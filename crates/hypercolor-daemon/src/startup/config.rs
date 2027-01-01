//! Config sources for the daemon, server identity resolution, and
//! instance ID management.
//!
//! Loading itself lives in [`ConfigManager::load_with_sources`] (Spec 76
//! §3.1). What the daemon owns is the source set: which file, which CLI
//! flags overlay it, and the driver-entry seeding hook the builtin driver
//! bundle supplies from above core.

use std::path::PathBuf;

use anyhow::{Context, Result};
use tracing::warn;
use uuid::Uuid;

use hypercolor_core::config::{CliOverrides, ConfigManager, ConfigSources, EnvOverrides};
use hypercolor_types::config::{HypercolorConfig, RenderAccelerationMode, ServoGpuImportMode};
use hypercolor_types::server::ServerIdentity;

use super::host::HostCapabilities;
use crate::network;

const INSTANCE_ID_FILE_NAME: &str = "instance_id";
const DEFAULT_INSTANCE_NAME: &str = "hypercolor";

/// Everything one daemon start feeds into the load pipeline.
///
/// `file` is the explicit `--config` path (or `HYPERCOLOR_CONFIG`): when
/// set the file must exist, and when absent the platform default path is
/// used, falling back to defaults. The seed hook installs the builtin
/// driver entries that live above core.
#[must_use]
pub fn config_sources(
    file: Option<PathBuf>,
    compositor_acceleration_mode: Option<RenderAccelerationMode>,
    servo_gpu_import_mode: Option<ServoGpuImportMode>,
) -> ConfigSources {
    ConfigSources {
        file,
        cli: CliOverrides {
            compositor_acceleration_mode,
            servo_gpu_import_mode,
        },
        env: EnvOverrides::from_process_env(),
        seed: Some(normalize_daemon_driver_configs),
    }
}

/// Construct a default configuration (all defaults, current schema version).
#[must_use]
pub fn default_config() -> HypercolorConfig {
    let mut config = ConfigManager::default_config();
    normalize_daemon_driver_configs(&mut config);
    config
}

/// Parse a TOML string into a [`HypercolorConfig`] for tests and tooling.
///
/// Runs the daemon's driver seeding on top of the one canonical parser, so
/// a parsed string and a loaded file yield the same config.
///
/// # Errors
///
/// Returns an error if the TOML is malformed or cannot be deserialized.
pub fn parse_config_toml(toml_str: &str) -> Result<HypercolorConfig> {
    let mut config = ConfigManager::parse_toml(toml_str)?;
    normalize_daemon_driver_configs(&mut config);
    Ok(config)
}

pub(crate) fn normalize_daemon_driver_configs(config: &mut HypercolorConfig) {
    network::normalize_builtin_driver_config_entries(config);
}

pub(super) fn resolve_server_identity(
    config: &HypercolorConfig,
    host: &HostCapabilities,
) -> Result<ServerIdentity> {
    Ok(ServerIdentity {
        instance_id: load_or_create_instance_id()?,
        instance_name: resolve_instance_name(config, host),
        version: env!("CARGO_PKG_VERSION").to_owned(),
    })
}

fn load_or_create_instance_id() -> Result<String> {
    let instance_id_path = ConfigManager::data_dir().join(INSTANCE_ID_FILE_NAME);

    if let Ok(raw) = std::fs::read_to_string(&instance_id_path) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && Uuid::parse_str(trimmed).is_ok() {
            return Ok(trimmed.to_owned());
        }

        warn!(
            path = %instance_id_path.display(),
            "Ignoring invalid persisted instance ID; generating a replacement"
        );
    }

    if let Some(parent) = instance_id_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }

    let instance_id = Uuid::now_v7().to_string();
    std::fs::write(&instance_id_path, format!("{instance_id}\n"))
        .with_context(|| format!("failed to write {}", instance_id_path.display()))?;

    Ok(instance_id)
}

/// The configured name, or the first usable one the host offers: a name it
/// was given, then the one it reports. An offer that only says `localhost`
/// does not hide the ones after it.
fn resolve_instance_name(config: &HypercolorConfig, host: &HostCapabilities) -> String {
    config
        .network
        .instance_name
        .clone()
        .or_else(|| {
            (host.given_host_names)()
                .iter()
                .find_map(|name| instance_name_from_host(name))
        })
        .or_else(|| (host.host_name)().and_then(|name| instance_name_from_host(&name)))
        .unwrap_or_else(|| DEFAULT_INSTANCE_NAME.to_owned())
}

/// The name people know a host by: macOS reports `studio.local`, and a host
/// nobody named reports `localhost`.
fn instance_name_from_host(host: &str) -> Option<String> {
    let host = host.trim().trim_end_matches('.');
    let name = match host.len().checked_sub(".local".len()) {
        Some(end) if host.is_char_boundary(end) && host[end..].eq_ignore_ascii_case(".local") => {
            &host[..end]
        }
        _ => host,
    };
    let unnamed = name.is_empty()
        || name.eq_ignore_ascii_case("localhost")
        || name.to_ascii_lowercase().starts_with("localhost.");
    (!unnamed).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use hypercolor_types::config::HypercolorConfig;

    use super::{DEFAULT_INSTANCE_NAME, instance_name_from_host, resolve_instance_name};
    use crate::startup::HostCapabilities;

    #[test]
    fn a_host_is_named_the_way_people_know_it() {
        for (host, name) in [
            ("studio.local", Some("studio")),
            ("Studio.LOCAL.", Some("Studio")),
            ("studio", Some("studio")),
            ("studio.example.com", Some("studio.example.com")),
            ("localhost", None),
            ("localhost.localdomain", None),
            (".local", None),
            (" ", None),
        ] {
            assert_eq!(instance_name_from_host(host).as_deref(), name, "{host:?}");
        }
    }

    #[test]
    fn a_host_name_nobody_can_use_gives_way_to_the_next() {
        let name = |host| resolve_instance_name(&HypercolorConfig::default(), &host);
        let given = HostCapabilities {
            given_host_names: || vec!["localhost".to_owned(), "studio".to_owned()],
            host_name: || Some("desk.local".to_owned()),
            ..HostCapabilities::ISOLATED
        };

        assert_eq!(name(given), "studio");
        assert_eq!(
            name(HostCapabilities {
                given_host_names: || vec!["localhost".to_owned()],
                ..given
            }),
            "desk"
        );
        assert_eq!(
            name(HostCapabilities {
                given_host_names: Vec::new,
                host_name: || Some("localhost".to_owned()),
                ..given
            }),
            DEFAULT_INSTANCE_NAME
        );
    }

    #[test]
    fn a_configured_name_wins_over_every_host_name() {
        let mut config = HypercolorConfig::default();
        config.network.instance_name = Some("Studio Rig".to_owned());
        let host = HostCapabilities {
            given_host_names: || vec!["studio".to_owned()],
            host_name: || Some("desk.local".to_owned()),
            ..HostCapabilities::ISOLATED
        };

        assert_eq!(resolve_instance_name(&config, &host), "Studio Rig");
    }

    #[test]
    fn an_isolated_daemon_takes_no_name_from_its_host() {
        assert_eq!(
            resolve_instance_name(&HypercolorConfig::default(), &HostCapabilities::ISOLATED),
            DEFAULT_INSTANCE_NAME
        );
    }
}
