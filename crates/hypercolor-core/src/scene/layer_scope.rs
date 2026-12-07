//! How a layer's output scope behaves as stacks and memberships change.
//!
//! A scoped layer names outputs of its own zone. These rules keep that
//! true without ever widening a scope: a request may only introduce ids
//! the zone holds, a layer follows its outputs when they move to another
//! zone together, and the stack-wide gestures (apply, clear) leave the
//! layers they are not about alone.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use hypercolor_types::api::scene::{LayerMove, LayerSlot};
use hypercolor_types::effect::EffectId;
use hypercolor_types::layer::{LayerScope, SceneLayer, SceneLayerId};
use hypercolor_types::scene::{Scene, Zone, ZoneId, ZoneRecord};
use hypercolor_types::spatial::Output;

use super::LayerMutationError;
use crate::spatial::is_display_zone;

/// One output a membership edit moves from one zone of a scene to another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputMove {
    /// The output's id in both zones' layouts.
    pub output_id: String,
    /// The zone that holds the output before the edit.
    pub from: ZoneId,
    /// The zone that holds it afterwards.
    pub to: ZoneId,
}

/// Refuse a scope that introduces an id the zone does not hold.
///
/// `carried` is the scope of the layer being replaced, whose ids may be
/// dormant and are not re-checked. A new layer carries nothing.
///
/// # Errors
///
/// [`LayerMutationError::ScopeOutputMissing`] naming the first such id.
pub fn check_introduced_scope(
    zone: &Zone,
    layer: &SceneLayer,
    carried: Option<&LayerScope>,
) -> Result<(), LayerMutationError> {
    let Some(scope) = &layer.scope else {
        return Ok(());
    };
    let missing = scope.outputs.iter().find(|id| {
        !carried.is_some_and(|carried| carried.contains(id))
            && !zone.layout.zones.iter().any(|output| output.id == **id)
    });
    match missing {
        Some(output) => Err(LayerMutationError::ScopeOutputMissing {
            layer_id: layer.id,
            output: output.clone(),
        }),
        None => Ok(()),
    }
}

/// Replace a zone's whole-zone layers with `base`, keeping every scoped
/// layer above it in its existing order, dormant ones included.
pub(super) fn replace_unscoped_layers(zone: &mut Zone, base: SceneLayer) {
    let mut layers = Vec::with_capacity(zone.layers.len() + 1);
    layers.push(base);
    layers.extend(zone.layers.drain(..).filter(|layer| layer.scope.is_some()));
    zone.layers = layers;
}

/// Remove a zone's lighting: every layer goes except those
/// [`is_screen_only`] proves are faces and those in `waiting`, which the
/// scene manager knows are faces whose screen has not been stored yet.
/// Returns whether any layer was removed.
pub(super) fn clear_lighting_layers(zone: &mut Zone, waiting: &[SceneLayerId]) -> bool {
    let before = zone.layers.len();
    let Zone { layers, layout, .. } = zone;
    layers.retain(|layer| is_screen_only(&layout.zones, layer) || waiting.contains(&layer.id));
    zone.layers.len() != before
}

/// Whether every id in a layer's scope is a live output of the zone and a
/// screen. Anything else is lighting.
///
/// The zone's own layout says which outputs are screens, so an id that
/// names no current output cannot be shown to be one. A layer scoped to a
/// screen and a strip is lighting whether or not the strip is still in the
/// zone, or re-adding the strip would light it after a stop. The cost is
/// accepted: a face whose screen has left the zone is removed by a clear.
fn is_screen_only(outputs: &[Output], layer: &SceneLayer) -> bool {
    let Some(scope) = &layer.scope else {
        return false;
    };
    !scope.outputs.is_empty()
        && scope.outputs.iter().all(|id| {
            outputs
                .iter()
                .any(|output| output.id == *id && is_display_zone(output))
        })
}

/// The effect a stop gesture ends in this zone: the zone's effect, by the
/// one rule every reader shares ([`Zone::effect_layer`]).
///
/// It differs from that rule in one case. A zone with no whole-zone effect
/// can still hold an overlay scoped to LED outputs, and a clear removes
/// it, so the stop names that overlay's effect: something did stop. A
/// face that survives the clear is not stopped, so it is never the answer.
#[must_use]
pub fn first_lighting_effect(zone: &Zone) -> Option<EffectId> {
    zone.effect_layer()
        .or_else(|| {
            zone.layers.iter().find(|layer| {
                layer.effect_id().is_some() && !is_screen_only(&zone.layout.zones, layer)
            })
        })
        .and_then(SceneLayer::effect_id)
}

