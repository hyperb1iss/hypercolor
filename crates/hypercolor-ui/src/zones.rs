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
    /// The active scene, shared by every consumer, as it was last read (see
    /// [`Held`]). `None` only until the first read that succeeds, when the
    /// rig is unknown and not empty.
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

    /// What `edit` is made under in the zone `id`. See [`shown::EditTerms`].
    pub fn terms(&self, edit: shown::SceneEdit, id: &str) -> shown::EditTerms {
        self.active_scene.with(|live| {
            let shown = live
                .as_ref()
                .and_then(|live| shown::zone_scene(&live.zones, id));
            shown::EditTerms::of(edit, shown)
        })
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
    /// Every saved scene (the daemon omits the ephemeral default), as last
    /// read (see [`Held`]).
    pub scenes: Memo<Vec<api::SceneSummary>>,
    /// The saved scenes that hold nothing for this rig, by id: the zones
    /// they were made for are gone, and they store no screen.
    pub empty: Memo<HashSet<String>>,
    /// The shared active scene — same memo as [`ZonesContext::active_scene`].
    pub active: Memo<Option<api::SceneDocument>>,
    /// The scene being switched, as [`api::SceneSwitch::scene_token`] names
    /// it, from the request until what it left has been read back (see
    /// [`Switching`]). Switchers disable and spin on this row; the displayed
    /// value flips only when the daemon confirms.
    pub switching: Memo<Option<String>>,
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

/// What was last read of something the page reads again and again.
///
/// A read that failed is no news: the rig has the zones it had, the library
/// its scenes, and a drag, a selection, or a form under way goes on as it
/// was. A good read is kept as it comes in, whether or not anything on the
/// page looks at it before the next one fails.
pub struct Held<T: Send + Sync + 'static> {
    value: RwSignal<Option<T>>,
    /// How many reads have begun.
    begun: StoredValue<u64>,
    /// The place of the read that `value` is from.
    taken: StoredValue<u64>,
}

// Handles alone, whatever `T` is.
impl<T: Send + Sync + 'static> Clone for Held<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Send + Sync + 'static> Copy for Held<T> {}

impl<T: Clone + PartialEq + Send + Sync + 'static> Held<T> {
    #[must_use]
    pub fn new() -> Self {
        Self {
            value: RwSignal::new(None),
            begun: StoredValue::new(0),
            taken: StoredValue::new(0),
        }
    }

    /// Begin a read. Returns its place among them.
    #[must_use]
    pub fn begin(self) -> u64 {
        self.begun
            .try_update_value(|begun| {
                *begun += 1;
                *begun
            })
            .unwrap_or_default()
    }

    /// The read at `place` came in with `read`, or failed. One that comes in
    /// after a later read is old news.
    pub fn finish(self, place: u64, read: Option<T>) {
        if read.is_some()
            && self
                .taken
                .try_get_value()
                .is_some_and(|taken| taken < place)
        {
            self.taken.set_value(place);
            self.value.set(read);
        }
    }

    /// What it holds. `None` until the first read that succeeds.
    #[must_use]
    pub fn get(self) -> Memo<Option<T>> {
        Memo::new(move |_| self.value.get())
    }
}

impl<T: Clone + PartialEq + Send + Sync + 'static> Default for Held<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// A switch on its way. It ends when the page has read the scene it left,
/// not when the daemon answers: until then every row still shows the zones
/// as they were, and a second press would act on those.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switching {
    pub token: String,
    /// The read of the live scene that shows it, once the daemon has
    /// answered.
    pub shown_by: Option<u64>,
}

impl Switching {
    /// Whether it is still on its way when `read` is the newest read of the
    /// live scene to finish. A read that failed counts: there is nothing
    /// more to wait for.
    #[must_use]
    pub fn waits(&self, read: Option<u64>) -> bool {
        self.shown_by
            .is_none_or(|shown_by| read.is_none_or(|read| read < shown_by))
    }
}

