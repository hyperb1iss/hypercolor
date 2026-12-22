//! `hyper effects` -- effect browsing, activation, and control.

use anyhow::Result;
use clap::{Args, Subcommand};
use std::collections::BTreeMap;

use hypercolor_types::api::effects::{
    EffectDetailResponse, EffectListResponse, EffectSourceKind, RescanResponse,
};
use hypercolor_types::api::output::{OutputPatchRequest, OutputPowerMode, OutputResource};
use hypercolor_types::api::scene::{
    ApplyEffectRequest, ApplyEffectResponse, ClearSceneRequest, PatchControlsRequest,
    ReplaceLayerRequest, SceneDocument, ZoneResource,
};
use hypercolor_types::control::ControlValue;
use hypercolor_types::effect::{ControlDefinition, EffectCategory};
use hypercolor_types::layer::{LayerSource, SceneLayer, zone_effect_layer};
use hypercolor_types::scene::{ZoneId, ZoneRole};

use super::effect_authoring::{self, EffectCaptureArgs, EffectConsoleArgs, EffectInstallArgs};
use super::zones::find_zone;
use crate::client::DaemonClient;
use crate::output::{OutputContext, OutputFormat, urlencoded};

/// Effect browsing and control.
#[derive(Debug, Args)]
pub struct EffectsArgs {
    #[command(subcommand)]
    pub command: EffectCommand,
}

/// Effect subcommands.
#[derive(Debug, Subcommand)]
pub enum EffectCommand {
    /// List available lighting effects.
    List(EffectListArgs),
    /// Activate a lighting effect by name.
    Activate(EffectActivateArgs),
    /// Stop the running effects: every zone's, or one zone's with --zone.
    Stop(EffectStopArgs),
    /// Pause all output without discarding the active effect state.
    Pause,
    /// Resume output from the preserved effect state.
    Resume,
    /// Show detailed information about an effect.
    Info(EffectInfoArgs),
    /// Patch controls on the currently running effect (without re-applying).
    Patch(EffectPatchArgs),
    /// Reset controls on the currently running effect to defaults.
    Reset(EffectResetArgs),
    /// Rescan the effect library for new or changed effects.
    Rescan,
    /// Save the composed canvas as an image, to see what is rendering.
    Capture(EffectCaptureArgs),
    /// Show console output and script errors from HTML effects.
    Console(EffectConsoleArgs),
    /// Install or update an HTML effect file.
    Install(EffectInstallArgs),
}

/// Arguments for `effects list`.
#[derive(Debug, Args)]
pub struct EffectListArgs {
    /// Filter by rendering source (native, html, shader).
    #[arg(long)]
    pub source: Option<EffectSourceKind>,

    /// Filter to audio-reactive effects only.
    #[arg(long)]
    pub audio: bool,

    /// Search effects by name, description, author, or tag.
    #[arg(long)]
    pub search: Option<String>,

    /// Filter by category.
    #[arg(long)]
    pub category: Option<EffectCategory>,
}

/// Arguments for `effects activate`.
#[derive(Debug, Args)]
pub struct EffectActivateArgs {
    /// Effect name or ID. Case, spaces, and punctuation in a name are ignored.
    pub effect: String,

    /// Set arbitrary control parameters (repeatable, format: key=value).
    #[arg(long, short, value_parser = parse_key_value)]
    pub param: Vec<(String, String)>,

    /// Shorthand for `--param speed=N`, in the effect's own range.
    #[arg(long)]
    pub speed: Option<u32>,

    /// Shorthand for `--param intensity=N`, in the effect's own range.
    #[arg(long)]
    pub intensity: Option<u32>,

    /// Load the effect into this zone (name or ID) instead of the primary zone.
    #[arg(long)]
    pub zone: Option<String>,
}

/// Arguments for `effects stop`.
#[derive(Debug, Args)]
pub struct EffectStopArgs {
    /// Clear only this zone (name or ID) instead of every zone.
    #[arg(long)]
    pub zone: Option<String>,
}

/// Arguments for `effects reset`.
#[derive(Debug, Args)]
pub struct EffectResetArgs {
    /// Reset the effect in this zone (name or ID) instead of the primary zone.
    #[arg(long)]
    pub zone: Option<String>,
}

/// Arguments for `effects info`.
#[derive(Debug, Args)]
pub struct EffectInfoArgs {
    /// Effect name or ID.
    pub effect: String,
}

