//! The owner's answers to effects that ask for network access.
//!
//! The answers live in their own file rather than the config: any control
//! client may write config, and config travels in backups, while only the
//! owner of this installation may let an effect onto its network.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hypercolor_core::effect::{NetworkApproval, NetworkApprovals, RescanReport};
use hypercolor_types::api::effects::SetEffectNetworkAccessRequest;
use hypercolor_types::effect::{EffectId, EffectMetadata};

use super::{EffectContext, EffectRegistryUpdate};
use crate::domain::{DomainError, ResourceKind};
use crate::persistence::{serialize_json_pretty, write_atomic};

/// File name of the saved answers under the data root.
pub(crate) const NETWORK_APPROVALS_FILE: &str = "effect-network-access.json";

/// Where one installation keeps its answers.
#[derive(Debug, Clone)]
pub(crate) struct NetworkApprovalFile(PathBuf);

impl NetworkApprovalFile {
    pub(crate) fn in_dir(data_dir: &Path) -> Self {
        Self(data_dir.join(NETWORK_APPROVALS_FILE))
    }

    /// Read the saved answers. A file that cannot be read allows nothing:
    /// the owner is asked again rather than guessed at.
    pub(crate) fn load(&self) -> NetworkApprovals {
        let raw = match std::fs::read(&self.0) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return NetworkApprovals::default();
            }
            Err(error) => {
                tracing::warn!(
                    path = %self.0.display(),
                    %error,
                    "Could not read which effects may use the network; allowing none"
                );
                return NetworkApprovals::default();
            }
        };
        serde_json::from_slice(&raw).unwrap_or_else(|error| {
            tracing::warn!(
                path = %self.0.display(),
                %error,
                "Could not understand which effects may use the network; allowing none"
            );
            NetworkApprovals::default()
        })
    }

    fn save(&self, approvals: &NetworkApprovals) -> Result<(), DomainError> {
        let payload = serialize_json_pretty(approvals)
            .map_err(|error| DomainError::Internal(error.into()))?;
        write_atomic(&self.0, &payload).map_err(|error| DomainError::Internal(error.into()))
    }
}

impl EffectContext {
    /// Save the owner's answer for one effect and reload it if it is running.
    ///
    /// # Errors
    ///
    /// Refuses an answer to a question the effect is no longer asking, so
    /// the owner never allows something they were not shown.
    pub(crate) async fn set_network_access(
        &self,
        id_or_name: &str,
        answer: &SetEffectNetworkAccessRequest,
    ) -> Result<EffectMetadata, DomainError> {
        let update_guard = Arc::clone(&self.update_gate).write_owned().await;
        let effect = self
            .resolve_metadata(id_or_name)
            .await
            .ok_or_else(|| DomainError::not_found(ResourceKind::Effect, id_or_name))?;
        let approval = answer
            .allowed
            .then(|| approval_for(&effect, answer))
            .transpose()?;

        let registry = self.registry.read().await;
        let base_generation = registry.generation();
        let mut candidate = registry.clone();
        drop(registry);
        let mut approvals = candidate.network_approvals().clone();
        approvals.set(effect.id, approval);
        candidate.set_network_approvals(approvals.clone());
        let metadata = candidate_metadata(&candidate, effect.id)?;

        let mut publication = EffectRegistryUpdate {
            pending_file: None,
            update_guard,
            registry: Arc::clone(&self.registry),
            base_generation,
            candidate,
            report: RescanReport {
                updated: 1,
                ..RescanReport::default()
            },
        }
        .prepare_publication()
        .await?;
        // Saved once nothing can refuse the update, so the file never allows
        // an effect the catalog does not.
        self.identity.network_approvals.save(&approvals)?;
        let report = publication.publish();
        super::invalidate_active_zones(self).await?;
        self.publish_registry_update(&report);
        tracing::info!(
            effect = %metadata.name,
            effect_id = %metadata.id,
            allowed = metadata.network.allowed,
            sites = metadata.network.sites.len(),
            "The owner answered an effect's request for network access"
        );
        Ok(metadata)
    }
}

fn candidate_metadata(
    registry: &hypercolor_core::effect::EffectRegistry,
    id: EffectId,
) -> Result<EffectMetadata, DomainError> {
    registry
        .get(&id)
        .map(|entry| entry.metadata.clone())
        .ok_or_else(|| {
            DomainError::Internal(anyhow::anyhow!(
                "effect {id} left the catalog while answered"
            ))
        })
}

