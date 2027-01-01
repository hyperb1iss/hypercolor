//! Hypercolor CLI -- control your RGB lighting from the terminal.
//!
//! The `hypercolor` binary is the primary interface for interacting with the
//! Hypercolor daemon. It communicates via HTTP REST to the daemon's API
//! and renders output as styled tables, plain text, or JSON.

pub mod client;
pub mod commands;
pub mod config;
#[cfg(unix)]
mod install_command;
pub mod output;
#[cfg(windows)]
mod windows_install;

use std::future::Future;
use std::pin::Pin;

use anyhow::{Result, bail};
#[cfg(unix)]
use clap::Args;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};

use client::DaemonClient;
use output::{OutputContext, OutputFormat};

pub type CliExtensionFuture<'a> = Pin<Box<dyn Future<Output = Result<()>> + 'a>>;

pub trait CliExtension {
    fn command_name(&self) -> &'static str;

    fn execute<'a>(
        &'a self,
        args: &'a [String],
        client: &'a DaemonClient,
        ctx: &'a OutputContext,
    ) -> CliExtensionFuture<'a>;
}

// ── CLI definition ──────────────────────────────────────────────────────

/// Hypercolor RGB lighting control.
#[derive(Parser)]
#[command(
    name = "hypercolor",
    version,
    about = "RGB lighting orchestration engine",
    styles = output::painter::help_styles(),
    subcommand_required = true,
    arg_required_else_help = true,
)]
pub struct Cli {
    // ── Connection ──────────────────────────────────────────────────
    // Host and port carry no clap default: `None` is the only way to tell
    // "not given" apart from "given the default value", and a value the
    // caller named must always beat the profile.
    /// Daemon hostname or IP [default: the profile's host, else localhost]
    #[arg(
        long,
        global = true,
        env = "HYPERCOLOR_HOST",
        help_heading = "Connection"
    )]
    host: Option<String>,

    /// Daemon port [default: the profile's port, else 9420]
    #[arg(
        long,
        global = true,
        env = "HYPERCOLOR_PORT",
        help_heading = "Connection"
    )]
    port: Option<u16>,

    /// Bearer token for authenticated requests
    #[arg(
        long,
        global = true,
        env = "HYPERCOLOR_API_KEY",
        help_heading = "Connection"
    )]
    api_key: Option<String>,

    /// Named connection profile from cli.toml
    #[arg(
        long,
        global = true,
        env = "HYPERCOLOR_PROFILE",
        help_heading = "Connection"
    )]
    profile: Option<String>,

    // ── Output ──────────────────────────────────────────────────────
    /// Output format: table, json, plain
    #[arg(
        long,
        global = true,
        default_value = "table",
        value_enum,
        hide_possible_values = true,
        help_heading = "Output"
    )]
    format: OutputFormat,

    /// Shorthand for --format json
    #[arg(long, short = 'j', global = true, help_heading = "Output")]
    json: bool,

    /// Suppress non-essential output
    #[arg(long, short, global = true, help_heading = "Output")]
    quiet: bool,

    /// Disable colored output
    #[arg(long, global = true, help_heading = "Output")]
    no_color: bool,

    /// Color theme name
    #[arg(long, global = true, env = "HYPERCOLOR_THEME", help_heading = "Output")]
    theme: Option<String>,

    /// Increase verbosity (-v, -vv, -vvv)
    #[arg(short, long, global = true, action = clap::ArgAction::Count,
          help_heading = "Output")]
    verbose: u8,

    #[command(subcommand)]
    pub command: Commands,
}

impl Cli {
    /// The connection settings this invocation named, by flag or by their
    /// `HYPERCOLOR_*` environment variables; clap already lets a flag beat
    /// its variable.
    fn connection_request(&self) -> config::ConnectionRequest {
        config::ConnectionRequest {
            host: self.host.clone(),
            port: self.port,
            api_key: self.api_key.clone(),
            profile: self.profile.clone(),
        }
    }
}

/// Top-level subcommands.
///
/// `display_order` controls the order in which clap lists them under the
/// "Commands:" heading. Logical grouping: lighting → devices → library →
/// network → system.
#[derive(Subcommand)]
pub enum Commands {
    // ── Lighting ──────────────────────────────────────────────
    /// System state, render loop, and active effect
    #[command(display_order = 1)]
    Status(commands::status::StatusArgs),

