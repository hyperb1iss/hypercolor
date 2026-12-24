//! The owner's answers to effects that asked for network access.

use std::collections::{BTreeMap, BTreeSet};

use hypercolor_types::effect::{EffectId, EffectMetadata};
use hypercolor_types::effect_network::{PrivateInput, SiteName};
use serde::{Deserialize, Serialize};

/// What the owner was shown when they allowed one effect.
///
/// An effect keeps its id when its page changes, so the answer covers what
/// the question said and nothing more: a page that now names another site, or
/// reads something else private, has to ask again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkApproval {
    /// Sites the owner allowed.
    pub sites: BTreeSet<SiteName>,
    /// The private things the effect read at the time.
    #[serde(default)]
    pub private_inputs: BTreeSet<PrivateInput>,
}

impl NetworkApproval {
    /// The answer that allows exactly what `metadata` asks for.
    #[must_use]
    pub fn for_request(metadata: &EffectMetadata) -> Self {
        Self {
            sites: metadata.network.sites.iter().cloned().collect(),
            private_inputs: metadata.private_inputs().into_iter().collect(),
        }
    }

    fn covers(&self, metadata: &EffectMetadata) -> bool {
        metadata
            .network
            .sites
            .iter()
            .all(|site| self.sites.contains(site))
            && metadata
                .private_inputs()
                .iter()
                .all(|input| self.private_inputs.contains(input))
    }
}

/// Every effect the owner allowed onto the network, by effect id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NetworkApprovals(BTreeMap<uuid::Uuid, NetworkApproval>);

impl NetworkApprovals {
    /// Whether the owner allowed everything `metadata` asks for now.
    #[must_use]
    pub fn allow(&self, metadata: &EffectMetadata) -> bool {
        !metadata.network.is_empty()
            && self
                .0
                .get(&metadata.id.0)
                .is_some_and(|approval| approval.covers(metadata))
    }

    /// Save an answer, or forget it with `None`.
    pub fn set(&mut self, id: EffectId, approval: Option<NetworkApproval>) {
        match approval {
            Some(approval) => {
                self.0.insert(id.0, approval);
            }
            None => {
                self.0.remove(&id.0);
            }
        }
    }
}
