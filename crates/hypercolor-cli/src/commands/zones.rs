//! `hyper zones` -- the live scene's lighting zones, each driven by name.

use anyhow::{Result, bail};
use clap::{ArgGroup, Args, Subcommand};
use hypercolor_types::api::envelope::ListResponse;
use hypercolor_types::api::scene::{PatchZoneRequest, ZoneListResponse, ZoneResource, ZoneSummary};
use hypercolor_types::scene::ZoneRole;

use super::brightness::brightness_percent;
use crate::client::DaemonClient;
use crate::output::{OutputContext, OutputFormat, wire_label};

/// Lighting zones of the live scene.
#[derive(Debug, Args)]
pub struct ZonesArgs {
    #[command(subcommand)]
    pub command: ZoneCommand,
}

/// Zone subcommands.
#[derive(Debug, Subcommand)]
pub enum ZoneCommand {
    /// List the live scene's lighting zones.
    List,
    /// Show one zone.
    Show(ZoneTargetArgs),
    /// Switch a zone on.
    On(ZoneTargetArgs),
    /// Switch a zone off, keeping its effect.
    Off(ZoneTargetArgs),
    /// Change a zone's brightness or name.
    Set(ZoneSetArgs),
}

/// A zone named on the command line.
#[derive(Debug, Args)]
pub struct ZoneTargetArgs {
    /// Zone name or ID.
    pub zone: String,
}

/// Arguments for `zones set`.
#[derive(Debug, Args)]
#[command(group(ArgGroup::new("change").required(true).multiple(true)))]
pub struct ZoneSetArgs {
    /// Zone name or ID.
    pub zone: String,

    /// Zone brightness level (0-100).
    #[arg(long, group = "change")]
    pub brightness: Option<u32>,

    /// New zone name.
    #[arg(long, group = "change")]
    pub name: Option<String>,
}

/// Execute the `zones` subcommand tree.
///
/// # Errors
///
/// Returns an error if the daemon is unreachable, the zone is not found,
/// or the daemon refuses the change.
pub async fn execute(args: &ZonesArgs, client: &DaemonClient, ctx: &OutputContext) -> Result<()> {
    match &args.command {
        ZoneCommand::List => execute_list(client, ctx).await,
        ZoneCommand::Show(target) => execute_show(target, client, ctx).await,
        ZoneCommand::On(target) => execute_power(target, true, client, ctx).await,
        ZoneCommand::Off(target) => execute_power(target, false, client, ctx).await,
        ZoneCommand::Set(set_args) => execute_set(set_args, client, ctx).await,
    }
}

/// Resolve a zone named on the command line against the live scene.
///
/// # Errors
///
/// Returns an error if the daemon is unreachable or `query` names no
/// lighting zone, listing the zones it could have named.
pub async fn find_zone(client: &DaemonClient, query: &str) -> Result<ZoneSummary> {
    let response: ZoneListResponse = client.get("/scene/zones").await?;
    resolve_zone(query, &response.items).cloned()
}

/// Pick the lighting zone `query` names, by the rules the MCP tools use: an
/// exact ID, then an exact name in any case, then a unique part of a name,
/// after trimming. Display zones are never picked: each screen has one, and
/// several share a name.
///
/// # Errors
///
/// Returns an error naming the available zones when nothing matches, the
/// matches when a part of a name is ambiguous, or the reason when the query
/// names a screen's display zone.
pub fn resolve_zone<'a>(query: &str, zones: &'a [ZoneSummary]) -> Result<&'a ZoneSummary> {
    let trimmed = query.trim();
    let lowercase = trimmed.to_lowercase();
    let (lighting, screens): (Vec<&ZoneSummary>, Vec<&ZoneSummary>) = zones
        .iter()
        .partition(|zone| zone.role != ZoneRole::Display);

    if let Some(zone) = lighting
        .iter()
        .copied()
        .find(|zone| zone.id.to_string() == trimmed)
    {
        return Ok(zone);
    }
    let exact = lighting
        .iter()
        .copied()
        .filter(|zone| zone.name.to_lowercase() == lowercase)
        .collect::<Vec<_>>();
    if let Some(zone) = single(query, &exact)? {
        return Ok(zone);
    }
    if let Some(screen) = screens
        .iter()
        .find(|zone| zone.id.to_string() == trimmed || zone.name.to_lowercase() == lowercase)
    {
        bail!(
            "'{}' is a screen's display zone, not a lighting zone",
            screen.name
        );
    }
    let partial = if lowercase.is_empty() {
        Vec::new()
    } else {
        lighting
            .iter()
            .copied()
            .filter(|zone| zone.name.to_lowercase().contains(&lowercase))
            .collect()
    };
    if let Some(zone) = single(query, &partial)? {
        return Ok(zone);
    }
    if lighting.is_empty() {
        bail!("No zone matches '{trimmed}': the live scene has no lighting zones");
    }
    bail!(
        "No zone matches '{trimmed}'. Zones: {}",
        zone_names(&lighting)
    )
}

