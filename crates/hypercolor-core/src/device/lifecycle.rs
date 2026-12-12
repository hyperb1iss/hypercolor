//! Device lifecycle orchestration and action planning.
//!
//! [`DeviceLifecycleManager`] coordinates per-device state machines and emits
//! high-level actions for async runtime code (daemon/API) to execute.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use hypercolor_driver_api::DiscoveryConnectBehavior;
use hypercolor_types::device::{
    DeviceError, DeviceFingerprint, DeviceHandle, DeviceId, DeviceIdentifier, DeviceInfo,
    DeviceState,
};

use super::state_machine::{DeviceStateMachine, FlapEscalation, ReconnectPolicy};

const DEFAULT_MAX_RECONNECT_ATTEMPTS: u32 = 6;
const CONNECT_IN_FLIGHT_STALE_AFTER: Duration = Duration::from_mins(1);

/// Action emitted by [`DeviceLifecycleManager`] for runtime execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleAction {
    /// Connect a physical device and map it for frame routing.
    Connect {
        device_id: DeviceId,
        backend_id: String,
        layout_device_id: String,
    },

    /// Disconnect a physical device.
    Disconnect {
        device_id: DeviceId,
        backend_id: String,
    },

    /// Explicit map action (kept for future split connect/map runtimes).
    Map {
        layout_device_id: String,
        backend_id: String,
        device_id: DeviceId,
    },

    /// Remove a layout->device mapping.
    Unmap { layout_device_id: String },

    /// Spawn or reschedule reconnect task.
    SpawnReconnect {
        device_id: DeviceId,
        delay: Duration,
    },

    /// Cancel reconnect task if one exists.
    CancelReconnect { device_id: DeviceId },
}

/// What a complete scan's miss did to a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryMiss {
    /// The device is live and had a miss to spare, so it stays as it is.
    Tolerated,
    /// The device is gone; these actions retire it.
    Retired(Vec<LifecycleAction>),
}

struct ManagedDevice {
    state_machine: DeviceStateMachine,
    backend_id: String,
    layout_device_id: String,
    identifier: DeviceIdentifier,
    connect_behavior: DiscoveryConnectBehavior,
    /// Complete scans in a row that did not see the device.
    missed_scans: u32,
}

/// Pure lifecycle coordinator for discovered devices.
///
/// Owns one [`DeviceStateMachine`] per tracked device and returns actions for
/// async executors. This keeps the manager deterministic and easy to unit test.
pub struct DeviceLifecycleManager {
    devices: HashMap<DeviceId, ManagedDevice>,
    connect_in_flight: HashMap<DeviceId, Instant>,
    reconnect_scheduled: HashSet<DeviceId>,
    reconnect_policy: ReconnectPolicy,
    connect_in_flight_stale_after: Duration,
}

impl Default for DeviceLifecycleManager {
    fn default() -> Self {
        let reconnect_policy = ReconnectPolicy {
            max_attempts: Some(DEFAULT_MAX_RECONNECT_ATTEMPTS),
            ..ReconnectPolicy::default()
        };
        Self {
            devices: HashMap::new(),
            connect_in_flight: HashMap::new(),
            reconnect_scheduled: HashSet::new(),
            reconnect_policy,
            connect_in_flight_stale_after: CONNECT_IN_FLIGHT_STALE_AFTER,
        }
    }
}

impl DeviceLifecycleManager {
    /// Create an empty lifecycle manager.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a lifecycle manager with a custom reconnect policy.
    #[must_use]
    pub fn with_reconnect_policy(reconnect_policy: ReconnectPolicy) -> Self {
        Self {
            devices: HashMap::new(),
            connect_in_flight: HashMap::new(),
            reconnect_scheduled: HashSet::new(),
            reconnect_policy,
            connect_in_flight_stale_after: CONNECT_IN_FLIGHT_STALE_AFTER,
        }
    }

    /// Override the stale in-flight connect age.
    #[must_use]
    pub fn with_connect_in_flight_stale_after(mut self, stale_after: Duration) -> Self {
        self.connect_in_flight_stale_after = stale_after;
        self
    }

    /// Number of tracked devices.
    #[must_use]
    pub fn tracked_device_count(&self) -> usize {
        self.devices.len()
    }

    /// Snapshot tracked device IDs.
    #[must_use]
    pub fn tracked_device_ids(&self) -> Vec<DeviceId> {
        self.devices.keys().copied().collect()
    }

    /// Return the current state for a tracked device.
    #[must_use]
    pub fn state(&self, device_id: DeviceId) -> Option<DeviceState> {
        self.devices
            .get(&device_id)
            .map(|managed| managed.state_machine.state().clone())
    }

    /// Return the deterministic layout device ID for a tracked device.
    #[must_use]
    pub fn layout_device_id_for(&self, device_id: DeviceId) -> Option<&str> {
        self.devices
            .get(&device_id)
            .map(|managed| managed.layout_device_id.as_str())
    }

    /// Re-point a managed device onto a new layout binding id.
    ///
    /// A portable re-bind changes a device's identity while it may be
    /// live; without this, routing keeps mapping frames to the layout id
    /// the device carried before the re-bind. Returns the backend id and
    /// the previous layout id when the device is managed.
    pub fn rebind_layout_device_id(
        &mut self,
        device_id: DeviceId,
        layout_device_id: impl Into<String>,
    ) -> Option<(String, String)> {
        let managed = self.devices.get_mut(&device_id)?;
        let previous = std::mem::replace(&mut managed.layout_device_id, layout_device_id.into());
        Some((managed.backend_id.clone(), previous))
    }

