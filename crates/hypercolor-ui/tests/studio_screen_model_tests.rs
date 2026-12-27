//! The rules for a screen in Studio: where its layers live, what the
//! composition panel lists for it, what its chip says, where a new face
//! goes, and how a face is copied onto the same screen of another scene.

#[path = "support/rig.rs"]
mod rig;

use std::collections::{HashMap, HashSet};

use hypercolor_types::api::displays::{DisplayFaceRendering, DisplayFaceScope};
use hypercolor_types::api::scene::{
    ZoneMember, ZoneMemberId, ZoneResource, ZoneSceneRef, ZoneViewOf,
};
use hypercolor_types::device::DeviceId;
use hypercolor_types::effect::EffectId;
use hypercolor_types::layer::{
    BlendMode, LayerAdjust, LayerScope, LayerSource, LayerTransform, SceneLayer, SceneLayerId,
};
use hypercolor_types::scene::{DisplayFaceTarget, SceneId, SceneMutationMode, ZoneId, ZoneRole};
use hypercolor_ui::pages::studio::screen_model::{
    Composition, FaceReport, KEPT_CHIP, KEPT_NOTICE, KeptFaceRow, KeptSelection, PlacedScreen,
    ScreenRef, StackHome, UnplacedDisplay, add_outcome_words, card_face, copy_layer_to_scene,
    copy_prompt, faceless_displays, is_screen_layer, kept_face_row, kept_selection, placed_screens,
    plan_add_to_all_screens, plan_screen_adds, reorder_within, screen_chip, screen_panel,
    screens_label, screens_refusal, selected_screens, takes_copies, unplaced_face, unplaced_screen,
    unplaced_screens, zone_screen_lines,
};
use hypercolor_ui::pages::studio::screen_model::{layer_scene_id, unplaced_screen_lines};

use rig::{DESK, EVENING, MOVIE, Shows, THEATER, live};

fn member(id: &str, device: &str, segment: Option<&str>, name: &str) -> ZoneMember {
    ZoneMember {
        id: ZoneMemberId(id.to_owned()),
        device_id: device.to_owned(),
        segment: segment.map(str::to_owned),
        name: name.to_owned(),
    }
}

fn zone(name: &str, role: ZoneRole, members: Vec<ZoneMember>) -> ZoneResource {
    ZoneResource {
        audio: hypercolor_types::scene::ZoneAudio::Rig,
        id: ZoneId::new(),
        name: name.to_owned(),
        description: None,
        role,
        enabled: true,
        brightness: 1.0,
        color: None,
        display_target: None,
        members,
        layout: None,
        layers: Vec::new(),
        view_of: None,
        scene: None,
    }
}

/// A display zone for `device`: a view of `owner` when one is given, a
/// stored zone of the screen's own otherwise.
fn display_zone(device: DeviceId, owner: Option<(&ZoneResource, &str)>) -> ZoneResource {
    let mut zone = zone("LCD", ZoneRole::Display, Vec::new());
    zone.display_target = Some(DisplayFaceTarget::new(device));
    zone.view_of = owner.map(|(owner, output)| ZoneViewOf {
        zone: owner.id,
        member: ZoneMemberId(output.to_owned()),
    });
    zone
}

fn layer(name: &str, scope: Option<&[&str]>) -> SceneLayer {
    SceneLayer {
        id: SceneLayerId::new(),
        name: Some(name.to_owned()),
        source: LayerSource::ColorFill {
            rgba: [0.2, 0.4, 0.6, 1.0],
        },
        blend: BlendMode::Alpha,
        opacity: 1.0,
        transform: LayerTransform::default(),
        adjust: LayerAdjust::default(),
        bindings: Vec::new(),
        enabled: true,
        scope: scope.map(|ids| LayerScope {
            outputs: ids.iter().map(|id| (*id).to_owned()).collect(),
        }),
    }
}

fn ids(ids: &[&str]) -> HashSet<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

/// A rig of three panels and a keyboard: Main holds the keyboard and two
/// panels, Desk holds the third.
struct Rig {
    zones: Vec<ZoneResource>,
    devices: [DeviceId; 3],
    physical: HashMap<String, String>,
}

impl Rig {
    fn new() -> Self {
        let devices = [DeviceId::new(), DeviceId::new(), DeviceId::new()];
        let main = zone(
            "Primary",
            ZoneRole::Primary,
            vec![
                member("k70", "usb:k70", None, "K70"),
                member("lcd1", "sim:lcd1", Some("Display"), "TL LCD 1"),
                member("lcd2", "sim:lcd2", Some("Display"), "TL LCD 2"),
            ],
        );
        let desk = zone(
            "Desk",
            ZoneRole::Custom,
            vec![member("lcd3", "sim:lcd3", Some("Display"), "Pump")],
        );
        let views = vec![
            display_zone(devices[0], Some((&main, "lcd1"))),
            display_zone(devices[1], Some((&main, "lcd2"))),
            display_zone(devices[2], Some((&desk, "lcd3"))),
        ];
        let physical = HashMap::from([
            ("sim:lcd1".to_owned(), devices[0].to_string()),
            ("sim:lcd2".to_owned(), devices[1].to_string()),
            ("sim:lcd3".to_owned(), devices[2].to_string()),
        ]);
        let mut zones = vec![main, desk];
        zones.extend(views);
        Self {
            zones,
            devices,
            physical,
        }
    }

    fn screens(&self) -> Vec<PlacedScreen> {
        placed_screens(&self.zones, &self.physical, true)
    }

    fn main(&mut self) -> &mut ZoneResource {
        &mut self.zones[0]
    }
}

// ── Where a screen's layers live ─────────────────────────────────────────

#[test]
fn a_placed_screen_keeps_its_layers_in_the_zone_that_places_it() {
    let rig = Rig::new();
    let screens = rig.screens();

    let names: Vec<&str> = screens.iter().map(|screen| screen.name.as_str()).collect();
    assert_eq!(names, ["TL LCD 1", "TL LCD 2", "Pump"]);
    assert_eq!(screens[0].zone_name, "Main");
    assert_eq!(screens[2].zone_name, "Desk");
    assert!(
        screens
            .iter()
            .all(|screen| screen.home == Some(StackHome::Owner))
    );
    assert_eq!(
        screens[0].home_zone_id(),
        Some(rig.zones[0].id.to_string().as_str())
    );
    assert_eq!(
        screens[0].device_id.as_deref(),
        Some(rig.devices[0].to_string().as_str())
    );
}

