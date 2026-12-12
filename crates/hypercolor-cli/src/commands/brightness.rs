//! `hyper brightness` -- output brightness control, global or per zone.

use anyhow::Result;
use clap::{Args, Subcommand};
use hypercolor_types::api::output::{OutputPatchRequest, OutputResource};
use hypercolor_types::api::scene::PatchZoneRequest;

use super::zones::{find_zone, patch_zone, unit_brightness};
use crate::client::DaemonClient;
use crate::output::{OutputContext, OutputFormat};

/// Output brightness control, global or per zone.
#[derive(Debug, Args)]
pub struct BrightnessArgs {
    #[command(subcommand)]
    pub command: BrightnessCommand,
}

/// Brightness subcommands.
#[derive(Debug, Subcommand)]
pub enum BrightnessCommand {
    /// Get the current brightness level, global or one zone's.
    Get(BrightnessGetArgs),
    /// Set the brightness level (0-100), global or one zone's.
    Set(BrightnessSetArgs),
}

/// Arguments for `brightness get`.
#[derive(Debug, Args)]
pub struct BrightnessGetArgs {
    /// Read this zone's brightness (name or ID) instead of the global level.
    #[arg(long)]
    pub zone: Option<String>,
}

/// Arguments for `brightness set`.
#[derive(Debug, Args)]
pub struct BrightnessSetArgs {
    /// Brightness level (0-100).
    pub value: u32,

    /// Set this zone's brightness (name or ID) instead of the global level.
    #[arg(long)]
    pub zone: Option<String>,
}

pub async fn execute(
    args: &BrightnessArgs,
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    match &args.command {
        BrightnessCommand::Get(get_args) => execute_get(get_args, client, ctx).await,
        BrightnessCommand::Set(set_args) => execute_set(set_args, client, ctx).await,
    }
}

async fn execute_get(
    args: &BrightnessGetArgs,
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    if let Some(query) = &args.zone {
        let zone = find_zone(client, query).await?;
        match ctx.format {
            OutputFormat::Json => ctx.print_json(&zone)?,
            OutputFormat::Plain | OutputFormat::Table => {
                println!("{}", brightness_percent(f64::from(zone.brightness)));
            }
        }
        return Ok(());
    }

    let response: OutputResource = client.get("/output").await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain | OutputFormat::Table => {
            println!("{}", brightness_percent(f64::from(response.brightness)));
        }
    }

    Ok(())
}

async fn execute_set(
    args: &BrightnessSetArgs,
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    let percent = args.value.min(100);
    if let Some(query) = &args.zone {
        let zone = find_zone(client, query).await?;
        let response = patch_zone(
            client,
            &zone,
            &PatchZoneRequest {
                brightness: Some(unit_brightness(percent)),
                ..PatchZoneRequest::default()
            },
        )
        .await?;
        match ctx.format {
            OutputFormat::Json => ctx.print_json(&response)?,
            OutputFormat::Plain | OutputFormat::Table => {
                ctx.success(&format!("{} brightness set to {percent}%", response.name));
            }
        }
        return Ok(());
    }

    let body = OutputPatchRequest {
        power: None,
        brightness: Some(f32::from(u16::try_from(percent).unwrap_or(100)) / 100.0),
    };
    let response: OutputResource = client.patch("/output", &body).await?;

    match ctx.format {
        OutputFormat::Json => ctx.print_json(&response)?,
        OutputFormat::Plain | OutputFormat::Table => {
            ctx.success(&format!("Brightness set to {}%", args.value.min(100)));
        }
    }

    Ok(())
}

/// Render the wire's `0.0..=1.0` brightness as the 0-100 percentage
/// this command has always spoken.
#[allow(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "brightness is clamped to the unit interval before scaling"
)]
pub(crate) fn brightness_percent(brightness: f64) -> u8 {
    (brightness.clamp(0.0, 1.0) * 100.0).round() as u8
}
