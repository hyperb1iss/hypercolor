use hypercolor_types::attachment::{
    ComponentCategory, ComponentOrigin, ComponentSlot, ComponentSuggestedZone, ComponentTemplate,
};
use hypercolor_types::spatial::{Corner, LedTopology, NormalizedPosition, StripDirection};
use hypercolor_ui::api::{ComponentBindingSummary, TemplateSummary};
use hypercolor_ui::components::attachment_editor::{
    ComponentDraft, DraftRow, RowTemplate, expand_bindings_to_drafts, persisted_targets,
    readdress_rows, summarize_channel, template_listing,
};

fn slot() -> ComponentSlot {
    ComponentSlot {
        id: "channel-1".to_owned(),
        name: "Channel 1".to_owned(),
        led_start: 0,
        led_count: 48,
        suggested_categories: vec![ComponentCategory::Fan],
        allowed_templates: Vec::new(),
        allow_custom: true,
    }
}

fn template(id: &str, name: &str, category: ComponentCategory, led_count: u32) -> TemplateSummary {
    TemplateSummary {
        id: id.to_owned(),
        name: name.to_owned(),
        vendor: "Lian Li".to_owned(),
        category,
        origin: ComponentOrigin::BuiltIn,
        led_count,
        description: String::new(),
        image_url: None,
        tags: Vec::new(),
    }
}

fn binding(
    slot_id: &str,
    template_id: &str,
    template_name: &str,
    instances: u32,
    led_offset: u32,
    name: Option<&str>,
) -> ComponentBindingSummary {
    ComponentBindingSummary {
        slot_id: slot_id.to_owned(),
        template_id: template_id.to_owned(),
        template_name: template_name.to_owned(),
        name: name.map(ToOwned::to_owned),
        enabled: true,
        instances,
        led_offset,
        effective_led_count: 16_u32.saturating_mul(instances.max(1)),
    }
}

fn pack_rows(rows: &[DraftRow], templates: &[TemplateSummary]) -> Vec<(u32, u32)> {
    let mut offset = 0_u32;
    rows.iter()
        .map(|row| {
            let led_count = row
                .led_count(templates)
                .expect("test rows should resolve to a template");
            let placement = (offset, offset.saturating_add(led_count));
            offset = placement.1;
            placement
        })
        .collect()
}

#[test]
fn expand_slot_bindings_splits_multi_instance_bindings_into_rows() {
    let rows = expand_bindings_to_drafts(
        "channel-1",
        &[binding(
            "channel-1",
            "lian-li-sl-unifan-fan",
            "Lian Li UNIFan SL120 - 16 LED",
            3,
            0,
            Some("Top Fan"),
        )],
        &[],
        &[],
    );

    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].name, "Top Fan 1");
    assert_eq!(rows[2].name, "Top Fan 3");
}

#[test]
fn expand_bindings_to_drafts_tracks_saved_binding_targets_per_instance() {
    let rows = expand_bindings_to_drafts(
        "channel-1",
        &[
            binding("channel-1", "rear-fan", "Rear Fan", 1, 16, Some("Rear")),
            binding("channel-1", "front-fan", "Front Fan", 2, 0, Some("Front")),
        ],
        &[],
        &[],
    );

    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].name, "Front 1");
    assert_eq!(
        rows[0]
            .persisted_target
            .expect("saved rows should carry a persisted target")
            .binding_index,
        1
    );
    assert_eq!(
        rows[1]
            .persisted_target
            .expect("second instance should carry a persisted target")
            .instance,
        1
    );
    assert_eq!(
        rows[2]
            .persisted_target
            .expect("later bindings should preserve their original index")
            .binding_index,
        0
    );
}

#[test]
fn pack_slot_rows_auto_packs_rows_without_manual_offsets() {
    let templates = vec![template(
        "lian-li-sl-unifan-fan",
        "Lian Li UNIFan SL120 - 16 LED",
        ComponentCategory::Fan,
        16,
    )];
    let rows = vec![
        DraftRow::from_component("lian-li-sl-unifan-fan".to_owned(), String::new()),
        DraftRow::from_component("lian-li-sl-unifan-fan".to_owned(), String::new()),
        DraftRow::from_component("lian-li-sl-unifan-fan".to_owned(), String::new()),
    ];

    let packed = pack_rows(&rows, &templates);

    assert_eq!(packed.len(), 3);
    assert_eq!(packed[0].0, 0);
    assert_eq!(packed[1].0, 16);
    assert_eq!(packed[2].0, 32);
    assert_eq!(packed[2].1, 48);
}