#[test]
fn a_screen_with_a_stored_zone_is_addressed_through_that_zone() {
    // A stack the daemon could not convert exactly stays in a zone of the
    // screen's own, with no view_of, and is written through that zone.
    let mut rig = Rig::new();
    rig.zones[2].view_of = None;
    let stored = rig.zones[2].id.to_string();

    let screens = rig.screens();
    assert_eq!(screens[0].home, Some(StackHome::Stored(stored.clone())));
    assert_eq!(screens[0].home_zone_id(), Some(stored.as_str()));
    assert_eq!(screens[1].home, Some(StackHome::Owner));
}

#[test]
fn a_daemon_from_before_screen_layers_stores_every_screen_in_its_own_zone() {
    let mut rig = Rig::new();
    for zone in &mut rig.zones[2..] {
        zone.view_of = None;
    }
    // One screen has no zone stored for it at all: nothing can hold a layer.
    rig.zones.pop();

    let screens = placed_screens(&rig.zones, &rig.physical, false);
    assert!(matches!(screens[0].home, Some(StackHome::Stored(_))));
    assert!(matches!(screens[1].home, Some(StackHome::Stored(_))));
    assert_eq!(screens[2].home, None);
    assert_eq!(screens[2].home_zone_id(), None);
}

#[test]
fn identical_panel_names_are_told_apart_by_count() {
    let mut rig = Rig::new();
    for member in &mut rig.main().members {
        if member.segment.is_some() {
            member.name = "Uni Fan TL LCD".to_owned();
        }
    }
    let names: Vec<String> = rig
        .screens()
        .into_iter()
        .map(|screen| screen.name)
        .collect();
    assert_eq!(names, ["Uni Fan TL LCD 1", "Uni Fan TL LCD 2", "Pump"]);
}

#[test]
fn a_display_no_zone_places_is_unplaced() {
    let rig = Rig::new();
    let stray = DeviceId::new();
    let displays = vec![
        (rig.devices[0].to_string(), "TL LCD 1".to_owned()),
        (stray.to_string(), "Spare panel".to_owned()),
    ];
    assert_eq!(unplaced_screens(&displays, &rig.screens()), ["Spare panel"]);
}

// ── The selection that turns the panel to screens ────────────────────────

#[test]
fn a_screen_no_zone_places_opens_on_the_stack_the_scene_keeps_for_it() {
    let main = zone("Main", ZoneRole::Primary, Vec::new());
    let device = DeviceId::new();
    let mut own = display_zone(device, None);
    own.layers = vec![layer("Glow", None), layer("Clock", None)];
    let zones = vec![main, own.clone()];
    let display = |device: DeviceId, name: &str| UnplacedDisplay {
        device_id: device.to_string(),
        layout_id: format!("simulator:{device}"),
        name: name.to_owned(),
    };

    let screen = unplaced_screen(&zones, &[], &display(device, "Spare panel"))
        .expect("the scene keeps its stack");
    assert!(!screen.placed);
    assert_eq!(screen.name, "Spare panel");
    assert_eq!(screen.home, Some(StackHome::Stored(own.id.to_string())));
    assert_eq!(screen.home_zone_id(), Some(own.id.to_string().as_str()));

    // Its panel lists that stack top first, written through that zone,
    // and nothing behind it: no canvas is behind a screen no zone places,
    // so no row is how the stack meets one.
    let panel = screen_panel(&zones, &[&screen]).expect("panel");
    assert_eq!(panel.title, "Spare panel");
    assert_eq!(panel.heading, "On this screen");
    assert_eq!(
        panel
            .rows
            .iter()
            .map(|row| (row.zone_id.as_str(), row.layer_id, row.meets_backdrop))
            .collect::<Vec<_>>(),
        [
            (screen.zone_id.as_str(), own.layers[1].id, false),
            (screen.zone_id.as_str(), own.layers[0].id, false),
        ]
    );
    assert!(
        panel
            .rows
            .iter()
            .all(|row| row.composition == Composition::Layer)
    );
    assert!(panel.behind_heading.is_empty());
    assert!(panel.behind.is_empty());

    // A new layer goes on top of that stack, with no target of its own.
    let adds = plan_screen_adds(&zones, &[&screen]);
    assert_eq!(adds.len(), 1);
    assert_eq!(adds[0].zone_id, screen.zone_id);
    assert_eq!(adds[0].scope, None);
    assert_eq!(adds[0].beneath, 2);

    // A display with no zone kept for it has nothing to open.
    assert_eq!(
        unplaced_screen(&zones, &[], &display(DeviceId::new(), "Other")),
        None
    );
}