/// The zone's effect layer, whose input bindings carry over when the same
/// effect is applied again. The same rule as [`Zone::effect_layer`], so
/// the effect a status names is the one whose bindings an apply keeps.
pub(super) fn base_effect_layer(zone: &Zone) -> Option<&SceneLayer> {
    zone.effect_layer()
}

/// What happens to one scoped layer when outputs leave its zone.
enum Carry {
    /// Every live output went to one zone, and the layer goes with them.
    Move(ZoneId),
    /// Some live outputs stayed; the ones that left drop out of the scope.
    Narrow(LayerScope),
}

/// Decide which scoped layers follow a set of outputs between zones.
///
/// Call this before the membership edit is applied: which of a scope's
/// ids are live is read from the zones as they stand. Each layer of a
/// zone that loses outputs is handled against everything the edit moves
/// out of that zone:
///
/// - No scope, or no scope id among the moved outputs: unchanged.
/// - Every live scope id moves to the same zone: the layer moves to the
///   top of that zone's stack, keeping its id, its order among the layers
///   moved with it, and its scope.
/// - Some live ids move and some stay: the layer stays and the moved ids
///   leave its scope.
/// - Every live id moves but to different zones: the layer stays with its
///   scope intact and goes dormant, because no one zone holds what it
///   named and dropping every id would leave an empty scope.
///
/// A layer whose id the destination already uses also stays, and so does
/// the second of two layers that share an id and would land in the same
/// zone. Layer ids are unique within a zone, not across a scene, and a
/// carry never overwrites a layer or drops one.
#[must_use]
pub fn plan_layer_carry(scene: &Scene, moves: &[OutputMove]) -> Vec<LayerMove> {
    let mut carries: Vec<(ZoneId, SceneLayerId, Carry)> = Vec::new();
    for zone in &scene.zones {
        let leaving: HashMap<&str, ZoneId> = moves
            .iter()
            .filter(|moved| moved.from == zone.id && moved.to != zone.id)
            .filter(|moved| scene.zones.iter().any(|target| target.id == moved.to))
            .filter(|moved| {
                zone.layout
                    .zones
                    .iter()
                    .any(|output| output.id == moved.output_id)
            })
            .map(|moved| (moved.output_id.as_str(), moved.to))
            .collect();
        if leaving.is_empty() {
            continue;
        }
        for layer in &zone.layers {
            let Some(scope) = &layer.scope else {
                continue;
            };
            let Some(carry) = carry_for(scene, zone, layer.id, scope, &leaving) else {
                continue;
            };
            let lands_on_a_twin = carries.iter().any(|(_, carried, prior)| {
                *carried == layer.id
                    && matches!(
                        (prior, &carry),
                        (Carry::Move(taken), Carry::Move(wanted)) if taken == wanted
                    )
            });
            if !lands_on_a_twin {
                carries.push((zone.id, layer.id, carry));
            }
        }
    }
    if carries.is_empty() {
        return Vec::new();
    }

    // Lay out every stack as the edit leaves it, so each record can name
    // the index its layer ends at.
    let moved_out: HashSet<(ZoneId, SceneLayerId)> = carries
        .iter()
        .filter(|(_, _, carry)| matches!(carry, Carry::Move(_)))
        .map(|(zone_id, layer_id, _)| (*zone_id, *layer_id))
        .collect();
    let mut final_stacks: HashMap<ZoneId, Vec<SceneLayerId>> = scene
        .zones
        .iter()
        .map(|zone| {
            let stack = zone
                .layers
                .iter()
                .map(|layer| layer.id)
                .filter(|layer_id| !moved_out.contains(&(zone.id, *layer_id)))
                .collect();
            (zone.id, stack)
        })
        .collect();
    for (_, layer_id, carry) in &carries {
        if let Carry::Move(destination) = carry
            && let Some(stack) = final_stacks.get_mut(destination)
        {
            stack.push(*layer_id);
        }
    }

    carries
        .into_iter()
        .filter_map(|(source, layer_id, carry)| {
            let zone = scene.zones.iter().find(|zone| zone.id == source)?;
            let from_index = zone.layers.iter().position(|layer| layer.id == layer_id)?;
            let scope_before = zone.layers[from_index].scope.clone()?;
            let (destination, scope_after) = match carry {
                Carry::Move(destination) => (destination, scope_before.clone()),
                Carry::Narrow(scope_after) => (source, scope_after),
            };
            let to_index = final_stacks
                .get(&destination)?
                .iter()
                .position(|id| *id == layer_id)?;
            Some(LayerMove {
                layer_id,
                from: LayerSlot {
                    zone_id: source,
                    index: from_index,
                },
                to: LayerSlot {
                    zone_id: destination,
                    index: to_index,
                },
                scope_before,
                scope_after,
            })
        })
        .collect()
}

