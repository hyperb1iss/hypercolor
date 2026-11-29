//! The device card's folded output list: when it folds, what the toggle
//! says, and which selections open it.

use std::collections::HashSet;

use hypercolor_ui::pages::studio::pane_model::{
    FOLD_OUTPUTS_ABOVE, fold_label, output_list_folds, selects_part_of,
};

fn ids(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn selection(names: &[&str]) -> HashSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_placed_card_lists_a_handful_of_outputs_and_folds_many() {
    assert!(!output_list_folds(true, 2));
    assert!(!output_list_folds(true, FOLD_OUTPUTS_ABOVE));
    assert!(output_list_folds(true, FOLD_OUTPUTS_ABOVE + 1));
}

#[test]
fn an_unassigned_card_always_folds() {
    assert!(output_list_folds(false, 2));
    assert!(output_list_folds(false, 40));
}

#[test]
fn the_toggle_names_outputs_once_placed_and_channels_before() {
    assert_eq!(fold_label(true, 21), "21 outputs");
    assert_eq!(fold_label(false, 4), "4 channels");
}

#[test]
fn picking_one_output_selects_part_of_its_device() {
    let outputs = ids(&["a", "b", "c"]);
    assert!(selects_part_of(&outputs, &selection(&["b"])));
    assert!(selects_part_of(
        &outputs,
        &selection(&["a", "c", "elsewhere"])
    ));
}

#[test]
fn selecting_the_whole_device_or_none_of_it_is_not_a_part() {
    let outputs = ids(&["a", "b", "c"]);
    assert!(!selects_part_of(&outputs, &selection(&["a", "b", "c"])));
    assert!(!selects_part_of(&outputs, &selection(&["elsewhere"])));
    assert!(!selects_part_of(&outputs, &selection(&[])));
    assert!(!selects_part_of(&[], &selection(&["a"])));
}

// ── One row per bound component ─────────────────────────────────────────

mod component_rows {
    use hypercolor_types::attachment::{
        ComponentCanvasSize, ComponentCategory, ComponentSuggestedZone,
    };
    use hypercolor_types::spatial::{
        LedTopology, NormalizedPosition, Output, OutputComponent, StripDirection, Winding,
    };
    use hypercolor_ui::api::{ComponentBindingSummary, DeviceComponentsResponse, SegmentSummary};
    use hypercolor_ui::layout_utils::active_suggested_zones;
    use hypercolor_ui::pages::studio::pane_model::card_rows;

    const HUB: &str = "usb:nollie";

    fn segments() -> Vec<SegmentSummary> {
        serde_json::from_value(serde_json::json!([
            { "id": "channel-1", "name": "Channel 1", "led_count": 60, "topology": "strip" },
            { "id": "channel-2", "name": "Channel 2", "led_count": 256, "topology": "strip" },
        ]))
        .expect("valid segments")
    }

    fn fan(instance: u32) -> ComponentSuggestedZone {
        ComponentSuggestedZone {
            slot_id: "channel-2".to_owned(),
            template_id: "sl-infinity".to_owned(),
            template_name: "SL Infinity".to_owned(),
            name: format!("SL Infinity {}", instance + 1),
            instance,
            led_start: 256 + instance * 20,
            led_count: 20,
            category: ComponentCategory::Fan,
            default_size: ComponentCanvasSize::default(),
            topology: LedTopology::Ring {
                count: 20,
                start_angle: 0.0,
                direction: Winding::Clockwise,
            },
            led_mapping: None,
        }
    }

    fn output(id: &str, segment: &str, attachment: Option<&ComponentSuggestedZone>) -> Output {
        Output {
            id: id.to_owned(),
            name: id.to_owned(),
            device_id: HUB.to_owned(),
            zone_name: Some(segment.to_owned()),
            position: NormalizedPosition::new(0.5, 0.5),
            size: NormalizedPosition::new(0.1, 0.1),
            rotation: 0.0,
            scale: 1.0,
            display_order: 0,
            orientation: None,
            topology: LedTopology::Strip {
                count: 20,
                direction: StripDirection::LeftToRight,
            },
            led_positions: Vec::new(),
            led_mapping: None,
            sampling_mode: None,
            edge_behavior: None,
            shape: None,
            shape_preset: None,
            attachment: attachment.map(ComponentSuggestedZone::output_component),
            brightness: None,
        }
    }

    fn binding(enabled: bool, instances: u32) -> ComponentBindingSummary {
        ComponentBindingSummary {
            slot_id: "channel-2".to_owned(),
            template_id: "sl-infinity".to_owned(),
            template_name: "SL Infinity".to_owned(),
            name: None,
            enabled,
            instances,
            led_offset: 0,
            effective_led_count: 20 * instances,
        }
    }

    #[test]
    fn a_bound_channel_lists_one_row_per_component_matched_by_id() {
        let fans: Vec<_> = (0..3).map(fan).collect();
        let held = output(&fans[1].output_id(HUB), "channel-2", Some(&fans[1]));
        let elsewhere = output(&fans[2].output_id(HUB), "channel-2", Some(&fans[2]));
        let rows = card_rows(HUB, &segments(), &fans, Some(&[held]), &[elsewhere]);

        // Channel 1 as a whole, then fans 1 and 2; fan 3 is another
        // zone's.
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].segment, "Channel 1");
        assert!(rows[0].component.is_none());
        assert!(rows[0].outputs.is_empty());

        let first = rows[1].component.as_ref().expect("fan 1 row");
        assert_eq!(first.output_id, fans[0].output_id(HUB));
        assert_eq!(first.name, "SL Infinity 1");
        assert!(rows[1].outputs.is_empty(), "no zone holds fan 1");

        let second = rows[2].component.as_ref().expect("fan 2 row");
        assert_eq!(second.output_id, fans[1].output_id(HUB));
        assert_eq!(rows[2].outputs, vec![fans[1].output_id(HUB)]);
        assert_eq!(rows[2].segment, "Channel 2");
    }

    #[test]
    fn a_channel_held_whole_lists_as_one_row_with_every_output_on_it() {
        let fans: Vec<_> = (0..3).map(fan).collect();
        let whole = output("auto-nollie-channel-2", "Channel 2", None);
        let rows = card_rows(HUB, &segments(), &fans, Some(&[whole]), &[]);
        assert_eq!(rows.len(), 2);
        assert!(rows[1].component.is_none());
        assert_eq!(rows[1].outputs, vec!["auto-nollie-channel-2".to_owned()]);

        // With no bound components, a channel holding several outputs
        // stands for all of them.
        let pair = [
            output("fan-a", "channel-2", Some(&fans[0])),
            output("fan-b", "channel-2", Some(&fans[1])),
        ];
        let rows = card_rows(HUB, &segments(), &[], Some(&pair), &[]);
        assert_eq!(
            rows[1].outputs,
            vec!["fan-a".to_owned(), "fan-b".to_owned()]
        );
    }

    #[test]
    fn a_disabled_binding_lists_no_component_rows() {
        let profile = DeviceComponentsResponse {
            device_id: "nollie".to_owned(),
            device_name: "Nollie".to_owned(),
            slots: Vec::new(),
            bindings: vec![binding(false, 2), binding(true, 1)],
            suggested_zones: vec![fan(0), fan(1), fan(2)],
        };
        let active = active_suggested_zones(&profile);
        assert_eq!(active, vec![fan(2)], "only the enabled binding's zone");
        let rows = card_rows(HUB, &segments(), &active, Some(&[]), &[]);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[1]
                .component
                .as_ref()
                .map(|component| component.name.as_str()),
            Some("SL Infinity 3")
        );

        let disabled = DeviceComponentsResponse {
            bindings: vec![binding(false, 3)],
            ..profile
        };
        let rows = card_rows(
            HUB,
            &segments(),
            &active_suggested_zones(&disabled),
            Some(&[]),
            &[],
        );
        assert!(rows.iter().all(|row| row.component.is_none()));
    }

    #[test]
    fn component_output_ids_match_the_layout_seed() {
        let fans = [fan(0)];
        let seeded = hypercolor_ui::layout_geometry::seeded_attachment_layout(
            HUB,
            "Nollie",
            &fans,
            0,
            4.0 / 3.0,
        );
        assert_eq!(seeded.zones[0].id, "attachment-usb_nollie-channel_2-256-0");
        assert_eq!(seeded.zones[0].id, fans[0].output_id(HUB));
        assert_eq!(
            seeded.zones[0].attachment,
            Some(OutputComponent {
                template_id: "sl-infinity".to_owned(),
                slot_id: "channel-2".to_owned(),
                instance: 0,
                led_start: Some(256),
                led_count: Some(20),
                led_mapping: None,
            })
        );
    }
}
