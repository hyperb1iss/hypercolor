//! Global zone + scene state.
//!
//! One shared `/scene` resource and one `/scenes` list resource,
//! refreshed from WebSocket scene events, exposed app-wide as
//! [`ZonesContext`] (what zones exist, which one is focused) and
//! [`ScenesContext`] (what scenes exist, switching between them). Studio,
//! the dashboard, the sidebar, and the effects page all read the same
//! state — no page-local `fetch_active_scene` snapshots that go stale
//! when a scene changes from another surface, another client, or the CLI.

pub mod brightness;
pub mod shown;
pub mod surface;

use std::collections::HashSet;

use hypercolor_types::scene::ZoneRole;
use leptos::prelude::*;

use crate::api;
use crate::app::WsContext;
use crate::toasts;
use crate::ws::SceneEventHint;
use surface::{Surface, surfaces_from_zones};

/// Zone-level view of the active scene, provided at the app root.
#[derive(Clone, Copy)]
pub struct ZonesContext {
    /// The active scene, shared by every consumer. `None` while loading
    /// or when only the ephemeral default is running with no zones yet.
    pub active_scene: Memo<Option<api::SceneDocument>>,
    /// All zones of the active scene in scene order (LED zones and
    /// display Screens), as the UI presents them.
    pub zones: Memo<Vec<Surface>>,
    /// LED-role zones only — what effect application targets.
    pub led_zones: Memo<Vec<Surface>>,
    /// Whether the scene composes more than one LED zone. The trigger
    /// for per-zone affordances (now-playing rows, zone tabs, badges).
    pub multi_zone: Memo<bool>,
    /// Whether the active scene has been read for this connection, so
    /// `multi_zone` and the zone lists describe it rather than an empty
    /// page still loading. See [`scene_read_settles`].
    pub scene_resolved: Memo<bool>,
    /// The one record of which LED zone effect applies, presets, the
    /// controls, and the preview target. `None`, or an id that has left
    /// the scene, means the primary zone. Written by the zone tabs and by
    /// Studio's selection; read through [`ZonesContext::target_zone`].
    pub focused_zone: RwSignal<Option<String>>,
    /// Refetch the shared active-scene resource.
    pub refresh: Callback<()>,
    /// Takes a zone change into Studio's history, while Studio is open.
    /// Elsewhere it is `None`, and a zone patch writes directly.
    pub studio_zone_change: StoredValue<Option<Callback<StudioZoneChange>>>,
}

/// A zone change Studio's history records as one undo step.
#[derive(Clone, Debug, PartialEq)]
pub enum StudioZoneChange {
    /// Written by history now; undo returns to the scene as it stands.
    Patch {
        zone_id: String,
        after: api::zones::PatchZoneRequest,
    },
    /// Already written by the drag that made it, so only recorded.
    Dragged(brightness::BrightnessStep),
}

impl ZonesContext {
    /// Look up a zone by id.
    pub fn zone(&self, id: &str) -> Option<Surface> {
        self.zones
            .with(|zones| zones.iter().find(|zone| zone.id == id).cloned())
    }

    /// The LED zone writes currently target. See [`surface::target_zone`].
    pub fn target_zone(&self) -> Option<Surface> {
        let focused = self.focused_zone.get();
        self.zones
            .with(|zones| surface::target_zone(zones, focused.as_deref()).cloned())
    }

    /// [`ZonesContext::target_zone`] without tracking, for event handlers.
    pub fn target_zone_untracked(&self) -> Option<Surface> {
        let focused = self.focused_zone.get_untracked();
        self.zones
            .with_untracked(|zones| surface::target_zone(zones, focused.as_deref()).cloned())
    }

    /// The scene the zone `id` shows, when it is not the one the scene
    /// picker names. See [`Surface::other_scene`].
    pub fn other_scene(&self, id: &str) -> Option<String> {
        let zone = self.zone(id)?;
        self.active_scene
            .with(|live| zone.other_scene(live.as_ref()).map(str::to_owned))
    }

    /// Why `edit` is refused in the zone `id`. See [`shown::refusal`].
    pub fn refusal(&self, edit: shown::SceneEdit, id: &str) -> Option<String> {
        self.active_scene
            .with(|live| shown::refusal(edit, shown::zone_scene(&live.as_ref()?.zones, id)))
    }

    /// The primary LED zone of the active scene.
    pub fn primary_zone(&self) -> Option<Surface> {
        self.zones
            .with(|zones| surface::primary_led_zone(zones).cloned())
    }