fn carry_for(
    scene: &Scene,
    zone: &Zone,
    layer_id: SceneLayerId,
    scope: &LayerScope,
    leaving: &HashMap<&str, ZoneId>,
) -> Option<Carry> {
    if !scope
        .outputs
        .iter()
        .any(|id| leaving.contains_key(id.as_str()))
    {
        return None;
    }
    let live = zone
        .scoped_outputs(scope)
        .map(|output| output.id.as_str())
        .collect::<Vec<_>>();
    let destinations = live
        .iter()
        .map(|id| leaving.get(id).copied())
        .collect::<Option<HashSet<ZoneId>>>();
    match destinations {
        // Every live id leaves.
        Some(destinations) => {
            let mut destinations = destinations.into_iter();
            let destination = destinations.next()?;
            if destinations.next().is_some() {
                return None;
            }
            let taken = scene
                .zones
                .iter()
                .find(|target| target.id == destination)
                .is_some_and(|target| target.layers.iter().any(|layer| layer.id == layer_id));
            (!taken).then_some(Carry::Move(destination))
        }
        // At least one live id stays.
        None => Some(Carry::Narrow(LayerScope {
            outputs: scope
                .outputs
                .iter()
                .filter(|id| !leaving.contains_key(id.as_str()))
                .cloned()
                .collect(),
        })),
    }
}

/// Check a caller-supplied set of layer moves against the scene as it
/// stands, with the membership half of the edit already applied.
///
/// Each move must find its layer at the stated slot with the stated
/// scope, must not introduce a scope id its destination does not hold,
/// and must leave every stack addressable at the indices it names.
pub(super) fn validate_layer_moves(
    scene: &Scene,
    moves: &[LayerMove],
) -> Result<(), LayerMutationError> {
    let zone = |zone_id: ZoneId| {
        scene
            .zones
            .iter()
            .find(|zone| zone.id == zone_id)
            .ok_or(LayerMutationError::ZoneMissing)
    };
    // A layer id is unique within a zone, not across a scene, so a move is
    // identified by its source zone and id, and two moves may not land the
    // same id in one zone.
    let mut moving = HashSet::new();
    let mut landing = HashSet::new();
    for moved in moves {
        let layer_id = moved.layer_id;
        if !moving.insert((moved.from.zone_id, layer_id))
            || !landing.insert((moved.to.zone_id, layer_id))
        {
            return Err(LayerMutationError::DuplicateLayer { layer_id });
        }
        let source = zone(moved.from.zone_id)?;
        let destination = zone(moved.to.zone_id)?;
        let layer = source
            .layers
            .get(moved.from.index)
            .filter(|layer| layer.id == layer_id)
            .filter(|layer| layer.scope.as_ref() == Some(&moved.scope_before))
            .ok_or(LayerMutationError::LayerMoveStale { layer_id })?;

        if source.id != destination.id
            && destination
                .layers
                .iter()
                .any(|resident| resident.id == layer_id)
        {
            return Err(LayerMutationError::DuplicateLayer { layer_id });
        }

        let mut carried = layer.clone();
        carried.scope = Some(moved.scope_after.clone());
        carried
            .validate()
            .map_err(|errors| LayerMutationError::InvalidLayer { errors })?;
        check_introduced_scope(destination, &carried, Some(&moved.scope_before))?;
    }

    for target in &scene.zones {
        let arriving = moves
            .iter()
            .filter(|moved| moved.to.zone_id == target.id)
            .collect::<Vec<_>>();
        if arriving.is_empty() {
            continue;
        }
        let leaving = moves
            .iter()
            .filter(|moved| moved.from.zone_id == target.id)
            .count();
        let staying = target.layers.len() - leaving;
        let len = staying + arriving.len();
        let mut indices = HashSet::new();
        for moved in arriving {
            if moved.to.index >= len || !indices.insert(moved.to.index) {
                return Err(LayerMutationError::InvalidIndex {
                    index: moved.to.index,
                    len,
                });
            }
        }
    }
    Ok(())
}