    /// Handle a discovered or reappeared device.
    ///
    /// Creates lifecycle tracking for new devices and emits `Connect` when
    /// the device is in `Known` state.
    pub fn on_discovered(
        &mut self,
        device_id: DeviceId,
        device_info: &DeviceInfo,
        fingerprint: Option<&DeviceFingerprint>,
    ) -> Vec<LifecycleAction> {
        self.on_discovered_with_behavior(
            device_id,
            device_info,
            fingerprint,
            DiscoveryConnectBehavior::AutoConnect,
        )
    }

    /// Handle a discovered or reappeared device with explicit connect behavior.
    pub fn on_discovered_with_behavior(
        &mut self,
        device_id: DeviceId,
        device_info: &DeviceInfo,
        fingerprint: Option<&DeviceFingerprint>,
        connect_behavior: DiscoveryConnectBehavior,
    ) -> Vec<LifecycleAction> {
        let backend_id = device_info.output_backend_id().to_ascii_lowercase();
        let layout_device_id = Self::layout_device_id_with_fingerprint(device_info, fingerprint);
        let connect_already_in_flight = self.connect_in_flight.contains_key(&device_id);
        let mut mark_connect_in_flight = false;

        let actions = {
            let managed = self.devices.entry(device_id).or_insert_with(|| {
                let identifier = Self::identifier_for_device(device_info, fingerprint);
                ManagedDevice {
                    state_machine: DeviceStateMachine::with_policy(
                        identifier.clone(),
                        self.reconnect_policy.clone(),
                    ),
                    backend_id: backend_id.clone(),
                    layout_device_id: layout_device_id.clone(),
                    identifier,
                    connect_behavior,
                    missed_scans: 0,
                }
            });

            managed.backend_id = backend_id;
            managed.layout_device_id = layout_device_id;
            managed.connect_behavior = connect_behavior;

            let mut actions = Vec::new();
            if self.reconnect_scheduled.remove(&device_id) {
                actions.push(LifecycleAction::CancelReconnect { device_id });
            }

            let previous_state = managed.state_machine.state().clone();
            if !managed.connect_behavior.should_auto_connect() {
                match previous_state {
                    DeviceState::Connected | DeviceState::Active => {
                        managed.state_machine.on_hot_unplug();
                        actions.push(Self::disconnect_action(device_id, managed));
                        actions.push(LifecycleAction::Unmap {
                            layout_device_id: managed.layout_device_id.clone(),
                        });
                    }
                    DeviceState::Reconnecting => {
                        managed.state_machine.on_hot_unplug();
                    }
                    DeviceState::Known | DeviceState::Disabled => {}
                }
                return actions;
            }

            if matches!(
                managed.state_machine.state(),
                DeviceState::Known | DeviceState::Reconnecting
            ) && !connect_already_in_flight
            {
                actions.push(Self::connect_action(device_id, managed));
                mark_connect_in_flight = true;
            }

            actions
        };

        if mark_connect_in_flight {
            self.mark_connect_in_flight(device_id);
        }

        actions
    }

    /// Build a recovery connect action for a Known device whose previous
    /// connect guard survived beyond the async task that owned it.
    #[must_use]
    pub fn retry_stale_known_connect(&mut self, device_id: DeviceId) -> Option<LifecycleAction> {
        let action = {
            let started_at = self.connect_in_flight.get(&device_id)?;
            if started_at.elapsed() < self.connect_in_flight_stale_after {
                return None;
            }

            let managed = self.devices.get(&device_id)?;
            if *managed.state_machine.state() != DeviceState::Known
                || !managed.connect_behavior.should_auto_connect()
            {
                return None;
            }

            Self::connect_action(device_id, managed)
        };

        self.mark_connect_in_flight(device_id);
        Some(action)
    }

    fn mark_connect_in_flight(&mut self, device_id: DeviceId) {
        self.connect_in_flight.insert(device_id, Instant::now());
    }

    #[must_use]
    fn connect_in_flight(&self, device_id: DeviceId) -> bool {
        self.connect_in_flight.contains_key(&device_id)
    }

    /// When the connect this manager is waiting on for `device_id` was
    /// issued, or `None` when no connect is in flight.
    ///
    /// A device retired meanwhile has none, and a reissued connect carries
    /// a later instant, so a connect can tell whether it is still wanted.
    #[must_use]
    pub fn connect_in_flight_since(&self, device_id: DeviceId) -> Option<Instant> {
        self.connect_in_flight.get(&device_id).copied()
    }

    /// Transition a device to connected after a successful backend connect.
    pub fn on_connected(
        &mut self,
        device_id: DeviceId,
    ) -> Result<Vec<LifecycleAction>, DeviceError> {
        self.connect_in_flight.remove(&device_id);
        let reconnect_canceled = self.reconnect_scheduled.remove(&device_id);
        let managed = self.managed_mut(device_id)?;

        let handle = DeviceHandle::new(managed.identifier.clone(), managed.backend_id.clone());
        managed.state_machine.on_connected(handle)?;

        let mut actions = Vec::new();
        if reconnect_canceled {
            actions.push(LifecycleAction::CancelReconnect { device_id });
        }
        Ok(actions)
    }

    /// Handle backend connect failure by entering reconnect mode.
    pub fn on_connect_failed(
        &mut self,
        device_id: DeviceId,
    ) -> Result<Vec<LifecycleAction>, DeviceError> {
        self.connect_in_flight.remove(&device_id);
        let delay = {
            let managed = self.managed_mut(device_id)?;
            managed.state_machine.on_connect_failed()?
        };
        self.reconnect_scheduled.insert(device_id);
        Ok(vec![LifecycleAction::SpawnReconnect { device_id, delay }])
    }

    /// Handle a backend connect failure that should not be retried automatically.
    pub fn on_connect_abandoned(
        &mut self,
        device_id: DeviceId,
    ) -> Result<Vec<LifecycleAction>, DeviceError> {
        self.connect_in_flight.remove(&device_id);
        let reconnect_canceled = self.reconnect_scheduled.remove(&device_id);
        let managed = self.managed_mut(device_id)?;
        managed.state_machine.on_connect_abandoned();

        let mut actions = Vec::new();
        if reconnect_canceled {
            actions.push(LifecycleAction::CancelReconnect { device_id });
        }
        Ok(actions)
    }

