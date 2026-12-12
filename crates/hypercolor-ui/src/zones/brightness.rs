//! Zone brightness while sliders drag it.
//!
//! A drag writes as it goes, so the lights follow the thumb. It has at most
//! one write on the wire: a newer value waits, replacing any older one that
//! waits, and goes out when the write before it is answered, so the daemon
//! takes a drag's values in the order they were made. Each drag is a value
//! of its own, kept by zone and by the scene the zone shows until its write
//! is answered, so no other drag and no scene switch can take its place or
//! its answer. Another scene going on elsewhere leaves it alone.
//!
//! The daemon answers a write with the scene revision it landed at. A
//! slider shows its drag until a scene read at that revision or a later one
//! is in, and the scene from then on: an older read never moves the thumb
//! back, and a change made elsewhere shows as soon as the drag is over.
//!
//! A drag that has been let go and whose last value landed names one step,
//! from where it began, for Studio's history. A refused write ends its
//! drag: it sends nothing more, names no step, and gives the slider back to
//! the scene once it is let go. Kept Leptos-free for tests.

use hypercolor_types::api::scene::SceneDocument;
use hypercolor_types::scene::SceneId;

use super::shown::look_scene;
use crate::api::Fence;

/// Brightness as a slider and its readout show it: a whole percent.
#[must_use]
pub fn brightness_percent(brightness: f32) -> u8 {
    // The clamp holds the product inside 0..=100, so the cast is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let percent = (brightness.clamp(0.0, 1.0) * 100.0).round() as u8;
    percent
}

/// The brightness a whole percent names.
#[must_use]
pub fn brightness_from_percent(percent: u8) -> f32 {
    f32::from(percent.min(100)) / 100.0
}

/// Whether two brightness values read the same on a slider.
#[must_use]
pub fn same_brightness(left: f32, right: f32) -> bool {
    brightness_percent(left) == brightness_percent(right)
}

/// Whether `key` steps a range input, so holding it down repeats changes.
#[must_use]
pub fn steps_slider(key: &str) -> bool {
    matches!(
        key,
        "ArrowLeft"
            | "ArrowRight"
            | "ArrowUp"
            | "ArrowDown"
            | "PageUp"
            | "PageDown"
            | "Home"
            | "End"
    )
}

/// What tells a key from every other while it is down: its physical `code`,
/// which a modifier pressed with it cannot rename, or its name `key` from a
/// source that gives no code, as on-screen keyboards may.
#[must_use]
pub fn key_id(key: String, code: String) -> String {
    if code.is_empty() { key } else { code }
}

/// The one step a finished drag took, in the scene it was made in.
#[derive(Debug, Clone, PartialEq)]
pub struct BrightnessStep {
    /// The scene the zone showed.
    pub scene_id: SceneId,
    pub zone_id: String,
    /// The brightness the drag began from.
    pub from: f32,
    /// The brightness it came to rest on.
    pub to: f32,
}

/// One write of a drag, to send and then to answer it by.
#[derive(Debug, Clone, PartialEq)]
pub struct BrightnessWrite {
    pub scene_id: SceneId,
    pub zone_id: String,
    pub value: f32,
}

/// Where a drag's latest write stands.
#[derive(Debug, Clone, PartialEq)]
enum Wire {
    Unsent,
    Out,
    /// `value` landed, at this scene revision.
    Landed {
        value: f32,
        at: Fence,
    },
    Refused,
}

#[derive(Debug, Clone, PartialEq)]
struct Drag {
    scene_id: SceneId,
    zone_id: String,
    /// The brightness the slider showed when the drag began.
    origin: f32,
    /// The newest value, which the slider shows.
    value: f32,
    /// The slider has not been let go.
    held: bool,
    wire: Wire,
}

impl Drag {
    fn is(&self, scene_id: SceneId, zone_id: &str) -> bool {
        self.scene_id == scene_id && self.zone_id == zone_id
    }

    /// Whether the newest value still has to go out, with nothing of this
    /// drag on the wire.
    fn waits(&self) -> bool {
        match &self.wire {
            Wire::Unsent => true,
            Wire::Landed { value, .. } => !same_brightness(*value, self.value),
            Wire::Out | Wire::Refused => false,
        }
    }

    /// The revision the drag finished at: let go, with its newest value
    /// landed. `None` while there is more to come.
    fn finished_at(&self) -> Option<&Fence> {
        match &self.wire {
            Wire::Landed { at, .. } if !self.held && !self.waits() => Some(at),
            _ => None,
        }
    }

    /// Whether `scene` was read after the drag finished. Revisions compare
    /// within one daemon run; another run's scene is news either way.
    fn seen_by(&self, scene: &SceneDocument) -> bool {
        self.finished_at()
            .is_some_and(|at| at.run != scene.run_epoch || at.revision <= scene.revision)
    }

    fn step(&self) -> Option<BrightnessStep> {
        self.finished_at()?;
        (!same_brightness(self.origin, self.value)).then(|| BrightnessStep {
            scene_id: self.scene_id,
            zone_id: self.zone_id.clone(),
            from: self.origin,
            to: self.value,
        })
    }
}

/// A key that steps a slider, while it is down.
#[derive(Debug, Clone, PartialEq)]
struct HeldKey {
    /// See [`key_id`].
    id: String,
    /// The slider said it was let go since the key last stepped it.
    let_go: bool,
}

