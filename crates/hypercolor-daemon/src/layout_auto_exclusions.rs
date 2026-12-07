//! Persisted exclusions for discovery-driven layout reconciliation.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::Path;

use anyhow::Context;
use hypercolor_types::scene::{ZoneId, ZoneRecord, ZoneRole};
use hypercolor_types::spatial::Output;
use serde::{Deserialize, Serialize};

use crate::persistence::{serialize_json_pretty, write_atomic};

/// Discovery auto-sync exclusion scope.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LayoutAutoExclusionKey {
    Layout(String),
    Zone(ZoneId),
}

impl LayoutAutoExclusionKey {
    pub fn layout(layout_id: impl Into<String>) -> Self {
        Self::Layout(layout_id.into())
    }

    #[must_use]
    pub const fn zone(zone_id: ZoneId) -> Self {
        Self::Zone(zone_id)
    }

    fn sort_key(&self) -> String {
        match self {
            Self::Layout(layout_id) => format!("layout:{layout_id}"),
            Self::Zone(zone_id) => format!("zone:{zone_id}"),
        }
    }
}

impl fmt::Display for LayoutAutoExclusionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Layout(layout_id) => write!(f, "layout:{layout_id}"),
            Self::Zone(zone_id) => write!(f, "zone:{zone_id}"),
        }
    }
}

/// In-memory layout exclusion store keyed by layout or zone.
pub type LayoutAutoExclusionStore = HashMap<LayoutAutoExclusionKey, HashSet<String>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedLayoutAutoExclusionEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layout_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    zone_id: Option<ZoneId>,
    #[serde(default)]
    excluded_device_ids: Vec<String>,
}

impl PersistedLayoutAutoExclusionEntry {
    fn key(&self) -> Option<LayoutAutoExclusionKey> {
        if self.scope.as_deref() == Some("zone") || self.zone_id.is_some() {
            return self.zone_id.map(LayoutAutoExclusionKey::zone);
        }

        self.layout_id
            .as_ref()
            .filter(|layout_id| !layout_id.trim().is_empty())
            .map(|layout_id| LayoutAutoExclusionKey::layout(layout_id.clone()))
    }

    fn from_key(key: &LayoutAutoExclusionKey, excluded_device_ids: Vec<String>) -> Self {
        match key {
            LayoutAutoExclusionKey::Layout(layout_id) => Self {
                scope: None,
                layout_id: Some(layout_id.clone()),
                zone_id: None,
                excluded_device_ids,
            },
            LayoutAutoExclusionKey::Zone(zone_id) => Self {
                scope: Some("zone".to_owned()),
                layout_id: None,
                zone_id: Some(*zone_id),
                excluded_device_ids,
            },
        }
    }

    fn sort_key(&self) -> String {
        self.key().map_or_else(String::new, |key| key.sort_key())
    }
}

/// Load persisted layout auto-exclusions from disk.
///
/// Missing files return an empty store. Files from before zones were the
/// rig's name a scene beside each zone, and a saved scene kept the zone ids
/// of the scene it was taken from, so one zone can have an entry per scene.
/// Its exclusions are all of theirs: each device was taken out on purpose.
pub fn load(path: &Path) -> anyhow::Result<LayoutAutoExclusionStore> {
    if !path.exists() {
        return Ok(HashMap::new());
    }

    let raw = fs::read_to_string(path).with_context(|| {
        format!(
            "failed to read layout auto-exclusions at {}",
            path.display()
        )
    })?;
    let entries: Vec<PersistedLayoutAutoExclusionEntry> =
        serde_json::from_str(&raw).with_context(|| {
            format!(
                "failed to parse layout auto-exclusions at {}",
                path.display()
            )
        })?;

    let mut out = LayoutAutoExclusionStore::with_capacity(entries.len());
    for entry in entries {
        let Some(key) = entry.key() else {
            continue;
        };
        let excluded_device_ids = entry
            .excluded_device_ids
            .into_iter()
            .filter(|device_id| !device_id.trim().is_empty())
            .collect::<HashSet<_>>();
        if !excluded_device_ids.is_empty() {
            out.entry(key).or_default().extend(excluded_device_ids);
        }
    }

    Ok(out)
}