fn approval_for(
    effect: &EffectMetadata,
    answer: &SetEffectNetworkAccessRequest,
) -> Result<NetworkApproval, DomainError> {
    if effect.network.is_empty() {
        return Err(DomainError::validation(format!(
            "'{}' does not ask for network access",
            effect.name
        )));
    }
    let asked = NetworkApproval::for_request(effect);
    let shown = NetworkApproval {
        sites: answer.sites.iter().cloned().collect::<BTreeSet<_>>(),
        private_inputs: answer.private_inputs.iter().copied().collect(),
    };
    if asked != shown {
        return Err(DomainError::conflict(format!(
            "'{}' now asks for something different; read what it asks for and answer again",
            effect.name
        )));
    }
    Ok(asked)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use hypercolor_types::api::effects::SetEffectNetworkAccessRequest;
    use hypercolor_types::effect::EffectMetadata;
    use hypercolor_types::effect_network::PrivateInput;

    use super::NetworkApprovalFile;
    use crate::app_state::{AppState, AppStateBuilder};
    use crate::domain::DomainError;

    const ASKS: &str = r#"<meta network-access="api.weather.gov" />"#;

    fn daemon(data_dir: &Path) -> AppState {
        AppStateBuilder::new(data_dir.to_path_buf()).build()
    }

    async fn install(state: &AppState, data_dir: &Path, head: &str) -> EffectMetadata {
        let folder = data_dir.join("effects/user");
        std::fs::create_dir_all(&folder).expect("effect folder");
        let html = format!(
            "<!DOCTYPE html><html><head><title>Forecast</title>{head}</head>\
             <body><canvas id=\"exCanvas\"></canvas><script>1</script></body></html>"
        );
        state
            .domains
            .effects
            .install_registry_file(&folder.join("forecast.html"), &html)
            .await
            .expect("effect should install")
            .metadata
    }

    fn yes(sites: &[&str], private_inputs: &[PrivateInput]) -> SetEffectNetworkAccessRequest {
        SetEffectNetworkAccessRequest {
            allowed: true,
            sites: sites
                .iter()
                .map(|site| site.parse().expect("site"))
                .collect(),
            private_inputs: private_inputs.to_vec(),
        }
    }

    #[tokio::test]
    async fn an_answer_takes_effect_and_outlives_a_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = daemon(dir.path());
        let effect = install(&state, dir.path(), ASKS).await;
        assert!(!effect.network.allowed);
        let id = effect.id.to_string();

        let mut events = state.event_bus.subscribe_all();
        let allowed = state
            .domains
            .effects
            .set_network_access(&id, &yes(&["api.weather.gov"], &[]))
            .await
            .expect("the owner may answer");
        assert!(allowed.network.allowed);
        assert!(
            std::iter::from_fn(|| events.try_recv().ok()).any(|event| matches!(
                event.event,
                hypercolor_types::event::HypercolorEvent::EffectRegistryUpdated { updated: 1, .. }
            )),
            "open pages hear about the answer"
        );
        drop(state);

        let restarted = daemon(dir.path());
        restarted
            .domains
            .effects
            .rescan_registry()
            .await
            .expect("rescan");
        let effects = &restarted.domains.effects;
        let found = effects.resolve_metadata(&id).await.expect("effect");
        assert!(found.network.allowed);

        let refused = SetEffectNetworkAccessRequest {
            allowed: false,
            sites: Vec::new(),
            private_inputs: Vec::new(),
        };
        let denied = effects
            .set_network_access(&id, &refused)
            .await
            .expect("the owner may take it back without repeating the question");
        assert!(!denied.network.allowed);
        assert!(!daemon_allows(dir.path(), &denied));
    }

    fn daemon_allows(data_dir: &Path, effect: &EffectMetadata) -> bool {
        NetworkApprovalFile::in_dir(data_dir).load().allow(effect)
    }

    #[tokio::test]
    async fn an_answer_to_an_outdated_question_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = daemon(dir.path());
        let shown = install(&state, dir.path(), ASKS).await;
        let id = shown.id.to_string();
        install(
            &state,
            dir.path(),
            r#"<meta network-access="api.weather.gov" /><meta input-reactive="true" />"#,
        )
        .await;

        let effects = &state.domains.effects;
        let error = effects
            .set_network_access(&id, &yes(&["api.weather.gov"], &[]))
            .await
            .expect_err("the owner was not shown the keyboard");
        assert!(matches!(error, DomainError::Conflict { .. }), "{error}");

        let answered = effects
            .set_network_access(&id, &yes(&["api.weather.gov"], &[PrivateInput::Keyboard]))
            .await
            .expect("the owner was shown everything");
        assert!(answered.network.allowed);
    }

    #[tokio::test]
    async fn an_effect_that_never_asked_cannot_be_allowed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = daemon(dir.path());
        let effect = install(&state, dir.path(), "").await;
        let error = state
            .domains
            .effects
            .set_network_access(&effect.id.to_string(), &yes(&[], &[]))
            .await
            .expect_err("there is nothing to allow");
        assert!(matches!(error, DomainError::Validation { .. }), "{error}");
    }

    #[test]
    fn a_damaged_file_allows_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = NetworkApprovalFile::in_dir(dir.path());
        std::fs::write(&file.0, b"{ not json").expect("write");
        assert_eq!(file.load(), super::NetworkApprovals::default());
    }
}