/// Arguments for `effects patch`.
#[derive(Debug, Args)]
pub struct EffectPatchArgs {
    /// Control parameters to update (repeatable, format: key=value).
    #[arg(long, short, value_parser = parse_key_value, required = true)]
    pub param: Vec<(String, String)>,

    /// Patch the effect in this zone (name or ID) instead of the primary zone.
    #[arg(long)]
    pub zone: Option<String>,
}

/// Parse a `key=value` string.
fn parse_key_value(s: &str) -> Result<(String, String), String> {
    let pos = s
        .find('=')
        .ok_or_else(|| format!("invalid KEY=VALUE: no '=' found in '{s}'"))?;
    Ok((s[..pos].to_string(), s[pos + 1..].to_string()))
}

fn parse_control_value(raw: &str) -> serde_json::Value {
    serde_json::from_str(raw).unwrap_or_else(|_| serde_json::Value::String(raw.to_owned()))
}

/// Execute the `effects` subcommand tree.
///
/// # Errors
///
/// Returns an error if the daemon is unreachable or the requested effect
/// is not found.
pub async fn execute(args: &EffectsArgs, client: &DaemonClient, ctx: &OutputContext) -> Result<()> {
    match &args.command {
        EffectCommand::List(list_args) => execute_list(list_args, client, ctx).await,
        EffectCommand::Activate(activate_args) => {
            execute_activate(activate_args, client, ctx).await
        }
        EffectCommand::Stop(stop_args) => execute_stop(stop_args, client, ctx).await,
        EffectCommand::Pause => execute_output_power(client, ctx, OutputPowerMode::Paused).await,
        EffectCommand::Resume => execute_output_power(client, ctx, OutputPowerMode::Running).await,
        EffectCommand::Info(info_args) => execute_info(info_args, client, ctx).await,
        EffectCommand::Patch(patch_args) => execute_patch(patch_args, client, ctx).await,
        EffectCommand::Reset(reset_args) => execute_reset(reset_args, client, ctx).await,
        EffectCommand::Rescan => execute_rescan(client, ctx).await,
        EffectCommand::Capture(capture_args) => {
            effect_authoring::execute_capture(capture_args, client, ctx).await
        }
        EffectCommand::Console(console_args) => {
            effect_authoring::execute_console(console_args, client, ctx).await
        }
        EffectCommand::Install(install_args) => {
            effect_authoring::execute_install(install_args, client, ctx).await
        }
    }
}

async fn execute_list(
    args: &EffectListArgs,
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    let mut path = "/effects".to_string();
    let mut query_parts = Vec::new();

    if let Some(source) = &args.source {
        query_parts.push(format!("source={}", urlencoded(source.as_str())));
    }
    if args.audio {
        query_parts.push("audio_reactive=true".to_string());
    }
    if let Some(search) = &args.search {
        query_parts.push(format!("q={}", urlencoded(search)));
    }
    if let Some(category) = &args.category {
        query_parts.push(format!("category={}", urlencoded(category.as_str())));
    }
    if !query_parts.is_empty() {
        path = format!("{path}?{}", query_parts.join("&"));
    }

    let response: EffectListResponse = client.get(&path).await?;
    let effects = &response.items;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain => {
            for effect in effects {
                println!("{}", effect.name);
            }
        }
        OutputFormat::Table => {
            let headers = ["Effect", "Category", "Author", "Version"];
            let rows: Vec<Vec<String>> = effects
                .iter()
                .map(|e| {
                    vec![
                        ctx.painter.name(&e.name),
                        ctx.painter.muted(e.category.as_str()),
                        ctx.painter.muted(&e.author),
                        ctx.painter.number(&e.version),
                    ]
                })
                .collect();

            ctx.print_table(&headers, &rows);
            println!();
            ctx.info(&format!(
                "{} effects",
                ctx.painter.number(&effects.len().to_string())
            ));
        }
    }

    Ok(())
}