/// The one zone in `matches`, `None` when there are none, or an ambiguity
/// error naming them.
fn single<'a>(query: &str, matches: &[&'a ZoneSummary]) -> Result<Option<&'a ZoneSummary>> {
    match matches {
        [] => Ok(None),
        [zone] => Ok(Some(*zone)),
        many => bail!(
            "Zone '{}' is ambiguous: {}. Use the full name or the ID",
            query.trim(),
            zone_names(many)
        ),
    }
}

fn zone_names(zones: &[&ZoneSummary]) -> String {
    zones
        .iter()
        .map(|zone| zone.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

async fn execute_list(client: &DaemonClient, ctx: &OutputContext) -> Result<()> {
    let response: ZoneListResponse = client.get("/scene/zones").await?;
    let zones = ListResponse::complete(
        response
            .items
            .into_iter()
            .filter(|zone| zone.role != ZoneRole::Display)
            .collect::<Vec<_>>(),
    );

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&zones)?,
        OutputFormat::Plain => {
            for zone in &zones.items {
                println!("{}", zone.name);
            }
        }
        OutputFormat::Table => {
            let headers = ["Zone", "Power", "Brightness", "Effect", "Members"];
            let rows: Vec<Vec<String>> = zones
                .items
                .iter()
                .map(|zone| {
                    vec![
                        ctx.painter.name(&zone.name),
                        power_label(ctx, zone.enabled),
                        ctx.painter.number(&format!(
                            "{}%",
                            brightness_percent(f64::from(zone.brightness))
                        )),
                        zone.effect.as_ref().map_or_else(
                            || ctx.painter.muted("none"),
                            |effect| effect.name.clone(),
                        ),
                        ctx.painter.number(&zone.member_count.to_string()),
                    ]
                })
                .collect();

            ctx.print_table(&headers, &rows);
            println!();
            ctx.info(&format!(
                "{} zones",
                ctx.painter.number(&zones.items.len().to_string())
            ));
        }
    }

    Ok(())
}

async fn execute_show(
    args: &ZoneTargetArgs,
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    let zone = find_zone(client, &args.zone).await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&zone)?,
        OutputFormat::Plain => {
            println!("{}", zone.name);
        }
        OutputFormat::Table => {
            println!();
            ctx.info(&zone.name);
            println!();
            ctx.info(&format!("Power        {}", power_label(ctx, zone.enabled)));
            ctx.info(&format!(
                "Brightness   {}%",
                brightness_percent(f64::from(zone.brightness))
            ));
            ctx.info(&format!(
                "Effect       {}",
                zone.effect
                    .as_ref()
                    .map_or("none", |effect| effect.name.as_str())
            ));
            ctx.info(&format!("Members      {}", zone.member_count));
            ctx.info(&format!("Role         {}", wire_label(&zone.role)));
            ctx.info(&format!("ID           {}", zone.id));
            println!();
        }
    }

    Ok(())
}

async fn execute_power(
    args: &ZoneTargetArgs,
    enabled: bool,
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    let zone = find_zone(client, &args.zone).await?;
    let response = patch_zone(
        client,
        &zone,
        &PatchZoneRequest {
            enabled: Some(enabled),
            ..PatchZoneRequest::default()
        },
    )
    .await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain | OutputFormat::Table => {
            ctx.success(&format!(
                "Zone {} switched {}",
                response.name,
                if response.enabled { "on" } else { "off" }
            ));
        }
    }

    Ok(())
}

async fn execute_set(args: &ZoneSetArgs, client: &DaemonClient, ctx: &OutputContext) -> Result<()> {
    let zone = find_zone(client, &args.zone).await?;
    let response = patch_zone(
        client,
        &zone,
        &PatchZoneRequest {
            name: args.name.clone(),
            brightness: args.brightness.map(unit_brightness),
            ..PatchZoneRequest::default()
        },
    )
    .await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain | OutputFormat::Table => {
            ctx.success(&format!("Zone {} updated", response.name));
        }
    }

    Ok(())
}

/// Send `patch` to the zone `GET /scene/zones` resolved.
///
/// # Errors
///
/// Returns an error if the daemon is unreachable or refuses the patch.
pub async fn patch_zone(
    client: &DaemonClient,
    zone: &ZoneSummary,
    patch: &PatchZoneRequest,
) -> Result<ZoneResource> {
    client
        .patch(&format!("/scene/zones/{}", zone.id), patch)
        .await
}

/// A 0-100 brightness from the command line as the wire's unit interval,
/// clamped as `brightness set` clamps it.
#[must_use]
pub fn unit_brightness(percent: u32) -> f32 {
    f32::from(u16::try_from(percent.min(100)).unwrap_or(100)) / 100.0
}

fn power_label(ctx: &OutputContext, enabled: bool) -> String {
    if enabled {
        ctx.painter.success("on")
    } else {
        ctx.painter.muted("off")
    }
}
