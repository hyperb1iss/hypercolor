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
    reported_hostname: fn() -> Option<String>,
) -> Result<ServerIdentity> {
    let instance_id = load_or_create_instance_id()?;
    let instance_name = config.network.instance_name.clone().unwrap_or_else(|| {
        first_usable_name([env_hostname, configured_hostname, reported_hostname])
            .unwrap_or_else(|| DEFAULT_INSTANCE_NAME.to_owned())
    });

    Ok(ServerIdentity {
        instance_id,
        instance_name,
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

/// The first of `sources` that names the host. A source that only says
/// `localhost` does not hide the ones after it.
fn first_usable_name<const N: usize>(sources: [fn() -> Option<String>; N]) -> Option<String> {
    sources
        .into_iter()
        .find_map(|source| source().and_then(|host| instance_name_from_host(&host)))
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

/// Every host name this machine was given, for the names a keyless request
/// may call the daemon by. Never the name it merely answers to: a network can
/// assign that one.
pub(crate) fn system_host_names() -> Vec<String> {
    let mut names = env_hostname()
        .into_iter()
        .chain(configured_hostname())
        .collect::<Vec<_>>();
    names.dedup();
    names
}

fn env_hostname() -> Option<String> {
    ["HOSTNAME", "COMPUTERNAME"].iter().find_map(|key| {
        std::env::var(key).ok().and_then(|value| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        })
    })
}

/// The name an administrator gave this host.
#[cfg(unix)]
fn configured_hostname() -> Option<String> {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .and_then(|value| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        })
}

#[cfg(not(unix))]
fn configured_hostname() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::{first_usable_name, instance_name_from_host};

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
    fn a_source_without_a_usable_name_gives_way_to_the_next() {
        let given = || Some("studio".to_owned());
        let reported = || Some("desk.local".to_owned());
        let localhost = || Some("localhost".to_owned());
        let missing = || None;

        assert_eq!(
            first_usable_name([given, reported]).as_deref(),
            Some("studio")
        );
        assert_eq!(
            first_usable_name([localhost, missing, reported]).as_deref(),
            Some("desk")
        );
        assert_eq!(first_usable_name([localhost, missing]), None);
    }
}