/// Whether a saved scene that covers no zone of this rig has nothing else to
/// show: `document` is the scene as stored, and it stores no screen.
#[must_use]
pub fn stores_no_screen(document: &api::SceneDocument) -> bool {
    !document
        .zones
        .iter()
        .any(|zone| zone.role == ZoneRole::Display)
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

    /// Read the live scene again. Returns the read that will show it as it
    /// is from now on.
    fn refresh(self) -> u64 {
        self.requested
            .try_update(|generation| {
                *generation = generation.wrapping_add(1);
                *generation
            })
            .unwrap_or_default()
    }

    /// The newest read to have finished, well or not.
    fn finished(self) -> Option<u64> {
        self.resource
            .with(|read| read.as_ref().map(|(_, generation, _)| *generation))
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
    let held_scene = Held::new();
    let active_scene_resource = api::daemon_resource(move || {
        let connection = connection_generation.get_untracked();
        let generation = requested.get();
        let place = held_scene.begin();
        async move {
            let read = api::fetch_active_scene().await;
            held_scene.finish(place, read.as_ref().ok().cloned());
            (connection, generation, read)
        }
    });
    let active_read = ActiveSceneRead {
        resource: active_scene_resource,
        requested,
    };
    provide_context(active_read);
    let held_scenes = Held::new();
    let scenes_resource = api::daemon_resource(move || {
        let place = held_scenes.begin();
        async move { held_scenes.finish(place, api::list_scenes().await.ok()) }
    });

    // Memo (not derive) so refetches that return identical state don't
    // wake every zone-aware surface in the app.
    let active_scene = held_scene.get();
    let scene_resolved = Memo::new(move |_| {
        let generation = connection_generation.get();
        active_scene_resource.with(|read| {
            read.as_ref().is_some_and(|(read_generation, _, scene)| {
                scene_read_settles(*read_generation, scene.is_ok(), generation)
            })
        })
    });
    let library = held_scenes.get();
    let scenes = Memo::new(move |_| library.get().unwrap_or_default());
    // The list says which zones a scene covers and not whether it stores a
    // screen, so one that covers none is read whole. One that can't be read
    // stays on offer, and the daemon has the last word.
    let empty_resource = api::daemon_resource(move || {
        // Every read of the list, since a scene can gain a screen and read
        // the same there.
        scenes_resource.track();
        let bare: Vec<String> = scenes.with(|scenes| {
            scenes
                .iter()
                .filter(|scene| scene.covers.is_empty())
                .map(|scene| scene.id.clone())
                .collect()
        });
        async move {
            let mut empty = HashSet::new();
            for id in bare {
                if api::fetch_stored_scene(&id)
                    .await
                    .is_ok_and(|document| stores_no_screen(&document))
                {
                    empty.insert(id);
                }
            }
            empty
        }
    });
    let empty = Memo::new(move |_| empty_resource.get().unwrap_or_default());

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

    let refresh_active = Callback::new(move |()| {
        active_read.refresh();
    });
    let refresh_all = Callback::new(move |()| {
        active_read.refresh();
        scenes_resource.refetch();
    });

    let on_its_way = RwSignal::new(None::<Switching>);
    let switching = Memo::new(move |_| {
        let read = active_read.finished();
        on_its_way.with(|switching| {
            switching
                .as_ref()
                .filter(|switching| switching.waits(read))
                .map(|switching| switching.token.clone())
        })
    });
    let switch = Callback::new(move |switch: api::SceneSwitch| {
        if switching.get_untracked().is_some() {
            return;
        }
        let token = switch.scene_token().to_owned();
        on_its_way.set(Some(Switching {
            token: token.clone(),
            shown_by: None,
        }));
        leptos::task::spawn_local(async move {
            match api::switch_scene(&switch).await {
                Ok(()) => {
                    let shown_by = Some(active_read.refresh());
                    on_its_way.set(Some(Switching { token, shown_by }));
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
                    on_its_way.set(None);
                    toasts::toast_error(&format!("{failed}: {error}"));
                }
            }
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
        empty,
        active: active_scene,
        switching,
        refresh: refresh_all,
        switch,
    };
    provide_context(zones_ctx);
    provide_context(scenes_ctx);
    (zones_ctx, scenes_ctx)
}