#[test]
fn summarize_slot_rows_flags_overflow_when_rows_exceed_slot_capacity() {
    let slot = slot();
    let templates = vec![
        template(
            "fan",
            "Lian Li UNIFan SL120 - 16 LED",
            ComponentCategory::Fan,
            16,
        ),
        template(
            "strip",
            "Lian Li O11 Dynamic Evo Front Strip - 47 LED",
            ComponentCategory::Case,
            47,
        ),
    ];
    let rows = vec![
        DraftRow::from_component("fan".to_owned(), String::new()),
        DraftRow::from_component("strip".to_owned(), String::new()),
    ];

    let summary = summarize_channel(&slot, &rows, &templates);

    assert_eq!(summary.total_leds, 63);
    assert_eq!(summary.overflow_leds, 15);
    assert!(!summary.is_valid());
}

/// Saving a channel moves its components to the end of the device's list,
/// so the components of every other channel change places too.
#[test]
fn rows_follow_their_components_when_another_channel_is_saved() {
    let templates = [template("fan", "Fan", ComponentCategory::Fan, 16)];
    let fan = |slot: &str, offset: u32| binding(slot, "fan", "Fan", 1, offset, None);
    let before = [
        fan("channel-1", 0),
        fan("channel-2", 0),
        fan("channel-2", 16),
    ];
    let mut saved = expand_bindings_to_drafts("channel-2", &before, &templates, &[]);
    let mut drafts = saved.clone();
    // One row taken off and one added, neither saved yet.
    drafts.remove(0);
    drafts.push(DraftRow::new_strip(8));

    let after = [
        fan("channel-2", 0),
        fan("channel-2", 16),
        fan("channel-1", 0),
    ];
    readdress_rows(
        &mut saved,
        &mut drafts,
        &persisted_targets("channel-2", &after),
    );
    let places = |rows: &[DraftRow]| {
        rows.iter()
            .map(|row| row.persisted_target.map(|target| target.binding_index))
            .collect::<Vec<_>>()
    };
    assert_eq!(places(&saved), [Some(0), Some(1)]);
    assert_eq!(places(&drafts), [Some(1), None]);
}

/// Edits made while a save was on its way are still edits after it.
#[test]
fn a_save_marks_only_what_it_sent_as_saved() {
    let sent = vec![DraftRow::new_strip(8)];
    let mut drafts = sent.clone();
    drafts[0].name = "Shelf".to_owned();

    let stored = [binding("channel-1", "custom", "Custom", 1, 0, None)];
    let mut saved = sent;
    readdress_rows(
        &mut saved,
        &mut drafts,
        &persisted_targets("channel-1", &stored),
    );
    assert_ne!(saved, drafts);
    assert_eq!(saved[0].persisted_target, drafts[0].persisted_target);
    drafts[0].name.clear();
    assert_eq!(saved, drafts);
}

#[test]
fn rows_that_no_longer_match_what_is_saved_point_nowhere() {
    let stored = [
        binding("channel-1", "fan", "Fan", 1, 0, None),
        binding("channel-1", "fan", "Fan", 1, 16, None),
    ];
    let mut saved = expand_bindings_to_drafts("channel-1", &stored, &[], &[]);
    let mut drafts = saved.clone();
    readdress_rows(
        &mut saved,
        &mut drafts,
        &persisted_targets("channel-1", &stored[..1]),
    );
    assert!(
        saved
            .iter()
            .chain(&drafts)
            .all(|row| row.persisted_target.is_none())
    );
}

/// The template a new row of this kind makes when the library has none.
fn made_for(kind: ComponentDraft) -> ComponentTemplate {
    let mut row = DraftRow::new_strip(1);
    row.kind = kind;
    match row.template(&[]) {
        RowTemplate::New(template) => *template,
        RowTemplate::Existing(id) => panic!("an empty library has no {id}"),
    }
}

/// The one row a channel opens with when `template` is saved on it.
fn reopened(template: &ComponentTemplate, name: Option<&str>, instances: u32) -> Vec<DraftRow> {
    let mut saved = binding(
        "channel-1",
        &template.id,
        &template.name,
        instances,
        0,
        name,
    );
    saved.effective_led_count = template.led_count() * instances;
    let zone = ComponentSuggestedZone {
        slot_id: "channel-1".to_owned(),
        template_id: template.id.clone(),
        template_name: template.name.clone(),
        name: template.name.clone(),
        instance: 0,
        led_start: 0,
        led_count: template.led_count(),
        category: template.category.clone(),
        default_size: template.default_size,
        topology: template.topology.clone(),
        led_mapping: template.led_mapping.clone(),
    };
    expand_bindings_to_drafts(
        "channel-1",
        &[saved],
        &[template_listing(template)],
        &[zone],
    )
}

const WIDE: ComponentDraft = ComponentDraft::Matrix { cols: 8, rows: 2 };
const SQUARE: ComponentDraft = ComponentDraft::Matrix { cols: 4, rows: 4 };

#[test]
fn a_saved_matrix_opens_with_its_own_columns_and_rows() {
    let rows = reopened(&made_for(WIDE), None, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, WIDE);
}