    /// Mark that at least one frame was successfully written.
    pub fn on_frame_success(&mut self, device_id: DeviceId) -> Result<(), DeviceError> {
        let managed = self.managed_mut(device_id)?;
        managed.state_machine.on_frame_success()
    }

    /// Handle a communication failure and schedule reconnect.
    ///
    /// A failure shortly after a reconnect keeps growing the backoff; see
    /// [`DeviceStateMachine::on_comm_error`].
    pub fn on_comm_error(
        &mut self,
        device_id: DeviceId,
    ) -> Result<Vec<LifecycleAction>, DeviceError> {
        self.on_comm_error_at(device_id, Instant::now())
    }

    /// [`Self::on_comm_error`] with an explicit clock reading.
    pub fn on_comm_error_at(
        &mut self,
        device_id: DeviceId,
        now: Instant,
    ) -> Result<Vec<LifecycleAction>, DeviceError> {
        self.reconnect_after(device_id, |state_machine| {
            state_machine.on_comm_error_at(now)
        })
    }

    /// Rebuild a working session because its driver asked for it.
    ///
    /// Unlike [`Self::on_comm_error`] this is not a fault, so it retries at
    /// the initial delay and leaves the flap streak alone. See
    /// [`DeviceStateMachine::on_reconnect_requested`].
    pub fn on_reconnect_requested(
        &mut self,
        device_id: DeviceId,
    ) -> Result<Vec<LifecycleAction>, DeviceError> {
        self.reconnect_after(device_id, DeviceStateMachine::on_reconnect_requested)
    }

    fn reconnect_after(
        &mut self,
        device_id: DeviceId,
        transition: impl FnOnce(&mut DeviceStateMachine) -> Result<(), DeviceError>,
    ) -> Result<Vec<LifecycleAction>, DeviceError> {
        self.connect_in_flight.remove(&device_id);
        let (disconnect_action, unmap_action, next_retry_delay) = {
            let managed = self.managed_mut(device_id)?;
            transition(&mut managed.state_machine)?;
            (
                Self::disconnect_action(device_id, managed),
                LifecycleAction::Unmap {
                    layout_device_id: managed.layout_device_id.clone(),
                },
                managed
                    .state_machine
                    .reconnect_status()
                    .map(|status| status.next_retry),
            )
        };

        let mut actions = vec![disconnect_action, unmap_action];

        if let Some(delay) = next_retry_delay {
            self.reconnect_scheduled.insert(device_id);
            actions.push(LifecycleAction::SpawnReconnect { device_id, delay });
        }

        Ok(actions)
    }

    /// Reconnects in a row that failed again before proving stable.
    #[must_use]
    pub fn flap_count(&self, device_id: DeviceId) -> Option<u32> {
        self.devices
            .get(&device_id)
            .map(|managed| managed.state_machine.flap_count())
    }

    /// Whether the device's flap streak has already been escalated.
    #[must_use]
    pub fn is_flapping(&self, device_id: DeviceId) -> bool {
        self.devices
            .get(&device_id)
            .is_some_and(|managed| managed.state_machine.is_flapping())
    }

    /// Take the one-shot report raised when a device's flap streak crossed
    /// the escalation threshold. See [`DeviceStateMachine::take_flap_escalation`].
    pub fn take_flap_escalation(&mut self, device_id: DeviceId) -> Option<FlapEscalation> {
        self.devices
            .get_mut(&device_id)?
            .state_machine
            .take_flap_escalation()
    }

    /// Build a reconnect connect action after retry delay elapses.
    #[must_use]
    pub fn on_reconnect_attempt(&mut self, device_id: DeviceId) -> Option<LifecycleAction> {
        if self.connect_in_flight(device_id) {
            return None;
        }

        let action = {
            let managed = self.devices.get(&device_id)?;
            if *managed.state_machine.state() != DeviceState::Reconnecting {
                return None;
            }
            Self::connect_action(device_id, managed)
        };

        self.mark_connect_in_flight(device_id);
        Some(action)
    }

    /// Update reconnect backoff after a failed retry attempt.
    pub fn on_reconnect_failed(
        &mut self,
        device_id: DeviceId,
    ) -> Result<Vec<LifecycleAction>, DeviceError> {
        self.connect_in_flight.remove(&device_id);
        let next_delay = {
            let managed = self.managed_mut(device_id)?;
            managed.state_machine.on_reconnect_failed()
        };

        let mut actions = Vec::new();
        match next_delay {
            Some(delay) => {
                self.reconnect_scheduled.insert(device_id);
                actions.push(LifecycleAction::SpawnReconnect { device_id, delay });
            }
            None => {
                if self.reconnect_scheduled.remove(&device_id) {
                    actions.push(LifecycleAction::CancelReconnect { device_id });
                }
            }
        }

        Ok(actions)
    }

    /// Record that a scan saw a device, which starts its misses over.
    ///
    /// Only a scanner's report counts. Reconciling a device that is already
    /// tracked goes through [`Self::on_discovered_with_behavior`] and leaves
    /// the count alone, so a layout edit cannot hide a device that left.
    pub fn on_discovery_seen(&mut self, device_id: DeviceId) {
        if let Some(managed) = self.devices.get_mut(&device_id) {
            managed.missed_scans = 0;
        }
    }