    /// Untracked focused-zone id, validated against the current scene.
    /// `None` when unset or stale.
    pub fn focused_zone_id_untracked(&self) -> Option<String> {
        let id = self.focused_zone.get_untracked()?;
        self.zones
            .with_untracked(|zones| zones.iter().any(|zone| zone.id == id).then_some(id))
    }

    /// Immutable effect-layer identity and scene revision at the write target.
    pub fn effect_target_untracked(
        &self,
        effect_id: &str,
        zone_id: Option<&str>,
    ) -> Option<(api::EffectLayerTarget, api::Fence)> {
        self.active_scene
            .with_untracked(|scene| effect_target_in_scene(scene.as_ref()?, effect_id, zone_id))
    }
}

/// The layer a write to `effect_id` in the zone `zone_id` addresses (the
/// primary zone for `None`), with the fence of the scene it was read in.
#[must_use]
pub fn effect_target_in_scene(
    scene: &api::SceneDocument,
    effect_id: &str,
    zone_id: Option<&str>,
) -> Option<(api::EffectLayerTarget, api::Fence)> {
    let zone = match zone_id {
        Some(zone_id) => scene
            .zones
            .iter()
            .find(|zone| zone.id.to_string() == zone_id),
        None => scene
            .zones
            .iter()
            .find(|zone| zone.role == ZoneRole::Primary)
            .or_else(|| {
                scene
                    .zones
                    .iter()
                    .find(|zone| zone.role != ZoneRole::Display)
            }),
    }?;
    let layer = api::zone_layer_playing(&zone.layers, effect_id)?;
    Some((
        api::EffectLayerTarget {
            effect_id: effect_id.to_owned(),
            zone_id: zone.id.to_string(),
            layer_id: layer.id.to_string(),
        },
        api::Fence::of(scene),
    ))
}

/// One LED zone's active-effect state — the per-zone answer to "what is
/// playing here". Derived from the shared scene plus the effects index;
/// every now-playing surface reads these instead of the singular
/// primary-zone snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct ZoneEffectState {
    /// Zone identity and presentation (name, color, enabled, top layer).
    pub zone: Surface,
    /// The zone's directly-assigned effect, if any. A zone driven by an
    /// authored layer stack reports its top layer via `zone.top_layer`.
    pub effect_id: Option<String>,
    /// Effect display name, resolved from the effects index; falls back
    /// to the zone's top-layer caption when the index doesn't know it.
    pub effect_name: Option<String>,
    pub effect_category: Option<String>,
    pub control_values: std::collections::HashMap<String, hypercolor_types::control::ControlValue>,
    pub preset_id: Option<String>,
    /// Scene revision observed with the control values.
    pub revision: u64,
    /// Labels of the zone's enabled layers, bottom to top.
    pub layer_labels: Vec<String>,
    /// The place in `layer_labels` of the layer the zone is known by: the
    /// topmost that covers the whole zone (see
    /// [`surface::featured_position`]). `None` reads as the top.
    pub featured_layer: Option<usize>,
}

/// The labels of `zone`'s own enabled layers, bottom to top, and the
/// place among them of the layer the zone is known by. A screen's layers
/// are that screen's, and are left out. `effect_name` resolves an effect
/// id to its name.
#[must_use]
pub fn zone_layer_labels(
    zone: &api::ZoneResource,
    effect_name: impl Fn(&str) -> Option<String>,
) -> (Vec<String>, Option<usize>) {
    let own = surface::zone_own_layers(zone);
    let enabled = || own.iter().copied().filter(|layer| layer.enabled);
    let labels = enabled()
        .map(|layer| {
            let effect = match &layer.source {
                hypercolor_types::layer::LayerSource::Effect { effect_id, .. } => {
                    effect_name(&effect_id.to_string())
                }
                _ => None,
            };
            surface::layer_label(layer, effect.as_deref())
        })
        .collect();
    (labels, surface::featured_position(enabled()))
}

impl ZoneEffectState {
    /// What the zone is showing, in words: the resolved effect name,
    /// else the top layer caption, else nothing.
    #[must_use]
    pub fn display_label(&self) -> Option<String> {
        self.effect_name
            .clone()
            .or_else(|| self.zone.top_layer.clone())
    }

    /// What the zone shows, in one short line: the layer it is known by
    /// plus how many more it stacks ("Touch Ripple +1"). A layer limited
    /// to some outputs plays on part of the zone, so the line names the
    /// top layer that covers all of it, as every other caption does.
    #[must_use]
    pub fn stack_label(&self) -> Option<String> {
        let known_by = self
            .featured_layer
            .and_then(|index| self.layer_labels.get(index))
            .or_else(|| self.layer_labels.last())
            .cloned()
            .or_else(|| self.display_label())?;
        let others = self.layer_labels.len().saturating_sub(1);
        Some(if others == 0 {
            known_by
        } else {
            format!("{known_by} +{others}")
        })
    }