    /// Browse, activate, and control lighting effects
    #[command(display_order = 2)]
    Effects(commands::effects::EffectsArgs),

    /// Output brightness (0-100), global or one zone's
    #[command(display_order = 3)]
    Brightness(commands::brightness::BrightnessArgs),

    /// Lighting zones: list them, switch one on or off, set its brightness
    #[command(display_order = 4)]
    Zones(commands::zones::ZonesArgs),

    /// Saved looks: list, create, snapshot, put on, and take off
    #[command(display_order = 5)]
    Scenes(commands::scenes::ScenesArgs),

    // ── Devices ───────────────────────────────────────────────
    /// Discovery, pairing, and hardware management
    #[command(display_order = 10)]
    Devices(commands::devices::DevicesArgs),

    /// Dynamic driver and device controls
    #[command(display_order = 11)]
    Controls(commands::controls::ControlsArgs),

    /// Driver module inventory and controls
    #[command(display_order = 12)]
    Drivers(commands::drivers::DriversArgs),

    /// Guided installation and setup of the optional OpenRGB bridge
    #[command(display_order = 16)]
    Openrgb(commands::openrgb::OpenRgbArgs),

    /// Retain the explicitly started OpenRGB child and its control channel
    #[command(hide = true)]
    OpenrgbOwner {
        #[arg(long)]
        data_dir: std::path::PathBuf,
    },

    /// Spatial LED layout configuration
    #[command(display_order = 13)]
    Layouts(commands::layouts::LayoutsArgs),

    /// List the audio inputs the daemon can capture from
    #[command(display_order = 14)]
    Audio(commands::audio::AudioArgs),

    /// Explicit host-input and screen-capture permission actions
    #[command(display_order = 15)]
    Access(commands::access::AccessArgs),

    // ── Library ───────────────────────────────────────────────
    /// Favorites, presets, and playlists
    #[command(display_order = 20)]
    Library(commands::library::LibraryArgs),

    // ── Network ───────────────────────────────────────────────
    /// Daemon version, identity, and health
    #[command(display_order = 30)]
    Server(commands::server::ServerArgs),

    /// Discover daemons on the local network
    #[command(display_order = 31)]
    Servers(commands::servers::ServersArgs),

    /// Daemon lifecycle (start, stop, restart)
    #[command(display_order = 32)]
    Service(commands::service::ServiceArgs),

    // ── System ────────────────────────────────────────────────
    /// Daemon and CLI configuration
    #[command(display_order = 40)]
    Config(commands::config::ConfigArgs),

    /// Health checks and diagnostic reports
    #[command(display_order = 41)]
    Diagnose(commands::diagnose::DiagnoseArgs),

    /// Generate shell completion scripts
    #[command(display_order = 42)]
    Completions(commands::completions::CompletionsArgs),

    /// Guides for AI agents: print one, or tell your agents about them
    #[command(display_order = 43)]
    Skill(commands::skill::SkillArgs),

    // ── Interactive ──────────────────────────────────────────
    /// Launch the interactive terminal dashboard
    #[cfg(feature = "tui")]
    #[command(display_order = 50)]
    Tui(commands::tui::TuiArgs),

    #[command(external_subcommand)]
    External(Vec<String>),
}

#[doc(hidden)]
#[cfg(unix)]
#[derive(Debug, Args)]
pub struct InstallReleaseArgs {
    #[arg(long, value_name = "ABSOLUTE_PATH")]
    install_prefix: std::path::PathBuf,

    #[arg(long, value_name = "ABSOLUTE_PATH")]
    install_dir: std::path::PathBuf,

    #[arg(long, value_parser = install_command::parse_manifest_digest)]
    expected_manifest_sha256: hypercolor_install::UnitId,

    #[arg(long)]
    no_service: bool,

    #[arg(long)]
    validate_only: bool,

    /// Seconds a started release must stay up, unchanged, before the
    /// install commits it; 0 commits right after the first health proof.
    #[arg(
        long,
        value_name = "SECONDS",
        default_value_t = hypercolor_install::DEFAULT_PROBATION_WINDOW.as_secs(),
        value_parser = install_command::parse_probation_seconds
    )]
    probation_seconds: u64,
}

