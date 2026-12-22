//! CLIP light writes share one bridge budget, independent of DTLS frame delivery.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use hypercolor_driver_api::{Attempt, PeerDisposition, SkipReason, Transmission};
use hypercolor_types::device::{
    DeviceColorFormat, DeviceError, DeviceId, DeviceInfo, DeviceTopologyHint, SegmentInfo,
};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until};

use crate::{HueBridgeClient, HueEntertainmentConfig, HueLight, rgb_to_cie_xyb};

// Signify recommends up to ten individual light commands per second per bridge.
const INTERVAL: Duration = Duration::from_millis(100);

pub(crate) fn selected(
    ids: &[String],
    lights: &[HueLight],
    config: Option<&HueEntertainmentConfig>,
) -> Vec<HueLight> {
    if ids.is_empty() || crate::validate_light_ids(ids.iter().map(String::as_str)).is_err() {
        return Vec::new();
    }
    let mut streamed = HashSet::new();
    if let Some(area) = config {
        streamed.extend(area.light_services.iter());
        for channel in &area.channels {
            // Older bridges without light_services must identify the light
            // directly. An entertainment service id alone proves no ownership.
            if channel.members.is_empty() && area.light_services.is_empty() {
                return Vec::new();
            }
            for member in &channel.members {
                if let Some(id) = member
                    .light_id
                    .as_ref()
                    .filter(|id| lights.iter().any(|light| light.id == **id))
                {
                    streamed.insert(id);
                } else if area.light_services.is_empty() {
                    return Vec::new();
                }
            }
        }
    }
    ids.iter()
        .filter(|id| !streamed.contains(id))
        .filter_map(|id| {
            lights
                .iter()
                .find(|light| light.id == *id && !light.streaming)
                .cloned()
        })
        .collect()
}

pub(crate) fn append_segments(info: &mut DeviceInfo, targets: &[HueLight]) {
    if info.segments.is_empty() && !targets.is_empty() {
        info.capabilities.max_fps = 10;
    }
    info.segments
        .extend(targets.iter().map(|light| SegmentInfo {
            // Segment names are routing keys. Two lamps can share a Hue name.
            name: format!("{} ({})", light.name, light.id),
            led_count: 1,
            topology: DeviceTopologyHint::Point,
            color_format: DeviceColorFormat::Rgb,
            layout_hint: None,
        }));
    info.capabilities.led_count = info.total_led_count();
}

fn command(light: &HueLight, [red, green, blue]: [u8; 3], white_kelvin: u16) -> Value {
    let level = red.max(green).max(blue);
    if level == 0 {
        return json!({"on":{"on":false}});
    }
    let mut value = json!({"on":{"on":true}});
    if light.dimming {
        value["dimming"] = json!({"brightness": (100.0 * f64::from(level) / 255.0).max(1.0)});
    }
    if let Some((cool, warm)) = light.mirek
        && (!light.color || red == green && green == blue)
    {
        let kelvin = u32::from(white_kelvin.max(1));
        let mirek = ((1_000_000 + kelvin / 2) / kelvin).clamp(u32::from(cool), u32::from(warm));
        value["color_temperature"] = json!({"mirek":mirek});
    } else if light.color {
        let xy = rgb_to_cie_xyb(red, green, blue, &light.resolved_gamut());
        value["color"] = json!({"xy":{"x":xy.x,"y":xy.y}});
    }
    value
}

pub(crate) enum Progress {
    Waiting(Attempt),
    Sending(Transmission, usize),
}

pub(crate) struct Job {
    pub(crate) progress: Progress,
    pub(crate) lights: Arc<[HueLight]>,
    pub(crate) colors: Arc<Vec<[u8; 3]>>,
    pub(crate) brightness: u8,
}

impl Job {
    fn settle(self, superseded: bool) {
        match self.progress {
            Progress::Waiting(attempt) => {
                attempt.skip(if superseded {
                    SkipReason::Superseded
                } else {
                    SkipReason::Unchanged
                });
            }
            Progress::Sending(tx, pixels) => {
                if superseded {
                    tx.written_part(pixels.saturating_mul(3));
                } else {
                    tx.written();
                }
            }
        }
    }
}