    /// Every enabled layer, top first ("Touch Ripple over Bubble Garden").
    #[must_use]
    pub fn stack_description(&self) -> Option<String> {
        if self.layer_labels.is_empty() {
            return self.display_label();
        }
        Some(
            self.layer_labels
                .iter()
                .rev()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" over "),
        )
    }

    /// The effect that owns this zone's picture by itself: its only
    /// layer, when that layer is an enabled effect and the zone is live.
    /// A stacked zone composes several sources, and a paused zone or
    /// layer shows none, so no one effect owns those frames.
    #[must_use]
    pub fn sole_effect_id(&self) -> Option<&str> {
        if !self.zone.enabled || self.zone.layer_ids.len() != 1 || self.layer_labels.len() != 1 {
            return None;
        }
        self.effect_id.as_deref()
    }

    /// Whether the zone is actively rendering something.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.zone.enabled && (self.effect_id.is_some() || self.zone.top_layer.is_some())
    }
}

/// Scene-library view, provided at the app root.
#[derive(Clone, Copy)]
pub struct ScenesContext {
    /// Every saved scene (the daemon omits the ephemeral default).
    pub scenes: Memo<Vec<api::SceneSummary>>,
    /// The shared active scene — same memo as [`ZonesContext::active_scene`].
    pub active: Memo<Option<api::SceneDocument>>,
    /// The scene being switched, as [`api::SceneSwitch::scene_token`] names
    /// it. Switchers disable and spin on this row; the displayed value
    /// flips only when the daemon confirms.
    pub switching: ReadSignal<Option<String>>,
    /// Refetch both the list and the active scene.
    pub refresh: Callback<()>,
    /// Change which scenes are on. No optimistic flip: a switch can change
    /// every zone and can fail validation daemon-side.
    pub switch: Callback<api::SceneSwitch>,
}

impl ScenesContext {
    /// Put a scene on in every zone it covers. `None` is Default, which
    /// takes every saved scene off.
    pub fn put_on(self, scene: Option<String>) {
        self.switch
            .run(api::SceneSwitch::PutOn { scene, zones: None });
    }
}

/// The completed shared read, including requests whose document is unchanged.
/// Retained scene memos remain visible while a new request is in flight.
#[derive(Clone, Copy)]
pub(crate) struct ActiveSceneRead {
    resource: LocalResource<(u64, u64, api::ApiResult<api::SceneDocument>)>,
    requested: RwSignal<u64>,
}

impl ActiveSceneRead {
    pub fn track(self) {
        self.requested.track();
        self.resource.track();
    }

    pub fn current(self, connection: u64) -> Option<(u64, api::SceneDocument)> {
        let requested = self.requested.get();
        self.resource.with(|read| {
            let (read_connection, generation, document) = read.as_ref()?;
            (*read_connection == connection && *generation == requested)
                .then(|| document.as_ref().ok().cloned())
                .flatten()
                .map(|document| (*generation, document))
        })
    }

    pub fn is_current(self, generation: u64, connection: u64) -> bool {
        self.requested.get_untracked() == generation
            && self.resource.with_untracked(|read| {
                read.as_ref()
                    .is_some_and(|(read_connection, read_generation, result)| {
                        *read_connection == connection
                            && *read_generation == generation
                            && result.is_ok()
                    })
            })
    }

    fn refresh(self) {
        self.requested
            .update(|generation| *generation = generation.wrapping_add(1));
    }
}

/// Whether one read of the active scene tells the page what scene this
/// connection serves.
///
/// A document always does, even one read on an earlier connection: a
/// refetch keeps the last document until the next one lands. A failed
/// read counts only when it was made on the current, admitted connection.
/// One made before the socket opened (generation 0, or an earlier socket:
/// the daemon still binding at app boot) says nothing about the scene it
/// is about to serve.
#[must_use]
pub const fn scene_read_settles(
    read_generation: u64,
    read_ok: bool,
    connection_generation: u64,
) -> bool {
    read_ok || (connection_generation > 0 && read_generation == connection_generation)
}