#[cfg(unix)]
#[derive(Parser)]
#[command(name = "hypercolor __install-release")]
struct InstallReleaseInvocation {
    #[command(flatten)]
    args: InstallReleaseArgs,
}

#[doc(hidden)]
#[cfg(unix)]
#[derive(Debug, Args)]
pub struct UninstallReleaseArgs {
    #[arg(long, value_name = "ABSOLUTE_PATH")]
    install_prefix: std::path::PathBuf,

    #[arg(long, value_name = "ABSOLUTE_PATH")]
    install_dir: std::path::PathBuf,
}

#[cfg(unix)]
#[derive(Parser)]
#[command(name = "hypercolor __uninstall-release")]
struct UninstallReleaseInvocation {
    #[command(flatten)]
    args: UninstallReleaseArgs,
}

#[cfg(unix)]
fn parse_uninstall_release_invocation<I, T>(
    raw_args: I,
) -> Option<std::result::Result<UninstallReleaseArgs, clap::Error>>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString>,
{
    let mut raw_args = raw_args.into_iter().map(Into::into);
    let executable = raw_args.next()?;
    let command = raw_args.next()?;
    if command != std::ffi::OsStr::new("__uninstall-release") {
        return None;
    }

    Some(
        UninstallReleaseInvocation::try_parse_from(std::iter::once(executable).chain(raw_args))
            .map(|invocation| invocation.args),
    )
}

#[cfg(unix)]
fn parse_install_release_invocation<I, T>(
    raw_args: I,
) -> Option<std::result::Result<InstallReleaseArgs, clap::Error>>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString>,
{
    let mut raw_args = raw_args.into_iter().map(Into::into);
    let executable = raw_args.next()?;
    let command = raw_args.next()?;
    if command != std::ffi::OsStr::new("__install-release") {
        return None;
    }

    Some(
        InstallReleaseInvocation::try_parse_from(std::iter::once(executable).chain(raw_args))
            .map(|invocation| invocation.args),
    )
}

// ── Main ────────────────────────────────────────────────────────────────

/// The command line of the product at `version`.
#[must_use]
pub fn command(version: &'static str) -> clap::Command {
    Cli::command().version(version)
}

pub async fn run() -> Result<()> {
    run_with_extensions(env!("CARGO_PKG_VERSION"), &[]).await
}

