//! A zone's layer stack in Studio's journal: a layer removed and put
//! back where it sat, a stack reordered, and the ids both follow.

use std::collections::HashMap;

use hypercolor_types::api::scene::{
    LayerMove, LayerSlot, MemberEdit, MemberState, PatchZoneRequest, SceneDocument, ZoneSceneRef,
};
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::EffectId;
use hypercolor_types::layer::{
    BlendMode, LayerAdjust, LayerScope, LayerSource, LayerTransform, SceneLayer, SceneLayerId,
};
use hypercolor_types::scene::{SceneId, SceneMutationMode, ZoneId, ZoneRole};
use hypercolor_ui::api::Fence;
use hypercolor_ui::pages::studio::history::{
    AddedLayer, DeletedZone, LookBack, MadeIn, RemovedLayer, Replay, Settled, Showed, StudioEdit,
    StudioJournal, made_in, recreate_request, reorder_step, replay_announcement, replay_in,
    replayable_order, restored_order,
};

const CASE: &str = "11111111-1111-4111-8111-111111111111";
const KEYBOARD: &str = "22222222-2222-4222-8222-222222222222";

fn zone_id(id: &str) -> ZoneId {
    id.parse::<uuid::Uuid>().map(ZoneId).expect("zone id")
}

fn ids<const N: usize>() -> [SceneLayerId; N] {
    [(); N].map(|()| SceneLayerId::new())
}

fn scoped(outputs: &[&str]) -> LayerScope {
    LayerScope {
        outputs: outputs.iter().map(|id| (*id).to_owned()).collect(),
    }
}

/// Case holds the stand, Keyboard the keys.
fn scene() -> SceneDocument {
    let member = |id: &str| serde_json::json!({ "id": id, "device_id": format!("usb:{id}"), "segment": "Main", "name": id });
    let placement = |id: &str| {
        serde_json::json!({ "member": id, "position": { "x": 0.5, "y": 0.5 },
        "size": { "x": 0.1, "y": 0.1 }, "topology": { "type": "strip", "count": 15, "direction": "left_to_right" } })
    };
    serde_json::from_value(serde_json::json!({
        "id": "33333333-3333-4333-8333-333333333333", "name": "Desk", "kind": "named",
        "is_default": false, "revision": 9,
        "zones": [
            { "id": CASE, "name": "Case", "role": "primary", "enabled": true, "brightness": 1,
              "members": [member("stand")], "layout": { "placements": [placement("stand")] }, "layers": [] },
            { "id": KEYBOARD, "name": "Keyboard", "role": "custom", "enabled": true, "brightness": 1,
              "members": [member("keys")], "layout": { "placements": [placement("keys")] }, "layers": [] },
        ],
    }))
    .expect("valid scene fixture")
}

/// Ripples: an effect with a control somebody turned, dimmed and paused.
fn ripples(id: SceneLayerId, scope: Option<LayerScope>) -> SceneLayer {
    SceneLayer {
        id,
        name: Some("Ripples".to_owned()),
        source: LayerSource::Effect {
            effect_id: EffectId::new(uuid::Uuid::from_u128(7)),
            controls: HashMap::from([("speed".to_owned(), ControlValue::Float(0.25))]),
            control_bindings: HashMap::new(),
            preset_id: None,
        },
        blend: BlendMode::Screen,
        opacity: 0.4,
        transform: LayerTransform::default(),
        adjust: LayerAdjust::default(),
        bindings: Vec::new(),
        enabled: false,
        scope,
    }
}

fn removed(zone: &str, id: SceneLayerId, index: usize) -> StudioEdit {
    StudioEdit::LayerRemoved(Box::new(RemovedLayer {
        zone_id: zone.to_owned(),
        name: "Ripples".to_owned(),
        index,
        layer: ripples(id, None),
    }))
}