/// Build and provide [`ZonesContext`] + [`ScenesContext`]. Called once
/// from the app root, after the WebSocket manager exists.
pub fn provide_scene_contexts(
    last_scene_event: ReadSignal<Option<SceneEventHint>>,
) -> (ZonesContext, ScenesContext) {
    // Each read remembers the connection it was made on, so a failure
    // from before the socket opened is not taken for this connection's.
    let connection_generation = expect_context::<WsContext>().connection_generation;
    let requested = RwSignal::new(0_u64);
    let active_scene_resource = api::daemon_resource(move || {
        let connection = connection_generation.get_untracked();
        let generation = requested.get();
        async move { (connection, generation, api::fetch_active_scene().await) }
    });
    let active_read = ActiveSceneRead {
        resource: active_scene_resource,
        requested,
    };
    provide_context(active_read);
    let scenes_resource = api::daemon_resource(api::list_scenes);

    // Memo (not derive) so refetches that return identical state don't
    // wake every zone-aware surface in the app.
    let active_scene = Memo::new(move |_| {
        active_scene_resource
            .get()
            .and_then(|(_, _, scene)| scene.ok())
    });
    let scene_resolved = Memo::new(move |_| {
        let generation = connection_generation.get();
        active_scene_resource.with(|read| {
            read.as_ref().is_some_and(|(read_generation, _, scene)| {
                scene_read_settles(*read_generation, scene.is_ok(), generation)
            })
        })
    });
    let scenes = Memo::new(move |_| {
        scenes_resource
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
    });

    let zones = Memo::new(move |_| {
        active_scene
            .get()
            .map(|scene| surfaces_from_zones(&scene.zones))
            .unwrap_or_default()
    });
    let led_zones = zones;
    let multi_zone = Memo::new(move |_| {
        active_scene
            .get()
            .is_some_and(|scene| surface::multi_led_zone(&scene.zones))
    });

    let refresh_active = Callback::new(move |()| active_read.refresh());
    let refresh_all = Callback::new(move |()| {
        active_read.refresh();
        scenes_resource.refetch();
    });

    let (switching, set_switching) = signal(None::<String>);
    let switch = Callback::new(move |switch: api::SceneSwitch| {
        if switching.get_untracked().is_some() {
            return;
        }
        set_switching.set(Some(switch.scene_token().to_owned()));
        leptos::task::spawn_local(async move {
            match api::switch_scene(&switch).await {
                Ok(()) => {
                    active_read.refresh();
                    scenes_resource.refetch();
                }
                Err(error) => {
                    let failed = match &switch {
                        api::SceneSwitch::PutOn { scene: Some(_), .. } => "Couldn't switch scene",
                        api::SceneSwitch::PutOn { scene: None, .. } => {
                            "Couldn't return to the default scene"
                        }
                        api::SceneSwitch::TakeOff { .. } => "Couldn't take the scene off",
                    };
                    toasts::toast_error(&format!("{failed}: {error}"));
                }
            }
            set_switching.set(None);
        });
    });

    // A zone commit includes every control value and the new scene revision.
    // Its per-control notifications share that invalidation, so a compound
    // edit fetches one authoritative snapshot instead of one per control.
    let scene_generation = Memo::new(move |_| {
        last_scene_event.with(|hint| hint.as_ref().map_or(0, |hint| hint.scene_generation))
    });
    Effect::new(move |previous: Option<u64>| {
        let current = scene_generation.get();
        if previous.unwrap_or_default() != current {
            active_read.refresh();
        }
        current
    });

    // Activation and library CRUD also refresh the saved-scene list.
    Effect::new(move |previous: Option<Option<SceneEventHint>>| {
        let current = last_scene_event.get();
        if previous.as_ref() == Some(&current) {
            return current;
        }
        let Some(hint) = current.as_ref() else {
            return current;
        };

        if matches!(
            hint.event_type.as_str(),
            "active_scene_changed" | "scene_library_changed"
        ) {
            scenes_resource.refetch();
        }

        current
    });

    // A zone that joins or leaves the rig changes which zones the saved
    // scenes cover, and no library event says so.
    let zone_ids = Memo::new(move |_| {
        zones.with(|zones| {
            zones
                .iter()
                .map(|zone| zone.id.clone())
                .collect::<HashSet<_>>()
        })
    });
    Effect::new(move |previous: Option<HashSet<String>>| {
        let current = zone_ids.get();
        if previous.is_some_and(|previous| !previous.is_empty() && previous != current) {
            scenes_resource.refetch();
        }
        current
    });

    let zones_ctx = ZonesContext {
        active_scene,
        zones,
        led_zones,
        multi_zone,
        scene_resolved,
        focused_zone: RwSignal::new(None),
        refresh: refresh_active,
        studio_zone_change: StoredValue::new(None),
    };
    let scenes_ctx = ScenesContext {
        scenes,
        active: active_scene,
        switching,
        refresh: refresh_all,
        switch,
    };
    provide_context(zones_ctx);
    provide_context(scenes_ctx);
    (zones_ctx, scenes_ctx)
}