// A frame can already have started on DTLS, so the mailbox owns either
// phase of its receipt until every remaining light has taken the update.
#[derive(Default)]
pub(crate) struct Mailbox(Mutex<Option<Job>>);

impl Mailbox {
    fn take(&self) -> Option<Job> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

pub(crate) fn post(sender: &watch::Sender<Mailbox>, job: Option<Job>) {
    if let Some(old) = sender.send_replace(Mailbox(Mutex::new(job))).take() {
        old.settle(true);
    }
}

pub(crate) async fn run(
    id: DeviceId,
    client: HueBridgeClient,
    white_kelvin: u16,
    mut frames: watch::Receiver<Mailbox>,
) {
    let mut last = HashMap::new();
    // A lamp with a local fault must not consume one of the bridge's
    // ten slots on every pass. Only its own retry is deferred.
    let mut retries = HashMap::<String, (Instant, Duration)>::new();
    let mut previous = Arc::default();
    let mut next = Instant::now();
    let mut cursor = 0;
    while frames.changed().await.is_ok() {
        let Some(mut job) = frames.borrow_and_update().take() else {
            continue;
        };
        // A topology refresh can be followed by another frame before the
        // worker sees the invalidation. Never reuse the old lamp cache then.
        if !Arc::ptr_eq(&previous, &job.lights) {
            last.clear();
            retries.clear();
            previous = Arc::clone(&job.lights);
        }
        let n = job.lights.len();
        let colors = &job.colors[job.colors.len() - n..];
        let mut remaining = n;
        let mut failure = None;
        let mut partial = false;
        let mut retry_at: Option<Instant> = None;
        while remaining > 0 {
            let i = cursor % n;
            let light = &job.lights[i];
            let body = command(
                light,
                super::backend::scale_color(colors[i], job.brightness),
                white_kelvin,
            );
            if let Some(&(at, _)) = retries.get(&light.id)
                && at > Instant::now()
            {
                retry_at = Some(retry_at.map_or(at, |earliest| earliest.min(at)));
                partial = true;
            } else if last.get(&light.id) != Some(&body) {
                sleep_until(next).await;
                // Start at the unsent lamp on the newest frame. An animated
                // first lamp must never starve its siblings.
                if frames.has_changed().unwrap_or(true) {
                    break;
                }
                next = Instant::now() + INTERVAL;
                if let Progress::Waiting(attempt) = job.progress {
                    job.progress = Progress::Sending(attempt.start(), 0);
                }
                let mut payload = body.clone();
                if light.dimming {
                    payload["dynamics"] = json!({"duration": INTERVAL.as_millis() * n as u128});
                }
                match client.update_light(&light.id, payload).await {
                    Ok(PeerDisposition::Accepted) => {
                        retries.remove(&light.id);
                        last.insert(light.id.clone(), body);
                        if let Progress::Sending(_, pixels) = &mut job.progress {
                            *pixels += 1;
                        }
                    }
                    refused => {
                        partial = true;
                        last.remove(&light.id);
                        let delay = retries
                            .get(&light.id)
                            .map_or(Duration::from_secs(1), |(_, delay)| {
                                (*delay * 2).min(Duration::from_secs(30))
                            });
                        retries.insert(light.id.clone(), (Instant::now() + delay, delay));
                        if let Err(error) = refused {
                            tracing::warn!(light = %light.id, %error, "Hue light transport failed");
                            failure = Some(DeviceError::write(id, error));
                        }
                    }
                }
            }
            cursor = (i + 1) % n;
            remaining -= 1;
        }
        // Only a complete pass can prove that backoff alone prevented I/O.
        // Breaking early means a newer frame took this one's place.
        if remaining == 0
            && let Some(at) = retry_at
            && let Progress::Waiting(attempt) = job.progress
        {
            attempt.skip(SkipReason::Deferred {
                retry_at: at.into_std(),
            });
        } else if partial && let Progress::Sending(tx, 0) = job.progress {
            if let Some(error) = failure {
                tx.failed_transient(error);
            } else {
                tx.answered(PeerDisposition::Declined);
            }
        } else {
            // DTLS and healthy CLIP writes already succeeded. Reporting a
            // bridge failure here could force the host to reopen the stream.
            job.settle(partial || remaining != 0);
        }
    }
}