fn reordered(zone: &str, before: &[SceneLayerId], after: &[SceneLayerId]) -> StudioEdit {
    StudioEdit::LayersReordered {
        zone_id: zone.to_owned(),
        name: "Ripples".to_owned(),
        before: before.to_vec(),
        after: after.to_vec(),
    }
}

fn added(zone: &str, id: SceneLayerId) -> StudioEdit {
    StudioEdit::LayersAdded {
        name: "Ripples".to_owned(),
        layers: vec![AddedLayer {
            zone_id: zone.to_owned(),
            layer: ripples(id, None),
            lands_on: vec!["Whole zone".to_owned()],
        }],
    }
}

fn retargeted(zone: &str, id: SceneLayerId) -> StudioEdit {
    StudioEdit::LayerScope {
        zone_id: zone.to_owned(),
        layer_id: id,
        name: "Ripples".to_owned(),
        before: None,
        after: Some(scoped(&["keys"])),
    }
}

/// The keys went from Case to Keyboard and took `layer` along.
fn carried(layer: SceneLayerId) -> StudioEdit {
    let scene = scene();
    let output = hypercolor_ui::api::zone_outputs(&scene.zones[1]).remove(0);
    let state = |zone: &str| MemberState {
        zone_id: zone_id(zone),
        output: output.clone(),
        index: 0,
    };
    let slot = |zone: &str| LayerSlot {
        zone_id: zone_id(zone),
        index: 0,
    };
    StudioEdit::Members {
        changes: vec![MemberEdit {
            before: Some(state(CASE)),
            after: Some(state(KEYBOARD)),
        }],
        layer_moves: vec![LayerMove {
            layer_id: layer,
            from: slot(CASE),
            to: slot(KEYBOARD),
            scope_before: scoped(&["keys"]),
            scope_after: scoped(&["keys"]),
        }],
    }
}

fn removed_layer(edit: Option<&StudioEdit>) -> (String, usize, SceneLayerId) {
    match edit {
        Some(StudioEdit::LayerRemoved(removed)) => {
            (removed.zone_id.clone(), removed.index, removed.layer.id)
        }
        other => panic!("expected a removal, found {other:?}"),
    }
}

// ── A removed layer ─────────────────────────────────────────────────────

#[test]
fn a_removed_layer_is_made_again_as_it_stood() {
    let scene = scene();
    let layer = ripples(SceneLayerId::new(), Some(scoped(&["keys"])));

    let request = recreate_request(&layer, &scene.zones[1]).expect("the keys are still there");

    assert_eq!(request.name.as_deref(), Some("Ripples"));
    assert_eq!(
        request.source, layer.source,
        "its controls come back with it"
    );
    assert_eq!(request.blend, Some(BlendMode::Screen));
    assert_eq!(request.opacity, Some(0.4));
    assert_eq!(request.enabled, Some(false));
    assert_eq!(request.scope, Some(scoped(&["keys"])));

    // A whole-zone layer comes back on the whole zone, whatever it holds.
    let whole = recreate_request(&ripples(SceneLayerId::new(), None), &scene.zones[0])
        .expect("a zone always takes a whole-zone layer");
    assert_eq!(whole.scope, None);

    // Its outputs all left: there is nothing to put it back on, and it
    // must not come back on the whole zone instead.
    assert_eq!(recreate_request(&layer, &scene.zones[0]), None);
}

#[test]
fn a_restored_layer_goes_back_to_the_place_it_held() {
    let [base, glow, top, made] = ids();
    // The daemon makes a layer on top of its stack.
    let stack = [base, glow, top, made];

    assert_eq!(
        restored_order(&stack, made, 1),
        Some(vec![base, made, glow, top])
    );
    assert_eq!(
        restored_order(&stack, made, 0),
        Some(vec![made, base, glow, top])
    );
    // It was the top layer, and is again: nothing to move.
    assert_eq!(restored_order(&stack, made, 3), None);
    // The stack is shorter than it was: the layer stays on top.
    assert_eq!(restored_order(&stack, made, 9), None);
    assert_eq!(restored_order(&[made], made, 4), None);
    // Not the stack the create answered with.
    assert_eq!(restored_order(&[base, glow], made, 0), None);
}

