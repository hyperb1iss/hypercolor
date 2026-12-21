//! Per-run network controller handoff. A controller remains released when
//! its layout changes. Devices added to a room later need an explicit release.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hypercolor_types::api::scene::{SceneDocument, ZoneResource};
use hypercolor_types::device::{
    ConnectionType, DeviceId, DeviceInfo, DeviceState, DriverTransportKind,
};
use hypercolor_types::event::{DisconnectReason, HypercolorEvent};
use hypercolor_types::scene::ZoneId;

use super::{DomainError, LayoutContext};
use crate::discovery::DiscoveryRuntime;
use crate::logical_devices::{LogicalDevice, LogicalDeviceKind};

#[derive(Default)]
pub(super) struct ZoneControl {
    released: Mutex<HashMap<DeviceId, ZoneId>>,
    opening: Mutex<HashMap<DeviceId, usize>>,
    workflow: tokio::sync::Mutex<()>,
}

// Admission spans backend open through lifecycle publication, including
// temporary identify and paired devices with no discovery connect fence.
pub(crate) struct ConnectionLease(Arc<ZoneControl>, DeviceId);

impl Drop for ConnectionLease {
    fn drop(&mut self) {
        let mut opening = self.0.opening();
        if let Some(count) = opening.get_mut(&self.1) {
            *count -= 1;
            if *count == 0 {
                opening.remove(&self.1);
            }
        }
    }
}