#[test]
fn the_screens_no_zone_places_are_listed_with_the_faces_they_show() {
    let main = zone("Main", ZoneRole::Primary, Vec::new());
    let (clock, saved, bare) = (DeviceId::new(), DeviceId::new(), DeviceId::new());
    let mut with_face = display_zone(clock, None);
    with_face.layers = vec![layer("Clock", None)];
    let zones = vec![
        main,
        with_face,
        display_zone(saved, None),
        display_zone(bare, None),
    ];
    let display = |device: DeviceId, name: &str| UnplacedDisplay {
        device_id: device.to_string(),
        layout_id: format!("simulator:{device}"),
        name: name.to_owned(),
    };
    let kept = HashMap::from([(saved.to_string(), "Gauge".to_owned())]);
    let lines = unplaced_screen_lines(
        &zones,
        &[],
        &[
            display(clock, "Pump LCD"),
            display(saved, "Spare"),
            display(bare, "Side"),
            display(DeviceId::new(), "Gone"),
        ],
        |layer| layer.name.clone().unwrap_or_default(),
        &kept,
    );
    assert_eq!(
        lines
            .iter()
            .map(|line| (line.screen.name.as_str(), line.face.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("Pump LCD", Some("Clock")),
            ("Spare", Some("Gauge")),
            ("Side", None),
        ]
    );
    assert!(lines.iter().all(|line| !line.screen.placed));
}

#[test]
fn a_screen_some_zone_places_is_never_opened_as_unplaced() {
    // A stack the daemon could not convert stays in a zone of the
    // screen's own while its box sits in Main. That screen is placed.
    let mut rig = Rig::new();
    rig.zones[2].view_of = None;
    let placed = rig.screens();
    let display = UnplacedDisplay {
        device_id: rig.devices[0].to_string(),
        layout_id: placed[0].layout_id.clone(),
        name: "TL LCD 1".to_owned(),
    };
    assert_eq!(unplaced_screen(&rig.zones, &placed, &display), None);
}

#[test]
fn only_a_selection_of_screens_alone_turns_the_panel_to_them() {
    let rig = Rig::new();
    let screens = rig.screens();
    let main = rig.zones[0].id.to_string();

    let one = selected_screens(&screens, &main, &ids(&["lcd1"]));
    assert_eq!(screens_label(&one), "TL LCD 1");
    let two = selected_screens(&screens, &main, &ids(&["lcd1", "lcd2"]));
    assert_eq!(screens_label(&two), "TL LCD 1 and TL LCD 2");

    // A keyboard in the selection makes it a selection of the zone's
    // outputs, which the zone's own layer list answers.
    assert!(selected_screens(&screens, &main, &ids(&["lcd1", "k70"])).is_empty());
    assert!(selected_screens(&screens, &main, &ids(&[])).is_empty());
    // Another zone's screen is not this zone's selection.
    assert!(selected_screens(&screens, &main, &ids(&["lcd3"])).is_empty());
}

#[test]
fn three_screens_go_by_their_count() {
    let mut rig = Rig::new();
    rig.main()
        .members
        .push(member("lcd4", "sim:lcd4", Some("Display"), "TL LCD 3"));
    let screens = rig.screens();
    let main = rig.zones[0].id.to_string();
    let three = selected_screens(&screens, &main, &ids(&["lcd1", "lcd2", "lcd4"]));
    assert_eq!(screens_label(&three), "3 screens");
}

// ── The two groups of the panel ──────────────────────────────────────────

#[test]
fn a_layer_is_a_screens_own_only_when_screens_are_all_it_reaches() {
    let rig = Rig::new();
    let main = &rig.zones[0];
    assert!(is_screen_layer(main, &layer("Clock", Some(&["lcd1"]))));
    assert!(is_screen_layer(
        main,
        &layer("Clock", Some(&["lcd1", "lcd2"]))
    ));
    // A departed output does not count; the screens that remain do.
    assert!(is_screen_layer(
        main,
        &layer("Clock", Some(&["gone", "lcd1"]))
    ));
    assert!(!is_screen_layer(
        main,
        &layer("Glow", Some(&["k70", "lcd1"]))
    ));
    assert!(!is_screen_layer(main, &layer("Bubbles", None)));
    assert!(!is_screen_layer(main, &layer("Lost", Some(&["gone"]))));
}

#[test]
fn the_panel_lists_a_screens_layers_and_what_is_behind_it() {
    let mut rig = Rig::new();
    let bubbles = layer("Bubbles", None);
    let ripples = layer("Ripples", Some(&["k70"]));
    let glow = layer("Glow", Some(&["k70", "lcd1"]));
    let clock = layer("Neon Clock", Some(&["lcd1"]));
    let badge = layer("Badge", Some(&["lcd1", "lcd2"]));
    let other = layer("Pulse Temp", Some(&["lcd2"]));
    rig.main().layers = vec![
        bubbles.clone(),
        ripples,
        clock.clone(),
        glow.clone(),
        badge.clone(),
        other,
    ];
    let screens = rig.screens();
    let main = rig.zones[0].id.to_string();

    let panel = screen_panel(
        &rig.zones,
        &selected_screens(&screens, &main, &ids(&["lcd1"])),
    )
    .expect("the zone holds the screen");

    assert_eq!(panel.title, "TL LCD 1");
    assert_eq!(panel.heading, "On this screen");
    assert_eq!(panel.behind_heading, "Behind it, from Main");
    // Its own layers, top first: the shared badge over the clock. The
    // other panel's face is not among them.
    let rows: Vec<SceneLayerId> = panel.rows.iter().map(|row| row.layer_id).collect();
    assert_eq!(rows, [badge.id, clock.id]);
    assert!(panel.rows.iter().all(|row| row.zone_id == main));
    assert_eq!(panel.rows[1].stack_index, 2);
    // The bottom one meets what is behind the screen; the one above
    // blends within the stack.
    assert!(panel.rows[1].meets_backdrop);
    assert!(!panel.rows[0].meets_backdrop);
    assert!(
        panel
            .rows
            .iter()
            .all(|row| row.composition == Composition::Layer)
    );
    // Behind it: the canvas layers that reach it, top first. The layer on
    // the keyboard alone does not.
    let behind: Vec<(SceneLayerId, bool)> = panel
        .behind
        .iter()
        .map(|row| (row.layer_id, row.whole_zone))
        .collect();
    assert_eq!(behind, [(glow.id, false), (bubbles.id, true)]);
}

#[test]
fn a_disabled_bottom_layer_hands_the_backdrop_to_the_one_above() {
    let mut rig = Rig::new();
    let mut clock = layer("Neon Clock", Some(&["lcd1"]));
    clock.enabled = false;
    let badge = layer("Badge", Some(&["lcd1"]));
    rig.main().layers = vec![clock.clone(), badge.clone()];
    let screens = rig.screens();
    let main = rig.zones[0].id.to_string();

    let panel = screen_panel(
        &rig.zones,
        &selected_screens(&screens, &main, &ids(&["lcd1"])),
    )
    .expect("the zone holds the screen");
    let meets: Vec<(SceneLayerId, bool)> = panel
        .rows
        .iter()
        .map(|row| (row.layer_id, row.meets_backdrop))
        .collect();
    assert_eq!(meets, [(badge.id, true), (clock.id, false)]);
}

#[test]
fn several_screens_share_one_row_for_a_layer_on_all_of_them() {
    let mut rig = Rig::new();
    let clock = layer("Neon Clock", Some(&["lcd1", "lcd2"]));
    let badge = layer("Badge", Some(&["lcd2"]));
    rig.main().layers = vec![layer("Bubbles", None), clock.clone(), badge.clone()];
    let screens = rig.screens();
    let main = rig.zones[0].id.to_string();

    let panel = screen_panel(
        &rig.zones,
        &selected_screens(&screens, &main, &ids(&["lcd1", "lcd2"])),
    )
    .expect("the zone holds the screens");

    assert_eq!(panel.heading, "On these screens");
    assert_eq!(panel.behind_heading, "Behind them, from Main");
    let rows: Vec<SceneLayerId> = panel.rows.iter().map(|row| row.layer_id).collect();
    assert_eq!(rows, [badge.id, clock.id]);
    // The clock is the bottom of both stacks.
    assert!(panel.rows[1].meets_backdrop);
    assert!(!panel.rows[0].meets_backdrop);
    assert_eq!(panel.behind.len(), 1);
}

#[test]
fn a_stored_zone_lists_its_whole_stack_and_holds_the_composition_itself() {
    let mut rig = Rig::new();
    rig.zones[2].view_of = None;
    let mut face = layer("Neon Clock", None);
    face.source = LayerSource::Effect {
        effect_id: EffectId::new(uuid::Uuid::now_v7()),
        controls: HashMap::new(),
        control_bindings: HashMap::new(),
        preset_id: None,
    };
    let overlay = layer("Badge", None);
    rig.zones[2].layers = vec![face.clone(), overlay.clone()];
    rig.main().layers = vec![layer("Bubbles", None)];
    let stored = rig.zones[2].id.to_string();
    let device = rig.devices[0].to_string();
    let screens = rig.screens();
    let main = rig.zones[0].id.to_string();

    let panel = screen_panel(
        &rig.zones,
        &selected_screens(&screens, &main, &ids(&["lcd1"])),
    )
    .expect("the zone holds the screen");

    // It reads the same as any screen: its layers, then what is behind.
    assert_eq!(panel.heading, "On this screen");
    let rows: Vec<SceneLayerId> = panel.rows.iter().map(|row| row.layer_id).collect();
    assert_eq!(rows, [overlay.id, face.id]);
    assert!(panel.rows.iter().all(|row| row.zone_id == stored));
    assert_eq!(panel.rows[1].composition, Composition::Display(device));
    assert_eq!(panel.rows[0].composition, Composition::Layer);
    assert_eq!(panel.behind.len(), 1);

    // With no face in the stack, the display's route would change the
    // face saved with the screen, or find nothing. The bottom row then
    // has no blend to offer.
    rig.zones[2].layers = vec![layer("Photo", None), overlay.clone()];
    let panel = screen_panel(
        &rig.zones,
        &selected_screens(&screens, &main, &ids(&["lcd1"])),
    )
    .expect("the zone holds the screen");
    assert_eq!(panel.rows[1].composition, Composition::Fixed);
    assert!(panel.rows[1].meets_backdrop);
    assert_eq!(panel.rows[0].composition, Composition::Layer);
}

#[test]
fn removing_a_shared_face_takes_only_the_screens_shown_out_of_it() {
    use hypercolor_ui::pages::studio::screen_model::{FaceRemoval, face_removal};

    let scope = LayerScope {
        outputs: vec!["lcd1".to_owned(), "lcd2".to_owned(), "lcd3".to_owned()],
    };
    // One of three selected: the other two keep the face.
    assert_eq!(
        face_removal(Some(&scope), &["lcd2"]),
        FaceRemoval::Narrow(LayerScope {
            outputs: vec!["lcd1".to_owned(), "lcd3".to_owned()],
        })
    );
    assert_eq!(
        face_removal(Some(&scope), &["lcd1", "lcd3"]),
        FaceRemoval::Narrow(LayerScope {
            outputs: vec!["lcd2".to_owned()],
        })
    );
    // Every screen it is on is selected: the layer goes.
    assert_eq!(
        face_removal(Some(&scope), &["lcd3", "lcd1", "lcd2"]),
        FaceRemoval::Delete
    );
    // A layer of a screen's own zone has no target to narrow.
    assert_eq!(face_removal(None, &["lcd1"]), FaceRemoval::Delete);
}

#[test]
fn layers_reorder_within_a_screens_stack_without_moving_the_rest() {
    let [base, clock, ripples, badge] = [
        SceneLayerId::new(),
        SceneLayerId::new(),
        SceneLayerId::new(),
        SceneLayerId::new(),
    ];
    let stack = [base, clock, ripples, badge];
    let group = [clock, badge];

    assert_eq!(
        reorder_within(&stack, &group, clock, 1),
        Some(vec![base, badge, ripples, clock])
    );
    assert_eq!(
        reorder_within(&stack, &group, badge, -1),
        Some(vec![base, badge, ripples, clock])
    );
    // The edges of the group are the edges of the move.
    assert_eq!(reorder_within(&stack, &group, badge, 1), None);
    assert_eq!(reorder_within(&stack, &group, clock, -1), None);
    assert_eq!(reorder_within(&stack, &group, ripples, 1), None);
}

// ── The chip, the card, and the saved face ───────────────────────────────

#[test]
fn the_chip_names_the_face_or_offers_one() {
    let none = KeptSelection::None;
    let named = screen_chip(Some("Neon Clock"), &none, 1);
    assert_eq!(named.face.as_deref(), Some("Neon Clock"));
    assert_eq!(named.action(), "Face settings");
    assert_eq!(named.title(), "Change this screen's face and its settings");

    // A saved face that is showing is the face to name.
    let shared = KeptSelection::Shared(KeptFaceRow {
        name: "Pulse Temp".to_owned(),
        effect_id: "pulse".to_owned(),
    });
    let kept = screen_chip(None, &shared, 2);
    assert_eq!(kept.face.as_deref(), Some("Pulse Temp"));
    assert_eq!(kept.action(), "Face settings");
    assert_eq!(
        kept.title(),
        "Change these screens' faces and their settings"
    );

    let empty = screen_chip(None, &none, 1);
    assert_eq!(empty.face, None);
    assert!(empty.offers_face());
    assert_eq!(empty.action(), "Face");
    assert_eq!(empty.title(), "Give this screen a face");
    assert_eq!(
        screen_chip(None, &none, 3).title(),
        "Give these screens a face"
    );
    assert_eq!(screen_chip(Some("  "), &none, 1).face, None);
}

#[test]
fn the_chip_opens_the_layers_of_screens_that_already_show_faces() {
    // Two saved faces that differ, or one screen with a saved face and
    // one with none: no single name, but not screens without a face. A
    // click opens their layers, never the picker.
    for kept in [
        KeptSelection::Differ,
        KeptSelection::Some {
            screens: vec!["LCD 2".to_owned()],
            of: 2,
        },
    ] {
        let chip = screen_chip(None, &kept, 2);
        assert!(!chip.offers_face(), "{kept:?}");
        assert_eq!(chip.face.as_deref(), Some("Faces"));
        assert_eq!(chip.action(), "Face settings");
    }
}

#[test]
fn a_card_names_the_top_layer_of_its_own_screen() {
    let mut rig = Rig::new();
    let clock = layer("Neon Clock", Some(&["lcd1", "lcd2"]));
    let badge = layer("Badge", Some(&["lcd2"]));
    rig.main().layers = vec![layer("Bubbles", None), clock.clone(), badge.clone()];
    let screens = rig.screens();

    assert_eq!(
        card_face(&rig.zones, &screens[0]).map(|layer| layer.id),
        Some(clock.id)
    );
    assert_eq!(
        card_face(&rig.zones, &screens[1]).map(|layer| layer.id),
        Some(badge.id)
    );
    // A screen with nothing of its own names no face, whatever is behind.
    assert!(card_face(&rig.zones, &screens[2]).is_none());
}

#[test]
fn a_zones_card_lists_its_screens_with_the_face_each_shows() {
    let mut rig = Rig::new();
    rig.main().layers = vec![layer("Bubbles", None), layer("Neon Clock", Some(&["lcd1"]))];
    let screens = rig.screens();
    let main = rig.zones[0].id.to_string();
    // The second panel shows a face saved with it.
    let kept = HashMap::from([(rig.devices[1].to_string(), "Sensor Grid".to_owned())]);
    let name = |layer: &SceneLayer| layer.name.clone().unwrap_or_default();

    let lines = zone_screen_lines(&rig.zones, &screens, &main, name, &kept);
    let shown: Vec<(&str, Option<&str>)> = lines
        .iter()
        .map(|line| (line.screen.name.as_str(), line.face.as_deref()))
        .collect();
    assert_eq!(
        shown,
        [
            ("TL LCD 1", Some("Neon Clock")),
            ("TL LCD 2", Some("Sensor Grid")),
        ]
    );

    // Another zone's screen is that zone's to list, and shows nothing.
    let desk = rig.zones[1].id.to_string();
    let lines = zone_screen_lines(&rig.zones, &screens, &desk, name, &kept);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].screen.name, "Pump");
    assert_eq!(lines[0].face, None);
}