#[test]
fn a_removal_is_one_step_that_undoes_and_redoes() {
    let [old, minted] = ids();
    let mut journal = StudioJournal::default();
    let place = journal.record(removed(CASE, old, 1), MadeIn::new());

    let (id, edit) = journal.replayed(false).expect("one step to undo");
    assert_eq!(id, place);
    assert_eq!(edit, &removed(CASE, old, 1));

    // The undo made the layer again under a new id; the step waits on the
    // redo side, naming the layer it would take out.
    journal.settle(place, Settled::Unapplied(removed(CASE, minted, 1)));
    assert!(journal.undo_edit().is_none(), "one step, taken back whole");
    assert_eq!(
        removed_layer(journal.redo_edit()),
        (CASE.to_owned(), 1, minted)
    );

    journal.settle(place, Settled::Applied(removed(CASE, minted, 1)));
    assert_eq!(
        removed_layer(journal.undo_edit()),
        (CASE.to_owned(), 1, minted)
    );
    assert!(journal.redo_edit().is_none());
}

#[test]
fn an_undone_removal_takes_every_step_that_names_its_layer_to_the_new_id() {
    let [ripples_id, glow, minted] = ids();
    let mut journal = StudioJournal::default();
    let add = journal.record(added(CASE, ripples_id), MadeIn::new());
    let target = journal.record(retargeted(CASE, ripples_id), MadeIn::new());
    let order = journal.record(
        reordered(CASE, &[ripples_id, glow], &[glow, ripples_id]),
        MadeIn::new(),
    );
    let removal = journal.record(removed(CASE, ripples_id, 1), MadeIn::new());

    // Undoing the removal makes the layer again, and the daemon gives it
    // a new id. Every step before it named the old one.
    journal.remap_layer(CASE, ripples_id, minted);
    journal.settle(removal, Settled::Unapplied(removed(CASE, minted, 1)));

    assert_eq!(
        journal.edit(order),
        Some(&reordered(CASE, &[minted, glow], &[glow, minted]))
    );
    assert_eq!(journal.edit(target), Some(&retargeted(CASE, minted)));
    assert_eq!(journal.edit(add), Some(&added(CASE, minted)));
    assert_eq!(
        removed_layer(journal.redo_edit()),
        (CASE.to_owned(), 1, minted)
    );
}

#[test]
fn a_removal_waiting_to_be_redone_follows_its_layer() {
    let [made, remade, other] = ids();
    let mut journal = StudioJournal::default();
    journal.record(added(CASE, made), MadeIn::new());
    let removal = journal.record(removed(CASE, made, 0), MadeIn::new());
    journal.complete(false);
    journal.complete(false);

    // Redoing the add makes the layer again under a new id, and the
    // removal waiting behind it has to find that layer.
    journal.remap_layer(CASE, made, remade);
    journal.complete(true);
    assert_eq!(
        removed_layer(journal.redo_edit()),
        (CASE.to_owned(), 0, remade)
    );

    // Once the removal is applied its layer is gone: a layer that takes
    // an id is some other layer, and the record keeps what it removed.
    journal.complete(true);
    journal.remap_layer(CASE, remade, other);
    assert_eq!(
        removed_layer(journal.edit(removal)),
        (CASE.to_owned(), 0, remade)
    );
}

// ── A reordered stack ───────────────────────────────────────────────────