impl ZoneControl {
    fn opening(&self) -> MutexGuard<'_, HashMap<DeviceId, usize>> {
        self.opening.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn released(&self) -> MutexGuard<'_, HashMap<DeviceId, ZoneId>> {
        self.released.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl LayoutContext {
    pub(crate) fn is_released(&self, id: DeviceId) -> bool {
        self.control.released().contains_key(&id)
    }

    pub(crate) fn connection_lease(&self, id: DeviceId) -> Option<ConnectionLease> {
        let mut opening = self.control.opening();
        if self.is_released(id) {
            return None;
        }
        *opening.entry(id).or_default() += 1;
        Some(ConnectionLease(Arc::clone(&self.control), id))
    }

    pub(crate) async fn released_devices(
        &self,
        runtime: &DiscoveryRuntime,
        zone: &ZoneResource,
    ) -> Vec<String> {
        let logical = runtime.logical_devices.read().await;
        let released = self.control.released();
        sorted_ids(released.iter().filter_map(|(&id, &origin)| {
            (origin == zone.id
                || zone.members.iter().any(|m| {
                    logical
                        .get(&m.device_id)
                        .is_some_and(|entry| entry.physical_device_id == id)
                }))
            .then_some(id)
        }))
    }

    pub(crate) async fn set_zone_control(
        &self,
        runtime: DiscoveryRuntime,
        output: crate::domain::output::OutputContext,
        document: SceneDocument,
        zone: ZoneResource,
        release: bool,
    ) -> Result<(Vec<String>, Vec<String>), DomainError> {
        let layout = self.clone();
        // Finish revocation even if the MCP caller disconnects.
        crate::audit_log::spawn_attributed(async move {
            let _guard = layout.control.workflow.lock().await;
            let mut connected = HashSet::new();
            let targets = if release {
                layout
                    .release_targets(&runtime, &document, &zone, &mut connected)
                    .await?
            } else {
                layout.reclaim_targets(&runtime, &document, &zone).await?
            };
            layout
                .publication
                .scenes()
                .read_with_revision(|_, revision| {
                    if revision != document.revision {
                        return Err(DomainError::conflict(
                            "Zone changed during handoff. Inspect it and retry",
                        ));
                    }
                    let opening = layout.control.opening();
                    if targets.iter().any(|id| opening.contains_key(id)) {
                        return Err(DomainError::conflict(
                            "Controller is connecting. Retry after it finishes",
                        ));
                    }
                    let mut released = layout.control.released();
                    for &id in &targets {
                        if release {
                            released.insert(id, zone.id);
                        } else {
                            released.remove(&id);
                        }
                    }
                    Ok(())
                })
                .await?;
            let changed = sorted_ids(targets.iter().copied());
            let power = output.output_power_snapshot();
            let globally_released = power.session_release_active()
                || power.output_override == crate::output_power::OutputOverride::Stopped;
            if !targets.is_empty() && (release || !globally_released) {
                layout
                    .sync_connectivity(runtime.clone(), Some(targets))
                    .await;
            }
            for id in connected {
                runtime
                    .event_bus
                    .publish(HypercolorEvent::DeviceDisconnected {
                        device_id: id.to_string(),
                        reason: DisconnectReason::User,
                        will_retry: false,
                    });
            }
            Ok((changed, layout.released_devices(&runtime, &zone).await))
        })
        .await
        .map_err(|error| DomainError::Internal(error.into()))?
    }

    async fn reclaim_targets(
        &self,
        runtime: &DiscoveryRuntime,
        document: &SceneDocument,
        zone: &ZoneResource,
    ) -> Result<HashSet<DeviceId>, DomainError> {
        let logical = runtime.logical_devices.read().await.clone();
        let released = self.control.released().clone();
        let mut targets = HashSet::new();
        for (id, origin) in released {
            let mut current = document.zones.iter().filter(|z| {
                z.members.iter().any(|m| {
                    logical
                        .get(&m.device_id)
                        .is_some_and(|entry| entry.physical_device_id == id)
                })
            });
            let first = current.next();
            // A deleted zone cannot receive a reclaim command.
            if origin != zone.id
                && (document.zones.iter().any(|z| z.id == origin)
                    || first.is_none_or(|z| z.id != zone.id))
            {
                continue;
            }
            if current.next().is_some() {
                return Err(DomainError::conflict(format!(
                    "Controller {id} now serves multiple zones. Assign it to one zone before reclaiming it"
                )));
            }
            targets.insert(id);
        }
        Ok(targets)
    }

    async fn release_targets(
        &self,
        runtime: &DiscoveryRuntime,
        document: &SceneDocument,
        zone: &ZoneResource,
        connected: &mut HashSet<DeviceId>,
    ) -> Result<HashSet<DeviceId>, DomainError> {
        let logical = runtime.logical_devices.read().await.clone();
        let mut targets = HashSet::new();
        for tracked in runtime.device_registry.list().await {
            let info = &tracked.info;
            let id = info.id;
            if info.origin.transport != DriverTransportKind::Network
                || info.connection_type != ConnectionType::Network
                || !tracked.user_settings.enabled
                || tracked.state == DeviceState::Disabled
                || self.is_released(id)
            {
                continue;
            }
            let canonical = self
                .convergence
                .resolved_layout_device_id(runtime, info)
                .await;
            let belongs = |key: &str| {
                key == canonical || logical.get(key).is_some_and(|d| d.physical_device_id == id)
            };
            if !zone.members.iter().any(|m| belongs(&m.device_id)) {
                continue;
            }
            if document
                .zones
                .iter()
                .any(|z| z.id != zone.id && z.members.iter().any(|m| belongs(&m.device_id)))
                || !covers_controller(info, zone, &canonical, &logical)
            {
                return Err(DomainError::conflict(format!(
                    "Cannot release {} because it has outputs outside {}",
                    info.name, zone.name
                )));
            }
            if runtime
                .lifecycle_manager
                .lock()
                .await
                .connect_in_flight_since(id)
                .is_some()
                || runtime
                    .backend_manager
                    .lock()
                    .await
                    .is_direct_control_active(info.output_backend_id(), id)
            {
                return Err(DomainError::conflict(format!(
                    "{} is busy. Retry after it finishes",
                    info.name
                )));
            }
            if tracked.state.is_renderable() {
                connected.insert(id);
            }
            targets.insert(id);
        }
        Ok(targets)
    }
}

fn covers_controller(
    info: &DeviceInfo,
    zone: &ZoneResource,
    canonical: &str,
    logical: &HashMap<String, LogicalDevice>,
) -> bool {
    let segments = info
        .segments
        .iter()
        .filter(|s| s.led_count > 0)
        .collect::<Vec<_>>();
    !segments.is_empty()
        && segments.iter().all(|segment| {
            zone.members.iter().any(|m| {
                let full_device =
                    logical
                        .get(&m.device_id)
                        .map_or(m.device_id == canonical, |entry| {
                            entry.physical_device_id == info.id
                                && entry.kind == LogicalDeviceKind::Default
                        });
                full_device
                    && m.segment
                        .as_ref()
                        .map_or(segments.len() == 1, |name| *name == segment.name)
            })
        })
}

fn sorted_ids(ids: impl Iterator<Item = DeviceId>) -> Vec<String> {
    let mut out = ids.map(|id| id.to_string()).collect::<Vec<_>>();
    out.sort_unstable();
    out
}