async fn execute_activate(
    args: &EffectActivateArgs,
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    let definitions = if args.param.is_empty() {
        Vec::new()
    } else {
        effect_control_definitions(client, &args.effect).await?
    };
    let mut controls = BTreeMap::new();
    for (key, value) in &args.param {
        controls.insert(
            key.clone(),
            control_value_from_json(key, parse_control_value(value), &definitions)?,
        );
    }
    if let Some(speed) = args.speed {
        controls.insert("speed".to_string(), ControlValue::Int(i64::from(speed)));
    }
    if let Some(intensity) = args.intensity {
        controls.insert(
            "intensity".to_string(),
            ControlValue::Int(i64::from(intensity)),
        );
    }

    let zone = match &args.zone {
        Some(query) => Some(find_zone(client, query).await?),
        None => None,
    };
    let body = ApplyEffectRequest {
        zone: zone.as_ref().map(|zone| zone.id),
        controls: (!controls.is_empty()).then_some(controls),
        ..ApplyEffectRequest::default()
    };

    // The daemon's apply endpoint uses effect IDs in the path.
    // URL-encode the effect name/slug for path-based lookup.
    let path = format!("/effects/{}/apply", urlencoded(&args.effect));
    let response: ApplyEffectResponse = client.post(&path, &body).await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain | OutputFormat::Table => match &zone {
            Some(zone) => ctx.success(&format!("Effect set in {}: {}", zone.name, args.effect)),
            None => ctx.success(&format!("Effect set: {}", args.effect)),
        },
    }

    Ok(())
}

async fn execute_stop(
    args: &EffectStopArgs,
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    let zone = match &args.zone {
        Some(query) => Some(find_zone(client, query).await?),
        None => None,
    };
    let response: SceneDocument = client
        .post(
            "/scene/clear",
            &ClearSceneRequest {
                zone: zone.as_ref().map(|zone| zone.id),
            },
        )
        .await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain | OutputFormat::Table => match &zone {
            Some(zone) => ctx.success(&format!("Effect stopped in {}", zone.name)),
            None => ctx.success("Effect stopped"),
        },
    }

    Ok(())
}

async fn execute_output_power(
    client: &DaemonClient,
    ctx: &OutputContext,
    state: OutputPowerMode,
) -> Result<()> {
    let response: OutputResource = client
        .patch(
            "/output",
            &OutputPatchRequest {
                power: Some(state),
                brightness: None,
            },
        )
        .await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain | OutputFormat::Table => {
            ctx.success(match state {
                OutputPowerMode::Paused => "Output paused",
                OutputPowerMode::Running => "Output resumed",
            });
        }
    }

    Ok(())
}

async fn execute_info(
    args: &EffectInfoArgs,
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    let path = format!("/effects/{}", urlencoded(&args.effect));
    let response: EffectDetailResponse = client.get(&path).await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain => {
            println!("{}", response.name);
        }
        OutputFormat::Table => {
            println!();
            ctx.info(&response.name);
            println!();
            ctx.info(&format!("Author       {}", response.author));
            ctx.info(&format!("Category     {}", response.category.as_str()));
            if !response.description.is_empty() {
                ctx.info(&format!("Description  {}", response.description));
            }
            println!();
        }
    }

    Ok(())
}

async fn execute_patch(
    args: &EffectPatchArgs,
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    let (zone, layer, effect_id, _) = active_effect_layer(client, args.zone.as_deref()).await?;
    let definitions = effect_control_definitions(client, &effect_id).await?;
    let mut values = BTreeMap::new();
    for (key, value) in &args.param {
        values.insert(
            key.clone(),
            control_value_from_json(key, parse_control_value(value), &definitions)?,
        );
    }

    let path = format!("/scene/zones/{zone}/layers/{}/controls", layer.id);
    let response: ZoneResource = client
        .patch(
            &path,
            &PatchControlsRequest {
                values,
                clear_bindings: Vec::new(),
            },
        )
        .await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain | OutputFormat::Table => {
            let count = args.param.len();
            ctx.success(&format!("Patched {count} control(s)"));
        }
    }

    Ok(())
}

