//! What a daemon reaches on the machine it runs on.

use std::sync::Arc;

use anyhow::Result;
use hypercolor_core::config::ConfigManager;
use hypercolor_core::config::paths::IsolatedUserDirs;
use hypercolor_core::device::usb_hotplug::UsbHotplugTask;
use hypercolor_core::device::{UnclaimedDeviceStore, UsbHotplugMonitor, UsbProtocolConfigStore};
use hypercolor_core::input::screen::planner::ScreenAdmissionCapacity;
use hypercolor_core::input::screen::{ScreenByteAdmissionCoordinator, ScreenMonitor};
use hypercolor_core::input::{InputManager, InteractionSource, ScreenSource};
use hypercolor_core::session::SessionMonitor;
use hypercolor_driver_support::CredentialStore;
use hypercolor_network::DriverModuleRegistry;
use hypercolor_types::api::system::AudioDeviceInfo;
use hypercolor_types::audio::{AudioPipelineConfig, AudioSourceType};
use hypercolor_types::config::{AudioConfig, CaptureConfig, HypercolorConfig, InputConfig};
use hypercolor_types::host_software::{HardwareBrokerReport, HostInventory, HostSoftwareSnapshot};
use hypercolor_types::scheduling::CpuScheduling;

use super::services::{
    CaptureConfigPersistenceGate, ScreenCapacityPlan, build_interaction_source,
    compose_native_inputs, compose_silent_inputs, prepare_platform_screen_capture_source,
    prepare_silent_screen_source,
};
use crate::api::system::enumerate_audio_input_devices;
use crate::network;

pub(super) type BuildDrivers = fn(
    &HypercolorConfig,
    Arc<CredentialStore>,
    UsbProtocolConfigStore,
    UnclaimedDeviceStore,
) -> Result<DriverModuleRegistry>;

pub(super) type ComposeInputs =
    fn(&HypercolorConfig, &Arc<ConfigManager>, &InputManager, ScreenCapacityPlan) -> Result<()>;

/// Builds the screen source a capture configuration asks for, at boot or
/// when a live change replaces it.
pub(crate) type PrepareScreenSource =
    fn(
        &CaptureConfig,
        Arc<ConfigManager>,
        &Arc<HypercolorConfig>,
        ScreenByteAdmissionCoordinator,
        ScreenAdmissionCapacity,
    ) -> Result<(Box<dyn ScreenSource>, CaptureConfigPersistenceGate)>;

/// The audio input an audio configuration resolves to.
pub(crate) struct AudioInputSpec {
    pub(crate) name: String,
    pub(crate) pipeline: AudioPipelineConfig,
}

/// What a running daemon keeps reaching for on its host: readings it takes
/// on request, and the factories a live configuration change rebuilds from.
#[derive(Clone, Copy)]
pub(crate) struct HostCapabilities {
    /// The name the operating system answers to. macOS has no
    /// `/etc/hostname`, and a background service has no name in its
    /// environment.
    ///
    /// A network can assign this name, so a request may not call the daemon
    /// by it alone. The advertised `.local` address adds this installation's
    /// own ID.
    pub(crate) host_name: fn() -> Option<String>,
    pub(crate) running_software: fn() -> HostInventory,
    pub(crate) hardware_broker: fn() -> Option<HardwareBrokerReport>,
    /// The daemon's own CPU scheduling, where the platform has classes to
    /// report.
    pub(crate) cpu_scheduling: fn() -> Option<CpuScheduling>,
    pub(crate) audio_devices: fn() -> Result<Vec<AudioDeviceInfo>>,
    pub(crate) capture_monitors: fn() -> Vec<ScreenMonitor>,
    pub(crate) usb_hotplug: fn(&UsbHotplugMonitor) -> Result<Option<UsbHotplugTask>>,
    pub(crate) audio_input: fn(&AudioConfig) -> AudioInputSpec,
    pub(crate) screen_source: PrepareScreenSource,
    pub(crate) interaction_source: fn(&InputConfig) -> Option<Box<dyn InteractionSource>>,
}