/// Three matrices of 16 lights are not three of 48.
#[test]
fn chained_copies_of_a_matrix_each_open_at_the_size_of_one() {
    let rows = reopened(&made_for(WIDE), None, 3);
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.kind == WIDE));
}

#[test]
fn a_row_left_alone_keeps_the_template_it_was_saved_with() {
    let mut shelf = made_for(ComponentDraft::Strip { led_count: 30 });
    shelf.name = "Shelf".to_owned();
    let twin = made_for(ComponentDraft::Strip { led_count: 30 });
    let library = [template_listing(&twin), template_listing(&shelf)];
    let own = RowTemplate::Existing(shelf.id.clone());
    for name in [None, Some("Desk")] {
        let mut row = reopened(&shelf, name, 1).remove(0);
        assert_eq!(row.kind, ComponentDraft::Strip { led_count: 30 });
        assert_eq!(row.template(&library), own);
        // Its name is kept beside the template, not in it.
        row.name = "Bookcase".to_owned();
        assert_eq!(row.template(&library), own);
    }
}

/// A row without a name goes by its template's, so one that lost its name
/// cannot stay on a template called after it.
#[test]
fn a_row_whose_name_was_cleared_moves_to_a_template_called_after_its_size() {
    let mut shelf = made_for(ComponentDraft::Strip { led_count: 30 });
    shelf.name = "Shelf".to_owned();
    let plain = made_for(ComponentDraft::Strip { led_count: 30 });
    let library = [template_listing(&shelf), template_listing(&plain)];
    let mut row = reopened(&shelf, Some("Shelf"), 1).remove(0);
    row.name.clear();
    assert_eq!(row.template(&library), RowTemplate::Existing(plain.id));
}

#[test]
fn a_resized_row_takes_a_template_of_its_new_size() {
    let small = made_for(ComponentDraft::Strip { led_count: 30 });
    let large = made_for(ComponentDraft::Strip { led_count: 40 });
    let mut row = reopened(&small, None, 1).remove(0);
    row.kind = ComponentDraft::Strip { led_count: 40 };
    let library = [template_listing(&small), template_listing(&large)];
    assert_eq!(row.template(&library), RowTemplate::Existing(large.id));
    assert!(matches!(row.template(&library[..1]), RowTemplate::New(_)));
}

/// Both have sixteen lights and neither can stand in for the other.
#[test]
fn a_matrix_never_takes_the_template_of_another_shape() {
    let square = template_listing(&made_for(SQUARE));
    let mut row = DraftRow::new_strip(1);
    row.kind = WIDE;
    let RowTemplate::New(made) = row.template(std::slice::from_ref(&square)) else {
        panic!("8 by 2 is not 4 by 4");
    };
    assert_eq!(
        made.topology,
        LedTopology::Matrix {
            width: 8,
            height: 2,
            serpentine: true,
            start_corner: Corner::TopLeft,
        }
    );
    let library = [square, template_listing(&made)];
    assert_eq!(row.template(&library), RowTemplate::Existing(made.id));
}

/// The library says nothing about where the lights sit, so a strip somebody
/// wrote by hand is never taken for a straight one of the same length.
#[test]
fn a_new_strip_never_takes_a_template_with_a_story_of_its_own() {
    let mut fan = made_for(ComponentDraft::Strip { led_count: 20 });
    fan.description = "A fan that goes on strip channels".to_owned();
    let row = DraftRow::new_strip(20);
    assert!(matches!(
        row.template(&[template_listing(&fan)]),
        RowTemplate::New(_)
    ));
}

/// Opening these as strips would lose the shape at the next save.
#[test]
fn a_template_no_strip_or_matrix_describes_stays_a_library_component() {
    let strip = || made_for(ComponentDraft::Strip { led_count: 2 });
    let bent = ComponentTemplate {
        topology: LedTopology::Custom {
            positions: vec![
                NormalizedPosition { x: 0.0, y: 0.0 },
                NormalizedPosition { x: 1.0, y: 1.0 },
            ],
        },
        ..strip()
    };
    let backwards = ComponentTemplate {
        topology: LedTopology::Strip {
            count: 2,
            direction: StripDirection::RightToLeft,
        },
        ..strip()
    };
    let rewired = ComponentTemplate {
        led_mapping: Some(vec![1, 0]),
        ..strip()
    };
    let case = ComponentTemplate {
        category: ComponentCategory::Case,
        ..strip()
    };
    for template in [bent, backwards, rewired, case] {
        let row = reopened(&template, None, 1).remove(0);
        assert_eq!(
            row.kind,
            ComponentDraft::Component {
                template_id: template.id.clone()
            }
        );
        assert_eq!(row.template(&[]), RowTemplate::Existing(template.id));
    }
}