    /// Handle a complete scan that did not see a device.
    ///
    /// A live device (renderable or reconnecting) rides out `tolerated`
    /// misses in a row, and the next one retires it as
    /// [`Self::on_device_vanished`] would. A device that is not live retires
    /// on its first miss. [`Self::on_discovery_seen`] starts the count over.
    pub fn on_discovery_miss(&mut self, device_id: DeviceId, tolerated: u32) -> DiscoveryMiss {
        let Some(managed) = self.devices.get_mut(&device_id) else {
            return DiscoveryMiss::Retired(Vec::new());
        };
        let state = managed.state_machine.state();
        let live = state.is_renderable() || *state == DeviceState::Reconnecting;
        if live && managed.missed_scans < tolerated {
            managed.missed_scans += 1;
            return DiscoveryMiss::Tolerated;
        }
        DiscoveryMiss::Retired(self.on_device_vanished(device_id))
    }

    /// Handle disappearance from discovery scan or hot-unplug event.
    pub fn on_device_vanished(&mut self, device_id: DeviceId) -> Vec<LifecycleAction> {
        let Some(managed) = self.devices.get_mut(&device_id) else {
            return Vec::new();
        };

        let previous = managed.state_machine.state().clone();
        managed.state_machine.on_hot_unplug();
        self.connect_in_flight.remove(&device_id);

        let mut actions = vec![LifecycleAction::Unmap {
            layout_device_id: managed.layout_device_id.clone(),
        }];

        if previous.is_renderable() {
            actions.insert(0, Self::disconnect_action(device_id, managed));
        }

        if self.reconnect_scheduled.remove(&device_id) {
            actions.push(LifecycleAction::CancelReconnect { device_id });
        }

        actions
    }

    /// User-driven disable transition.
    pub fn on_user_disable(
        &mut self,
        device_id: DeviceId,
    ) -> Result<Vec<LifecycleAction>, DeviceError> {
        let reconnect_canceled = self.reconnect_scheduled.remove(&device_id);
        self.connect_in_flight.remove(&device_id);
        let managed = self.managed_mut(device_id)?;
        let previous = managed.state_machine.state().clone();
        managed.state_machine.on_user_disable();

        let mut actions = vec![LifecycleAction::Unmap {
            layout_device_id: managed.layout_device_id.clone(),
        }];
        if previous.is_renderable() {
            actions.insert(0, Self::disconnect_action(device_id, managed));
        }
        if reconnect_canceled {
            actions.push(LifecycleAction::CancelReconnect { device_id });
        }
        Ok(actions)
    }

    /// User-driven enable transition.
    pub fn on_user_enable(
        &mut self,
        device_id: DeviceId,
    ) -> Result<Vec<LifecycleAction>, DeviceError> {
        let connect_already_in_flight = self.connect_in_flight(device_id);
        let mut mark_connect_in_flight = false;
        let action = {
            let managed = self.managed_mut(device_id)?;
            let was_disabled = *managed.state_machine.state() == DeviceState::Disabled;
            managed.state_machine.on_user_enable();

            if was_disabled
                && *managed.state_machine.state() == DeviceState::Known
                && managed.connect_behavior.should_auto_connect()
                && !connect_already_in_flight
            {
                mark_connect_in_flight = true;
                Some(Self::connect_action(device_id, managed))
            } else {
                None
            }
        };

        if mark_connect_in_flight {
            self.mark_connect_in_flight(device_id);
        }
        Ok(action.into_iter().collect())
    }

    /// Runtime-driven standby transition when a discovered device is not
    /// currently targeted by the active layout.
    pub fn on_runtime_deactivate(
        &mut self,
        device_id: DeviceId,
    ) -> Result<Vec<LifecycleAction>, DeviceError> {
        let reconnect_canceled = self.reconnect_scheduled.remove(&device_id);
        self.connect_in_flight.remove(&device_id);
        let managed = self.managed_mut(device_id)?;
        let previous = managed.state_machine.state().clone();

        let mut actions = Vec::new();
        match previous {
            DeviceState::Connected | DeviceState::Active => {
                managed.state_machine.on_hot_unplug();
                actions.push(Self::disconnect_action(device_id, managed));
                actions.push(LifecycleAction::Unmap {
                    layout_device_id: managed.layout_device_id.clone(),
                });
            }
            DeviceState::Reconnecting => {
                managed.state_machine.on_hot_unplug();
                actions.push(LifecycleAction::Unmap {
                    layout_device_id: managed.layout_device_id.clone(),
                });
            }
            DeviceState::Known | DeviceState::Disabled => {}
        }

        if reconnect_canceled {
            actions.push(LifecycleAction::CancelReconnect { device_id });
        }

        Ok(actions)
    }

    /// Derive a deterministic layout device ID from device origin and metadata.
    ///
    /// Fallback format: `<driver>:<normalized_name>`.
    #[must_use]
    pub fn layout_device_id(device_info: &DeviceInfo) -> String {
        let owner = Self::layout_owner_id(device_info);
        let name = sanitize_component(&device_info.name);
        format!("{owner}:{name}")
    }

    /// Derive the canonical layout device ID using the discovery fingerprint
    /// when one is available.
    #[must_use]
    pub fn canonical_layout_device_id(
        device_info: &DeviceInfo,
        fingerprint: Option<&DeviceFingerprint>,
    ) -> String {
        Self::layout_device_id_with_fingerprint(device_info, fingerprint)
    }

    fn managed_mut(&mut self, device_id: DeviceId) -> Result<&mut ManagedDevice, DeviceError> {
        self.devices
            .get_mut(&device_id)
            .ok_or_else(|| DeviceError::NotFound {
                device: device_id.to_string(),
            })
    }

    fn connect_action(device_id: DeviceId, managed: &ManagedDevice) -> LifecycleAction {
        LifecycleAction::Connect {
            device_id,
            backend_id: managed.backend_id.clone(),
            layout_device_id: managed.layout_device_id.clone(),
        }
    }