/// Run the command line as a product that adds `extensions` to it.
///
/// `version` is that product's own, which `--version` reports: a build that
/// extends this crate need not share this crate's version.
///
/// # Errors
///
/// Returns the error of whichever command ran.
pub async fn run_with_extensions(
    version: &'static str,
    extensions: &[&dyn CliExtension],
) -> Result<()> {
    // An installation's launcher is a copy of this program; see the role.
    #[cfg(target_os = "macos")]
    if let Some(status) = hypercolor_install::macos_bundle::run_macos_bundle_launcher_role() {
        std::process::exit(status);
    }
    #[cfg(windows)]
    match windows_install::parse_invocation(std::env::args_os()) {
        Some(Ok(args)) => return windows_install::execute(&args),
        Some(Err(error)) => error.exit(),
        None => {}
    }
    #[cfg(unix)]
    match parse_install_release_invocation(std::env::args_os()) {
        Some(Ok(args)) => return install_command::execute(&args),
        Some(Err(error)) => error.exit(),
        None => {}
    }
    #[cfg(unix)]
    match parse_uninstall_release_invocation(std::env::args_os()) {
        Some(Ok(args)) => return install_command::execute_uninstall(&args),
        Some(Err(error)) => error.exit(),
        None => {}
    }

    let cli = Cli::from_arg_matches(
        &command(version)
            .before_help(output::painter::help_banner())
            .get_matches(),
    )?;

    if let Commands::OpenrgbOwner { data_dir } = &cli.command {
        init_tracing(cli.verbose);
        return commands::openrgb_lifecycle::run_owner(data_dir.clone()).await;
    }

    // TUI takes over the terminal and routes tracing to a file instead of
    // stderr, so dispatch before CLI tracing initialization.
    #[cfg(feature = "tui")]
    if matches!(cli.command, Commands::Tui(_)) {
        let conn = config::resolve_connection(&cli.connection_request())?;
        let Commands::Tui(args) = cli.command else {
            unreachable!()
        };
        return hypercolor_tui::launch(
            conn.host,
            conn.port,
            conn.api_key,
            cli.theme,
            &args.log_level,
        )
        .await;
    }

    init_tracing(cli.verbose);

    let ctx = OutputContext::new(
        cli.format,
        cli.json,
        cli.quiet,
        cli.no_color,
        cli.theme.as_deref(),
    );

    // The guides explain how to fix a connection, so they print without one.
    if let Commands::Skill(args) = &cli.command {
        exit_on_error(commands::skill::execute(args, &ctx), &ctx);
        return Ok(());
    }

    let conn = config::resolve_connection(&cli.connection_request())?;
    let client = DaemonClient::new(&conn.host, conn.port, conn.api_key.as_deref());

    let result = match &cli.command {
        Commands::Status(args) => commands::status::execute(args, &client, &ctx).await,
        Commands::Devices(args) => commands::devices::execute(args, &client, &ctx).await,
        Commands::Controls(args) => commands::controls::execute(args, &client, &ctx).await,
        Commands::Drivers(args) => commands::drivers::execute(args, &client, &ctx).await,
        Commands::Openrgb(args) => commands::openrgb::execute(args, &client, &ctx).await,
        Commands::OpenrgbOwner { data_dir } => {
            commands::openrgb_lifecycle::run_owner(data_dir.clone()).await
        }
        Commands::Effects(args) => commands::effects::execute(args, &client, &ctx).await,
        Commands::Scenes(args) => commands::scenes::execute(args, &client, &ctx).await,
        Commands::Library(args) => commands::library::execute(args, &client, &ctx).await,
        Commands::Layouts(args) => commands::layouts::execute(args, &client, &ctx).await,
        Commands::Brightness(args) => commands::brightness::execute(args, &client, &ctx).await,
        Commands::Zones(args) => commands::zones::execute(args, &client, &ctx).await,
        Commands::Audio(args) => commands::audio::execute(args, &client, &ctx).await,
        Commands::Access(args) => commands::access::execute(args, &client, &ctx).await,
        Commands::Server(args) => commands::server::execute(args, &client, &ctx).await,
        Commands::Config(args) => commands::config::execute(args, &client, &ctx).await,
        Commands::Service(args) => commands::service::execute(args, &ctx).await,
        Commands::Diagnose(args) => commands::diagnose::execute(args, &client, &ctx).await,
        Commands::Servers(args) => commands::servers::execute(args, &ctx).await,
        Commands::External(args) => execute_external_command(args, extensions, &client, &ctx).await,
        Commands::Skill(_) => unreachable!(),
        #[cfg(feature = "tui")]
        Commands::Tui(_) => unreachable!(),
        Commands::Completions(args) => {
            let mut cmd = <Cli as clap::CommandFactory>::command();
            commands::completions::execute(args, &mut cmd);
            Ok(())
        }
    };

    exit_on_error(result, &ctx);
    Ok(())
}

fn exit_on_error(result: Result<()>, ctx: &OutputContext) {
    if let Err(e) = result {
        ctx.error(&format!("{e:#}"));
        std::process::exit(commands::status::exit_code_for_error(&e).unwrap_or(1));
    }
}

async fn execute_external_command(
    args: &[String],
    extensions: &[&dyn CliExtension],
    client: &DaemonClient,
    ctx: &OutputContext,
) -> Result<()> {
    let Some((command_name, command_args)) = args.split_first() else {
        bail!("missing external command");
    };

    for extension in extensions {
        if extension.command_name() == command_name {
            return extension.execute(command_args, client, ctx).await;
        }
    }

    bail!("unknown command: {command_name}");
}

fn init_tracing(verbosity: u8) {
    let level = match verbosity {
        0 => "warn",
        1 => "info",
        2 => "debug",
        _ => "trace",
    };

    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level));

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(filter)
        .with_target(false)
        // A closed stderr would be reported to stderr, which panics.
        .log_internal_errors(false)
        .init();
}