#[test]
fn a_reorder_replays_only_onto_the_layers_it_put_in_order() {
    let [base, glow, top, stranger] = ids();
    let before = [base, glow, top];

    // The same layers, in whatever order they stand now: the recorded
    // order goes back whole.
    assert_eq!(
        replayable_order(&[glow, base, top], &before),
        Some(before.to_vec())
    );
    assert_eq!(
        replayable_order(&[top, glow, base], &before),
        Some(before.to_vec())
    );
    // A layer joined, left, or was traded for another since: no order of
    // the recorded layers describes this stack.
    assert_eq!(
        replayable_order(&[glow, base, top, stranger], &before),
        None
    );
    assert_eq!(replayable_order(&[glow, base], &before), None);
    assert_eq!(replayable_order(&[glow, base, stranger], &before), None);
    assert_eq!(replayable_order(&[], &before), None);
}

#[test]
fn a_reorder_moves_a_layer_one_place_from_where_it_sits_now() {
    let [base, glow, top, face] = ids();

    assert_eq!(
        reorder_step(&[base, glow, top], &[base, glow, top], base, 1),
        Some(vec![glow, base, top])
    );
    // A second press, asked for while the panel still showed the stack
    // as it was before the first: the layer moves on, not back.
    assert_eq!(
        reorder_step(&[glow, base, top], &[base, glow, top], base, 1),
        Some(vec![glow, top, base])
    );
    // A layer outside the group keeps its slot: a screen's face between
    // two canvas layers is not what the canvas layers trade places with.
    assert_eq!(
        reorder_step(&[base, face, top], &[base, top], top, -1),
        Some(vec![top, face, base])
    );
    // Nowhere to go, and nothing to move.
    assert_eq!(reorder_step(&[base, glow], &[base, glow], glow, 1), None);
    assert_eq!(reorder_step(&[base, glow], &[base, glow], base, -1), None);
    assert_eq!(reorder_step(&[base, glow], &[base, glow], top, 1), None);
    assert_eq!(reorder_step(&[base, glow], &[glow], glow, 1), None);
}

#[test]
fn a_reorder_follows_its_layers_through_a_replace() {
    let [ripples_id, glow, minted] = ids();
    let mut journal = StudioJournal::default();
    let order = journal.record(
        reordered(CASE, &[ripples_id, glow], &[glow, ripples_id]),
        MadeIn::new(),
    );

    // A layer of the same id in another zone is another layer.
    journal.remap_layer(KEYBOARD, ripples_id, minted);
    assert_eq!(
        journal.edit(order),
        Some(&reordered(CASE, &[ripples_id, glow], &[glow, ripples_id]))
    );

    // A blend change replaced the layer in its own zone.
    journal.remap_layer(CASE, ripples_id, minted);
    assert_eq!(
        journal.edit(order),
        Some(&reordered(CASE, &[minted, glow], &[glow, minted]))
    );
}

#[test]
fn a_reorder_follows_a_layer_replaced_in_the_zone_it_was_carried_to() {
    let [ripples_id, glow, minted] = ids();
    let mut journal = StudioJournal::default();
    let order = journal.record(
        reordered(CASE, &[ripples_id, glow], &[glow, ripples_id]),
        MadeIn::new(),
    );
    journal.record(carried(ripples_id), MadeIn::new());

    // The layer sits in Keyboard now, and was replaced there. Undoing the
    // move brings that layer back to Case, where the reorder must know it.
    journal.remap_layer(KEYBOARD, ripples_id, minted);

    assert_eq!(
        journal.edit(order),
        Some(&reordered(CASE, &[minted, glow], &[glow, minted]))
    );
}

// ── Zones made again, and what the steps are called ─────────────────────

#[test]
fn a_recreated_zone_takes_its_layer_steps_along() {
    let [ripples_id, glow] = ids();
    let mut journal = StudioJournal::default();
    let order = journal.record(
        reordered(KEYBOARD, &[ripples_id, glow], &[glow, ripples_id]),
        MadeIn::new(),
    );
    let removal = journal.record(removed(KEYBOARD, ripples_id, 1), MadeIn::new());
    let elsewhere = journal.record(removed(CASE, glow, 0), MadeIn::new());
    let remade = ZoneId::new();

    journal.remap_zone(KEYBOARD, remade);

    assert_eq!(
        journal.edit(order),
        Some(&reordered(
            &remade.to_string(),
            &[ripples_id, glow],
            &[glow, ripples_id]
        ))
    );
    assert_eq!(
        removed_layer(journal.edit(removal)),
        (remade.to_string(), 1, ripples_id)
    );
    assert_eq!(
        removed_layer(journal.edit(elsewhere)),
        (CASE.to_owned(), 0, glow)
    );
}