    fn disconnect_action(device_id: DeviceId, managed: &ManagedDevice) -> LifecycleAction {
        LifecycleAction::Disconnect {
            device_id,
            backend_id: managed.backend_id.clone(),
        }
    }

    fn layout_device_id_with_fingerprint(
        device_info: &DeviceInfo,
        fingerprint: Option<&DeviceFingerprint>,
    ) -> String {
        let owner = Self::layout_owner_id(device_info);
        let Some(fingerprint) = fingerprint else {
            return Self::layout_device_id(device_info);
        };
        let value = fingerprint.as_str().to_ascii_lowercase();

        if let Some(value) = value.strip_prefix("net:") {
            let owner_prefix = format!("{owner}:");
            if let Some(driver_scoped_value) = value.strip_prefix(&owner_prefix) {
                return format!("{owner}:{}", sanitize_component(driver_scoped_value));
            }
            return format!("{owner}:{value}");
        }

        if let Some(value) = value.strip_prefix("bridge:") {
            let owner_prefix = format!("{owner}:");
            if let Some(driver_scoped_value) = value.strip_prefix(&owner_prefix) {
                return format!("{owner}:{}", sanitize_component(driver_scoped_value));
            }
            return Self::layout_device_id(device_info);
        }

        if let Some(value) = value.strip_prefix("usb:") {
            let owner_prefix = format!("{owner}:");
            let value = value.strip_prefix(&owner_prefix).unwrap_or(value);
            return format!("{owner}:{}", sanitize_component(value));
        }

        if let Some(value) = value.strip_prefix("smbus:") {
            let owner_prefix = format!("{owner}:");
            let value = value.strip_prefix(&owner_prefix).unwrap_or(value);
            return format!("{owner}:{}", sanitize_component(value));
        }

        let owner_prefix = format!("{owner}:");
        if let Some(value) = value.strip_prefix(&owner_prefix) {
            return format!("{owner}:{}", sanitize_component(value));
        }

        Self::layout_device_id(device_info)
    }

    fn layout_owner_id(device_info: &DeviceInfo) -> String {
        let driver_id = device_info.driver_id().trim();
        let owner = if driver_id.is_empty() {
            device_info.output_backend_id().trim()
        } else {
            driver_id
        };
        sanitize_component(owner)
    }

    fn identifier_for_device(
        device_info: &DeviceInfo,
        fingerprint: Option<&DeviceFingerprint>,
    ) -> DeviceIdentifier {
        let backend_id = device_info.output_backend_id();
        if let Some(fingerprint) = fingerprint {
            let value = fingerprint.as_str().to_owned();
            let owner_prefix = format!("{}:", Self::layout_owner_id(device_info));
            if let Some(rest) = value.strip_prefix("smbus:") {
                let rest = rest.strip_prefix(&owner_prefix).unwrap_or(rest);
                let (bus_path, address) = rest.rsplit_once(':').map_or((rest, 0), |(bus, raw)| {
                    let address = u16::from_str_radix(raw, 16).unwrap_or(0);
                    (bus, address)
                });
                return DeviceIdentifier::SmBus {
                    bus_path: bus_path.to_owned(),
                    address,
                };
            }
            if let Some(rest) = value.strip_prefix("usb:") {
                let rest = rest.strip_prefix(&owner_prefix).unwrap_or(rest);
                let mut parts = rest.splitn(3, ':');
                if let (Some(raw_vendor), Some(raw_product), Some(identity_key)) =
                    (parts.next(), parts.next(), parts.next())
                    && let (Ok(vendor_id), Ok(product_id)) = (
                        u16::from_str_radix(raw_vendor, 16),
                        u16::from_str_radix(raw_product, 16),
                    )
                {
                    let identity_key = identity_key.trim();
                    return DeviceIdentifier::UsbHid {
                        vendor_id,
                        product_id,
                        serial: (!identity_key.is_empty() && identity_key != "unknown")
                            .then(|| identity_key.to_owned()),
                        usb_path: None,
                    };
                }
            }
            if let Some(rest) = value.strip_prefix("bridge:")
                && let Some((service, device_serial)) = rest.split_once(':')
            {
                return DeviceIdentifier::Bridge {
                    service: service.to_owned(),
                    device_serial: device_serial.to_owned(),
                };
            }
            if let Some(rest) = value.strip_prefix("net:") {
                let mdns_hostname = rest
                    .strip_prefix(&owner_prefix)
                    .map(ToOwned::to_owned)
                    .or_else(|| Some(device_info.name.clone()));
                return DeviceIdentifier::Network {
                    mac_address: rest.to_owned(),
                    last_ip: None,
                    mdns_hostname,
                };
            }
        }

        fallback_identifier(device_info, backend_id)
    }
}

fn fallback_identifier(device_info: &DeviceInfo, backend_id: &str) -> DeviceIdentifier {
    DeviceIdentifier::Network {
        mac_address: format!("{backend_id}:{}", device_info.id),
        last_ip: None,
        mdns_hostname: Some(device_info.name.clone()),
    }
}