async fn execute_reset(
    args: &EffectResetArgs,
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    let (zone, layer, effect_id, _) = active_effect_layer(client, args.zone.as_deref()).await?;
    let detail: EffectDetailResponse = client.get(&format!("/effects/{effect_id}")).await?;
    let values: std::collections::HashMap<_, _> = detail
        .controls
        .into_iter()
        .map(|control| (control.control_id().to_owned(), control.default_value))
        .collect();
    let LayerSource::Effect {
        effect_id,
        control_bindings,
        ..
    } = &layer.source
    else {
        anyhow::bail!("The active zone has no effect layer");
    };
    let response: ZoneResource = client
        .put(
            &format!("/scene/zones/{zone}/layers/{}", layer.id),
            &ReplaceLayerRequest {
                source: LayerSource::Effect {
                    effect_id: *effect_id,
                    controls: values,
                    control_bindings: control_bindings.clone(),
                    preset_id: None,
                },
                name: layer.name.clone(),
                blend: Some(layer.blend),
                opacity: Some(layer.opacity),
                transform: Some(layer.transform),
                adjust: Some(layer.adjust),
                bindings: Some(layer.bindings.clone()),
                enabled: Some(layer.enabled),
                // Left unsaid, so the daemon keeps the layer's scope.
                scope: None,
            },
        )
        .await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain | OutputFormat::Table => {
            ctx.success("Controls reset to defaults");
        }
    }

    Ok(())
}

async fn execute_rescan(client: &DaemonClient, ctx: &OutputContext) -> Result<()> {
    let response: RescanResponse = client
        .post("/effects/rescan", &serde_json::json!({}))
        .await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain | OutputFormat::Table => {
            ctx.success(&format!(
                "Rescanned: {} added, {} updated, {} removed",
                response.added, response.updated, response.removed
            ));
        }
    }

    Ok(())
}

/// The zone and effect layer `effects patch` and `effects reset` act on:
/// the named zone's, or the primary zone's when none is named.
async fn active_effect_layer(
    client: &DaemonClient,
    zone: Option<&str>,
) -> Result<(ZoneId, SceneLayer, String, Vec<String>)> {
    let named = match zone {
        Some(query) => Some(find_zone(client, query).await?),
        None => None,
    };
    let scene: SceneDocument = client.get("/scene").await?;
    let zone = match &named {
        Some(named) => scene
            .zones
            .iter()
            .find(|zone| zone.id == named.id)
            .ok_or_else(|| anyhow::anyhow!("Zone {} left the live scene", named.name))?,
        None => effect_zone_of(&scene.zones)
            .ok_or_else(|| anyhow::anyhow!("The active scene has no lighting zone"))?,
    };
    let (layer, effect_id, bindings) =
        effect_layer_of(&zone.layers).ok_or_else(|| match &named {
            Some(named) => anyhow::anyhow!("Zone {} has no effect layer", named.name),
            None => anyhow::anyhow!("The active zone has no effect layer"),
        })?;
    Ok((zone.id, layer, effect_id, bindings))
}

/// The zone `effects patch` and `effects reset` act on: the primary zone,
/// or the first lighting zone of a scene that has none. Never a screen's
/// zone: a face there has no scope to tell it from an effect.
#[must_use]
pub fn effect_zone_of(zones: &[ZoneResource]) -> Option<&ZoneResource> {
    zones
        .iter()
        .find(|zone| zone.role == ZoneRole::Primary)
        .or_else(|| zones.iter().find(|zone| zone.role != ZoneRole::Display))
}

/// The layer `effects patch` and `effects reset` act on, with its effect id
/// and bound control names: the zone's effect, never an overlay scoped to
/// some of its outputs or a screen's face stacked above it.
#[must_use]
pub fn effect_layer_of(layers: &[SceneLayer]) -> Option<(SceneLayer, String, Vec<String>)> {
    let layer = zone_effect_layer(layers)?;
    let LayerSource::Effect {
        effect_id,
        control_bindings,
        ..
    } = &layer.source
    else {
        return None;
    };
    Some((
        layer.clone(),
        effect_id.to_string(),
        control_bindings.keys().cloned().collect(),
    ))
}

async fn effect_control_definitions(
    client: &DaemonClient,
    effect: &str,
) -> Result<Vec<ControlDefinition>> {
    let detail: EffectDetailResponse = client
        .get(&format!("/effects/{}", urlencoded(effect)))
        .await?;
    Ok(detail.controls)
}

fn control_value_from_json(
    name: &str,
    value: serde_json::Value,
    definitions: &[ControlDefinition],
) -> Result<ControlValue> {
    definitions
        .iter()
        .find(|definition| definition.control_id().eq_ignore_ascii_case(name))
        .map_or_else(
            || ControlValue::try_from_effect_json(&value).map_err(Into::into),
            |definition| definition.admit_effect_json(&value).map_err(Into::into),
        )
}