/// Refuse a layer move that the outputs an edit moves do not account for.
///
/// Membership is the rig's, so an edit of it lands under a locked scene, and
/// the layers that go along with it are all it may change there. A move that
/// stays in its zone may drop the ids of outputs that leave the zone and add
/// the ids of outputs that arrive in it. A move to another zone follows an
/// output it names and keeps its scope, as a plan never changes both. The
/// layers that stay in a zone stay in order.
///
/// # Errors
///
/// [`LayerMutationError::LayerMoveUnrelated`] naming the first such layer.
pub(super) fn check_related(
    scene: &Scene,
    moves: &[LayerMove],
    outputs: &[OutputMove],
) -> Result<(), LayerMutationError> {
    for moved in moves {
        let (from, to) = (moved.from.zone_id, moved.to.zone_id);
        let goes = |id: &String, wanted: &dyn Fn(&OutputMove) -> bool| {
            outputs
                .iter()
                .any(|output| output.output_id == *id && output.from != output.to && wanted(output))
        };
        let (before, after) = (&moved.scope_before, &moved.scope_after);
        let mut dropped = before.outputs.iter().filter(|id| !after.contains(id));
        let mut added = after.outputs.iter().filter(|id| !before.contains(id));
        let related = if from == to {
            before != after
                && dropped.all(|id| goes(id, &|output| output.from == from))
                && added.all(|id| goes(id, &|output| output.to == to))
        } else {
            before == after
                && before
                    .outputs
                    .iter()
                    .any(|id| goes(id, &|output| output.from == from && output.to == to))
        };
        if !related {
            return Err(LayerMutationError::LayerMoveUnrelated {
                layer_id: moved.layer_id,
            });
        }
    }

    let mut moved_scene = scene.clone();
    execute_layer_moves(&mut moved_scene, moves);
    for (before, after) in scene.zones.iter().zip(&moved_scene.zones) {
        let stays = |id: SceneLayerId| {
            !moves.iter().any(|moved| {
                moved.layer_id == id
                    && moved.from.zone_id != moved.to.zone_id
                    && [moved.from.zone_id, moved.to.zone_id].contains(&before.id)
            })
        };
        let staying = |zone: &Zone| {
            zone.layers
                .iter()
                .map(|layer| layer.id)
                .filter(|id| stays(*id))
                .collect::<Vec<_>>()
        };
        if let Some((_, layer_id)) = staying(before)
            .into_iter()
            .zip(staying(after))
            .find(|(was, now)| was != now)
        {
            return Err(LayerMutationError::LayerMoveUnrelated { layer_id });
        }
    }
    Ok(())
}

/// Carry out layer moves that are known to fit the scene: a plan from
/// [`plan_layer_carry`], or a set [`validate_layer_moves`] accepted.
///
/// Every moved layer leaves its stack first, then each lands at its final
/// index in ascending order, so an index always names a position in the
/// finished stack.
pub(super) fn execute_layer_moves(scene: &mut Scene, moves: &[LayerMove]) {
    let mut lifted: HashMap<(ZoneId, SceneLayerId), SceneLayer> = HashMap::new();
    let mut touched = Vec::new();
    for moved in moves {
        let Some(zone) = scene
            .zones
            .iter_mut()
            .find(|zone| zone.id == moved.from.zone_id)
        else {
            continue;
        };
        if let Some(index) = zone
            .layers
            .iter()
            .position(|layer| layer.id == moved.layer_id)
        {
            lifted.insert((zone.id, moved.layer_id), zone.layers.remove(index));
            if !touched.contains(&zone.id) {
                touched.push(zone.id);
            }
        }
    }

    let mut landing = moves.iter().collect::<Vec<_>>();
    landing.sort_by_key(|moved| moved.to.index);
    for moved in landing {
        let Some(mut layer) = lifted.remove(&(moved.from.zone_id, moved.layer_id)) else {
            continue;
        };
        let Some(zone) = scene
            .zones
            .iter_mut()
            .find(|zone| zone.id == moved.to.zone_id)
        else {
            continue;
        };
        layer.scope = Some(moved.scope_after.normalized());
        let index = moved.to.index.min(zone.layers.len());
        zone.layers.insert(index, layer);
        if !touched.contains(&zone.id) {
            touched.push(zone.id);
        }
    }

    for zone in &mut scene.zones {
        if touched.contains(&zone.id) {
            zone.layers_version = zone.layers_version.saturating_add(1);
        }
    }
}