fn sanitize_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_was_dash = false;

    for ch in input.trim().chars() {
        let mapped = if ch.is_ascii_alphanumeric() || ch == ':' || ch == '_' || ch == '-' {
            ch.to_ascii_lowercase()
        } else {
            '-'
        };

        if mapped == '-' {
            if prev_was_dash {
                continue;
            }
            prev_was_dash = true;
            out.push(mapped);
        } else {
            prev_was_dash = false;
            out.push(mapped);
        }
    }

    let out = out.trim_matches('-').to_owned();

    if out.is_empty() {
        "device".to_owned()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{DeviceLifecycleManager, LifecycleAction, ReconnectPolicy};
    use hypercolor_types::device::{
        ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceFamily, DeviceFingerprint,
        DeviceId, DeviceIdentifier, DeviceInfo, DeviceOrigin, DeviceState, DeviceTopologyHint,
        FingerprintNamespace, SegmentInfo,
    };
    use std::time::Duration;

    fn device_info(name: &str, family: DeviceFamily) -> DeviceInfo {
        let driver_id = family.id().into_owned();
        DeviceInfo {
            id: DeviceId::new(),
            name: name.to_owned(),
            vendor: "TestVendor".to_owned(),
            family,
            model: None,
            connection_type: ConnectionType::Network,
            origin: DeviceOrigin::native(driver_id, "output-backend", ConnectionType::Network),
            segments: vec![SegmentInfo {
                name: "Main".to_owned(),
                led_count: 16,
                topology: DeviceTopologyHint::Strip,
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            }],
            firmware_version: None,
            capabilities: DeviceCapabilities::default(),
        }
    }

    #[test]
    fn discovered_known_device_requests_connect() {
        let mut lifecycle = DeviceLifecycleManager::new();
        let info = device_info(
            "Network Fixture",
            DeviceFamily::new_static("net-driver", "Network Driver"),
        );
        let actions = lifecycle.on_discovered(
            info.id,
            &info,
            Some(&DeviceFingerprint::from_persisted(
                "net:aa:bb:cc:dd:ee:ff".to_owned(),
            )),
        );

        assert_eq!(actions.len(), 1);
        assert!(matches!(
            &actions[0],
            LifecycleAction::Connect {
                backend_id,
                layout_device_id,
                ..
            } if backend_id == "output-backend"
                && layout_device_id == "net-driver:aa:bb:cc:dd:ee:ff"
        ));
    }

    #[test]
    fn comm_error_emits_disconnect_unmap_and_reconnect() {
        let mut lifecycle = DeviceLifecycleManager::new();
        let info = device_info(
            "Recovering Fixture",
            DeviceFamily::new_static("net-driver", "Network Driver"),
        );
        lifecycle.on_discovered(info.id, &info, None);
        lifecycle
            .on_connected(info.id)
            .expect("connect transition should work");
        lifecycle
            .on_frame_success(info.id)
            .expect("frame success should transition active");

        let actions = lifecycle
            .on_comm_error(info.id)
            .expect("comm error should transition");

        assert!(
            actions
                .iter()
                .any(|action| matches!(action, LifecycleAction::Disconnect { .. }))
        );
        assert!(
            actions
                .iter()
                .any(|action| matches!(action, LifecycleAction::Unmap { .. }))
        );
        assert!(actions.iter().any(|action| matches!(
            action,
            LifecycleAction::SpawnReconnect { delay, .. }
            if *delay == Duration::from_secs(1)
        )));
        assert_eq!(lifecycle.state(info.id), Some(DeviceState::Reconnecting));
    }

    #[test]
    fn connect_failure_schedules_reconnect() {
        let mut lifecycle = DeviceLifecycleManager::new();
        let info = device_info(
            "Unreachable Device",
            DeviceFamily::new_static("net-driver", "Network Driver"),
        );
        lifecycle.on_discovered(info.id, &info, None);

        let actions = lifecycle
            .on_connect_failed(info.id)
            .expect("connect failure should be tracked");
        assert!(actions.iter().any(|action| matches!(
            action,
            LifecycleAction::SpawnReconnect { delay, .. }
            if *delay == Duration::from_secs(1)
        )));
        assert_eq!(lifecycle.state(info.id), Some(DeviceState::Reconnecting));
    }

    #[test]
    fn reconnect_failure_reschedules_and_exhaustion_cancels() {
        let mut lifecycle = DeviceLifecycleManager::with_reconnect_policy(ReconnectPolicy {
            initial_delay: Duration::from_millis(10),
            max_delay: Duration::from_millis(20),
            backoff_factor: 2.0,
            max_attempts: Some(2),
            jitter: 0.0,
        });
        let info = device_info(
            "Retry Fixture",
            DeviceFamily::new_static("net-driver", "Network Driver"),
        );
        lifecycle.on_discovered(
            info.id,
            &info,
            Some(&DeviceFingerprint::from_persisted(
                "net:office-node".to_owned(),
            )),
        );
        lifecycle
            .on_connected(info.id)
            .expect("connect transition should work");
        lifecycle
            .on_comm_error(info.id)
            .expect("comm error should transition");

        let actions = lifecycle
            .on_reconnect_failed(info.id)
            .expect("first reconnect failure should schedule");
        assert!(
            actions
                .iter()
                .any(|action| matches!(action, LifecycleAction::SpawnReconnect { .. }))
        );

        let exhaustion_actions = lifecycle
            .on_reconnect_failed(info.id)
            .expect("second reconnect failure should exhaust");
        assert!(
            exhaustion_actions
                .iter()
                .any(|action| matches!(action, LifecycleAction::CancelReconnect { .. }))
        );

        assert_eq!(lifecycle.state(info.id), Some(DeviceState::Known));
    }

    #[test]
    fn default_policy_eventually_exhausts_reconnects() {
        let mut lifecycle = DeviceLifecycleManager::new();
        let info = device_info(
            "Default Policy Device",
            DeviceFamily::new_static("net-driver", "Network Driver"),
        );
        lifecycle.on_discovered(info.id, &info, None);

        lifecycle
            .on_connect_failed(info.id)
            .expect("connect failure should transition to reconnecting");
        assert_eq!(lifecycle.state(info.id), Some(DeviceState::Reconnecting));

        for _ in 0..32 {
            lifecycle
                .on_reconnect_failed(info.id)
                .expect("reconnect failure update should succeed");
            if lifecycle.state(info.id) == Some(DeviceState::Known) {
                break;
            }
        }

        assert_eq!(
            lifecycle.state(info.id),
            Some(DeviceState::Known),
            "default reconnect policy should stop retrying after bounded attempts"
        );
    }

    #[test]
    fn disable_then_enable_reconnects_known_device() {
        let mut lifecycle = DeviceLifecycleManager::new();
        let info = device_info(
            "Toggle Fixture",
            DeviceFamily::new_static("net-driver", "Network Driver"),
        );
        lifecycle.on_discovered(info.id, &info, None);
        lifecycle
            .on_connected(info.id)
            .expect("connect transition should work");

        let disable_actions = lifecycle
            .on_user_disable(info.id)
            .expect("disable should be valid");
        assert!(
            disable_actions
                .iter()
                .any(|action| matches!(action, LifecycleAction::Disconnect { .. }))
        );
        assert_eq!(lifecycle.state(info.id), Some(DeviceState::Disabled));

        let enable_actions = lifecycle
            .on_user_enable(info.id)
            .expect("enable should be valid");
        assert!(
            enable_actions
                .iter()
                .any(|action| matches!(action, LifecycleAction::Connect { .. }))
        );
        assert_eq!(lifecycle.state(info.id), Some(DeviceState::Known));
    }

    #[test]
    fn vanished_active_device_requests_disconnect_and_unmap() {
        let mut lifecycle = DeviceLifecycleManager::new();
        let info = device_info(
            "Vanishing Fixture",
            DeviceFamily::new_static("net-driver", "Network Driver"),
        );
        lifecycle.on_discovered(info.id, &info, None);
        lifecycle
            .on_connected(info.id)
            .expect("connect transition should work");
        lifecycle
            .on_frame_success(info.id)
            .expect("frame success should transition active");

        let actions = lifecycle.on_device_vanished(info.id);
        assert!(
            actions
                .iter()
                .any(|action| matches!(action, LifecycleAction::Disconnect { .. }))
        );
        assert!(
            actions
                .iter()
                .any(|action| matches!(action, LifecycleAction::Unmap { .. }))
        );
        assert_eq!(lifecycle.state(info.id), Some(DeviceState::Known));
    }

    #[test]
    fn layout_id_falls_back_to_driver_prefix_and_normalized_name() {
        let info = device_info("My Test Device", DeviceFamily::named("Mock"));
        let layout_id = DeviceLifecycleManager::layout_device_id(&info);
        assert_eq!(layout_id, "mock:my-test-device");
    }

    #[test]
    fn network_fingerprints_use_driver_prefix_without_driver_special_cases() {
        let info = device_info(
            "Scoped Network Device",
            DeviceFamily::new_static("scoped-driver", "Scoped Driver"),
        );
        let fingerprint =
            DeviceFingerprint::from_persisted("net:scoped-driver:bridge.local".to_owned());

        let layout_id =
            DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));

        assert_eq!(layout_id, "scoped-driver:bridge-local");
    }

    #[test]
    fn unscoped_network_fingerprints_preserve_existing_layout_ids() {
        let info = device_info(
            "Unscoped Network Device",
            DeviceFamily::new_static("net-driver", "Network Driver"),
        );
        let fingerprint = DeviceFingerprint::from_persisted("net:aa:bb:cc:dd:ee:ff".to_owned());

        let layout_id =
            DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));

        assert_eq!(layout_id, "net-driver:aa:bb:cc:dd:ee:ff");
    }

    #[test]
    fn driver_scoped_bridge_fingerprints_use_portable_identity() {
        let info = device_info(
            "Renamable Bridge Device",
            DeviceFamily::new_static("simulator", "Simulator"),
        );
        let fingerprint = DeviceFingerprint::from_persisted(
            "bridge:simulator:01987654-3210-7abc-8def-0123456789ab".to_owned(),
        );

        let layout_id =
            DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));

        assert_eq!(layout_id, "simulator:01987654-3210-7abc-8def-0123456789ab");
    }

    #[test]
    fn mismatched_bridge_fingerprints_keep_the_name_derived_layout_id() {
        let info = device_info(
            "Renamable Bridge Device",
            DeviceFamily::new_static("simulator", "Simulator"),
        );
        let fingerprint = DeviceFingerprint::from_persisted("bridge:blocksd:LPMJW6".to_owned());

        let layout_id =
            DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));

        assert_eq!(layout_id, "simulator:renamable-bridge-device");
    }

    #[test]
    fn registry_bridge_fingerprints_keep_the_name_derived_layout_id() {
        let info = device_info("Matrix Panel", DeviceFamily::new_static("wled", "WLED"));
        let fingerprint = DeviceFingerprint::from_persisted(
            "bridge:registry:01987654-3210-7abc-8def-0123456789ab".to_owned(),
        );

        let layout_id =
            DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));

        assert_eq!(layout_id, "wled:matrix-panel");
    }

    #[test]
    fn usb_layout_ids_use_driver_origin_not_output_backend() {
        let mut info = device_info(
            "USB Fixture",
            DeviceFamily::new_static("usb-driver", "USB Driver"),
        );
        info.connection_type = ConnectionType::Usb;
        info.origin = DeviceOrigin::native("usb-driver", "usb", ConnectionType::Usb);
        let fingerprint = DeviceFingerprint::from_persisted("usb:/dev/hidraw2".to_owned());

        let layout_id =
            DeviceLifecycleManager::canonical_layout_device_id(&info, Some(&fingerprint));

        assert_eq!(layout_id, "usb-driver:dev-hidraw2");
    }

    #[test]
    fn driver_scoped_usb_fingerprints_preserve_legacy_layout_ids() {
        let mut lifecycle = DeviceLifecycleManager::new();
        let mut info = device_info(
            "Razer Huntsman V2",
            DeviceFamily::new_static("razer", "Razer"),
        );
        info.connection_type = ConnectionType::Usb;
        info.origin = DeviceOrigin::native("razer", "usb", ConnectionType::Usb);
        let fingerprint =
            DeviceFingerprint::mint(FingerprintNamespace::Usb, "razer", "1532:026c:001-6-4-2");

        let actions = lifecycle.on_discovered(info.id, &info, Some(&fingerprint));

        assert!(matches!(
            actions.as_slice(),
            [LifecycleAction::Connect {
                backend_id,
                layout_device_id,
                ..
            }] if backend_id == "usb" && layout_device_id == "razer:1532:026c:001-6-4-2"
        ));

        lifecycle
            .on_connected(info.id)
            .expect("driver-scoped USB connect transition should work");
        let handle = lifecycle
            .devices
            .get(&info.id)
            .and_then(|managed| managed.state_machine.handle())
            .expect("connected driver-scoped USB device should have a handle");

        assert!(matches!(
            handle.device_id(),
            DeviceIdentifier::UsbHid {
                vendor_id: 0x1532,
                product_id: 0x026c,
                serial: Some(serial),
                usb_path: None,
            } if serial == "001-6-4-2"
        ));
    }

    #[test]
    fn driver_scoped_smbus_fingerprints_preserve_legacy_layout_ids() {
        let mut lifecycle = DeviceLifecycleManager::new();
        let mut info = device_info(
            "ASUS Aura DRAM (SMBus 0x71)",
            DeviceFamily::new_static("asus", "ASUS"),
        );
        info.connection_type = ConnectionType::SmBus;
        info.origin = DeviceOrigin::native("asus", "smbus", ConnectionType::SmBus);
        let fingerprint =
            DeviceFingerprint::mint(FingerprintNamespace::SmBus, "asus", "/dev/i2c-9:71");

        let actions = lifecycle.on_discovered(info.id, &info, Some(&fingerprint));

        assert!(matches!(
            actions.as_slice(),
            [LifecycleAction::Connect {
                backend_id,
                layout_device_id,
                ..
            }] if backend_id == "smbus" && layout_device_id == "asus:dev-i2c-9:71"
        ));

        lifecycle
            .on_connected(info.id)
            .expect("driver-scoped SMBus connect transition should work");
        let handle = lifecycle
            .devices
            .get(&info.id)
            .and_then(|managed| managed.state_machine.handle())
            .expect("connected driver-scoped SMBus device should have a handle");

        assert!(matches!(
            handle.device_id(),
            DeviceIdentifier::SmBus { bus_path, address }
                if bus_path == "/dev/i2c-9" && *address == 0x71
        ));
    }

    #[test]
    fn unscoped_smbus_fingerprints_build_smbus_connection_handles() {
        let mut lifecycle = DeviceLifecycleManager::new();
        let mut info = device_info(
            "ASUS Aura DRAM (SMBus 0x71)",
            DeviceFamily::new_static("asus", "ASUS"),
        );
        info.connection_type = ConnectionType::SmBus;
        info.origin = DeviceOrigin::native("asus", "smbus", ConnectionType::SmBus);
        let fingerprint = DeviceFingerprint::from_persisted("smbus:/dev/i2c-9:71".to_owned());

        lifecycle.on_discovered(info.id, &info, Some(&fingerprint));
        lifecycle
            .on_connected(info.id)
            .expect("unscoped SMBus connect transition should work");
        let handle = lifecycle
            .devices
            .get(&info.id)
            .and_then(|managed| managed.state_machine.handle())
            .expect("connected unscoped SMBus device should have a handle");

        assert!(matches!(
            handle.device_id(),
            DeviceIdentifier::SmBus { bus_path, address }
                if bus_path == "/dev/i2c-9" && *address == 0x71
        ));
    }

    #[test]
    fn usb_fingerprints_build_usb_connection_handles() {
        let mut lifecycle = DeviceLifecycleManager::new();
        let mut info = device_info(
            "USB Fixture",
            DeviceFamily::new_static("usb-driver", "USB Driver"),
        );
        info.connection_type = ConnectionType::Usb;
        info.origin = DeviceOrigin::native("usb-driver", "usb", ConnectionType::Usb);
        let fingerprint = DeviceFingerprint::from_persisted("usb:1532:0099:001-6-4-4".to_owned());

        lifecycle.on_discovered(info.id, &info, Some(&fingerprint));
        lifecycle
            .on_connected(info.id)
            .expect("USB connect transition should work");

        let handle = lifecycle
            .devices
            .get(&info.id)
            .and_then(|managed| managed.state_machine.handle())
            .expect("connected USB device should have a handle");

        assert!(matches!(
            handle.device_id(),
            DeviceIdentifier::UsbHid {
                vendor_id: 0x1532,
                product_id: 0x0099,
                serial: Some(serial),
                usb_path: None,
            } if serial == "001-6-4-4"
        ));
        assert_eq!(handle.backend_id(), "usb");
    }

    #[test]
    fn bridge_fingerprints_build_bridge_connection_handles() {
        let mut lifecycle = DeviceLifecycleManager::new();
        let mut info = device_info(
            "Bridge Fixture",
            DeviceFamily::new_static("bridge-driver", "Bridge Driver"),
        );
        info.connection_type = ConnectionType::Bridge;
        info.origin = DeviceOrigin::native("bridge-driver", "blocks", ConnectionType::Bridge);
        let fingerprint = DeviceFingerprint::from_persisted("bridge:blocksd:LPMJW6".to_owned());

        lifecycle.on_discovered(info.id, &info, Some(&fingerprint));
        lifecycle
            .on_connected(info.id)
            .expect("bridge connect transition should work");

        let handle = lifecycle
            .devices
            .get(&info.id)
            .and_then(|managed| managed.state_machine.handle())
            .expect("connected bridge device should have a handle");

        assert!(matches!(
            handle.device_id(),
            DeviceIdentifier::Bridge {
                service,
                device_serial,
            } if service == "blocksd" && device_serial == "LPMJW6"
        ));
        assert_eq!(handle.backend_id(), "blocks");
    }
}