#[test]
fn layer_steps_are_announced_in_plain_words() {
    let zone = |_: &str| Some(("Case".to_owned(), ZoneRole::Primary));
    let device = |_: &str| None;
    let [ripples_id, glow] = ids();
    let say = |edit: &StudioEdit, redo| replay_announcement(edit, redo, &zone, &device);

    let removal = removed(CASE, ripples_id, 0);
    assert_eq!(
        say(&removal, false).as_deref(),
        Some("Undid: removing Ripples")
    );
    assert_eq!(
        say(&removal, true).as_deref(),
        Some("Redid: removing Ripples")
    );

    let order = reordered(CASE, &[ripples_id, glow], &[glow, ripples_id]);
    assert_eq!(
        say(&order, false).as_deref(),
        Some("Undid: moving Ripples in the layer order")
    );
    assert_eq!(
        say(&order, true).as_deref(),
        Some("Redid: moving Ripples in the layer order")
    );

    assert_eq!(
        say(&added(CASE, ripples_id), false).as_deref(),
        Some("Undid: adding Ripples")
    );
}

// ── The scene a step was made in ─────────────────────────────────────────

const EVENING: &str = "44444444-4444-4444-8444-444444444444";
const MOVIE: &str = "55555555-5555-4555-8555-555555555555";

fn shows(id: &str, mutation_mode: SceneMutationMode) -> Option<ZoneSceneRef> {
    Some(ZoneSceneRef {
        id: SceneId(id.parse().expect("scene id")),
        name: if id == EVENING {
            "Evening"
        } else {
            "Movie Night"
        }
        .to_owned(),
        mutation_mode,
    })
}

/// [`scene`] with Case and Keyboard showing the scenes named.
fn scenes_on(case: Option<ZoneSceneRef>, keyboard: Option<ZoneSceneRef>) -> SceneDocument {
    let mut live = scene();
    live.zones[0].scene = case;
    live.zones[1].scene = keyboard;
    live
}

fn evening() -> Option<ZoneSceneRef> {
    shows(EVENING, SceneMutationMode::Live)
}

fn movie() -> Option<ZoneSceneRef> {
    shows(MOVIE, SceneMutationMode::Live)
}

fn patched(after: PatchZoneRequest) -> StudioEdit {
    StudioEdit::ZonePatched {
        zone_id: CASE.to_owned(),
        before: after.clone(),
        after,
    }
}

fn go(edit: StudioEdit) -> Replay {
    Replay::Go {
        edit,
        skipped: None,
    }
}

#[test]
fn a_layer_step_replays_only_while_its_zone_shows_the_scene_it_was_made_in() {
    let [layer] = ids();
    let then = made_in(&scenes_on(evening(), evening()).zones);
    let steps = [
        removed(CASE, layer, 0),
        added(CASE, layer),
        retargeted(CASE, layer),
        reordered(CASE, &[layer], &[layer]),
        patched(PatchZoneRequest {
            brightness: Some(0.4),
            ..PatchZoneRequest::default()
        }),
        patched(PatchZoneRequest {
            enabled: Some(false),
            ..PatchZoneRequest::default()
        }),
    ];
    // Movie Night went on over Keyboard, so another scene is on top. Case
    // shows Evening still, and everything done to it can be taken back.
    let elsewhere = scenes_on(evening(), movie());
    // Movie Night took Case too. It is as open to edits as Evening was.
    let here = scenes_on(movie(), movie());
    for step in &steps {
        for redo in [false, true] {
            assert_eq!(
                replay_in(&elsewhere, &then, step.clone(), redo),
                go(step.clone())
            );
            assert_eq!(
                replay_in(&here, &then, step.clone(), redo),
                Replay::Drop("Evening is no longer on in Case.".to_owned()),
                "{step:?}"
            );
        }
    }
    // With one zone there is no zone to tell apart.
    let mut one = here;
    one.zones.truncate(1);
    assert_eq!(
        replay_in(&one, &then, removed(CASE, layer, 0), false),
        Replay::Drop("Evening is no longer on.".to_owned())
    );
}

