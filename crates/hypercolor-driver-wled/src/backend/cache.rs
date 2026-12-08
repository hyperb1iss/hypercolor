//! Device identity and metadata cache for WLED backends.
//!
//! Holds the types parsed from `/json/info`, `/json/state`, and the LED
//! outputs in `/json/cfg`, the state used to construct frames, describe the
//! controller's segments, and negotiate output behavior.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

// ── WLED Device Info ────────────────────────────────────────────────────

/// Information enriched from WLED's `/json/info` endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WledDeviceInfo {
    /// Firmware version string (e.g., "0.15.3").
    pub firmware_version: String,
    /// Firmware build ID in YYMMDDB format.
    pub build_id: u32,
    /// Hardware MAC address, lowercase hex without colons.
    pub mac: String,
    /// Human-friendly name configured in WLED.
    pub name: String,
    /// Total LED count across all segments.
    pub led_count: u16,
    /// Whether the device has RGBW LEDs.
    pub rgbw: bool,
    /// Maximum number of segments supported.
    pub max_segments: u8,
    /// Frames per second the strip was showing when it was asked. It says
    /// what the controller was doing, not what it can do: an idle one reports
    /// next to nothing, and one being streamed to reports the stream's rate.
    pub fps: u8,
    /// Current power draw in milliamps (if ABL is enabled).
    pub power_draw_ma: u16,
    /// Maximum power budget in milliamps.
    pub max_power_ma: u16,
    /// Free heap memory in bytes (health indicator).
    pub free_heap: u32,
    /// Uptime in seconds.
    pub uptime_secs: u32,
    /// Architecture string (e.g., "esp32").
    pub arch: String,
    /// Whether the controller is currently connected over `WiFi`.
    #[serde(default)]
    pub is_wifi: bool,
    /// Number of built-in effects.
    pub effect_count: u8,
    /// Number of palettes.
    pub palette_count: u16,
    /// Physical LED outputs from `/json/cfg`, in WLED's own order. `None`
    /// when this read produced no usable output list.
    #[serde(default)]
    pub outputs: Option<Vec<WledLedOutput>>,
}

const MIN_TARGET_FPS: u32 = 15;
const MAX_TARGET_FPS: u32 = 60;

/// One physical LED output (a data pin and its strip) from WLED's
/// `/json/cfg` `hw.led.ins`, as a range of the realtime pixel stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WledLedOutput {
    /// First stream index the output drives.
    pub start: u16,
    /// Number of LEDs on the output.
    pub len: u16,
}

/// One physical output as a run of the realtime stream: its 1-based number
/// in WLED's output list and its LED count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WledOutputRun {
    /// The output's number as WLED's LED settings page shows it.
    pub number: usize,
    /// LEDs on the output.
    pub led_count: u16,
}

impl WledDeviceInfo {
    /// The physical outputs as consecutive runs of the realtime stream,
    /// ordered by where they start.
    ///
    /// `None` unless two or more outputs tile the stream from LED 0 to the
    /// reported LED count with no gap and no overlap. A single output, or a
    /// layout Hypercolor cannot map exactly, streams as one strip.
    #[must_use]
    pub fn output_runs(&self) -> Option<Vec<WledOutputRun>> {
        let mut outputs: Vec<(usize, WledLedOutput)> = self
            .outputs
            .as_deref()?
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, output)| output.len > 0)
            .map(|(index, output)| (index + 1, output))
            .collect();
        if outputs.len() < 2 {
            return None;
        }
        outputs.sort_by_key(|(_, output)| output.start);

        let mut next_start = 0_u32;
        for (_, output) in &outputs {
            if u32::from(output.start) != next_start {
                return None;
            }
            next_start += u32::from(output.len);
        }
        if next_start != u32::from(self.led_count) {
            return None;
        }

        Some(
            outputs
                .into_iter()
                .map(|(number, output)| WledOutputRun {
                    number,
                    led_count: output.len,
                })
                .collect(),
        )
    }

    /// The rate worth streaming at: as many frames as the LED data lines can
    /// carry, within the range Hypercolor streams in.
    ///
    /// An LED takes a bit every 1.25 microseconds, and a strip latches after a
    /// pause. An ESP32 drives its outputs side by side, so the longest one
    /// sets the pace. An ESP8266 drives them one after another on the core
    /// that also runs its Wi-Fi, and reaches about half of what the line
    /// allows.
    #[must_use]
    pub fn target_fps(&self) -> u32 {
        const LATCH_US: u32 = 300;
        let one_core = self.arch.eq_ignore_ascii_case("esp8266");
        let leds = self
            .outputs
            .as_deref()
            .filter(|_| !one_core)
            .and_then(|outputs| outputs.iter().map(|output| output.len).max())
            .filter(|longest| *longest > 0)
            .unwrap_or(self.led_count);
        let us_per_led = if self.rgbw { 40 } else { 30 };
        let line_fps = 1_000_000 / (u32::from(leds) * us_per_led + LATCH_US);
        let reached = if one_core { line_fps / 2 } else { line_fps };
        reached.clamp(MIN_TARGET_FPS, MAX_TARGET_FPS)
    }
}

// ── WLED Segment Info ───────────────────────────────────────────────────

