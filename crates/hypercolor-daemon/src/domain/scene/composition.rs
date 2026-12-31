//! A look is a recipe for an ordinary saved scene. Build it off the live
//! stack so even a failure on the last zone leaves playback untouched.

use std::collections::{BTreeMap, HashMap, HashSet};

use hypercolor_color::Rgb;
use hypercolor_core::scene::replace_unscoped_layers;
use hypercolor_types::api::scene::SceneFence;
use hypercolor_types::api::scenes::{
    ComposeSceneRequest, ComposeZone, ComposedScene, ComposedZone,
};
use hypercolor_types::layer::{SceneLayer, SceneLayerId};
use hypercolor_types::scene::{SceneMutationMode, Zone};

use super::{SceneLibraryContext, SnapshotScene, color_layer, snapshot_candidate};
use crate::domain::DomainError;
use crate::domain::scene_tree::{check_scene_fence, zone_resource};
use crate::domain::zone_selector::{ZoneMatch, select_zone};
use crate::output_power::brightness_percent;

pub(crate) async fn compose_scene(
    ctx: &SceneLibraryContext,
    request: ComposeSceneRequest,
) -> Result<ComposedScene, DomainError> {
    let name = request.name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("default") {
        return Err(DomainError::validation_field(
            "name",
            "choose a name other than Default",
        ));
    }
    let fence = match (request.run_epoch, request.revision) {
        (Some(epoch), Some(revision)) => Some(SceneFence::new(epoch, revision)),
        (None, None) => None,
        _ => {
            return Err(DomainError::validation(
                "run_epoch and revision go together",
            ));
        }
    };
    let _admission = ctx.effects.admit_current().await;
    let _layout = ctx.layout.acquire_update_guard().await;
    let mut mutation = ctx.scene.begin_mutation().await;
    check_scene_fence(&mutation, fence.as_ref())?;
    if mutation
        .scenes()
        .list()
        .iter()
        .any(|scene| scene.name.trim().eq_ignore_ascii_case(name))
    {
        return Err(DomainError::conflict(format!(
            "A scene named '{name}' already exists"
        )));
    }
    let active = mutation
        .scenes()
        .active_scene()
        .ok_or_else(|| DomainError::conflict("no active scene"))?;
    let zones: Vec<_> = active
        .zones
        .iter()
        .map(|zone| zone_resource(zone, None))
        .collect();
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for item in &request.zones {
        let zone = select_zone(&item.zone, &zones, ZoneMatch::Exact)
            .map_err(|error| DomainError::validation_field("zones", error.to_string()))?;
        if !seen.insert(zone.id) {
            return Err(DomainError::validation_field(
                "zones",
                format!("Zone '{}' named twice", zone.name),
            ));
        }
        ids.push(zone.id);
    }

    let mut scene = snapshot_candidate(
        ctx,
        &mutation,
        SnapshotScene {
            name: name.to_owned(),
            description: None,
            zones: Some(ids.clone()),
        },
        super::SnapshotScope::Lighting,
    )?;
    scene.mutation_mode = request.mutation_mode.unwrap_or(SceneMutationMode::Snapshot);
    let mut plan = ComposedScene {
        name: name.to_owned(),
        preview: request.preview,
        revision: mutation.base_revision(),
        run_epoch: mutation.run_epoch().to_owned(),
        scene_id: None,
        zones: Vec::new(),
    };
    for (id, item) in ids.into_iter().zip(request.zones) {
        let zone = scene
            .zones
            .iter_mut()
            .find(|z| z.id == id)
            .ok_or_else(|| DomainError::conflict("zone is no longer in the scene"))?;
        plan.zones
            .push(prepare_zone(ctx, zone, item, &request.palette).await?);
    }

    let id = scene.id;
    mutation.create_scene(scene)?;
    if !request.preview {
        let commit = ctx.scene.commit(mutation).await?;
        plan.revision = commit.revision();
        plan.scene_id = Some(id.to_string());
    }
    Ok(plan)
}

async fn prepare_zone(
    ctx: &SceneLibraryContext,
    zone: &mut Zone,
    item: ComposeZone,
    palette: &BTreeMap<String, String>,
) -> Result<ComposedZone, DomainError> {
    if [
        item.color.is_some(),
        item.role.is_some(),
        item.effect.is_some(),
    ]
    .into_iter()
    .filter(|v| *v)
    .count()
        > 1
    {
        return Err(DomainError::validation_field(
            "zones",
            "choose only one role, color or effect per zone",
        ));
    }
    if let Some(level) = item.brightness {
        if level > 100 {
            return Err(DomainError::validation_field(
                "brightness",
                "expected 0 to 100",
            ));
        }
        zone.brightness = f32::from(level) / 100.0;
    }
    if let Some(enabled) = item.enabled {
        zone.enabled = enabled;
    }
    let color = match &item.role {
        Some(role) => Some(palette.get(role).ok_or_else(|| {
            DomainError::validation_field("role", format!("No palette entry for '{role}'"))
        })?),
        None => item.color.as_ref(),
    };
    let mut resolved = ComposedZone {
        id: zone.id.to_string(),
        name: zone.name.clone(),
        member_count: zone.layout.zones.len(),
        brightness: brightness_percent(zone.brightness),
        enabled: zone.enabled,
        effect: None,
        color: None,
    };
    if let Some(value) = color {
        let rgb = Rgb::from_hex(value)
            .map_err(|_| DomainError::validation_field("color", "expected an RGB hex color"))?;
        replace_unscoped_layers(zone, color_layer(rgb));
        resolved.color = Some(rgb.to_hex());
    } else if let Some(query) = item.effect {
        let (id, name) = ctx.effects.lighting_effect(&query).await?;
        let layer = SceneLayer::from_effect(
            SceneLayerId::new(),
            id,
            HashMap::new(),
            HashMap::new(),
            None,
        );
        replace_unscoped_layers(zone, layer);
        resolved.effect = Some(name);
    }
    Ok(resolved)
}
