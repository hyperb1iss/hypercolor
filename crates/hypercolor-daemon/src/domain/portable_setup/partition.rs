//! One set of zones for the scenes of a setup document.
//!
//! A setup carries whole scenes, so each has a copy of the zones it covers.
//! The copies agree in a document this release wrote. They need not in one
//! from before the rig had zones of its own, nor in one merged from two
//! machines. The Default scene covers every zone, so once a document agrees
//! with itself, that scene's zones are the rig's.

use hypercolor_core::scene::partition::{AdoptionReport, adopt_partition, adopt_scene};
use hypercolor_types::device::DeviceId;
use hypercolor_types::portable_setup::{PortableScene, PortableSetupV1, SetupBindings};
use hypercolor_types::scene::{Scene, SceneId, Zone, ZoneRecord};

/// Bring every scene of `setup` to one partition, the document's own.
///
/// A document that already agrees is left as it is. One without a Default
/// scene says nothing about the rig and is left as it is too.
pub(super) fn adopt(setup: &mut PortableSetupV1) -> AdoptionReport {
    let document = Document::of(setup);
    let mut scenes = document.scenes(setup);
    let Some(default) = take_default(&mut scenes) else {
        return AdoptionReport::default();
    };
    let adopted = adopt_partition(default, setup.selection.active_scene_id, scenes);
    // The Default scene is beneath every other, so some scene is active.
    setup.selection.active_scene_id = adopted.stack.first().map(|entry| entry.scene_id);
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
    let mut scenes = document.scenes(setup);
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

    fn scenes(&self, setup: &PortableSetupV1) -> Vec<Scene> {
        setup
            .scenes
            .iter()
            .map(|(id, scene)| scene.materialize(SceneId(*id), &self.identity, self.canvas))
            .collect()
    }

    fn replace_scenes(&self, setup: &mut PortableSetupV1, scenes: impl IntoIterator<Item = Scene>) {
        for scene in scenes {
            let portable = PortableScene::project(&scene, &self.identity)
                .expect("a document's own device ids are its bindings");
            setup.scenes.insert(scene.id.0, portable);
        }
    }
}