/// How many places a scene's layers can be put back to. An undo history is
/// shorter.
const REMEMBERED_STACKS: usize = 100;

/// The stacks one scene has had while outputs moved between zones and nobody
/// edited the scene.
///
/// Moving an output moves the layers that name it in every scene, and the
/// rule that decides how is not reversible: a layer lands on top, and a face
/// two screens share becomes two. A receipt reverses it for the layers on
/// show and knows nothing of the rest. So the stacks are kept here with the
/// zones that held the outputs they name, and an edit that puts those outputs
/// back puts the stacks back.
#[derive(Debug, Clone)]
pub(super) struct StackHistory {
    states: Vec<Arc<StackState>>,
    /// The one the scene has now.
    current: usize,
}

#[derive(Debug, PartialEq)]
struct StackState {
    stacks: Vec<(ZoneId, Vec<SceneLayer>)>,
    /// Every output a scope names, with the zone that held it.
    holders: BTreeMap<String, Option<ZoneId>>,
}

impl StackState {
    fn of(scene: &Scene, rig: &[ZoneRecord]) -> Self {
        let zones = || scene.zones.iter().filter(|zone| zone.is_led_zone());
        Self {
            stacks: zones().map(|zone| (zone.id, zone.layers.clone())).collect(),
            holders: zones()
                .flat_map(|zone| &zone.layers)
                .filter_map(|layer| layer.scope.as_ref())
                .flat_map(|scope| &scope.outputs)
                .map(|id| (id.clone(), holder(rig, id)))
                .collect(),
        }
    }

    fn fits(&self, rig: &[ZoneRecord]) -> bool {
        self.holders
            .iter()
            .all(|(id, zone)| holder(rig, id) == *zone)
    }
}

fn holder(rig: &[ZoneRecord], output_id: &str) -> Option<ZoneId> {
    rig.iter()
        .find(|zone| zone.layout.zones.iter().any(|held| held.id == output_id))
        .map(|zone| zone.id)
}

impl StackHistory {
    /// Take up a scene that outputs are about to move in, going on from what
    /// is remembered when the scene still has it, or else starting over.
    pub(super) fn resume(known: Option<Self>, scene: &Scene, rig: &[ZoneRecord]) -> Self {
        let now = StackState::of(scene, rig);
        known
            .filter(|known| *known.states[known.current] == now)
            .unwrap_or_else(|| Self {
                states: vec![Arc::new(now)],
                current: 0,
            })
    }

    /// Once the outputs have moved: put back the stacks the scene had when
    /// they were where they are now, or remember the ones it has. Without
    /// `recall` the scene keeps what the edit gave it either way.
    pub(super) fn settle(&mut self, scene: &mut Scene, rig: &[ZoneRecord], recall: bool) {
        let known = self.states.iter().position(|state| state.fits(rig));
        if let Some(known) = known {
            self.current = known;
            if !recall {
                self.states[known] = Arc::new(StackState::of(scene, rig));
                return;
            }
            for (zone_id, layers) in &self.states[known].stacks {
                if let Some(zone) = scene.zones.iter_mut().find(|zone| zone.id == *zone_id)
                    && zone.layers != *layers
                {
                    zone.layers.clone_from(layers);
                    zone.layers_version = zone.layers_version.saturating_add(1);
                }
            }
            return;
        }
        if self.states.len() == REMEMBERED_STACKS {
            self.states.remove(0);
        }
        self.states.push(Arc::new(StackState::of(scene, rig)));
        self.current = self.states.len() - 1;
    }
}
