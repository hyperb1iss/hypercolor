//! One set of zones for the scenes of a setup document.
//!
//! A setup carries whole scenes, so each has a copy of the zones it covers.
//! The copies agree in a document this release wrote. They need not in one
//! from before the rig had zones of its own, nor in one merged from two
//! machines. The Default scene covers every zone, so once a document agrees
//! with itself, that scene's zones are the rig's.

use std::collections::BTreeMap;

use hypercolor_core::scene::partition::{AdoptionReport, adopt_partition, adopt_scene};
use hypercolor_types::device::DeviceId;
use hypercolor_types::portable_setup::{PortableScene, PortableSetupV1, SetupBindings};
use hypercolor_types::scene::{Scene, SceneId, Zone, ZoneRecord};
use uuid::Uuid;

/// Bring every scene of `setup` to one partition, the document's own.
///
/// A document that already agrees is left as it is. One without a Default
/// scene says nothing about the rig and is left as it is too.
pub(super) fn adopt(setup: &mut PortableSetupV1) -> AdoptionReport {
    let document = Document::of(setup);
    let mut scenes = document.scenes(&setup.scenes);
    let Some(default) = take_default(&mut scenes) else {
        return AdoptionReport::default();
    };
    scenes.retain(|scene| !is_for_screens_alone(&setup.scenes[&scene.id.0]));
    // A scene for screens alone leaves the zones to the Default scene, so
    // that is what they show while it is active.
    let active = setup.selection.active_scene_id;
    let on_zones = active.filter(|id| {
        setup
            .scenes
            .get(&id.0)
            .is_none_or(|scene| !is_for_screens_alone(scene))
    });
    let adopted = adopt_partition(default, on_zones, scenes);
    if on_zones == active {
        // The Default scene is beneath every other, so some scene is active.
        setup.selection.active_scene_id = adopted.stack.first().map(|entry| entry.scene_id);
    }
    document.replace_scenes(
        setup,
        adopted
            .named_scenes
            .into_iter()
            .chain([adopted.default_scene]),
    );
    adopted.report
}

/// Bring the other scenes of `setup` to the Default scene's zones.
///
/// This is for a document merged from two: the Default scene it ended up
/// with decides what the rig is, whatever the scenes beside it were made on.
pub(super) fn align(setup: &mut PortableSetupV1) -> AdoptionReport {
    let mut report = AdoptionReport::default();
    let document = Document::of(setup);
    let mut scenes = document.scenes(&setup.scenes);
    let Some(default) = take_default(&mut scenes) else {
        return report;
    };
    let zones = records(&default);
    for scene in &mut scenes {
        adopt_scene(&zones, scene, &mut report);
    }
    document.replace_scenes(setup, scenes);
    report
}

/// `scenes` with a display zone under the id this release gives it, and each
/// with the zones it came with. They are of `setup`, or of a version of it
/// with the same devices.
pub(super) fn rewritten(
    setup: &PortableSetupV1,
    scenes: &BTreeMap<Uuid, PortableScene>,
) -> BTreeMap<Uuid, PortableScene> {
    let document = Document::of(setup);
    document
        .scenes(scenes)
        .iter()
        .map(|scene| (scene.id.0, document.project(scene)))
        .collect()
}

/// Whether a scene has a look for screens and for no LED zone, on purpose.
///
/// Before the rig had zones, a scene without any took all of it and left it
/// dark. Only since then does a document have a display zone under the id of
/// its screen.
fn is_for_screens_alone(scene: &PortableScene) -> bool {
    !scene.zones.is_empty()
        && scene.zones.iter().all(|zone| {
            zone.display_target
                .as_ref()
                .is_some_and(|target| zone.id == target.zone_id())
        })
}

/// The LED zones of a scene as the rig's records.
pub(crate) fn records(scene: &Scene) -> Vec<ZoneRecord> {
    scene
        .zones
        .iter()
        .filter(|zone| zone.is_led_zone())
        .map(Zone::record)
        .collect()
}

fn take_default(scenes: &mut Vec<Scene>) -> Option<Scene> {
    let index = scenes.iter().position(|scene| scene.id.is_default())?;
    Some(scenes.remove(index))
}

/// Reads a document's scenes in its own terms, where every device is known
/// by its id in the document, so that nothing is lost on the way back.
struct Document {
    identity: SetupBindings,
    canvas: (u32, u32),
}

impl Document {
    fn of(setup: &PortableSetupV1) -> Self {
        Self {
            identity: SetupBindings {
                devices: setup
                    .devices
                    .keys()
                    .map(|id| (DeviceId::from_uuid(*id), *id))
                    .collect(),
                ..SetupBindings::default()
            },
            canvas: (setup.output.canvas_width, setup.output.canvas_height),
        }
    }

    fn scenes(&self, scenes: &BTreeMap<Uuid, PortableScene>) -> Vec<Scene> {
        scenes
            .iter()
            .map(|(id, scene)| scene.materialize(SceneId(*id), &self.identity, self.canvas))
            .collect()
    }

    fn project(&self, scene: &Scene) -> PortableScene {
        PortableScene::project(scene, &self.identity)
            .expect("a document's own device ids are its bindings")
    }

    fn replace_scenes(&self, setup: &mut PortableSetupV1, scenes: impl IntoIterator<Item = Scene>) {
        for scene in scenes {
            setup.scenes.insert(scene.id.0, self.project(&scene));
        }
    }
}