#[test]
fn what_belongs_to_the_rig_replays_whatever_is_on() {
    let [layer] = ids();
    let then = made_in(&scenes_on(evening(), evening()).zones);
    let now = scenes_on(movie(), shows(MOVIE, SceneMutationMode::Snapshot));
    let rename = PatchZoneRequest {
        name: Some("Tower".to_owned()),
        ..PatchZoneRequest::default()
    };
    assert_eq!(
        replay_in(&now, &then, patched(rename.clone()), false),
        go(patched(rename.clone()))
    );
    // A patch of both keeps the half that is the rig's.
    let both = PatchZoneRequest {
        enabled: Some(false),
        ..rename.clone()
    };
    assert_eq!(
        replay_in(&now, &then, patched(both), false),
        go(patched(rename))
    );
    // The keys go back. The layer that went with them was Evening's, and
    // Movie Night may hold a copy of it under the same id.
    let StudioEdit::Members { changes, .. } = carried(layer) else {
        panic!("a move");
    };
    assert_eq!(
        replay_in(&now, &then, carried(layer), false),
        go(StudioEdit::members(changes))
    );
    let still = scenes_on(evening(), evening());
    assert_eq!(
        replay_in(&still, &then, carried(layer), false),
        go(carried(layer))
    );
}

#[test]
fn a_locked_scene_takes_no_layer_step_and_still_takes_power() {
    let [layer] = ids();
    let then = made_in(&scenes_on(evening(), evening()).zones);
    let locked = scenes_on(shows(EVENING, SceneMutationMode::Snapshot), evening());
    assert_eq!(
        replay_in(&locked, &then, removed(CASE, layer, 0), false),
        Replay::Drop("Evening is locked. Its layers and controls can't be changed.".to_owned())
    );
    let off = patched(PatchZoneRequest {
        enabled: Some(false),
        ..PatchZoneRequest::default()
    });
    assert_eq!(replay_in(&locked, &then, off.clone(), false), go(off));
    let other = removed(KEYBOARD, layer, 0);
    assert_eq!(
        replay_in(&locked, &then, other.clone(), false),
        go(other),
        "Keyboard's scene is open"
    );
}

#[test]
fn a_step_made_where_no_scene_was_on_replays_only_while_none_is() {
    let [layer] = ids();
    let then = made_in(&scenes_on(None, evening()).zones);
    let off = patched(PatchZoneRequest {
        enabled: Some(false),
        ..PatchZoneRequest::default()
    });
    for step in [removed(CASE, layer, 0), off] {
        assert_eq!(
            replay_in(&scenes_on(None, evening()), &then, step.clone(), false),
            go(step.clone())
        );
        assert_eq!(
            replay_in(&scenes_on(evening(), evening()), &then, step, false),
            Replay::Drop("Evening has come on in Case since.".to_owned())
        );
    }
}

/// One face on both zones, as one step.
fn added_to_both(case: SceneLayerId, keyboard: SceneLayerId) -> StudioEdit {
    let (
        StudioEdit::LayersAdded { name, mut layers },
        StudioEdit::LayersAdded { layers: more, .. },
    ) = (added(CASE, case), added(KEYBOARD, keyboard))
    else {
        panic!("two adds");
    };
    layers.extend(more);
    StudioEdit::LayersAdded { name, layers }
}