/// Every drag the scene has not caught up with, at most one for a zone of
/// a scene, and the key stepping the focused slider.
#[derive(Debug, Default)]
pub struct BrightnessDrags {
    drags: Vec<Drag>,
    key: Option<HeldKey>,
}

impl BrightnessDrags {
    /// What a slider on `zone_id` shows.
    #[must_use]
    pub fn shown(&self, scene: &SceneDocument, zone_id: &str) -> f32 {
        let shows = look_scene(scene, zone_id);
        if let Some(drag) = self
            .drags
            .iter()
            .find(|drag| drag.is(shows, zone_id) && !drag.seen_by(scene))
        {
            return drag.value;
        }
        scene
            .zones
            .iter()
            .find(|zone| zone.id.to_string() == zone_id)
            .map_or(1.0, |zone| zone.brightness)
    }

    /// A slider on `zone_id` moved to `value`. It carries on a drag there
    /// that is not finished, and otherwise begins one from what it showed.
    pub fn input(&mut self, scene: &SceneDocument, zone_id: &str, value: f32) {
        let shows = look_scene(scene, zone_id);
        if let Some(drag) = self
            .drags
            .iter_mut()
            .find(|drag| drag.is(shows, zone_id) && drag.finished_at().is_none())
        {
            drag.value = value;
            drag.held = true;
            return;
        }
        let origin = self.shown(scene, zone_id);
        self.drags
            .retain(|drag| !drag.is(shows, zone_id) && !drag.seen_by(scene));
        self.drags.push(Drag {
            scene_id: shows,
            zone_id: zone_id.to_owned(),
            origin,
            value,
            held: true,
            wire: Wire::Unsent,
        });
    }

    /// The next write to send with the rig as `live` has it; send until there
    /// is none. A write goes to the scene the zone shows, so a drag made in
    /// another sends nothing more, and goes once it has no write out.
    pub fn next_write(&mut self, live: Option<&SceneDocument>) -> Option<BrightnessWrite> {
        self.drags.retain(|drag| {
            drag.wire == Wire::Out
                || live.is_none_or(|live| look_scene(live, &drag.zone_id) == drag.scene_id)
        });
        // Scenes copied from one another share zone ids, so a write out for
        // the zone counts whichever scene it was made in.
        let index = self.drags.iter().position(|drag| {
            drag.waits()
                && !self
                    .drags
                    .iter()
                    .any(|other| other.wire == Wire::Out && other.zone_id == drag.zone_id)
        })?;
        let drag = &mut self.drags[index];
        drag.wire = Wire::Out;
        Some(BrightnessWrite {
            scene_id: drag.scene_id,
            zone_id: drag.zone_id.clone(),
            value: drag.value,
        })
    }

    /// `write` landed at the revision `landed`, or, for `None`, was refused
    /// or never answered. Returns the step of a drag this finished.
    pub fn answered(
        &mut self,
        write: &BrightnessWrite,
        landed: Option<Fence>,
    ) -> Option<BrightnessStep> {
        let index = self
            .drags
            .iter()
            .position(|drag| drag.is(write.scene_id, &write.zone_id))?;
        let drag = &mut self.drags[index];
        if let Some(at) = landed {
            drag.wire = Wire::Landed {
                value: write.value,
                at,
            };
            return drag.step();
        }
        if drag.held {
            drag.wire = Wire::Refused;
        } else {
            self.drags.remove(index);
        }
        None
    }

    /// The slider on `zone_id` says it was let go: a pointer released it, a
    /// key moved it, or a typed value was taken. A key that is still down
    /// may move it again, so the drag then ends with the key. `None` names
    /// every zone, here and below.
    pub fn let_go(&mut self, zone_id: Option<&str>) -> Vec<BrightnessStep> {
        if let Some(key) = self.key.as_mut() {
            key.let_go = true;
            return Vec::new();
        }
        self.end(zone_id)
    }

    /// The key `key`, told apart by `id`, went down on a slider or repeated.
    pub fn key_down(&mut self, key: &str, id: String) {
        if steps_slider(key) {
            self.key = Some(HeldKey { id, let_go: false });
        }
    }

    /// The key `id` came up on the slider on `zone_id`, or, for `None`,
    /// the slider lost focus. Only the key stepping it ends the drag, and
    /// only once the slider has said it was let go: one that waits before
    /// it says so is still to be heard from.
    pub fn key_up(&mut self, id: Option<&str>, zone_id: Option<&str>) -> Vec<BrightnessStep> {
        let released = self.key.take_if(|key| id.is_none_or(|id| id == key.id));
        if released.is_some_and(|key| key.let_go) {
            self.end(zone_id)
        } else {
            Vec::new()
        }
    }

    /// A slider left the page, or steers another zone now, and will not say
    /// it was let go.
    pub fn leave(&mut self) -> Vec<BrightnessStep> {
        self.key = None;
        self.end(None)
    }

    fn end(&mut self, zone_id: Option<&str>) -> Vec<BrightnessStep> {
        let mut steps = Vec::new();
        self.drags.retain_mut(|drag| {
            if !drag.held || zone_id.is_some_and(|zone_id| zone_id != drag.zone_id) {
                return true;
            }
            drag.held = false;
            steps.extend(drag.step());
            drag.wire != Wire::Refused
        });
        steps
    }
}
