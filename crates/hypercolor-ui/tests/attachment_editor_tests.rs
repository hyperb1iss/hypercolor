use hypercolor_types::attachment::{ComponentCategory, ComponentOrigin, ComponentSlot};
use hypercolor_ui::api::{ComponentBindingSummary, TemplateSummary};
use hypercolor_ui::components::attachment_editor::{
    ComponentDraft, DraftRow, InlineResolution, InlineTemplate, TemplateChoice,
    expand_bindings_to_drafts, inline_template_id, resolve_inline_template, summarize_channel,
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

fn user_template(id: &str, category: ComponentCategory, led_count: u32) -> TemplateSummary {
    TemplateSummary {
        origin: ComponentOrigin::User,
        ..template(id, id, category, led_count)
    }
}

#[test]
fn a_rehydrated_user_strip_keeps_its_template_and_is_not_recreated() {
    // A strip saved before deterministic ids carries a clock-minted id.
    let saved = user_template("custom-strip-1717000000000-0", ComponentCategory::Strip, 60);
    let mut strip = binding(
        "channel-1",
        "custom-strip-1717000000000-0",
        "Custom Strip - 60 LEDs",
        1,
        0,
        Some("Desk"),
    );
    strip.effective_led_count = 60;
    let rows = expand_bindings_to_drafts("channel-1", &[strip], &[saved]);

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, ComponentDraft::Strip { led_count: 60 });
    assert_eq!(
        rows[0].template_choice(),
        TemplateChoice::Existing("custom-strip-1717000000000-0".to_owned()),
        "saving an unchanged row binds the template it was read back from"
    );

    // Edited, the row needs the template of its new shape.
    let mut edited = rows[0].clone();
    edited.kind = ComponentDraft::Strip { led_count: 72 };
    assert_eq!(
        edited.template_choice(),
        TemplateChoice::Inline(InlineTemplate {
            id: "custom-strip-72".to_owned(),
            kind: ComponentDraft::Strip { led_count: 72 },
        })
    );
    // Its source template is not content: the dirty check sees the edit,
    // never where the row came from.
    let mut fresh = DraftRow::from_component(String::new(), "Desk".to_owned());
    fresh.kind = ComponentDraft::Strip { led_count: 60 };
    fresh.persisted_target = rows[0].persisted_target;
    assert_eq!(fresh, rows[0]);
}

#[test]
fn a_rehydrated_matrix_reads_its_dimensions_from_its_template_id() {
    let saved = user_template("custom-matrix-4x16", ComponentCategory::Matrix, 64);
    let mut matrix = binding(
        "channel-1",
        "custom-matrix-4x16",
        "Custom Matrix",
        1,
        0,
        None,
    );
    matrix.effective_led_count = 64;
    let rows = expand_bindings_to_drafts("channel-1", &[matrix], &[saved]);
    assert_eq!(rows[0].kind, ComponentDraft::Matrix { cols: 4, rows: 16 });
    assert_eq!(
        rows[0].template_choice(),
        TemplateChoice::Existing("custom-matrix-4x16".to_owned())
    );
}

#[test]
fn inline_templates_have_deterministic_ids_shared_by_shape() {
    assert_eq!(
        inline_template_id(&ComponentDraft::Strip { led_count: 60 }).as_deref(),
        Some("custom-strip-60")
    );
    assert_eq!(
        inline_template_id(&ComponentDraft::Matrix { cols: 8, rows: 4 }).as_deref(),
        Some("custom-matrix-8x4")
    );
    assert_eq!(
        inline_template_id(&ComponentDraft::Component {
            template_id: "fan".to_owned()
        }),
        None
    );
    let a = DraftRow::from_component("x".to_owned(), "Left".to_owned());
    let mut left = a.clone();
    left.kind = ComponentDraft::Strip { led_count: 60 };
    let mut right = a;
    right.name = "Right".to_owned();
    right.kind = ComponentDraft::Strip { led_count: 60 };
    assert_eq!(left.template_choice(), right.template_choice());

    let mut remembered = left.clone();
    remembered.remember_template("custom-strip-60".to_owned());
    assert_eq!(
        remembered.template_choice(),
        TemplateChoice::Existing("custom-strip-60".to_owned())
    );
}

#[test]
fn an_existing_template_of_the_same_shape_is_reused_and_another_shape_is_stepped_past() {
    let inline = InlineTemplate {
        id: "custom-strip-60".to_owned(),
        kind: ComponentDraft::Strip { led_count: 60 },
    };
    assert_eq!(
        resolve_inline_template(&inline, &[]),
        Some(InlineResolution::Create("custom-strip-60".to_owned()))
    );
    assert_eq!(
        resolve_inline_template(
            &inline,
            &[user_template(
                "custom-strip-60",
                ComponentCategory::Strip,
                60
            )]
        ),
        Some(InlineResolution::Reuse("custom-strip-60".to_owned()))
    );
    // The id holds a template of another shape: try the next one, never
    // a clock-minted id.
    assert_eq!(
        resolve_inline_template(
            &inline,
            &[user_template(
                "custom-strip-60",
                ComponentCategory::Matrix,
                60
            )]
        ),
        Some(InlineResolution::Create("custom-strip-60-2".to_owned()))
    );
    assert_eq!(
        resolve_inline_template(
            &inline,
            &[
                user_template("custom-strip-60", ComponentCategory::Strip, 61),
                user_template("custom-strip-60-2", ComponentCategory::Strip, 60),
            ]
        ),
        Some(InlineResolution::Reuse("custom-strip-60-2".to_owned()))
    );
    let template = inline.template("custom-strip-60");
    assert_eq!(template.id, "custom-strip-60");
    assert_eq!(template.category, ComponentCategory::Strip);
    assert_eq!(template.origin, ComponentOrigin::User);
    assert_eq!(template.topology.led_count(), 60);
}