#[test]
fn a_screen_no_zone_places_still_names_the_face_it_shows() {
    // Its box is in no zone, and its face goes on showing from a zone of
    // the screen's own. Its card names that face like any screen's.
    let mut rig = Rig::new();
    let spare = DeviceId::new();
    let mut stored = display_zone(spare, None);
    stored.layers = vec![layer("Under", None), layer("System Pulse", None)];
    rig.zones.push(stored);

    let face = unplaced_face(&rig.zones, &spare.to_string()).expect("the stored stack has a face");
    assert_eq!(face.name.as_deref(), Some("System Pulse"));
    // A placed screen's view is no stored stack, and a display the scene
    // lists nothing for has none.
    assert!(unplaced_face(&rig.zones, &rig.devices[0].to_string()).is_none());
    assert!(unplaced_face(&rig.zones, &DeviceId::new().to_string()).is_none());
}

#[test]
fn the_saved_face_is_asked_about_only_where_the_scene_shows_nothing() {
    // A display zone lists a screen's layers, placed or not. The views
    // of a real scene carry them; here the first panel's does.
    let mut rig = Rig::new();
    rig.zones[2].layers = vec![layer("Neon Clock", None)];
    let spare = DeviceId::new();
    rig.zones.push(display_zone(spare, None));

    let asked = faceless_displays(&rig.zones);
    assert_eq!(
        asked,
        [
            rig.devices[1].to_string(),
            rig.devices[2].to_string(),
            spare.to_string(),
        ]
    );
}

