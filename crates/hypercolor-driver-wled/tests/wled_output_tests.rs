//! Physical LED outputs from WLED's `/json/cfg`, and when they split a
//! controller into one segment per output.

use hypercolor_driver_wled::backend::{WledDeviceInfo, WledLedOutput, parse_wled_led_outputs};
use serde_json::json;

fn info_with(led_count: u16, outputs: &[(u16, u16)]) -> WledDeviceInfo {
    WledDeviceInfo {
        firmware_version: "0.15.1".to_owned(),
        build_id: 2_412_100,
        mac: "0070077d22f0".to_owned(),
        name: "WLED-Gledopto".to_owned(),
        led_count,
        rgbw: false,
        max_segments: 32,
        fps: 40,
        power_draw_ma: 0,
        max_power_ma: 0,
        free_heap: 0,
        uptime_secs: 0,
        arch: "esp32".to_owned(),
        is_wifi: true,
        effect_count: 0,
        palette_count: 0,
        outputs: Some(
            outputs
                .iter()
                .map(|&(start, len)| WledLedOutput { start, len })
                .collect(),
        ),
    }
}

fn run_lengths(info: &WledDeviceInfo) -> Option<Vec<(usize, u16)>> {
    info.output_runs().map(|runs| {
        runs.into_iter()
            .map(|run| (run.number, run.led_count))
            .collect()
    })
}

#[test]
fn outputs_are_read_from_the_hardware_led_list() {
    // The shape a four-pin Gledopto serves, trimmed to the fields that matter.
    let cfg = json!({
        "hw": { "led": {
            "total": 207,
            "ins": [
                { "start": 0, "len": 88, "pin": [2], "type": 22, "skip": 0 },
                { "start": 88, "len": 26, "pin": [4], "type": 22, "skip": 0 },
                { "start": 114, "len": 63, "pin": [12], "type": 22, "skip": 0 },
                { "start": 177, "len": 30, "pin": [16], "type": 22, "skip": 0 },
            ],
        }},
    });

    assert_eq!(
        parse_wled_led_outputs(&cfg),
        Some(vec![
            WledLedOutput { start: 0, len: 88 },
            WledLedOutput { start: 88, len: 26 },
            WledLedOutput {
                start: 114,
                len: 63
            },
            WledLedOutput {
                start: 177,
                len: 30
            },
        ])
    );
}

#[test]
fn a_config_without_an_led_list_has_no_outputs() {
    assert_eq!(
        parse_wled_led_outputs(&json!({ "id": { "name": "WLED" } })),
        None
    );
    assert_eq!(
        parse_wled_led_outputs(&json!({ "hw": { "led": { "ins": "nope" } } })),
        None
    );
}

#[test]
fn one_malformed_entry_makes_the_list_unusable() {
    // Skipping a bad entry would renumber every output after it.
    for bad in [
        json!({ "start": 120 }),
        json!({ "start": -1, "len": 4 }),
        json!({ "start": 120, "len": 70_000 }),
    ] {
        let cfg = json!({ "hw": { "led": { "ins": [
            { "start": 0, "len": 120 },
            bad.clone(),
            { "start": 120, "len": 120 },
        ]}}});
        assert_eq!(parse_wled_led_outputs(&cfg), None, "{bad}");
    }
}

#[test]
fn outputs_that_tile_the_stream_become_numbered_runs() {
    let gledopto = info_with(207, &[(0, 88), (88, 26), (114, 63), (177, 30)]);
    assert_eq!(
        run_lengths(&gledopto),
        Some(vec![(1, 88), (2, 26), (3, 63), (4, 30)])
    );

    let theater = info_with(240, &[(0, 120), (120, 120)]);
    assert_eq!(run_lengths(&theater), Some(vec![(1, 120), (2, 120)]));
}

#[test]
fn runs_follow_the_stream_but_keep_the_number_wled_shows() {
    // Output 1 drives the second half of the stream.
    let info = info_with(100, &[(60, 40), (0, 60)]);
    assert_eq!(run_lengths(&info), Some(vec![(2, 60), (1, 40)]));
}

#[test]
fn an_empty_output_neither_splits_nor_shifts_the_numbering() {
    let info = info_with(100, &[(0, 60), (60, 0), (60, 40)]);
    assert_eq!(run_lengths(&info), Some(vec![(1, 60), (3, 40)]));
}

#[test]
fn a_single_output_stays_one_strip() {
    let mut unread = info_with(144, &[]);
    unread.outputs = None;
    assert_eq!(run_lengths(&unread), None, "no output list read");
    assert_eq!(run_lengths(&info_with(144, &[(0, 144)])), None);
    assert_eq!(run_lengths(&info_with(144, &[])), None);
    assert_eq!(run_lengths(&info_with(144, &[(0, 144), (144, 0)])), None);
}

#[test]
fn outputs_that_do_not_tile_the_stream_exactly_stay_one_strip() {
    let gap = info_with(100, &[(0, 40), (50, 50)]);
    assert_eq!(run_lengths(&gap), None, "a hole between outputs");

    let overlap = info_with(100, &[(0, 60), (50, 50)]);
    assert_eq!(run_lengths(&overlap), None, "two outputs on one LED");

    let late_start = info_with(100, &[(10, 40), (50, 50)]);
    assert_eq!(run_lengths(&late_start), None, "the stream starts unmapped");

    let short = info_with(120, &[(0, 50), (50, 50)]);
    assert_eq!(run_lengths(&short), None, "LEDs past the last output");

    let long = info_with(80, &[(0, 50), (50, 50)]);
    assert_eq!(run_lengths(&long), None, "outputs past the LED count");
}

#[test]
fn outputs_survive_a_serde_round_trip_and_default_when_absent() {
    let info = info_with(240, &[(0, 120), (120, 120)]);
    let restored: WledDeviceInfo =
        serde_json::from_str(&serde_json::to_string(&info).expect("serialize"))
            .expect("deserialize");
    assert_eq!(restored.outputs, info.outputs);

    let mut legacy = serde_json::to_value(&info).expect("serialize");
    legacy
        .as_object_mut()
        .expect("info is an object")
        .remove("outputs");
    let restored: WledDeviceInfo = serde_json::from_value(legacy).expect("deserialize");
    assert_eq!(restored.outputs, None);
}