impl HostCapabilities {
    /// The machine the daemon runs on.
    pub(crate) const NATIVE: Self = Self {
        host_name: || sysinfo::System::host_name().ok(),
        running_software: crate::session::host_inventory,
        hardware_broker: crate::session::hardware_broker_report,
        cpu_scheduling: hypercolor_linux_session::cpu_scheduling,
        audio_devices: enumerate_audio_input_devices,
        capture_monitors: hypercolor_core::input::screen::available_monitors,
        usb_hotplug: |monitor| monitor.start().map(Some),
        audio_input: native_audio_input,
        screen_source: prepare_platform_screen_capture_source,
        interaction_source: build_interaction_source,
    };

    /// A host with nothing on it: every reading is empty, and every factory
    /// builds a source that stays silent.
    pub(crate) const ISOLATED: Self = Self {
        host_name: || None,
        running_software: || HostInventory::Listed(HostSoftwareSnapshot::default()),
        hardware_broker: || None,
        cpu_scheduling: || None,
        audio_devices: || Ok(Vec::new()),
        capture_monitors: Vec::new,
        usb_hotplug: |_| Ok(None),
        audio_input: silent_audio_input,
        screen_source: prepare_silent_screen_source,
        interaction_source: |_| None,
    };
}

fn native_audio_input(audio: &AudioConfig) -> AudioInputSpec {
    AudioInputSpec {
        name: format!("AudioInput({})", audio.device),
        pipeline: AudioPipelineConfig::from(audio),
    }
}

fn silent_audio_input(audio: &AudioConfig) -> AudioInputSpec {
    let mut spec = native_audio_input(audio);
    spec.pipeline.source = AudioSourceType::None;
    spec
}

/// The daemon's ports onto its host, chosen once at the composition root.
///
/// Discovery transports, input sources, session monitors, and every host
/// reading all reach outside the process. Initialization takes them as one
/// required value, so nothing below the composition root decides what the
/// daemon may touch.
pub struct HostPorts {
    pub(super) build_drivers: BuildDrivers,
    pub(super) compose_inputs: ComposeInputs,
    pub(super) session_monitors: Option<Vec<Box<dyn SessionMonitor>>>,
    pub(super) capabilities: HostCapabilities,
    pub(super) user_dirs: Option<Arc<IsolatedUserDirs>>,
}

impl HostPorts {
    /// The real host: every driver scans, native inputs run, and the
    /// platform's session monitors watch power and login state.
    #[must_use]
    pub fn native() -> Self {
        Self {
            build_drivers: network::build_builtin_driver_module_registry,
            compose_inputs: compose_native_inputs,
            session_monitors: None,
            capabilities: HostCapabilities::NATIVE,
            user_dirs: None,
        }
    }

    /// Replace the platform's session monitors, when the process host
    /// supplies its own (a Windows service receives power events itself).
    #[must_use]
    pub fn with_session_monitors(mut self, monitors: Vec<Box<dyn SessionMonitor>>) -> Self {
        self.session_monitors = Some(monitors);
        self
    }

    /// A daemon that touches nothing outside `dirs`: drivers compose but
    /// never scan, no input source reads the host, no monitor watches the
    /// session, and every host reading comes back empty. Audio stays
    /// registered on a source with no device.
    ///
    /// The ports keep a share of the claim, and so does the daemon composed
    /// from them, so every user directory stays inside it while either
    /// lives.
    #[must_use]
    pub fn isolated(dirs: &Arc<IsolatedUserDirs>) -> Self {
        Self {
            build_drivers: network::build_offline_driver_module_registry,
            compose_inputs: compose_silent_inputs,
            session_monitors: Some(Vec::new()),
            capabilities: HostCapabilities::ISOLATED,
            user_dirs: Some(Arc::clone(dirs)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::HostCapabilities;

    /// Reading `/etc/hostname` found nothing on macOS, so every Mac called
    /// itself "hypercolor".
    #[test]
    fn the_operating_system_knows_its_host_name() {
        assert!((HostCapabilities::NATIVE.host_name)().is_some_and(|name| !name.is_empty()));
        assert_eq!((HostCapabilities::ISOLATED.host_name)(), None);
    }
}