fn report(scope: DisplayFaceScope, rendering: Option<DisplayFaceRendering>) -> FaceReport {
    FaceReport {
        live_scope: scope,
        rendering,
        name: "Neon Clock".to_owned(),
        effect_id: "effect-1".to_owned(),
        settings: "{}".to_owned(),
    }
}

#[test]
fn a_saved_face_gets_a_row_unless_the_scene_covers_it() {
    let showing = report(
        DisplayFaceScope::Default,
        Some(DisplayFaceRendering::Default),
    );
    let row = kept_face_row(Some(&showing)).expect("the saved face is showing");
    assert_eq!(row.name, "Neon Clock");
    assert_eq!(row.effect_id, "effect-1");

    // The screen's zone is off, which hides the face and keeps its row.
    let zone_off = report(
        DisplayFaceScope::Default,
        Some(DisplayFaceRendering::Nothing),
    );
    assert!(kept_face_row(Some(&zone_off)).is_some());

    // The scene's own media or color covers it: no row.
    let covered = report(DisplayFaceScope::Default, Some(DisplayFaceRendering::Scene));
    assert_eq!(kept_face_row(Some(&covered)), None);
    // The scene has a face of its own: the report is not the saved one.
    let scene = report(DisplayFaceScope::Scene, Some(DisplayFaceRendering::Scene));
    assert_eq!(kept_face_row(Some(&scene)), None);
    assert_eq!(kept_face_row(None), None);

    // A daemon that does not say what is on the panel showed a saved face
    // whenever it reported one.
    let older = report(DisplayFaceScope::Default, None);
    assert!(kept_face_row(Some(&older)).is_some());
}

fn saved(name: &str, effect_id: &str) -> Option<FaceReport> {
    saved_with(name, effect_id, "{}")
}