#[test]
fn a_step_over_several_zones_replays_where_it_can_and_says_where_not() {
    let [case, keyboard] = ids();
    let then = made_in(&scenes_on(evening(), evening()).zones);
    let step = added_to_both(case, keyboard);
    let replay = |live: &SceneDocument| replay_in(live, &then, step.clone(), false);
    let only_keyboard = |why: &str| Replay::Go {
        edit: added(KEYBOARD, keyboard),
        skipped: Some(why.to_owned()),
    };

    assert_eq!(replay(&scenes_on(evening(), evening())), go(step.clone()));
    assert_eq!(
        replay(&scenes_on(
            shows(MOVIE, SceneMutationMode::Snapshot),
            evening()
        )),
        only_keyboard("Case was left as it is: Evening is no longer on in Case.")
    );
    assert_eq!(
        replay(&scenes_on(
            shows(EVENING, SceneMutationMode::Snapshot),
            evening()
        )),
        only_keyboard(
            "Case was left as it is: Evening is locked. Its layers and controls can't be changed."
        )
    );
    assert_eq!(
        replay(&scenes_on(movie(), movie())),
        Replay::Drop("Evening is no longer on in Case.".to_owned()),
        "nothing is left to do"
    );
}

#[test]
fn a_layer_is_undone_where_a_move_carried_it_only_in_its_own_scene() {
    let [layer] = ids();
    let then = made_in(&scenes_on(evening(), movie()).zones);
    // It was added to Case in Evening and its outputs have moved since.
    let mut live = scenes_on(evening(), evening());
    live.zones[1].layers = vec![ripples(layer, None)];
    assert_eq!(
        replay_in(&live, &then, added(CASE, layer), false),
        go(added(CASE, layer))
    );
    // In Movie Night the same id is a copy.
    live.zones[1].scene = movie();
    assert_eq!(
        replay_in(&live, &then, added(CASE, layer), false),
        Replay::Drop("Evening is no longer on in Keyboard.".to_owned())
    );
}

#[test]
fn a_step_follows_its_zone_to_the_id_a_restore_gave_it() {
    let [layer] = ids();
    let mut journal = StudioJournal::default();
    let then = made_in(&scenes_on(evening(), movie()).zones);
    let id = journal.record(removed(CASE, layer, 0), then);
    let restored = ZoneId::new();
    journal.remap_zone(CASE, restored);
    let scenes = journal.made_in(id).expect("recorded");
    assert_eq!(
        scenes.get(&restored.to_string()),
        Some(&Showed::of(evening().as_ref()))
    );
    assert!(!scenes.contains_key(CASE));
}

#[test]
fn a_rebuilt_zone_gets_its_look_only_in_the_scene_it_was_in() {
    let mut gone = scenes_on(evening(), evening()).zones.remove(1);
    let [layer] = ids();
    gone.layers = vec![ripples(layer, None)];
    let zone = gone.id;
    let record = DeletedZone::of(&gone, 1, 1);

    let same = scenes_on(movie(), evening());
    assert_eq!(
        record.look_back(Some(&same), zone),
        LookBack::At(Fence::of(&same)),
        "written at the very read that says whose it is"
    );
    let other = scenes_on(evening(), movie());
    assert_eq!(
        record.look_back(Some(&other), zone),
        LookBack::LeftOut(Some(
            "what it showed was part of Evening, which is not on in it".to_owned()
        ))
    );
    // A read that failed says nothing, and so does one without the zone.
    assert_eq!(record.look_back(None, zone), LookBack::Unknown);
    assert_eq!(
        record.look_back(Some(&same), ZoneId::new()),
        LookBack::Unknown
    );
    // A zone with nothing on it had nothing to leave out.
    gone.layers.clear();
    assert_eq!(
        DeletedZone::of(&gone, 1, 1).look_back(Some(&other), zone),
        LookBack::LeftOut(None)
    );
}