/// Move exclusions under a zone the rig does not have to its primary zone,
/// in the store and in the file at `path`.
///
/// Zones used to be each scene's own, and when the rig took one scene's, the
/// others' ids went out of use. A device stays out of the zone that discovery
/// adds to, which is the primary one, unless a zone of the rig holds it.
pub(crate) fn rehome(path: &Path, store: &mut LayoutAutoExclusionStore, zones: &[ZoneRecord]) {
    let Some(primary) = zones.iter().find(|zone| zone.role == ZoneRole::Primary) else {
        return;
    };
    let orphaned = store
        .extract_if(|key, _| {
            matches!(key, LayoutAutoExclusionKey::Zone(id) if zones.iter().all(|zone| zone.id != *id))
        })
        .flat_map(|(_, device_ids)| device_ids)
        .collect::<HashSet<_>>();
    if orphaned.is_empty() {
        return;
    }
    let held = zones
        .iter()
        .flat_map(|zone| &zone.layout.zones)
        .map(|output| &output.device_id)
        .collect::<HashSet<_>>();
    let kept_out = orphaned
        .into_iter()
        .filter(|device_id| !held.contains(device_id))
        .collect::<HashSet<_>>();
    tracing::info!(
        zone_id = %primary.id,
        devices = kept_out.len(),
        "Moved the devices kept out of zones that are gone to the primary zone"
    );
    if !kept_out.is_empty() {
        store
            .entry(LayoutAutoExclusionKey::zone(primary.id))
            .or_default()
            .extend(kept_out);
    }
    if let Err(error) = serialize(store).and_then(|bytes| Ok(write_atomic(path, &bytes)?)) {
        tracing::warn!(
            path = %path.display(),
            %error,
            "Failed to save the moved layout auto-exclusions"
        );
    }
}

pub(crate) fn serialize(store: &LayoutAutoExclusionStore) -> anyhow::Result<Vec<u8>> {
    let mut entries = store
        .iter()
        .filter_map(|(key, device_ids)| {
            if device_ids.is_empty() {
                return None;
            }

            let mut excluded_device_ids = device_ids.iter().cloned().collect::<Vec<_>>();
            excluded_device_ids.sort();
            Some(PersistedLayoutAutoExclusionEntry::from_key(
                key,
                excluded_device_ids,
            ))
        })
        .collect::<Vec<_>>();
    entries.sort_by_key(PersistedLayoutAutoExclusionEntry::sort_key);

    serialize_json_pretty(&entries).context("failed to serialize layout auto-exclusions")
}

/// Merge intentional device removals from a saved layout edit into the exclusion set.
///
/// Devices that were present before the save and are absent afterward are treated as
/// intentionally removed and become excluded from future discovery-driven layout
/// reconciliation. Any device that appears in the saved layout is removed from the
/// exclusion set.
#[must_use]
pub fn reconcile_layout_device_exclusions(
    previous_zones: &[Output],
    updated_zones: &[Output],
    existing_exclusions: &HashSet<String>,
) -> HashSet<String> {
    let previous_device_ids = zone_device_ids(previous_zones);
    let updated_device_ids = zone_device_ids(updated_zones);
    let mut next = existing_exclusions.clone();

    for device_id in previous_device_ids.difference(&updated_device_ids) {
        next.insert((*device_id).clone());
    }

    for device_id in &updated_device_ids {
        next.remove(device_id);
    }

    next
}

fn zone_device_ids(zones: &[Output]) -> HashSet<String> {
    zones
        .iter()
        .map(|zone| zone.device_id.clone())
        .collect::<HashSet<_>>()
}