fn saved_with(name: &str, effect_id: &str, settings: &str) -> Option<FaceReport> {
    Some(FaceReport {
        live_scope: DisplayFaceScope::Default,
        rendering: Some(DisplayFaceRendering::Default),
        name: name.to_owned(),
        effect_id: effect_id.to_owned(),
        settings: settings.to_owned(),
    })
}

#[test]
fn screens_showing_the_same_saved_face_share_its_row() {
    let clock = KeptFaceRow {
        name: "Clock".to_owned(),
        effect_id: "clock".to_owned(),
    };
    let both = kept_selection(&[
        ("LCD 1", saved("Clock", "clock")),
        ("LCD 2", saved("Clock", "clock")),
    ]);
    assert_eq!(both, KeptSelection::Shared(clock.clone()));
    assert_eq!(both.row(), Some(&clock));
    assert_eq!(both.note(), None);

    // One screen alone is the same rule.
    assert_eq!(
        kept_selection(&[("LCD 1", saved("Clock", "clock"))]),
        KeptSelection::Shared(clock)
    );
    assert_eq!(
        kept_selection(&[("LCD 1", None), ("LCD 2", None)]),
        KeptSelection::None
    );
    assert_eq!(kept_selection(&[]), KeptSelection::None);
}

#[test]
fn removing_a_saved_face_asks_first_and_names_what_it_reaches() {
    use hypercolor_ui::pages::studio::screen_model::remove_saved_prompt;

    let (ask, means) = remove_saved_prompt("Neon Clock", &["TL LCD 2".to_owned()]);
    assert_eq!(ask, "Remove Neon Clock from TL LCD 2?");
    assert_eq!(
        means,
        "It is saved with the screen, not in this scene, so it goes from every scene that shows it there. This cannot be undone."
    );
    let (ask, means) = remove_saved_prompt(
        "Neon Clock",
        &["TL LCD 2".to_owned(), "TL LCD 3".to_owned()],
    );
    assert_eq!(ask, "Remove Neon Clock from TL LCD 2 and TL LCD 3?");
    assert!(means.starts_with("It is saved with those screens, not in this scene"));
    let three = ["A".to_owned(), "B".to_owned(), "C".to_owned()];
    assert_eq!(
        remove_saved_prompt("Gauge", &three).0,
        "Remove Gauge from 3 screens?"
    );
}