/// A WLED segment as reported by `/json/state`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WledSegmentInfo {
    /// Segment index (0-based).
    pub id: u8,
    /// Start LED index (inclusive).
    pub start: u16,
    /// Stop LED index (exclusive).
    pub stop: u16,
    /// LED grouping factor.
    pub grouping: u8,
    /// Spacing between groups.
    pub spacing: u8,
    /// Whether the segment is currently on.
    pub on: bool,
    /// Segment brightness (0-255).
    pub brightness: u8,
    /// Whether the LEDs in this segment support RGBW.
    pub rgbw: bool,
    /// Virtual light capabilities bitfield.
    pub light_capabilities: u8,
}

impl WledSegmentInfo {
    /// Logical LED count accounting for grouping and spacing.
    #[must_use]
    pub fn pixel_count(&self) -> u16 {
        let raw = self.stop.saturating_sub(self.start);
        if self.grouping == 0 || self.spacing == 0 {
            return raw;
        }
        let group_size = u16::from(self.grouping) + u16::from(self.spacing);
        if group_size == 0 {
            return raw;
        }
        raw / group_size * u16::from(self.grouping)
    }
}

// ── JSON API Parsing ────────────────────────────────────────────────────

/// Parse the WLED `/json/info` response into a [`WledDeviceInfo`].
///
/// # Errors
///
/// Returns an error if required fields are missing or malformed.
pub fn parse_wled_info(json: &serde_json::Value) -> Result<WledDeviceInfo> {
    json.get("ver")
        .and_then(serde_json::Value::as_str)
        .context("WLED /json/info missing 'ver' field")?;

    #[allow(clippy::cast_possible_truncation, clippy::as_conversions)]
    Ok(WledDeviceInfo {
        firmware_version: json["ver"].as_str().unwrap_or("unknown").to_owned(),
        build_id: json["vid"].as_u64().unwrap_or(0) as u32,
        mac: json["mac"].as_str().unwrap_or("").to_owned(),
        name: json["name"].as_str().unwrap_or("WLED").to_owned(),
        led_count: json["leds"]["count"].as_u64().unwrap_or(0) as u16,
        rgbw: json["leds"]["rgbw"].as_bool().unwrap_or(false),
        max_segments: json["leds"]["maxseg"].as_u64().unwrap_or(1) as u8,
        fps: json["leds"]["fps"].as_u64().unwrap_or(0) as u8,
        power_draw_ma: json["leds"]["pwr"].as_u64().unwrap_or(0) as u16,
        max_power_ma: json["leds"]["maxpwr"].as_u64().unwrap_or(0) as u16,
        free_heap: json["freeheap"].as_u64().unwrap_or(0) as u32,
        uptime_secs: json["uptime"].as_u64().unwrap_or(0) as u32,
        arch: json["arch"].as_str().unwrap_or("unknown").to_owned(),
        is_wifi: json["wifi"]["bssid"]
            .as_str()
            .is_some_and(|bssid| !bssid.trim().is_empty()),
        effect_count: json["fxcount"].as_u64().unwrap_or(0) as u8,
        palette_count: json["palcount"].as_u64().unwrap_or(0) as u16,
        outputs: None,
    })
}

/// Parse the physical LED outputs from a WLED `/json/cfg` response.
///
/// `None` when the config has no `hw.led.ins` list or any entry lacks a
/// usable `start` and `len`: skipping one would shift the number of every
/// output after it.
#[must_use]
pub fn parse_wled_led_outputs(json: &serde_json::Value) -> Option<Vec<WledLedOutput>> {
    json["hw"]["led"]["ins"]
        .as_array()?
        .iter()
        .map(|output| {
            let start = u16::try_from(output["start"].as_u64()?).ok()?;
            let len = u16::try_from(output["len"].as_u64()?).ok()?;
            Some(WledLedOutput { start, len })
        })
        .collect()
}

/// Parse segments from the WLED `/json/state` response.
///
/// # Errors
///
/// Returns an error if the `seg` array is missing or malformed.
pub fn parse_wled_segments(json: &serde_json::Value) -> Result<Vec<WledSegmentInfo>> {
    let segments = json["seg"]
        .as_array()
        .context("Missing 'seg' array in WLED state response")?;

    #[allow(clippy::cast_possible_truncation, clippy::as_conversions)]
    let result: Vec<WledSegmentInfo> = segments
        .iter()
        .enumerate()
        .map(|(i, seg)| {
            // Bit 0 = RGB, Bit 1 = White in WLED's light capability bitfield.
            let lc = seg["lc"].as_u64().unwrap_or(1) as u8;
            let has_white = (lc & 0x02) != 0;

            WledSegmentInfo {
                id: seg["id"].as_u64().unwrap_or(i as u64) as u8,
                start: seg["start"].as_u64().unwrap_or(0) as u16,
                stop: seg["stop"].as_u64().unwrap_or(0) as u16,
                grouping: seg["grp"].as_u64().unwrap_or(1) as u8,
                spacing: seg["spc"].as_u64().unwrap_or(0) as u8,
                on: seg["on"].as_bool().unwrap_or(true),
                brightness: seg["bri"].as_u64().unwrap_or(255) as u8,
                rgbw: has_white,
                light_capabilities: lc,
            }
        })
        .collect();

    Ok(result)
}