#[test]
fn one_face_saved_under_different_settings_is_not_one_row() {
    // The row would show the first screen's hour format and write it to
    // the second the moment anything was touched.
    let apart = kept_selection(&[
        (
            "LCD 1",
            saved_with("Clock", "clock", r#"{"hourFormat":"12h"}"#),
        ),
        (
            "LCD 2",
            saved_with("Clock", "clock", r#"{"hourFormat":"24h"}"#),
        ),
    ]);
    assert_eq!(apart, KeptSelection::SettingsDiffer("Clock".to_owned()));
    assert_eq!(apart.row(), None);
    assert_eq!(
        apart.note().as_deref(),
        Some(
            "These screens show Clock, saved with each of them under different settings. Select one screen to change its settings."
        )
    );
    // The chip still opens their layers; they are not screens without a
    // face.
    assert!(!screen_chip(None, &apart, 2).offers_face());
}

#[test]
fn screens_showing_different_saved_faces_get_one_line_instead_of_a_row() {
    let differ = kept_selection(&[
        ("LCD 1", saved("Clock", "clock")),
        ("LCD 2", saved("Gauge", "gauge")),
    ]);
    assert_eq!(differ, KeptSelection::Differ);
    assert_eq!(differ.row(), None);
    assert_eq!(
        differ.note().as_deref(),
        Some("These screens show different saved faces. Select one screen to change its face.")
    );

    // A screen the scene gives layers of its own shows no saved face, so
    // the row cannot stand for the selection either, and the line names
    // the screen it means.
    let scene_face = Some(FaceReport {
        live_scope: DisplayFaceScope::Scene,
        rendering: Some(DisplayFaceRendering::Scene),
        name: "Clock".to_owned(),
        effect_id: "clock".to_owned(),
        settings: "{}".to_owned(),
    });
    let one = kept_selection(&[
        ("LCD 1", scene_face.clone()),
        ("LCD 2", saved("Clock", "clock")),
        ("LCD 3", None),
    ]);
    assert_eq!(
        one,
        KeptSelection::Some {
            screens: vec!["LCD 2".to_owned()],
            of: 3
        }
    );
    assert_eq!(
        one.note().as_deref(),
        Some("LCD 2 shows a face saved with it. Select it alone to change that face.")
    );
    let two = kept_selection(&[
        ("LCD 1", saved("Clock", "clock")),
        ("LCD 2", saved("Gauge", "gauge")),
        ("LCD 3", scene_face),
    ]);
    assert_eq!(
        two.note().as_deref(),
        Some("LCD 1 and LCD 2 show faces saved with them. Select one alone to change its face.")
    );
    let many = KeptSelection::Some {
        screens: vec!["A".to_owned(), "B".to_owned(), "C".to_owned()],
        of: 5,
    };
    assert_eq!(
        many.note().as_deref(),
        Some(
            "3 of these 5 screens show faces saved with them. Select one alone to change its face."
        )
    );
}

#[test]
fn the_saved_face_says_what_it_is_and_what_editing_it_means() {
    assert_eq!(KEPT_CHIP, "Saved with this screen");
    assert_eq!(
        KEPT_NOTICE,
        "Changes apply in every scene using this saved face."
    );
}

// ── Where a new face goes ────────────────────────────────────────────────

#[test]
fn one_face_on_three_screens_of_a_zone_is_one_layer() {
    let mut rig = Rig::new();
    rig.main()
        .members
        .push(member("lcd0", "sim:lcd0", Some("Display"), "TL LCD 0"));
    let screens = rig.screens();
    let main = rig.zones[0].id.to_string();
    let three = selected_screens(&screens, &main, &ids(&["lcd0", "lcd1", "lcd2"]));

    let adds = plan_screen_adds(&rig.zones, &three);

    assert_eq!(adds.len(), 1);
    assert_eq!(adds[0].zone_id, main);
    // Sorted, as a stored scope is.
    assert_eq!(
        adds[0].scope.as_ref().map(|scope| scope.outputs.clone()),
        Some(vec![
            "lcd0".to_owned(),
            "lcd1".to_owned(),
            "lcd2".to_owned()
        ])
    );
    assert_eq!(adds[0].screens.len(), 3);
}

#[test]
fn add_to_all_screens_makes_one_layer_per_zone_that_owns_screens() {
    let mut rig = Rig::new();
    rig.main().layers = vec![layer("Bubbles", None), layer("Clock", Some(&["lcd1"]))];
    let screens = rig.screens();
    let main = rig.zones[0].id.to_string();
    let desk = rig.zones[1].id.to_string();

    let plan = plan_add_to_all_screens(&rig.zones, &screens, &["Spare panel".to_owned()]);

    let targets: Vec<(&str, Option<Vec<String>>)> = plan
        .adds
        .iter()
        .map(|add| {
            (
                add.zone_id.as_str(),
                add.scope.as_ref().map(|scope| scope.outputs.clone()),
            )
        })
        .collect();
    assert_eq!(
        targets,
        [
            (
                main.as_str(),
                Some(vec!["lcd1".to_owned(), "lcd2".to_owned()])
            ),
            (desk.as_str(), Some(vec!["lcd3".to_owned()])),
        ]
    );
    // One screen in Main already has a face and one has none, so the new
    // layer is the bottom of a stack somewhere and meets the backdrop.
    assert_eq!(plan.adds[0].beneath, 0);
    assert_eq!(plan.screen_count(), 3);
    assert_eq!(plan.zone_names(), ["Main", "Desk"]);
    assert_eq!(plan.skipped, ["Spare panel"]);
    assert_eq!(
        plan.summary(),
        "3 screens in Main and Desk. Spare panel is in no zone and is skipped."
    );
}

/// Put a scene in the rig's zone at `index`.
fn shows(rig: &mut Rig, index: usize, mutation_mode: SceneMutationMode) {
    rig.zones[index].scene = Some(ZoneSceneRef {
        id: SceneId::new(),
        name: "Movie Night".to_owned(),
        mutation_mode,
    });
}

#[test]
fn a_screen_with_a_locked_scene_refuses_for_those_edited_with_it() {
    let mut rig = Rig::new();
    let screens = rig.screens();
    assert_eq!(screens_refusal(&rig.zones, &screens), None);

    // Zones 2, 3, and 4 are the screens' own, in the order of `screens`.
    shows(&mut rig, 2, SceneMutationMode::Live);
    shows(&mut rig, 3, SceneMutationMode::Snapshot);
    assert_eq!(screens_refusal(&rig.zones, &screens[..1]), None);
    let locked = Some("Movie Night is locked. Its layers and controls can't be changed.");
    assert_eq!(
        screens_refusal(&rig.zones, &screens[1..2]).as_deref(),
        locked
    );
    assert_eq!(
        screens_refusal(&rig.zones, &screens[..2]).as_deref(),
        locked
    );

    // Main locks, and the first screen's own scene still says it is open.
    shows(&mut rig, 0, SceneMutationMode::Snapshot);
    assert_eq!(screens_refusal(&rig.zones, &screens[..1]), None);
    // A screen the rig does not list yet goes by where its layers live.
    rig.zones.remove(2);
    assert_eq!(
        screens_refusal(&rig.zones, &screens[..1]).as_deref(),
        locked
    );
}

#[test]
fn add_to_all_screens_passes_over_a_locked_scene() {
    let mut rig = Rig::new();
    shows(&mut rig, 4, SceneMutationMode::Snapshot);
    let plan = plan_add_to_all_screens(&rig.zones, &rig.screens(), &[]);
    assert_eq!(plan.adds.len(), 1);
    assert_eq!(plan.zone_names(), ["Main"]);
    assert_eq!(plan.locked, ["Pump"]);
    assert_eq!(
        plan.summary(),
        "2 screens in Main. Pump shows a locked scene and is skipped."
    );
}

#[test]
fn add_to_all_screens_writes_a_stored_zone_through_itself() {
    let mut rig = Rig::new();
    rig.zones[2].view_of = None;
    rig.zones[2].layers = vec![layer("Old face", None)];
    let stored = rig.zones[2].id.to_string();
    let screens = rig.screens();

    let plan = plan_add_to_all_screens(&rig.zones, &screens, &[]);

    assert_eq!(plan.adds.len(), 3);
    let own = plan
        .adds
        .iter()
        .find(|add| add.zone_id == stored)
        .expect("the stored zone takes its own layer");
    assert_eq!(own.scope, None);
    assert_eq!(own.screens, ["TL LCD 1"]);
    assert_eq!(own.beneath, 1);
    assert_eq!(plan.summary(), "3 screens in Main and Desk.");
}

#[test]
fn an_add_reports_what_landed_and_what_did_not() {
    let names = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        add_outcome_words("Neon Clock", &names(&["TL LCD 1"]), &[]),
        "Neon Clock added to TL LCD 1"
    );
    assert_eq!(
        add_outcome_words("Neon Clock", &names(&["A", "B", "C"]), &[]),
        "Neon Clock added to 3 screens"
    );
    assert_eq!(
        add_outcome_words("Neon Clock", &names(&["A", "B"]), &names(&["Pump"])),
        "Neon Clock added to A and B. It could not be added to Pump."
    );
    assert_eq!(
        add_outcome_words("Neon Clock", &[], &names(&["Pump"])),
        "Neon Clock could not be added"
    );
}

// ── Copy to every scene ──────────────────────────────────────────────────

#[test]
fn copies_go_to_every_other_scene_that_is_not_locked() {
    assert!(takes_copies("b", SceneMutationMode::Live, "a"));
    assert!(!takes_copies("a", SceneMutationMode::Live, "a"));
    assert!(!takes_copies("b", SceneMutationMode::Snapshot, "a"));
    assert_eq!(
        copy_prompt("Neon Clock", "TL LCD 1", 6),
        "Use Neon Clock on TL LCD 1 in 6 scenes?"
    );
    assert_eq!(
        copy_prompt("Neon Clock", "3 screens", 1),
        "Use Neon Clock on 3 screens in 1 scene?"
    );
}

#[test]
fn a_copy_comes_from_the_scene_its_zone_shows() {
    // Movie Night is on top. The desk's layers are Evening's, so Evening is
    // the scene not to copy into, and Movie Night is one to copy to.
    let scene = live(
        MOVIE,
        &[(DESK, Shows::Live(EVENING)), (THEATER, Shows::Live(MOVIE))],
    );
    let source = layer_scene_id(&scene, DESK);
    assert_eq!(source, EVENING);
    assert!(takes_copies(MOVIE, SceneMutationMode::Live, &source));
    assert!(!takes_copies(EVENING, SceneMutationMode::Live, &source));
    assert_eq!(layer_scene_id(&scene, THEATER), MOVIE);
}

#[test]
fn a_copy_replaces_the_screens_layers_in_the_other_scene() {
    // The other scene places both panels in one zone under its own
    // output ids, with a face one panel has alone and one both share.
    let rig = Rig::new();
    let mut other = zone(
        "Primary",
        ZoneRole::Primary,
        vec![
            member("a", "usb:k70", None, "K70"),
            member("b", "sim:lcd1", Some("Display"), "TL LCD 1"),
            member("c", "sim:lcd2", Some("Display"), "TL LCD 2"),
        ],
    );
    let base = layer("Aurora", None);
    let own = layer("Old clock", Some(&["b"]));
    let shared = layer("Badge", Some(&["b", "c"]));
    let keys = layer("Ripples", Some(&["a"]));
    other.layers = vec![base.clone(), own, shared.clone(), keys.clone()];
    let mut zones = vec![other];

    let mut face = layer("Neon Clock", Some(&["lcd1"]));
    face.blend = BlendMode::Screen;
    face.opacity = 0.8;
    let screen = ScreenRef {
        device_id: rig.devices[0].to_string(),
        layout_id: "sim:lcd1".to_owned(),
    };

    assert_eq!(copy_layer_to_scene(&mut zones, &face, &[screen]), 1);

    let layers = &zones[0].layers;
    let names: Vec<&str> = layers
        .iter()
        .map(|layer| layer.name.as_deref().unwrap_or_default())
        .collect();
    assert_eq!(names, ["Aurora", "Badge", "Ripples", "Neon Clock"]);
    // The shared layer stops naming this screen and keeps the other.
    assert_eq!(
        layers[1].scope.as_ref().map(|scope| scope.outputs.clone()),
        Some(vec!["c".to_owned()])
    );
    // The copy is limited to the screen by that scene's output id, is a
    // layer of its own, and keeps how it blends.
    let copy = &layers[3];
    assert_eq!(
        copy.scope.as_ref().map(|scope| scope.outputs.clone()),
        Some(vec!["b".to_owned()])
    );
    assert_ne!(copy.id, face.id);
    assert_eq!(copy.blend, BlendMode::Screen);
    assert!((copy.opacity - 0.8).abs() < f32::EPSILON);
    // Lighting is untouched.
    assert_eq!(layers[0], base);
    assert_eq!(layers[2], keys);
}

#[test]
fn a_copy_on_two_screens_of_one_zone_is_one_layer_there() {
    let rig = Rig::new();
    let other = zone(
        "Primary",
        ZoneRole::Primary,
        vec![
            member("b", "sim:lcd1", Some("Display"), "TL LCD 1"),
            member("c", "sim:lcd2", Some("Display"), "TL LCD 2"),
        ],
    );
    let mut zones = vec![other];
    let face = layer("Neon Clock", Some(&["lcd1", "lcd2"]));
    let screens = [
        ScreenRef {
            device_id: rig.devices[0].to_string(),
            layout_id: "sim:lcd1".to_owned(),
        },
        ScreenRef {
            device_id: rig.devices[1].to_string(),
            layout_id: "sim:lcd2".to_owned(),
        },
    ];

    assert_eq!(copy_layer_to_scene(&mut zones, &face, &screens), 2);
    assert_eq!(zones[0].layers.len(), 1);
    assert_eq!(
        zones[0].layers[0]
            .scope
            .as_ref()
            .map(|scope| scope.outputs.clone()),
        Some(vec!["b".to_owned(), "c".to_owned()])
    );
}

#[test]
fn a_copy_into_a_stored_zone_becomes_that_zones_one_layer() {
    // A scene not opened since faces became layers still stores a zone
    // for the screen. The copy becomes its one layer, and its blend and
    // amount become how that zone meets what is behind it.
    let rig = Rig::new();
    let mut stored = display_zone(rig.devices[0], None);
    stored.layers = vec![layer("Old face", None), layer("Old overlay", None)];
    let mut zones = vec![zone("Primary", ZoneRole::Primary, Vec::new()), stored];

    let mut face = layer("Neon Clock", Some(&["lcd1"]));
    face.blend = BlendMode::Screen;
    face.opacity = 0.6;
    let screen = ScreenRef {
        device_id: rig.devices[0].to_string(),
        layout_id: "sim:lcd1".to_owned(),
    };

    assert_eq!(copy_layer_to_scene(&mut zones, &face, &[screen]), 1);

    let stored = &zones[1];
    assert_eq!(stored.layers.len(), 1);
    assert_eq!(stored.layers[0].name.as_deref(), Some("Neon Clock"));
    assert_eq!(stored.layers[0].scope, None);
    assert!((stored.layers[0].opacity - 1.0).abs() < f32::EPSILON);
    let target = stored.display_target.as_ref().expect("a display zone");
    assert_eq!(target.blend_mode, BlendMode::Screen);
    assert!((target.opacity - 0.6).abs() < f32::EPSILON);
}

#[test]
fn a_scene_that_places_the_screen_nowhere_takes_no_copy() {
    let rig = Rig::new();
    let mut zones = vec![zone(
        "Primary",
        ZoneRole::Primary,
        vec![member("a", "usb:k70", None, "K70")],
    )];
    let before = zones.clone();
    let face = layer("Neon Clock", Some(&["lcd1"]));
    let screen = ScreenRef {
        device_id: rig.devices[0].to_string(),
        layout_id: "sim:lcd1".to_owned(),
    };

    assert_eq!(copy_layer_to_scene(&mut zones, &face, &[screen]), 0);
    assert_eq!(zones, before);
}
