//! Tests for the `BackendManager` — device routing and frame dispatch.

use std::io;
use std::num::NonZeroU8;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use hypercolor_core::device::mock::{MockDeviceBackend, MockDeviceConfig};
use hypercolor_core::device::{BackendManager, SegmentRange};
use hypercolor_driver_api::{
    BackendInfo, DeviceBackend, DeviceFrameSink, Frame, OutputPolicy, PeerDisposition, SkipReason,
    Submission,
};
use hypercolor_types::canvas::{linear_to_output_u8, linear_to_srgb_u8, srgb_to_linear};
use hypercolor_types::device::{
    ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceColorSpace, DeviceError,
    DeviceFamily, DeviceFeatures,
};
use hypercolor_types::device::{
    DeviceId, DeviceInfo, DeviceOrigin, DeviceTopologyHint, OwnedDisplayFramePayload, SegmentInfo,
};
use hypercolor_types::event::ZoneColors;
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, OutputComponent, SamplingMode,
    SpatialLayout,
};
use tokio::sync::{Mutex, Notify};
use tracing_subscriber::fmt::writer::MakeWriter;

type Result<T> = std::result::Result<T, DeviceError>;

macro_rules! bail {
    ($($arg:tt)*) => {
        return Err(DeviceError::protocol("test backend", format!($($arg)*)))
    };
}

fn format_error_chain(error: &anyhow::Error) -> String {
    error
        .chain()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" | ")
}

// ── Slow Test Backend ────────────────────────────────────────────────────────

struct SlowRecordingBackend {
    expected_device_id: DeviceId,
    delay: Duration,
    writes: Arc<Mutex<Vec<Vec<[u8; 3]>>>>,
    write_count: Arc<AtomicUsize>,
    target_fps: Option<u32>,
    max_frame_silence: Option<Duration>,
    min_identical_sends: Option<u8>,
    write_times: Option<Arc<Mutex<Vec<Instant>>>>,
}

struct SharedSlowBackend {
    device_ids: Vec<DeviceId>,
    delay: Duration,
    writes: Arc<Mutex<Vec<DeviceId>>>,
    target_fps: u32,
}

impl SharedSlowBackend {
    fn new(
        device_ids: Vec<DeviceId>,
        delay: Duration,
        writes: Arc<Mutex<Vec<DeviceId>>>,
        target_fps: u32,
    ) -> Self {
        Self {
            device_ids,
            delay,
            writes,
            target_fps,
        }
    }

    fn contains(&self, id: &DeviceId) -> bool {
        self.device_ids.iter().any(|candidate| candidate == id)
    }
}

#[async_trait::async_trait]
impl DeviceBackend for SharedSlowBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "shared_slow".to_owned(),
            name: "Shared Slow Backend".to_owned(),
            description: "Serializes writes across several devices".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if !self.contains(id) {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if !self.contains(id) {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, colors: &[[u8; 3]]) -> Result<()> {
        if !self.contains(id) {
            bail!("unexpected device id {id}");
        }
        if colors.is_empty() {
            bail!("shared backend writes should carry LED colors");
        }

        tokio::time::sleep(self.delay).await;
        self.writes.lock().await.push(*id);
        Ok(())
    }

    fn output_policy(&self, id: &DeviceId) -> Option<OutputPolicy> {
        self.contains(id)
            .then(|| OutputPolicy::from_fps(self.target_fps))
    }
}

impl SlowRecordingBackend {
    fn new(
        expected_device_id: DeviceId,
        delay: Duration,
        writes: Arc<Mutex<Vec<Vec<[u8; 3]>>>>,
        write_count: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            expected_device_id,
            delay,
            writes,
            write_count,
            target_fps: None,
            max_frame_silence: None,
            min_identical_sends: None,
            write_times: None,
        }
    }

    fn with_target_fps(mut self, target_fps: u32) -> Self {
        self.target_fps = Some(target_fps);
        self
    }

    fn with_replay_after(mut self, max_frame_silence: Duration) -> Self {
        self.max_frame_silence = Some(max_frame_silence);
        self
    }

    fn with_min_identical_sends(mut self, sends: u8) -> Self {
        self.min_identical_sends = Some(sends);
        self
    }

    fn with_write_times(mut self, write_times: Arc<Mutex<Vec<Instant>>>) -> Self {
        self.write_times = Some(write_times);
        self
    }
}

#[async_trait::async_trait]
impl DeviceBackend for SlowRecordingBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "slow".to_owned(),
            name: "Slow Recording Backend".to_owned(),
            description: "Sleeps during writes to test non-blocking dispatch".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, _id: &DeviceId) -> Result<()> {
        Ok(())
    }

    async fn disconnect(&self, _id: &DeviceId) -> Result<()> {
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, colors: &[[u8; 3]]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        tokio::time::sleep(self.delay).await;
        self.write_count.fetch_add(1, Ordering::Relaxed);
        if let Some(write_times) = &self.write_times {
            write_times.lock().await.push(Instant::now());
        }
        self.writes.lock().await.push(colors.to_vec());
        Ok(())
    }

    fn output_policy(&self, id: &DeviceId) -> Option<OutputPolicy> {
        let target_fps = (*id == self.expected_device_id)
            .then_some(self.target_fps)
            .flatten()?;
        let policy = OutputPolicy::from_fps(target_fps);
        let policy = self.max_frame_silence.map_or(policy, |replay_after| {
            policy.with_replay_after(replay_after)
        });
        Some(
            self.min_identical_sends
                .and_then(NonZeroU8::new)
                .map_or(policy, |copies| policy.with_copies_before_idle(copies)),
        )
    }
}

struct DirectControlRecordingBackend {
    expected_device_id: DeviceId,
    connected: AtomicBool,
    writes: Arc<Mutex<Vec<Vec<[u8; 3]>>>>,
    brightness_writes: Arc<Mutex<Vec<u8>>>,
}

type SharedLedPayloadWrites = Arc<Mutex<Vec<Arc<Vec<[u8; 3]>>>>>;

struct SharedPayloadRecordingBackend {
    expected_device_id: DeviceId,
    writes: SharedLedPayloadWrites,
}

impl SharedPayloadRecordingBackend {
    fn new(expected_device_id: DeviceId, writes: SharedLedPayloadWrites) -> Self {
        Self {
            expected_device_id,
            writes,
        }
    }
}

struct FailingDisconnectBackend {
    expected_device_id: DeviceId,
    connected: AtomicBool,
}

#[async_trait::async_trait]
impl DeviceBackend for FailingDisconnectBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "fail_disconnect".to_owned(),
            name: "Failing Disconnect Backend".to_owned(),
            description: "Fails disconnect after accepting queued writes".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        self.connected.store(true, Ordering::Release);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        bail!("simulated disconnect failure")
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        if !self.connected.load(Ordering::Acquire) {
            return Err(DeviceError::Disconnected {
                device: id.to_string(),
            });
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl DeviceBackend for SharedPayloadRecordingBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "shared".to_owned(),
            name: "Shared Payload Recording Backend".to_owned(),
            description: "Records shared LED payloads for tests".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, _id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        bail!("borrowed color path should not be used for shared payload backend")
    }

    async fn submit_frame(&self, id: &DeviceId, frame: Frame) -> Submission {
        assert_eq!(*id, self.expected_device_id, "unexpected device id");
        let (colors, attempt) = frame.into_parts();
        let transmission = attempt.start();
        self.writes.lock().await.push(colors);
        transmission.written().into()
    }
}

type RecordedFrameWrites = Arc<Mutex<Vec<Vec<[u8; 3]>>>>;

struct FastFrameSink {
    writes: Arc<AtomicUsize>,
    recorded_writes: Option<RecordedFrameWrites>,
    panic_next: Option<Arc<AtomicBool>>,
    block_release: Option<Arc<Notify>>,
}

#[async_trait::async_trait]
impl DeviceFrameSink for FastFrameSink {
    fn is_closed(&self) -> bool {
        false
    }

    async fn submit(&self, frame: Frame) -> Submission {
        let (colors, attempt) = frame.into_parts();
        let transmission = attempt.start();
        if let Some(block_release) = &self.block_release {
            block_release.notified().await;
        }
        if self
            .panic_next
            .as_ref()
            .is_some_and(|panic_next| panic_next.swap(false, Ordering::SeqCst))
        {
            panic!("injected output worker panic");
        }
        if let Some(recorded_writes) = &self.recorded_writes {
            recorded_writes.lock().await.push(colors.as_ref().clone());
        }
        self.writes.fetch_add(1, Ordering::Relaxed);
        transmission.written().into()
    }
}

struct SuppressingFrameSink {
    attempts: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl DeviceFrameSink for SuppressingFrameSink {
    fn is_closed(&self) -> bool {
        false
    }

    async fn submit(&self, frame: Frame) -> Submission {
        self.attempts.fetch_add(1, Ordering::Relaxed);
        let (_, attempt) = frame.into_parts();
        attempt.skip(SkipReason::Unchanged).into()
    }
}

struct FastFrameSinkBackend {
    expected_device_id: DeviceId,
    writes: Arc<AtomicUsize>,
    target_fps: u32,
    suppress_writes: bool,
    recorded_writes: Option<RecordedFrameWrites>,
    panic_next: Option<Arc<AtomicBool>>,
    block_release: Option<Arc<Notify>>,
}

impl FastFrameSinkBackend {
    fn new(expected_device_id: DeviceId, writes: Arc<AtomicUsize>, target_fps: u32) -> Self {
        Self {
            expected_device_id,
            writes,
            target_fps,
            suppress_writes: false,
            recorded_writes: None,
            panic_next: None,
            block_release: None,
        }
    }

    fn suppressing(expected_device_id: DeviceId, attempts: Arc<AtomicUsize>) -> Self {
        Self {
            expected_device_id,
            writes: attempts,
            target_fps: 60,
            suppress_writes: true,
            recorded_writes: None,
            panic_next: None,
            block_release: None,
        }
    }

    fn panicking(
        expected_device_id: DeviceId,
        writes: Arc<AtomicUsize>,
        recorded_writes: RecordedFrameWrites,
        panic_next: Arc<AtomicBool>,
    ) -> Self {
        Self {
            expected_device_id,
            writes,
            target_fps: 60,
            suppress_writes: false,
            recorded_writes: Some(recorded_writes),
            panic_next: Some(panic_next),
            block_release: None,
        }
    }

    fn blocking(
        expected_device_id: DeviceId,
        writes: Arc<AtomicUsize>,
        block_release: Arc<Notify>,
    ) -> Self {
        Self {
            expected_device_id,
            writes,
            target_fps: 60,
            suppress_writes: false,
            recorded_writes: None,
            panic_next: None,
            block_release: Some(block_release),
        }
    }
}

#[async_trait::async_trait]
impl DeviceBackend for FastFrameSinkBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "fast_sink".to_owned(),
            name: "Fast Frame Sink Backend".to_owned(),
            description: "Exposes a zero-latency frame sink for queue pacing tests".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, _id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        bail!("backend-wide write path should not be used when a frame sink is available")
    }

    fn frame_sink(&self, id: &DeviceId) -> Option<Arc<dyn DeviceFrameSink>> {
        if *id != self.expected_device_id {
            return None;
        }
        if self.suppress_writes {
            return Some(Arc::new(SuppressingFrameSink {
                attempts: Arc::clone(&self.writes),
            }) as Arc<dyn DeviceFrameSink>);
        }

        Some(Arc::new(FastFrameSink {
            writes: Arc::clone(&self.writes),
            recorded_writes: self.recorded_writes.clone(),
            panic_next: self.panic_next.clone(),
            block_release: self.block_release.clone(),
        }) as Arc<dyn DeviceFrameSink>)
    }

    fn output_policy(&self, id: &DeviceId) -> Option<OutputPolicy> {
        (*id == self.expected_device_id).then(|| OutputPolicy::from_fps(self.target_fps))
    }
}

impl DirectControlRecordingBackend {
    fn new(
        expected_device_id: DeviceId,
        writes: Arc<Mutex<Vec<Vec<[u8; 3]>>>>,
        brightness_writes: Arc<Mutex<Vec<u8>>>,
    ) -> Self {
        Self {
            expected_device_id,
            connected: AtomicBool::new(false),
            writes,
            brightness_writes,
        }
    }
}

#[async_trait::async_trait]
impl DeviceBackend for DirectControlRecordingBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "recording".to_owned(),
            name: "Direct Control Recording Backend".to_owned(),
            description: "Records direct writes and brightness changes for tests".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.connected.store(true, Ordering::Release);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.connected.store(false, Ordering::Release);
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, colors: &[[u8; 3]]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        if !self.connected.load(Ordering::Acquire) {
            return Err(DeviceError::Disconnected {
                device: id.to_string(),
            });
        }

        self.writes.lock().await.push(colors.to_vec());
        Ok(())
    }

    async fn set_brightness(&self, id: &DeviceId, brightness: u8) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        if !self.connected.load(Ordering::Acquire) {
            return Err(DeviceError::Disconnected {
                device: id.to_string(),
            });
        }

        self.brightness_writes.lock().await.push(brightness);
        Ok(())
    }
}

struct FailOnceRecordingBackend {
    expected_device_id: DeviceId,
    writes: Arc<Mutex<Vec<Vec<[u8; 3]>>>>,
    attempts: Arc<AtomicUsize>,
    max_frame_silence: Option<Duration>,
}

impl FailOnceRecordingBackend {
    fn new(
        expected_device_id: DeviceId,
        writes: Arc<Mutex<Vec<Vec<[u8; 3]>>>>,
        attempts: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            expected_device_id,
            writes,
            attempts,
            max_frame_silence: None,
        }
    }

    fn with_replay_after(mut self, max_frame_silence: Duration) -> Self {
        self.max_frame_silence = Some(max_frame_silence);
        self
    }
}

#[async_trait::async_trait]
impl DeviceBackend for FailOnceRecordingBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "fail_once".to_owned(),
            name: "Fail Once Recording Backend".to_owned(),
            description: "Fails the first write, then records retries".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, _id: &DeviceId) -> Result<()> {
        Ok(())
    }

    async fn disconnect(&self, _id: &DeviceId) -> Result<()> {
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, colors: &[[u8; 3]]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        let attempt = self.attempts.fetch_add(1, Ordering::Relaxed);
        if attempt == 0 {
            return Err(DeviceError::write(id, "transient write failure"));
        }

        self.writes.lock().await.push(colors.to_vec());
        Ok(())
    }

    fn output_policy(&self, id: &DeviceId) -> Option<OutputPolicy> {
        (*id == self.expected_device_id).then(|| {
            let cadence = OutputPolicy::from_fps(60);
            self.max_frame_silence.map_or(cadence, |max_frame_silence| {
                cadence.with_replay_after(max_frame_silence)
            })
        })
    }
}

struct MetadataRefreshingBackend {
    expected_device_id: DeviceId,
    connected: AtomicBool,
    refreshed_info: DeviceInfo,
}

impl MetadataRefreshingBackend {
    fn new(expected_device_id: DeviceId) -> Self {
        Self {
            expected_device_id,
            connected: AtomicBool::new(false),
            refreshed_info: DeviceInfo {
                id: expected_device_id,
                name: "Connected Metadata Device".to_owned(),
                vendor: "Test".to_owned(),
                family: DeviceFamily::named("Test"),
                model: Some("Connected".to_owned()),
                connection_type: ConnectionType::Network,
                origin: DeviceOrigin::native("test", "test", ConnectionType::Network),
                segments: vec![
                    SegmentInfo {
                        name: "Pump Ring".to_owned(),
                        led_count: 4,
                        topology: DeviceTopologyHint::Ring { count: 4 },
                        color_format: DeviceColorFormat::Rgb,
                        layout_hint: None,
                    },
                    SegmentInfo {
                        name: "Case Strip".to_owned(),
                        led_count: 8,
                        topology: DeviceTopologyHint::Strip,
                        color_format: DeviceColorFormat::Rgb,
                        layout_hint: None,
                    },
                ],
                firmware_version: Some("2.0.0".to_owned()),
                capabilities: DeviceCapabilities {
                    led_count: 12,
                    supports_direct: true,
                    supports_brightness: false,
                    has_display: false,
                    display_resolution: None,
                    max_fps: 30,
                    color_space: hypercolor_types::device::DeviceColorSpace::default(),
                    features: DeviceFeatures::default(),
                },
            },
        }
    }
}

#[async_trait::async_trait]
impl DeviceBackend for MetadataRefreshingBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "metadata".to_owned(),
            name: "Metadata Refreshing Backend".to_owned(),
            description: "Returns connected-device metadata after handshake".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connected_device_info(&self, id: &DeviceId) -> Result<Option<DeviceInfo>> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        Ok(self
            .connected
            .load(Ordering::Acquire)
            .then_some(self.refreshed_info.clone()))
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.connected.store(true, Ordering::Release);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.connected.store(false, Ordering::Release);
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        Ok(())
    }
}

struct DisplayRecordingBackend {
    expected_device_id: DeviceId,
    connected: AtomicBool,
    display_writes: Arc<Mutex<Vec<Vec<u8>>>>,
}

struct RecoveringDisplayBackend {
    expected_device_id: DeviceId,
    fail_next: Arc<AtomicBool>,
    failure: DeviceError,
}

struct OrderedDisplayBackend {
    backend_id: &'static str,
    expected_device_id: DeviceId,
    attempts: Arc<AtomicUsize>,
    first_entered: Arc<Notify>,
    release_first: Arc<Notify>,
    entry_order: Arc<Mutex<Vec<u8>>>,
    block_first: bool,
}

impl RecoveringDisplayBackend {
    fn new(expected_device_id: DeviceId, fail_next: Arc<AtomicBool>) -> Self {
        Self {
            expected_device_id,
            fail_next,
            failure: DeviceError::WriteError {
                device: expected_device_id.to_string(),
                detail: "injected display failure".to_owned(),
            },
        }
    }

    fn with_failure(mut self, failure: DeviceError) -> Self {
        self.failure = failure;
        self
    }
}

impl OrderedDisplayBackend {
    fn new(
        backend_id: &'static str,
        expected_device_id: DeviceId,
        attempts: Arc<AtomicUsize>,
        first_entered: Arc<Notify>,
        release_first: Arc<Notify>,
        entry_order: Arc<Mutex<Vec<u8>>>,
        block_first: bool,
    ) -> Self {
        Self {
            backend_id,
            expected_device_id,
            attempts,
            first_entered,
            release_first,
            entry_order,
            block_first,
        }
    }
}

impl DisplayRecordingBackend {
    fn new(expected_device_id: DeviceId, display_writes: Arc<Mutex<Vec<Vec<u8>>>>) -> Self {
        Self {
            expected_device_id,
            connected: AtomicBool::new(false),
            display_writes,
        }
    }
}

struct ConnectRecordingBackend {
    expected_device_id: DeviceId,
    connected: AtomicBool,
    connect_attempts: Arc<AtomicUsize>,
    fail_connect: bool,
    target_fps: u32,
}

impl ConnectRecordingBackend {
    fn new(
        expected_device_id: DeviceId,
        connect_attempts: Arc<AtomicUsize>,
        fail_connect: bool,
        target_fps: u32,
    ) -> Self {
        Self {
            expected_device_id,
            connected: AtomicBool::new(false),
            connect_attempts,
            fail_connect,
            target_fps,
        }
    }
}

#[async_trait::async_trait]
impl DeviceBackend for ConnectRecordingBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "connect_recording".to_owned(),
            name: "Connect Recording Backend".to_owned(),
            description: "Records direct connection attempts".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.connect_attempts.fetch_add(1, Ordering::Relaxed);
        if self.fail_connect {
            bail!("connect failure");
        }

        self.connected.store(true, Ordering::Release);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.connected.store(false, Ordering::Release);
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        if !self.connected.load(Ordering::Acquire) {
            bail!("write while disconnected");
        }

        Ok(())
    }

    fn output_policy(&self, id: &DeviceId) -> Option<OutputPolicy> {
        (*id == self.expected_device_id && self.connected.load(Ordering::Acquire))
            .then(|| OutputPolicy::from_fps(self.target_fps))
    }
}

struct TimeoutConnectBackend {
    expected_device_id: DeviceId,
    connect_attempts: Arc<AtomicUsize>,
    disconnect_attempts: Arc<AtomicUsize>,
}

struct TransportTimeoutConnectBackend {
    expected_device_id: DeviceId,
    connect_attempts: Arc<AtomicUsize>,
    disconnect_attempts: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl DeviceBackend for TimeoutConnectBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "timeout_connect".to_owned(),
            name: "Timeout Connect Backend".to_owned(),
            description: "Sleeps during connect to test timeout recovery".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.connect_attempts.fetch_add(1, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_millis(100)).await;
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.disconnect_attempts.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        Ok(())
    }
}

#[async_trait::async_trait]
impl DeviceBackend for TransportTimeoutConnectBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "transport_timeout_connect".to_owned(),
            name: "Transport Timeout Connect Backend".to_owned(),
            description: "Returns a nested transport timeout during connect".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.connect_attempts.fetch_add(1, Ordering::Relaxed);
        Err(DeviceError::Timeout {
            after: Duration::from_secs(1),
        })
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.disconnect_attempts.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        Ok(())
    }
}

#[async_trait::async_trait]
impl DeviceBackend for DisplayRecordingBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "display".to_owned(),
            name: "Display Recording Backend".to_owned(),
            description: "Records display payloads for tests".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.connected.store(true, Ordering::Release);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        self.connected.store(false, Ordering::Release);
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }

        Ok(())
    }

    async fn write_display_payload_owned(
        &self,
        id: &DeviceId,
        payload: Arc<OwnedDisplayFramePayload>,
    ) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        if !self.connected.load(Ordering::Acquire) {
            bail!("display write while disconnected");
        }

        self.display_writes
            .lock()
            .await
            .push(payload.data.as_slice().to_vec());
        Ok(())
    }
}

#[async_trait::async_trait]
impl DeviceBackend for RecoveringDisplayBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "recovering_display".to_owned(),
            name: "Recovering Display Backend".to_owned(),
            description: "Fails one display delivery for fencing tests".to_owned(),
        }
    }

    fn adopt_device(&self, _discovered: &hypercolor_driver_api::DiscoveredDevice) -> Result<()> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn write_display_payload_owned(
        &self,
        id: &DeviceId,
        _payload: Arc<OwnedDisplayFramePayload>,
    ) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        if self.fail_next.swap(false, Ordering::AcqRel) {
            return Err(self.failure.clone());
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl DeviceBackend for OrderedDisplayBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: self.backend_id.to_owned(),
            name: "Ordered Display Backend".to_owned(),
            description: "Blocks display deliveries for serialization tests".to_owned(),
        }
    }

    fn adopt_device(&self, _discovered: &hypercolor_driver_api::DiscoveredDevice) -> Result<()> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn write_display_payload_owned(
        &self,
        id: &DeviceId,
        payload: Arc<OwnedDisplayFramePayload>,
    ) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        let attempt = self.attempts.fetch_add(1, Ordering::AcqRel);
        self.entry_order
            .lock()
            .await
            .push(payload.data.first().copied().unwrap_or_default());
        if attempt == 0 && self.block_first {
            self.first_entered.notify_one();
            self.release_first.notified().await;
        }
        Ok(())
    }
}

// ── Helpers ─────────────────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct SharedLogBuffer(Arc<StdMutex<Vec<u8>>>);

struct SharedLogWriter {
    buffer: Arc<StdMutex<Vec<u8>>>,
}

impl SharedLogBuffer {
    fn contents(&self) -> String {
        String::from_utf8(
            self.0
                .lock()
                .expect("shared log buffer lock should not be poisoned")
                .clone(),
        )
        .expect("captured test logs should be valid UTF-8")
    }
}

impl<'a> MakeWriter<'a> for SharedLogBuffer {
    type Writer = SharedLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        SharedLogWriter {
            buffer: Arc::clone(&self.0),
        }
    }
}

impl io::Write for SharedLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buffer
            .lock()
            .expect("shared log buffer lock should not be poisoned")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn make_layout(zones: Vec<Output>) -> SpatialLayout {
    SpatialLayout {
        id: "test-layout".into(),
        name: "Test Layout".into(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones,
        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

fn make_zone(id: &str, device_id: &str, led_count: u32) -> Output {
    Output {
        id: id.into(),
        name: id.into(),
        device_id: device_id.into(),
        zone_name: None,
        position: NormalizedPosition { x: 0.5, y: 0.5 },
        size: NormalizedPosition { x: 1.0, y: 1.0 },
        rotation: 0.0,
        scale: 1.0,
        orientation: None,
        topology: LedTopology::Strip {
            count: led_count,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        led_positions: Vec::new(),
        led_mapping: None,
        sampling_mode: None,
        edge_behavior: None,
        shape: None,
        shape_preset: None,
        display_order: 0,
        attachment: None,
        brightness: None,
    }
}

fn make_multi_zone_device_info(
    device_id: DeviceId,
    left_led_count: u32,
    right_led_count: u32,
) -> DeviceInfo {
    DeviceInfo {
        id: device_id,
        name: "Dygma Defy".to_owned(),
        vendor: "Dygma".to_owned(),
        family: DeviceFamily::new_static("dygma", "Dygma"),
        model: Some("defy_wired".to_owned()),
        connection_type: ConnectionType::Usb,
        origin: DeviceOrigin::native("test", "usb", ConnectionType::Usb),
        segments: vec![
            SegmentInfo {
                name: "Left Keys".to_owned(),
                led_count: left_led_count,
                topology: DeviceTopologyHint::Custom,
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
            SegmentInfo {
                name: "Right Keys".to_owned(),
                led_count: right_led_count,
                topology: DeviceTopologyHint::Custom,
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
        ],
        firmware_version: None,
        capabilities: DeviceCapabilities {
            led_count: left_led_count + right_led_count,
            supports_direct: true,
            supports_brightness: true,
            has_display: false,
            display_resolution: None,
            max_fps: 10,
            color_space: hypercolor_types::device::DeviceColorSpace::default(),
            features: DeviceFeatures::default(),
        },
    }
}

#[test]
fn placement_checks_use_the_live_logical_ranges_and_physical_device_identity() {
    let mut manager = BackendManager::new();
    let device = DeviceId::new();
    for (id, start) in [("first", 0), ("adjacent", 4), ("overlap", 3)] {
        manager.map_device_with_segment(id, "usb", device, Some(SegmentRange::new(start, 4)));
    }
    manager.map_device("other", "usb", DeviceId::new());
    let mut routes = manager.output_routes();
    routes.include_device(
        "adjacent".into(),
        &make_multi_zone_device_info(device, 4, 4),
        None,
    );
    let first = make_zone("a", "first", 4);
    assert!(!routes.overlap(&first, &make_zone("b", "adjacent", 4)));
    assert!(routes.overlap(&first, &make_zone("c", "overlap", 4)));
    assert!(!routes.overlap(&first, &make_zone("d", "other", 4)));
}

#[test]
fn a_controller_awaiting_topology_still_owns_its_stored_segment() {
    let mut routes = BackendManager::new().output_routes();
    let mut info = make_multi_zone_device_info(DeviceId::new(), 0, 0);
    info.segments.clear();
    routes.include_device("hub".into(), &info, None);
    let mut first = make_zone("a", "hub", 4);
    first.zone_name = Some("Left Keys".into());
    let mut other = make_zone("b", "hub", 4);
    other.zone_name.clone_from(&first.zone_name);
    assert!(routes.overlap(&first, &other));
    other.zone_name = Some("Right Keys".into());
    assert!(!routes.overlap(&first, &other));
}

const LED_PERCEPTUAL_COMPENSATION_STRENGTH: f32 = 0.22;
const LED_NEUTRAL_COMPENSATION_WEIGHT: f32 = 0.25;
const LED_HEADROOM_WEIGHT_FLOOR: f32 = 0.1;

fn expected_led_color(color: [u8; 3]) -> [u8; 3] {
    expected_led_color_with_brightness(color, 1.0)
}

fn expected_led_color_with_brightness(color: [u8; 3], brightness: f32) -> [u8; 3] {
    let brightness = brightness.clamp(0.0, 1.0);
    if brightness <= 0.0 {
        return [0, 0, 0];
    }

    linear_led_color(color, brightness).map(linear_to_output_u8)
}

fn linear_led_color(color: [u8; 3], brightness: f32) -> [f32; 3] {
    apply_led_perceptual_compensation([
        srgb_to_linear(f32::from(color[0]) / 255.0),
        srgb_to_linear(f32::from(color[1]) / 255.0),
        srgb_to_linear(f32::from(color[2]) / 255.0),
    ])
    .map(|channel| channel * brightness)
}

fn expected_led_color_with_zone_brightness(color: [u8; 3], brightness: f32) -> [u8; 3] {
    let brightness = brightness.clamp(0.0, 1.0);
    if brightness <= 0.0 {
        return [0, 0, 0];
    }
    if brightness >= 0.999 {
        return expected_led_color(color);
    }

    expected_led_color([
        (f32::from(color[0]) * brightness) as u8,
        (f32::from(color[1]) * brightness) as u8,
        (f32::from(color[2]) * brightness) as u8,
    ])
}

#[allow(clippy::similar_names)]
fn apply_led_perceptual_compensation(mut color: [f32; 3]) -> [f32; 3] {
    let max_channel = color[0].max(color[1]).max(color[2]);
    if max_channel <= f32::EPSILON {
        return color;
    }

    let min_channel = color[0].min(color[1]).min(color[2]);
    let luma = color[0].mul_add(0.2126, color[1].mul_add(0.7152, color[2] * 0.0722));
    let headroom = 1.0 - max_channel;
    if headroom <= f32::EPSILON {
        return color;
    }

    let whiteness = min_channel / max_channel;
    let colorfulness = LED_NEUTRAL_COMPENSATION_WEIGHT
        + (1.0 - LED_NEUTRAL_COMPENSATION_WEIGHT) * (1.0 - whiteness);
    let shadow_bias = 1.0 - luma;
    let headroom_weight = LED_HEADROOM_WEIGHT_FLOOR + (1.0 - LED_HEADROOM_WEIGHT_FLOOR) * headroom;
    let gain = 1.0
        + LED_PERCEPTUAL_COMPENSATION_STRENGTH
            * shadow_bias
            * shadow_bias
            * headroom_weight
            * colorfulness;
    let gain = gain.min(1.0 / max_channel);

    if gain <= 1.0 {
        return color;
    }

    color[0] = (color[0] * gain).min(1.0);
    color[1] = (color[1] * gain).min(1.0);
    color[2] = (color[2] * gain).min(1.0);
    color
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions
)]
fn baseline_srgb_to_led_pwm(channel: u8) -> u8 {
    (srgb_to_linear(f32::from(channel) / 255.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8
}

// ── Registration Tests ──────────────────────────────────────────────────────

#[test]
fn new_manager_is_empty() {
    let manager = BackendManager::new();
    assert_eq!(manager.backend_count(), 0);
    assert_eq!(manager.mapped_device_count(), 0);
}

#[test]
fn register_backend() {
    let mut manager = BackendManager::new();
    let backend = MockDeviceBackend::new();
    manager.register_backend(Arc::new(backend));

    assert_eq!(manager.backend_count(), 1);
    let ids = manager.backend_ids();
    assert!(ids.contains(&"mock"));
}

#[test]
fn register_replaces_existing_backend() {
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(MockDeviceBackend::new()));
    manager.register_backend(Arc::new(MockDeviceBackend::new()));

    // Still only one backend — replaced, not duplicated.
    assert_eq!(manager.backend_count(), 1);
}

#[test]
fn routing_snapshot_marks_registered_backend() {
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(MockDeviceBackend::new()));

    let device_id = DeviceId::new();
    manager.map_device("mock:device_1", "mock", device_id);

    let routing = manager.routing_snapshot();
    assert_eq!(routing.backend_ids, vec!["mock".to_string()]);
    assert_eq!(routing.mapping_count, 1);
    assert!(routing.mappings[0].backend_registered);
}

#[test]
fn debug_snapshot_is_empty_for_new_manager() {
    let manager = BackendManager::new();
    let snapshot = manager.debug_snapshot();
    assert_eq!(snapshot.queue_count, 0);
    assert_eq!(snapshot.mapped_device_count, 0);
    assert!(snapshot.queues.is_empty());
}

#[test]
fn routing_snapshot_is_empty_for_new_manager() {
    let manager = BackendManager::new();
    let snapshot = manager.routing_snapshot();
    assert_eq!(snapshot.backend_ids.len(), 0);
    assert_eq!(snapshot.mapping_count, 0);
    assert_eq!(snapshot.queue_count, 0);
    assert!(snapshot.mappings.is_empty());
    assert!(snapshot.orphaned_queues.is_empty());
}

// ── Device Mapping Tests ────────────────────────────────────────────────────

#[test]
fn map_and_unmap_device() {
    let mut manager = BackendManager::new();
    let device_id = DeviceId::new();

    manager.map_device("wled:strip_1", "wled", device_id);
    assert_eq!(manager.mapped_device_count(), 1);
    let routing = manager.routing_snapshot();
    assert_eq!(routing.mapping_count, 1);
    assert_eq!(routing.mappings[0].layout_device_id, "wled:strip_1");
    assert_eq!(routing.mappings[0].backend_id, "wled");
    assert_eq!(routing.mappings[0].device_id, device_id.to_string());
    assert!(!routing.mappings[0].backend_registered);
    assert!(!routing.mappings[0].queue_active);

    assert!(manager.unmap_device("wled:strip_1"));
    assert_eq!(manager.mapped_device_count(), 0);

    // Second unmap returns false.
    assert!(!manager.unmap_device("wled:strip_1"));
}

#[test]
fn mapped_device_targets_list_each_binding_with_its_backend() {
    let mut manager = BackendManager::new();
    let strip = DeviceId::new();
    let display = DeviceId::new();
    assert_eq!(manager.mapped_device_targets().count(), 0);

    manager.map_device("wled:strip_1", "wled", strip);
    manager.map_device("wled:strip_1_alias", "wled", strip);
    manager.map_device("simulator:lcd", "simulator", display);

    let mut targets = manager
        .mapped_device_targets()
        .map(|(backend_id, device_id)| (backend_id.to_owned(), device_id))
        .collect::<Vec<_>>();
    targets.sort();
    let mut expected = vec![
        ("simulator".to_owned(), display),
        ("wled".to_owned(), strip),
        ("wled".to_owned(), strip),
    ];
    expected.sort();
    assert_eq!(targets, expected);

    assert!(manager.unmap_device("simulator:lcd"));
    assert!(
        manager
            .mapped_device_targets()
            .all(|(backend_id, device_id)| backend_id == "wled" && device_id == strip)
    );
}

#[test]
fn unmap_device_clears_cached_display_fps_when_last_mapping_is_removed() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));
    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(5),
        Arc::clone(&writes),
        Arc::clone(&write_count),
    )
    .with_target_fps(33);

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));

    let runtime = tokio::runtime::Runtime::new().expect("create tokio runtime");
    runtime
        .block_on(manager.connect_device("slow", device_id, "slow:cache-cleanup"))
        .expect("connect should succeed");

    assert_eq!(manager.cached_display_fps("slow", device_id), Some(33));
    assert!(manager.unmap_device("slow:cache-cleanup"));
    assert_eq!(manager.cached_display_fps("slow", device_id), None);
}

#[tokio::test]
async fn connect_device_connects_backend_and_maps_layout_device() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Connect Flow Device".into(),
        led_count: 6,
        topology: LedTopology::Strip {
            count: 6,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));

    manager
        .connect_device("mock", device_id, "mock:connect-flow")
        .await
        .expect("connect_device should connect and map");

    assert_eq!(manager.mapped_device_count(), 1);

    let layout = make_layout(vec![make_zone("zone_0", "mock:connect-flow", 6)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[12, 34, 56]; 6],
    }];
    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 6);
    assert!(stats.errors.is_empty());
}

#[tokio::test]
async fn write_frame_hands_shared_led_payload_to_backend_queue() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let backend = SharedPayloadRecordingBackend::new(device_id, Arc::clone(&writes));
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("shared", device_id, "shared:leds")
        .await
        .expect("connect_device should connect and map");

    let layout = make_layout(vec![make_zone("zone_0", "shared:leds", 4)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[12, 34, 56]; 4],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    tokio::time::sleep(Duration::from_millis(30)).await;

    assert_eq!(stats.devices_written, 1);
    assert!(stats.errors.is_empty());
    let writes = writes.lock().await;
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].as_slice(), [expected_led_color([12, 34, 56]); 4]);
}

#[tokio::test]
async fn connect_device_fails_for_unknown_backend() {
    let mut manager = BackendManager::new();

    let error = manager
        .connect_device("missing-backend", DeviceId::new(), "missing:device")
        .await
        .expect_err("unknown backend should fail");
    assert!(
        error.to_string().contains("not registered"),
        "unexpected error: {error}"
    );
}

#[tokio::test]
async fn disconnect_device_disconnects_and_unmaps_layout_device() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Disconnect Flow Device".into(),
        led_count: 5,
        topology: LedTopology::Strip {
            count: 5,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));

    manager
        .connect_device("mock", device_id, "mock:disconnect-flow")
        .await
        .expect("connect should succeed");
    assert_eq!(manager.mapped_device_count(), 1);

    manager
        .disconnect_device("mock", device_id, "mock:disconnect-flow")
        .await
        .expect("disconnect should succeed");
    assert_eq!(manager.mapped_device_count(), 0);

    let layout = make_layout(vec![make_zone("zone_0", "mock:disconnect-flow", 5)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[200, 200, 200]; 5],
    }];
    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 0);
    assert!(stats.errors.is_empty());
}

#[tokio::test]
async fn disconnect_device_cleans_routing_even_when_backend_disconnect_fails() {
    let device_id = DeviceId::new();
    let backend = FailingDisconnectBackend {
        expected_device_id: device_id,
        connected: AtomicBool::new(false),
    };
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));

    manager
        .connect_device("fail_disconnect", device_id, "fail_disconnect:zombie")
        .await
        .expect("connect should succeed");

    let layout = make_layout(vec![make_zone("zone_0", "fail_disconnect:zombie", 4)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[80, 40, 20]; 4],
    }];
    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(manager.debug_snapshot().queue_count, 1);

    let error = manager
        .disconnect_device("fail_disconnect", device_id, "fail_disconnect:zombie")
        .await
        .expect_err("backend disconnect failure should still surface");
    let error_chain = format_error_chain(&error);
    assert!(
        error_chain.contains("simulated disconnect failure"),
        "unexpected error chain: {error_chain}"
    );

    assert_eq!(manager.mapped_device_count(), 0);
    assert_eq!(manager.debug_snapshot().queue_count, 0);

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 0);
    assert!(stats.errors.is_empty());
}

#[tokio::test]
async fn connect_device_caches_backend_target_fps_for_output_queue() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));
    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(5),
        Arc::clone(&writes),
        Arc::clone(&write_count),
    )
    .with_target_fps(37);

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("slow", device_id, "slow:fps-cache")
        .await
        .expect("connect should succeed");

    let layout = make_layout(vec![make_zone("zone_0", "slow:fps-cache", 4)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[1, 2, 3]; 4],
    }];
    manager.write_frame(&zone_colors, &layout);
    tokio::time::sleep(Duration::from_millis(40)).await;

    assert_eq!(manager.cached_display_fps("slow", device_id), Some(37));

    let snapshot = manager.debug_snapshot();
    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.target_fps, 37);
    assert_eq!(queue.frames_sent, 1);
}

#[tokio::test]
async fn disconnect_device_surfaces_backend_errors() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Disconnect Error Device".into(),
        led_count: 3,
        topology: LedTopology::Strip {
            count: 3,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));

    let error = manager
        .disconnect_device("mock", device_id, "mock:error")
        .await
        .expect_err("disconnect of non-connected device should fail");
    assert!(matches!(
        error.downcast_ref::<DeviceError>(),
        Some(DeviceError::Disconnected { device }) if device == &device_id.to_string()
    ));
}

#[tokio::test]
async fn write_device_colors_writes_immediately_to_connected_device() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Direct Write Device".into(),
        led_count: 4,
        topology: LedTopology::Strip {
            count: 4,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));

    manager
        .write_device_colors("mock", device_id, &[[1, 2, 3]; 4])
        .await
        .expect("direct write should succeed");
}

#[tokio::test]
async fn backend_io_connects_once_and_caches_target_fps() {
    let device_id = DeviceId::new();
    let connect_attempts = Arc::new(AtomicUsize::new(0));
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(ConnectRecordingBackend::new(
        device_id,
        Arc::clone(&connect_attempts),
        false,
        48,
    )));

    let io = manager
        .backend_io("connect_recording")
        .expect("backend io handle should exist");
    let output_policy = io.connect(device_id).await.expect("connect should succeed");

    manager.set_cached_output_policy("connect_recording", device_id, output_policy);
    manager.map_device("connect_recording:device", "connect_recording", device_id);

    assert_eq!(output_policy.display_fps(), 48);
    assert_eq!(connect_attempts.load(Ordering::Relaxed), 1);
    assert_eq!(
        manager.cached_display_fps("connect_recording", device_id),
        Some(48)
    );
}

#[tokio::test]
async fn backend_io_connect_failure_is_not_retried() {
    let device_id = DeviceId::new();
    let connect_attempts = Arc::new(AtomicUsize::new(0));
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(ConnectRecordingBackend::new(
        device_id,
        Arc::clone(&connect_attempts),
        true,
        60,
    )));

    let io = manager
        .backend_io("connect_recording")
        .expect("backend io handle should exist");
    let error = io
        .connect(device_id)
        .await
        .expect_err("connect failure should surface directly");

    assert!(error.to_string().contains("connect failure"));
    assert_eq!(connect_attempts.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn backend_io_connect_timeout_does_not_include_backend_lock_wait() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));
    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(100),
        Arc::clone(&writes),
        Arc::clone(&write_count),
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    let io = manager
        .backend_io("slow")
        .expect("backend io handle should exist");
    io.connect(device_id)
        .await
        .expect("initial connect should succeed");

    let write_task = {
        let io = io.clone();
        tokio::spawn(async move {
            let colors = vec![[1, 2, 3]; 4];
            io.write_colors(device_id, &colors)
                .await
                .expect("slow write should succeed");
        })
    };
    tokio::time::sleep(Duration::from_millis(10)).await;

    let output_policy = io
        .connect_with_timeout(device_id, Duration::from_millis(20))
        .await
        .expect("timeout should start after the backend lock is acquired");

    write_task.await.expect("write task should not panic");
    assert_eq!(output_policy.display_fps(), 60);
    assert_eq!(write_count.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn backend_io_connect_timeout_does_not_retry_or_disconnect() {
    let device_id = DeviceId::new();
    let connect_attempts = Arc::new(AtomicUsize::new(0));
    let disconnect_attempts = Arc::new(AtomicUsize::new(0));

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(TimeoutConnectBackend {
        expected_device_id: device_id,
        connect_attempts: Arc::clone(&connect_attempts),
        disconnect_attempts: Arc::clone(&disconnect_attempts),
    }));
    let io = manager
        .backend_io("timeout_connect")
        .expect("backend io handle should exist");

    let error = io
        .connect_with_timeout(device_id, Duration::from_millis(20))
        .await
        .expect_err("connect should time out");

    assert!(matches!(error, DeviceError::Timeout { .. }));
    assert_eq!(connect_attempts.load(Ordering::Relaxed), 1);
    assert_eq!(
        disconnect_attempts.load(Ordering::Relaxed),
        0,
        "timeout handling must not mutate backend lifecycle state"
    );
}

#[tokio::test]
async fn backend_io_transport_timeout_is_not_retried_or_disconnected() {
    let device_id = DeviceId::new();
    let connect_attempts = Arc::new(AtomicUsize::new(0));
    let disconnect_attempts = Arc::new(AtomicUsize::new(0));

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(TransportTimeoutConnectBackend {
        expected_device_id: device_id,
        connect_attempts: Arc::clone(&connect_attempts),
        disconnect_attempts: Arc::clone(&disconnect_attempts),
    }));
    let io = manager
        .backend_io("transport_timeout_connect")
        .expect("backend io handle should exist");

    let error = io
        .connect(device_id)
        .await
        .expect_err("connect should surface transport timeout");
    assert_eq!(
        error.recoverability(),
        hypercolor_types::device::ErrorRecoverability::Retry
    );
    assert!(matches!(error, DeviceError::Timeout { .. }));
    assert_eq!(connect_attempts.load(Ordering::Relaxed), 1);
    assert_eq!(
        disconnect_attempts.load(Ordering::Relaxed),
        0,
        "transport failures must not mutate backend lifecycle state"
    );
}

#[tokio::test]
async fn backend_io_write_colors_targets_backend_directly() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let brightness_writes = Arc::new(Mutex::new(Vec::new()));
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(DirectControlRecordingBackend::new(
        device_id,
        Arc::clone(&writes),
        Arc::clone(&brightness_writes),
    )));

    let io = manager
        .backend_io("recording")
        .expect("backend io handle should exist");
    io.connect(device_id).await.expect("connect should succeed");
    io.write_colors(device_id, &[[9, 8, 7]; 4])
        .await
        .expect("direct write should succeed");

    assert_eq!(*writes.lock().await, vec![vec![[9, 8, 7]; 4]]);
    assert!(brightness_writes.lock().await.is_empty());
}

#[tokio::test]
async fn backend_io_set_brightness_targets_backend_directly() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let brightness_writes = Arc::new(Mutex::new(Vec::new()));
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(DirectControlRecordingBackend::new(
        device_id,
        Arc::clone(&writes),
        Arc::clone(&brightness_writes),
    )));

    let io = manager
        .backend_io("recording")
        .expect("backend io handle should exist");
    io.connect(device_id).await.expect("connect should succeed");
    io.set_brightness(device_id, 64)
        .await
        .expect("brightness write should succeed");

    assert!(
        writes.lock().await.is_empty(),
        "brightness should not write colors"
    );
    assert_eq!(*brightness_writes.lock().await, vec![64]);
}

#[tokio::test]
async fn backend_io_disconnect_stops_future_direct_writes() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let brightness_writes = Arc::new(Mutex::new(Vec::new()));
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(DirectControlRecordingBackend::new(
        device_id,
        Arc::clone(&writes),
        Arc::clone(&brightness_writes),
    )));

    let io = manager
        .backend_io("recording")
        .expect("backend io handle should exist");
    io.connect(device_id).await.expect("connect should succeed");
    io.disconnect(device_id)
        .await
        .expect("disconnect should succeed");

    let error = io
        .write_colors(device_id, &[[1, 2, 3]; 4])
        .await
        .expect_err("writes should fail after disconnect");
    assert!(
        matches!(error, DeviceError::Disconnected { device } if device == device_id.to_string())
    );
}

#[tokio::test]
async fn backend_io_connected_device_info_returns_backend_metadata() {
    let device_id = DeviceId::new();
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(MetadataRefreshingBackend::new(device_id)));

    let io = manager
        .backend_io("metadata")
        .expect("backend io handle should exist");
    io.connect(device_id).await.expect("connect should succeed");

    let info = io
        .connected_device_info(device_id)
        .await
        .expect("metadata refresh should succeed")
        .expect("connected metadata should exist");

    assert_eq!(info.name, "Connected Metadata Device");
    assert_eq!(info.capabilities.led_count, 12);
}

#[tokio::test]
async fn write_device_colors_fails_for_unknown_backend() {
    let mut manager = BackendManager::new();
    let error = manager
        .write_device_colors("missing", DeviceId::new(), &[[0, 0, 0]; 1])
        .await
        .expect_err("missing backend should fail");

    assert!(
        error.to_string().contains("not registered"),
        "unexpected error: {error}"
    );
}

#[tokio::test]
async fn set_device_brightness_targets_backend_directly() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let brightness_writes = Arc::new(Mutex::new(Vec::new()));

    let backend = DirectControlRecordingBackend::new(
        device_id,
        Arc::clone(&writes),
        Arc::clone(&brightness_writes),
    );
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));

    manager
        .set_device_brightness("recording", device_id, 128)
        .await
        .expect("brightness write should succeed");

    assert!(
        writes.lock().await.is_empty(),
        "brightness should not write colors"
    );
    assert_eq!(*brightness_writes.lock().await, vec![128]);
}

#[tokio::test]
async fn connected_device_info_returns_backend_metadata() {
    let device_id = DeviceId::new();
    let backend = MetadataRefreshingBackend::new(device_id);
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));

    let info = manager
        .connected_device_info("metadata", device_id)
        .await
        .expect("metadata lookup should succeed")
        .expect("connected device metadata should exist");

    assert_eq!(info.id, device_id);
    assert_eq!(info.name, "Connected Metadata Device");
    assert_eq!(info.firmware_version.as_deref(), Some("2.0.0"));
    assert_eq!(info.segments.len(), 2);
    assert_eq!(
        info.segments[0].topology,
        DeviceTopologyHint::Ring { count: 4 }
    );
    assert_eq!(info.capabilities.led_count, 12);
    assert_eq!(info.capabilities.max_fps, 30);
}

#[tokio::test]
async fn display_output_lane_targets_registered_backend() {
    let device_id = DeviceId::new();
    let display_writes = Arc::new(Mutex::new(Vec::new()));

    let backend = DisplayRecordingBackend::new(device_id, Arc::clone(&display_writes));
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));

    let jpeg_data = vec![0xFF, 0xD8, 0xFF, 0xDB];
    manager
        .display_output_lane("display", device_id)
        .expect("registered display backend should expose a lane")
        .write(Arc::new(OwnedDisplayFramePayload::jpeg(
            0,
            0,
            Arc::new(jpeg_data.clone()),
        )))
        .await
        .expect("display write should succeed");

    assert_eq!(*display_writes.lock().await, vec![jpeg_data]);
}

#[tokio::test]
async fn display_output_lane_tracks_delivery_telemetry() {
    let device_id = DeviceId::new();
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let backend = DisplayRecordingBackend::new(device_id, Arc::clone(&display_writes));
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    let lane = manager
        .display_output_lane("display", device_id)
        .expect("registered display backend should expose a lane");

    let initial = lane.statistics();
    assert_ne!(initial.queue_generation, 0);
    assert_eq!(initial.transport_started, 0);
    lane.write(Arc::new(OwnedDisplayFramePayload::jpeg(
        16,
        16,
        Arc::new(vec![0xFF, 0xD8, 0xFF, 0xDB]),
    )))
    .await
    .expect("display delivery should succeed");

    let delivered = lane.statistics();
    assert_eq!(delivered.queue_generation, initial.queue_generation);
    assert_eq!(delivered.transport_started, 1);
    assert_eq!(delivered.transport_completed, 1);
    assert_eq!(delivered.transport_failed, 0);

    let shared = manager.device_output_statistics();
    assert_eq!(shared.len(), 1);
    assert_eq!(shared[0].device_id, device_id);
    assert_eq!(
        shared[0].display_queue_generation,
        Some(initial.queue_generation)
    );
    assert_eq!(shared[0].display_transport_started, 1);
    assert_eq!(shared[0].display_transport_completed, 1);
    assert_eq!(shared[0].display_transport_failed, 0);
    assert_eq!(
        manager.debug_snapshot().queues[0].display_transport_started,
        1
    );
}

#[tokio::test]
async fn device_output_statistics_merge_led_and_display_lanes() {
    let device_id = DeviceId::new();
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let backend = DisplayRecordingBackend::new(device_id, Arc::clone(&display_writes));
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("display:combined", "display", device_id);
    let layout = make_layout(vec![make_zone("zone_0", "display:combined", 1)]);
    manager.write_frame(
        &[ZoneColors {
            zone_id: "zone_0".into(),
            colors: vec![[16, 32, 64]],
        }],
        &layout,
    );
    let lane = manager
        .display_output_lane("display", device_id)
        .expect("registered backend should expose a display lane");
    lane.write(Arc::new(OwnedDisplayFramePayload::jpeg(
        16,
        16,
        Arc::new(vec![1]),
    )))
    .await
    .expect("display delivery should succeed");

    let statistics = manager.device_output_statistics();
    assert_eq!(statistics.len(), 1);
    assert_eq!(statistics[0].device_id, device_id);
    assert_ne!(statistics[0].queue_generation, 0);
    assert_eq!(
        statistics[0].display_queue_generation,
        Some(lane.queue_generation())
    );
    assert_eq!(statistics[0].display_transport_started, 1);
    assert_eq!(statistics[0].display_transport_completed, 1);
}

#[tokio::test]
async fn display_output_failures_join_the_typed_lifecycle_fence() {
    let device_id = DeviceId::new();
    let fail_next = Arc::new(AtomicBool::new(true));
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(RecoveringDisplayBackend::new(
        device_id,
        Arc::clone(&fail_next),
    )));
    let lane = manager
        .display_output_lane("recovering_display", device_id)
        .expect("registered display backend should expose a lane");
    let payload = Arc::new(OwnedDisplayFramePayload::jpeg(
        16,
        16,
        Arc::new(vec![0xFF, 0xD8, 0xFF, 0xDB]),
    ));

    lane.write(Arc::clone(&payload))
        .await
        .expect_err("first display delivery should fail");

    let failures = manager.async_write_failures();
    assert_eq!(failures.len(), 1);
    let failure = failures[0].clone();
    assert_eq!(failure.backend_id, "recovering_display");
    assert_eq!(failure.device_id, device_id);
    assert_eq!(
        failure.delivery_id.queue_generation,
        lane.queue_generation()
    );
    assert_eq!(failure.delivery_id.sequence, 1);
    assert!(failure.is_current());
    assert!(matches!(failure.error, DeviceError::WriteError { .. }));

    lane.write(payload)
        .await
        .expect("newer successful display delivery should recover the lane");

    assert!(!failure.is_current());
    assert!(!failure.try_acknowledge());
    assert!(manager.async_write_failures().is_empty());
    assert_eq!(lane.statistics().transport_started, 2);
    assert_eq!(lane.statistics().transport_completed, 1);
    assert_eq!(lane.statistics().transport_failed, 1);
}

#[tokio::test]
async fn concurrent_display_deliveries_preserve_physical_order() {
    let device_id = DeviceId::new();
    let attempts = Arc::new(AtomicUsize::new(0));
    let first_entered = Arc::new(Notify::new());
    let release_first = Arc::new(Notify::new());
    let entry_order = Arc::new(Mutex::new(Vec::new()));
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(OrderedDisplayBackend::new(
        "ordered_display",
        device_id,
        Arc::clone(&attempts),
        Arc::clone(&first_entered),
        Arc::clone(&release_first),
        Arc::clone(&entry_order),
        true,
    )));
    let lane = manager
        .display_output_lane("ordered_display", device_id)
        .expect("registered display backend should expose a lane");
    let older_payload = Arc::new(OwnedDisplayFramePayload::jpeg(16, 16, Arc::new(vec![1])));
    let newer_payload = Arc::new(OwnedDisplayFramePayload::jpeg(16, 16, Arc::new(vec![2])));

    let older_lane = lane.clone();
    let older_write = tokio::spawn(async move { older_lane.write(older_payload).await });
    first_entered.notified().await;

    let newer_lane = lane.clone();
    let newer_write = tokio::spawn(async move { newer_lane.write(newer_payload).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(attempts.load(Ordering::Acquire), 1);
    assert_eq!(*entry_order.lock().await, vec![1]);

    release_first.notify_one();
    older_write
        .await
        .expect("older display task should complete")
        .expect("older display delivery should succeed");
    newer_write
        .await
        .expect("newer display task should complete")
        .expect("newer display delivery should succeed");

    assert_eq!(*entry_order.lock().await, vec![1, 2]);
    assert_eq!(lane.statistics().transport_started, 2);
    assert_eq!(lane.statistics().transport_completed, 2);
    assert_eq!(lane.statistics().transport_failed, 0);
}

#[tokio::test]
async fn backend_replacement_waits_for_in_flight_display_delivery() {
    let device_id = DeviceId::new();
    let old_attempts = Arc::new(AtomicUsize::new(0));
    let new_attempts = Arc::new(AtomicUsize::new(0));
    let old_entered = Arc::new(Notify::new());
    let release_old = Arc::new(Notify::new());
    let entry_order = Arc::new(Mutex::new(Vec::new()));
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(OrderedDisplayBackend::new(
        "replaceable_display",
        device_id,
        Arc::clone(&old_attempts),
        Arc::clone(&old_entered),
        Arc::clone(&release_old),
        Arc::clone(&entry_order),
        true,
    )));
    let old_lane = manager
        .display_output_lane("replaceable_display", device_id)
        .expect("initial backend should expose a lane");
    let old_generation = old_lane.backend_generation();
    let old_write_lane = old_lane.clone();
    let old_write = tokio::spawn(async move {
        old_write_lane
            .write(Arc::new(OwnedDisplayFramePayload::jpeg(
                16,
                16,
                Arc::new(vec![1]),
            )))
            .await
    });
    old_entered.notified().await;

    manager.register_backend(Arc::new(OrderedDisplayBackend::new(
        "replaceable_display",
        device_id,
        Arc::clone(&new_attempts),
        Arc::new(Notify::new()),
        Arc::new(Notify::new()),
        Arc::clone(&entry_order),
        false,
    )));
    let new_lane = manager
        .display_output_lane("replaceable_display", device_id)
        .expect("replacement backend should expose a lane");
    assert!(!old_lane.is_active());
    assert_ne!(new_lane.backend_generation(), old_generation);

    let new_write_lane = new_lane.clone();
    let new_write = tokio::spawn(async move {
        new_write_lane
            .write(Arc::new(OwnedDisplayFramePayload::jpeg(
                16,
                16,
                Arc::new(vec![2]),
            )))
            .await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(new_attempts.load(Ordering::Acquire), 0);
    assert_eq!(*entry_order.lock().await, vec![1]);

    release_old.notify_one();
    old_write
        .await
        .expect("old write task should complete")
        .expect("in-flight old write should drain");
    new_write
        .await
        .expect("new write task should complete")
        .expect("replacement write should succeed");
    assert_eq!(*entry_order.lock().await, vec![1, 2]);
}

#[tokio::test]
async fn backend_replacement_preserves_retired_display_failure_ticket_until_claimed() {
    let device_id = DeviceId::new();
    let fail_next = Arc::new(AtomicBool::new(true));
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(RecoveringDisplayBackend::new(
        device_id,
        Arc::clone(&fail_next),
    )));
    let old_lane = manager
        .display_output_lane("recovering_display", device_id)
        .expect("initial backend should expose a lane");
    old_lane
        .write(Arc::new(OwnedDisplayFramePayload::jpeg(
            16,
            16,
            Arc::new(vec![1]),
        )))
        .await
        .expect_err("initial delivery should fail");
    let failure = manager
        .async_write_failures()
        .into_iter()
        .next()
        .expect("initial lane should retain its failure");
    assert!(failure.is_current());

    manager.register_backend(Arc::new(RecoveringDisplayBackend::new(
        device_id,
        Arc::new(AtomicBool::new(false)),
    )));
    let new_lane = manager
        .display_output_lane("recovering_display", device_id)
        .expect("replacement backend should expose a lane");

    assert!(!old_lane.is_active());
    assert!(failure.is_current());
    let retained_failure = manager
        .async_write_failures()
        .into_iter()
        .next()
        .expect("retired display failure should remain available to lifecycle fencing");
    assert!(retained_failure.is_from_retired_generation());
    assert!(retained_failure.try_acknowledge());
    assert!(!failure.is_current());
    assert!(manager.async_write_failures().is_empty());
    assert_ne!(new_lane.queue_generation(), old_lane.queue_generation());
    assert_ne!(new_lane.backend_generation(), old_lane.backend_generation());
    old_lane
        .write(Arc::new(OwnedDisplayFramePayload::jpeg(
            16,
            16,
            Arc::new(vec![2]),
        )))
        .await
        .expect_err("retired lane must reject new deliveries");
    assert!(manager.async_write_failures().is_empty());
}

#[tokio::test]
async fn claimed_retired_retry_failure_releases_supervisor_generation() {
    let device_id = DeviceId::new();
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(
        RecoveringDisplayBackend::new(device_id, Arc::new(AtomicBool::new(true))).with_failure(
            DeviceError::Timeout {
                after: Duration::from_millis(25),
            },
        ),
    ));
    let old_lane = manager
        .display_output_lane("recovering_display", device_id)
        .expect("initial backend should expose a lane");
    old_lane
        .write(Arc::new(OwnedDisplayFramePayload::jpeg(
            16,
            16,
            Arc::new(vec![1]),
        )))
        .await
        .expect_err("initial delivery should time out");

    manager.register_backend(Arc::new(RecoveringDisplayBackend::new(
        device_id,
        Arc::new(AtomicBool::new(false)),
    )));
    let _new_lane = manager
        .display_output_lane("recovering_display", device_id)
        .expect("replacement backend should expose a lane");
    let failure = manager
        .async_write_failures()
        .into_iter()
        .next()
        .expect("retired retryable failure should remain available for one claim");

    assert!(failure.is_from_retired_generation());
    assert!(matches!(failure.error, DeviceError::Timeout { .. }));
    assert!(failure.try_acknowledge());
    assert!(manager.async_write_failures().is_empty());
    assert_eq!(
        manager
            .display_delivery_supervisor_statistics()
            .retained_generations,
        1
    );
}

#[tokio::test]
async fn retired_retry_failure_precedes_current_generation_failure() {
    let device_id = DeviceId::new();
    let timeout_error = DeviceError::Timeout {
        after: Duration::from_millis(25),
    };
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(
        RecoveringDisplayBackend::new(device_id, Arc::new(AtomicBool::new(true)))
            .with_failure(timeout_error.clone()),
    ));
    manager
        .display_output_lane("recovering_display", device_id)
        .expect("initial backend should expose a lane")
        .write(Arc::new(OwnedDisplayFramePayload::jpeg(
            16,
            16,
            Arc::new(vec![1]),
        )))
        .await
        .expect_err("initial generation should time out");

    manager.register_backend(Arc::new(
        RecoveringDisplayBackend::new(device_id, Arc::new(AtomicBool::new(true)))
            .with_failure(timeout_error),
    ));
    manager
        .display_output_lane("recovering_display", device_id)
        .expect("replacement backend should expose a lane")
        .write(Arc::new(OwnedDisplayFramePayload::jpeg(
            16,
            16,
            Arc::new(vec![2]),
        )))
        .await
        .expect_err("current generation should time out");

    let failures = manager.async_write_failures();
    assert_eq!(failures.len(), 2);
    assert!(failures[0].is_from_retired_generation());
    assert!(!failures[1].is_from_retired_generation());
    assert!(failures[0].try_acknowledge());
    let current_failure = manager
        .async_write_failures()
        .into_iter()
        .next()
        .expect("current generation failure should remain after retired claim");
    assert!(!current_failure.is_from_retired_generation());
    assert!(current_failure.try_acknowledge());
}

#[tokio::test]
async fn display_delivery_does_not_hold_the_backend_manager_lock() {
    let device_id = DeviceId::new();
    let attempts = Arc::new(AtomicUsize::new(0));
    let first_entered = Arc::new(Notify::new());
    let release_first = Arc::new(Notify::new());
    let manager = Arc::new(Mutex::new(BackendManager::new()));
    let lane = {
        let mut manager = manager.lock().await;
        manager.register_backend(Arc::new(OrderedDisplayBackend::new(
            "lock_release_display",
            device_id,
            attempts,
            Arc::clone(&first_entered),
            Arc::clone(&release_first),
            Arc::new(Mutex::new(Vec::new())),
            true,
        )));
        manager
            .display_output_lane("lock_release_display", device_id)
            .expect("registered backend should expose a lane")
    };

    let write = tokio::spawn(async move {
        lane.write(Arc::new(OwnedDisplayFramePayload::jpeg(
            16,
            16,
            Arc::new(vec![1]),
        )))
        .await
    });
    first_entered.notified().await;
    let guard = tokio::time::timeout(Duration::from_millis(100), manager.lock())
        .await
        .expect("manager lock should remain available during display I/O");
    drop(guard);
    release_first.notify_one();
    write
        .await
        .expect("display task should complete")
        .expect("display delivery should succeed");
}

#[tokio::test]
async fn direct_control_suppresses_queued_writes_until_released() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let brightness_writes = Arc::new(Mutex::new(Vec::new()));

    let backend = DirectControlRecordingBackend::new(
        device_id,
        Arc::clone(&writes),
        Arc::clone(&brightness_writes),
    );
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("recording:device", "recording", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "recording:device", 4)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[9, 9, 9]; 4],
    }];

    let direct_control = manager.begin_direct_control("recording", device_id);
    let nested_direct_control = manager.begin_direct_control("recording", device_id);
    assert!(manager.is_direct_control_active("recording", device_id));
    drop(nested_direct_control);
    assert!(manager.is_direct_control_active("recording", device_id));

    let suppressed_stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(suppressed_stats.devices_written, 0);
    assert_eq!(suppressed_stats.total_leds, 0);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        writes.lock().await.is_empty(),
        "queued writes should be suppressed"
    );

    manager
        .write_device_colors("recording", device_id, &[[1, 2, 3]; 4])
        .await
        .expect("direct writes should still succeed");
    assert_eq!(*writes.lock().await, vec![vec![[1, 2, 3]; 4]]);

    drop(direct_control);
    assert!(!manager.is_direct_control_active("recording", device_id));

    let resumed_stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(resumed_stats.devices_written, 1);
    assert_eq!(resumed_stats.total_leds, 4);
    tokio::time::sleep(Duration::from_millis(30)).await;

    let recorded = writes.lock().await.clone();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[1], vec![expected_led_color([9, 9, 9]); 4]);
    assert!(
        brightness_writes.lock().await.is_empty(),
        "direct-control suppression should not touch brightness"
    );
}

#[test]
fn direct_control_guard_releases_during_panic_unwinding() {
    let manager = BackendManager::new();
    let device_id = DeviceId::new();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _direct_control = manager.begin_direct_control("recording", device_id);
        panic!("injected direct-control panic");
    }));

    assert!(result.is_err());
    assert!(!manager.is_direct_control_active("recording", device_id));
}

#[tokio::test]
async fn direct_control_guard_releases_when_task_is_cancelled() {
    let manager = BackendManager::new();
    let device_id = DeviceId::new();
    let direct_control = manager.begin_direct_control("recording", device_id);
    let task = tokio::spawn(async move {
        let _direct_control = direct_control;
        std::future::pending::<()>().await;
    });
    tokio::task::yield_now().await;

    assert!(manager.is_direct_control_active("recording", device_id));
    task.abort();
    let error = task
        .await
        .expect_err("cancelled direct-control task should stop");
    assert!(error.is_cancelled());
    assert!(!manager.is_direct_control_active("recording", device_id));
}

// ── write_frame Tests ───────────────────────────────────────────────────────

#[tokio::test]
async fn write_frame_routes_to_correct_backend() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Test Strip".into(),
        led_count: 10,
        topology: LedTopology::Strip {
            count: 10,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("mock:strip_1", "mock", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "mock:strip_1", 10)]);

    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[255, 0, 0]; 10],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 10);
    assert!(stats.errors.is_empty());
}

#[tokio::test]
async fn write_frame_scales_device_output_brightness() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let brightness_writes = Arc::new(Mutex::new(Vec::new()));
    let backend = DirectControlRecordingBackend::new(
        device_id,
        Arc::clone(&writes),
        Arc::clone(&brightness_writes),
    );
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("recording:strip", "recording", device_id);
    manager.set_device_output_brightness(device_id, 0.5);

    let layout = make_layout(vec![make_zone("zone_0", "recording:strip", 4)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[200, 100, 50]; 4],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 4);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        *writes.lock().await,
        vec![vec![
            expected_led_color_with_brightness([200, 100, 50], 0.5);
            4
        ]],
        "software output brightness should decode sRGB inputs, then scale in linear LED space"
    );
    assert!(
        brightness_writes.lock().await.is_empty(),
        "per-device output brightness should not issue hardware brightness writes"
    );
}

#[tokio::test]
async fn write_frame_encodes_srgb_for_devices_that_apply_their_own_gamma() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let backend = DirectControlRecordingBackend::new(
        device_id,
        Arc::clone(&writes),
        Arc::new(Mutex::new(Vec::new())),
    );
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("recording:strip", "recording", device_id);
    manager.set_device_output_brightness(device_id, 0.33);

    let mut device_info = make_multi_zone_device_info(device_id, 2, 2);
    device_info.capabilities.color_space = DeviceColorSpace::Srgb;
    assert!(manager.set_device_zone_segments("recording:strip", &device_info));

    // A dim saturated background: the case a second gamma pass erases.
    let dim_purple = [13, 0, 73];
    let layout = make_layout(vec![make_zone("zone_0", "recording:strip", 4)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![dim_purple; 4],
    }];
    manager.write_frame(&zone_colors, &layout);

    tokio::time::sleep(Duration::from_millis(30)).await;
    let linear = expected_led_color_with_brightness(dim_purple, 0.33);
    let expected = linear_led_color(dim_purple, 0.33).map(linear_to_srgb_u8);
    assert_eq!(*writes.lock().await, vec![vec![expected; 4]]);
    assert!(
        linear[2] < 8 && expected[2] >= 8,
        "linear bytes {linear:?} vanish in a 5-bit channel; sRGB bytes {expected:?} must not"
    );
    assert!(expected[0] > 0, "the red half of the purple must survive");

    device_info.capabilities.color_space = DeviceColorSpace::Rgb;
    assert!(manager.set_device_zone_segments("recording:strip", &device_info));
    manager.write_frame(&zone_colors, &layout);

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        writes.lock().await.last(),
        Some(&vec![linear; 4]),
        "a device that reverts to linear bytes stops being re-encoded"
    );
}

#[test]
fn device_output_brightness_tracks_effective_changes() {
    let mut manager = BackendManager::new();
    let device_id = DeviceId::new();

    assert_eq!(manager.device_output_brightness(device_id), 1.0);
    assert_eq!(manager.output_brightness_generation(), 0);

    manager.set_device_output_brightness(device_id, 0.5);
    assert_eq!(manager.device_output_brightness(device_id), 0.5);
    assert_eq!(manager.output_brightness_generation(), 1);

    manager.set_device_output_brightness(device_id, 0.5);
    assert_eq!(manager.output_brightness_generation(), 1);

    manager.set_device_output_brightness(device_id, -1.0);
    assert_eq!(manager.device_output_brightness(device_id), 0.0);
    assert_eq!(manager.output_brightness_generation(), 2);

    manager.set_device_output_brightness(device_id, 0.998);
    assert_eq!(manager.device_output_brightness(device_id), 0.998);
    assert_eq!(manager.output_brightness_generation(), 3);

    manager.set_device_output_brightness(device_id, 0.999);
    assert_eq!(manager.device_output_brightness(device_id), 1.0);
    assert_eq!(manager.output_brightness_generation(), 4);

    manager.set_device_output_brightness(device_id, 1.2);
    assert_eq!(manager.output_brightness_generation(), 4);
}

#[tokio::test]
async fn write_frame_decodes_screen_referred_srgb_before_hardware_output() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let brightness_writes = Arc::new(Mutex::new(Vec::new()));
    let backend = DirectControlRecordingBackend::new(
        device_id,
        Arc::clone(&writes),
        Arc::clone(&brightness_writes),
    );
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("recording:strip", "recording", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "recording:strip", 3)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[128, 128, 128], [255, 0, 255], [32, 64, 96]],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 3);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        *writes.lock().await,
        vec![vec![
            expected_led_color([128, 128, 128]),
            expected_led_color([255, 0, 255]),
            expected_led_color([32, 64, 96]),
        ]],
        "device writes should receive linear PWM values, not raw sRGB bytes"
    );
    assert!(
        brightness_writes.lock().await.is_empty(),
        "frame writes should not emit separate hardware brightness commands"
    );
}

#[tokio::test]
async fn write_frame_lifts_dark_chromatic_colors_without_blowing_out_neutrals() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let brightness_writes = Arc::new(Mutex::new(Vec::new()));
    let backend = DirectControlRecordingBackend::new(
        device_id,
        Arc::clone(&writes),
        Arc::clone(&brightness_writes),
    );
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("recording:strip", "recording", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "recording:strip", 3)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[0, 0, 128], [128, 128, 128], [255, 255, 255]],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 3);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(30)).await;
    let recorded = writes.lock().await.clone();
    let frame = recorded.first().expect("one frame should be written");

    assert!(
        frame[0][2] > baseline_srgb_to_led_pwm(128),
        "low-luminance blue should get a perceptual lift"
    );
    assert_eq!(
        frame[2],
        [255, 255, 255],
        "full white should remain unclipped"
    );
    assert!(
        frame[1][0] <= baseline_srgb_to_led_pwm(128).saturating_add(6),
        "neutral midtones should stay close to the source transfer"
    );
    assert!(
        brightness_writes.lock().await.is_empty(),
        "frame writes should not emit separate hardware brightness commands"
    );
}

#[tokio::test]
async fn write_frame_empty_layout_produces_no_writes() {
    let mut manager = BackendManager::new();
    let layout = make_layout(Vec::new());

    let stats = manager.write_frame(&[], &layout);
    assert_eq!(stats.devices_written, 0);
    assert_eq!(stats.total_leds, 0);
    assert!(stats.errors.is_empty());
}

#[tokio::test]
async fn write_frame_reuses_compiled_routing_plan_for_stable_layout() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Cached Strip".into(),
        led_count: 5,
        topology: LedTopology::Strip {
            count: 5,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("mock:cached-strip", "mock", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "mock:cached-strip", 5)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[255, 0, 0]; 5],
    }];

    manager.write_frame(&zone_colors, &layout);
    assert_eq!(manager.routing_plan_rebuild_count(), 1);
    assert_eq!(manager.ordered_routing_zone_count(&layout), 1);

    manager.write_frame(&zone_colors, &layout);
    assert_eq!(manager.routing_plan_rebuild_count(), 1);
}

#[tokio::test]
async fn ordered_routing_excludes_display_helper_zones() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Display Helper Strip".into(),
        led_count: 5,
        topology: LedTopology::Strip {
            count: 5,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("mock:display-helper", "mock", device_id);

    let mut display_zone = make_zone("display_helper", "mock:display-helper", 16);
    display_zone.zone_name = Some("Display".to_owned());
    let layout = make_layout(vec![
        make_zone("zone_0", "mock:display-helper", 5),
        display_zone,
    ]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[255, 0, 0]; 5],
    }];

    manager.write_frame(&zone_colors, &layout);

    assert_eq!(manager.routing_plan_rebuild_count(), 1);
    assert_eq!(manager.ordered_routing_zone_count(&layout), 1);
}

#[tokio::test]
async fn write_frame_rebuilds_routing_plan_when_layout_changes() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Cached Strip".into(),
        led_count: 5,
        topology: LedTopology::Strip {
            count: 5,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("mock:cached-strip", "mock", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "mock:cached-strip", 5)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[255, 0, 0]; 5],
    }];

    manager.write_frame(&zone_colors, &layout);
    assert_eq!(manager.routing_plan_rebuild_count(), 1);

    let mut remapped_zone = make_zone("zone_0", "mock:cached-strip", 5);
    remapped_zone.led_mapping = Some(vec![4, 3, 2, 1, 0]);
    let remapped_layout = make_layout(vec![remapped_zone]);

    manager.write_frame(&zone_colors, &remapped_layout);
    assert_eq!(manager.routing_plan_rebuild_count(), 2);
}

#[tokio::test]
async fn write_frame_rebuilds_routing_plan_when_zone_brightness_changes() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let brightness_writes = Arc::new(Mutex::new(Vec::new()));
    let backend = DirectControlRecordingBackend::new(
        device_id,
        Arc::clone(&writes),
        Arc::clone(&brightness_writes),
    );
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("recording:strip", "recording", device_id);

    let mut dim_zone = make_zone("zone_0", "recording:strip", 4);
    dim_zone.brightness = Some(0.25);
    let dim_layout = make_layout(vec![dim_zone]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[200, 100, 50]; 4],
    }];

    manager.write_frame(&zone_colors, &dim_layout);
    assert_eq!(manager.routing_plan_rebuild_count(), 1);
    tokio::time::sleep(Duration::from_millis(30)).await;

    let mut brighter_zone = make_zone("zone_0", "recording:strip", 4);
    brighter_zone.brightness = Some(0.5);
    let brighter_layout = make_layout(vec![brighter_zone]);

    manager.write_frame(&zone_colors, &brighter_layout);
    assert_eq!(manager.routing_plan_rebuild_count(), 2);

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        *writes.lock().await,
        vec![
            vec![expected_led_color_with_zone_brightness([200, 100, 50], 0.25); 4],
            vec![expected_led_color_with_zone_brightness([200, 100, 50], 0.5); 4],
        ]
    );
    assert!(brightness_writes.lock().await.is_empty());
}

#[test]
fn shared_layout_routing_tracks_copy_on_write_and_mapping_changes() {
    let mut manager = BackendManager::new();
    let mut layout = Arc::new(make_layout(vec![make_zone("zone_0", "mock:strip", 5)]));
    let first = manager.shared_routed_output_signature(&layout);
    assert_eq!(manager.routed_output_signature(&layout), first);
    assert_eq!(manager.shared_routed_output_signature(&layout), first);
    assert_eq!(manager.routing_plan_rebuild_count(), 1);

    Arc::make_mut(&mut layout).zones[0].led_mapping = Some(vec![4, 3, 2, 1, 0]);
    let remapped = manager.shared_routed_output_signature(&layout);
    assert_ne!(remapped, first);
    manager.map_device("mock:strip", "mock", DeviceId::new());
    assert_ne!(manager.shared_routed_output_signature(&layout), remapped);
    assert_eq!(manager.routing_plan_rebuild_count(), 3);
}

#[test]
fn routed_output_signature_tracks_layout_and_mapping_identity() {
    let first_device = DeviceId::new();
    let second_device = DeviceId::new();
    let mut manager = BackendManager::new();
    manager.map_device("mock:cached-strip", "mock", first_device);

    let layout = make_layout(vec![make_zone("zone_0", "mock:cached-strip", 5)]);
    let initial = manager.routed_output_signature(&layout);

    assert_eq!(manager.routed_output_signature(&layout), initial);

    let mut remapped_zone = make_zone("zone_0", "mock:cached-strip", 5);
    remapped_zone.led_mapping = Some(vec![4, 3, 2, 1, 0]);
    let remapped_layout = make_layout(vec![remapped_zone]);

    assert_ne!(manager.routed_output_signature(&remapped_layout), initial);

    manager.map_device("mock:cached-strip", "mock", second_device);

    assert_ne!(manager.routed_output_signature(&layout), initial);
}

#[tokio::test]
async fn write_frame_rebuilds_routing_plan_when_zone_segments_change() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Segmented Device".into(),
        led_count: 6,
        topology: LedTopology::Strip {
            count: 6,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("usb:dygma-defy", "mock", device_id);

    let mut zone = make_zone("zone_right_keys", "usb:dygma-defy", 4);
    zone.zone_name = Some("Right Keys".to_owned());
    let layout = make_layout(vec![zone]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_right_keys".into(),
        colors: vec![[0, 0, 255]; 4],
    }];

    assert!(manager.set_device_zone_segments(
        "usb:dygma-defy",
        &make_multi_zone_device_info(device_id, 2, 4)
    ));

    manager.write_frame(&zone_colors, &layout);
    assert_eq!(manager.routing_plan_rebuild_count(), 1);

    assert!(manager.set_device_zone_segments(
        "usb:dygma-defy",
        &make_multi_zone_device_info(device_id, 1, 5)
    ));

    manager.write_frame(&zone_colors, &layout);
    assert_eq!(manager.routing_plan_rebuild_count(), 2);
}

#[test]
fn connected_devices_without_layout_targets_reports_unreferenced_mappings() {
    let device_id = DeviceId::new();
    let mut manager = BackendManager::new();
    manager.map_device("usb:1532:0099:001-6-4-4", "usb", device_id);

    let layout = make_layout(Vec::new());

    let inactive = manager.connected_devices_without_layout_targets(&layout);
    assert_eq!(inactive, vec![("usb".to_owned(), device_id)]);
}

#[test]
fn connected_devices_without_layout_targets_treats_any_alias_as_active() {
    let device_id = DeviceId::new();
    let canonical = "usb:1532:0099:001-6-4-4";
    let physical_alias = device_id.to_string();

    let mut manager = BackendManager::new();
    manager.map_device(canonical, "usb", device_id);
    manager.map_device(physical_alias.clone(), "usb", device_id);

    let layout = make_layout(vec![make_zone("zone_0", &physical_alias, 11)]);

    let inactive = manager.connected_devices_without_layout_targets(&layout);
    assert!(inactive.is_empty());
}

#[test]
fn unassigned_output_zones_reports_whole_mapped_outputs_missing_from_layout() {
    let assigned_id = DeviceId::new();
    let unassigned_id = DeviceId::new();
    let mut manager = BackendManager::new();
    manager.map_device_with_segment(
        "usb:assigned",
        "usb",
        assigned_id,
        Some(SegmentRange::new(0, 2)),
    );
    manager.map_device_with_segment(
        "usb:unassigned",
        "usb",
        unassigned_id,
        Some(SegmentRange::new(0, 3)),
    );

    let layout = make_layout(vec![make_zone("assigned", "usb:assigned", 2)]);
    let unassigned = manager.unassigned_output_zones(&layout);

    assert_eq!(unassigned.len(), 1);
    assert_eq!(unassigned[0].device_id, "usb:unassigned");
    assert_eq!(unassigned[0].zone_name, None);
    assert_eq!(unassigned[0].topology.led_count(), 3);
}

#[test]
fn unassigned_output_zones_reports_missing_segments_for_partially_assigned_device() {
    let device_id = DeviceId::new();
    let mut manager = BackendManager::new();
    manager.map_device("usb:dygma-defy", "usb", device_id);
    assert!(manager.set_device_zone_segments(
        "usb:dygma-defy",
        &make_multi_zone_device_info(device_id, 2, 3)
    ));

    let mut left_zone = make_zone("left", "usb:dygma-defy", 2);
    left_zone.zone_name = Some("Left Keys".to_owned());
    let layout = make_layout(vec![left_zone]);
    let unassigned = manager.unassigned_output_zones(&layout);

    assert_eq!(unassigned.len(), 1);
    assert_eq!(unassigned[0].device_id, "usb:dygma-defy");
    assert_eq!(unassigned[0].zone_name.as_deref(), Some("Right Keys"));
    assert_eq!(unassigned[0].topology.led_count(), 3);
}

#[tokio::test]
async fn an_output_naming_a_segment_the_device_stopped_reporting_drives_and_covers_it_whole() {
    // A controller saved as one "Main" strip that now reports two physical
    // outputs: the saved output still lights every LED, and neither output
    // reads as unassigned underneath it.
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));
    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("wled:gledopto", "slow", device_id);
    assert!(manager.set_device_zone_segments(
        "wled:gledopto",
        &make_multi_zone_device_info(device_id, 2, 4)
    ));

    let mut main = make_zone("auto-wled-gledopto-main", "wled:gledopto", 6);
    main.zone_name = Some("Main".to_owned());
    let layout = make_layout(vec![main]);

    assert!(
        manager.unassigned_output_zones(&layout).is_empty(),
        "the saved whole-device output covers both reported segments"
    );

    // Full-scale channels pass the output transfer unchanged.
    let colors = vec![
        [255, 0, 0],
        [0, 255, 0],
        [0, 0, 255],
        [255, 255, 0],
        [0, 255, 255],
        [255, 0, 255],
    ];
    let stats = manager.write_frame(
        &[ZoneColors {
            zone_id: "auto-wled-gledopto-main".into(),
            colors: colors.clone(),
        }],
        &layout,
    );
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 6);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.first().expect("one frame should be written");
    assert_eq!(frame.as_slice(), colors.as_slice());
}

#[test]
fn an_attachment_output_on_a_vanished_slot_covers_only_its_own_range() {
    // A component on a slot the device no longer reports still drives its
    // own LED range: the segment under it is covered, and only the segment
    // it never touches reads as unassigned.
    let device_id = DeviceId::new();
    let mut manager = BackendManager::new();
    manager.map_device("wled:gledopto", "usb", device_id);
    assert!(manager.set_device_zone_segments(
        "wled:gledopto",
        &make_multi_zone_device_info(device_id, 2, 4)
    ));

    let mut strip = make_zone("attachment-wled-gledopto-main-0-0", "wled:gledopto", 2);
    strip.zone_name = Some("main".to_owned());
    strip.attachment = Some(OutputComponent {
        template_id: "custom-strip-2".to_owned(),
        slot_id: "main".to_owned(),
        instance: 0,
        led_start: Some(0),
        led_count: Some(2),
        led_mapping: None,
    });
    let layout = make_layout(vec![strip]);

    let unassigned = manager.unassigned_output_zones(&layout);
    let mut names = unassigned
        .iter()
        .filter_map(|zone| zone.zone_name.as_deref())
        .collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(names, vec!["Right Keys"]);
}

#[test]
fn an_output_that_drives_no_leds_covers_no_segment() {
    // A component bound with zero LEDs routes to an empty range; it writes
    // nothing, so the segment it sits in still reads as unassigned.
    let device_id = DeviceId::new();
    let mut manager = BackendManager::new();
    manager.map_device("usb:dygma-defy", "usb", device_id);
    assert!(manager.set_device_zone_segments(
        "usb:dygma-defy",
        &make_multi_zone_device_info(device_id, 2, 4)
    ));

    let mut empty = make_zone("attachment-empty", "usb:dygma-defy", 0);
    empty.zone_name = Some("Right Keys".to_owned());
    empty.attachment = Some(OutputComponent {
        template_id: "custom-strip-0".to_owned(),
        slot_id: "right-keys".to_owned(),
        instance: 0,
        led_start: Some(3),
        led_count: Some(0),
        led_mapping: None,
    });
    let unassigned = manager.unassigned_output_zones(&make_layout(vec![empty]));
    let mut names = unassigned
        .iter()
        .filter_map(|zone| zone.zone_name.as_deref())
        .collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(names, vec!["Left Keys", "Right Keys"]);
}

#[test]
fn a_logical_device_reports_only_its_own_segments_unassigned() {
    // Two logical devices split one controller; this one owns LEDs [0, 2).
    // The sibling's segment must not be filled through this mapping, which
    // would route it back onto the owned slice.
    let device_id = DeviceId::new();
    let mut manager = BackendManager::new();
    manager.map_device_with_segment(
        "logical:left",
        "usb",
        device_id,
        Some(SegmentRange::new(0, 2)),
    );
    assert!(manager.set_device_zone_segments(
        "logical:left",
        &make_multi_zone_device_info(device_id, 2, 4)
    ));

    let unplaced = manager.unassigned_output_zones(&make_layout(Vec::new()));
    let names = unplaced
        .iter()
        .filter_map(|zone| zone.zone_name.as_deref())
        .collect::<Vec<_>>();
    assert_eq!(names, vec!["Left Keys"]);

    let mut left = make_zone("left", "logical:left", 2);
    left.zone_name = Some("Left Keys".to_owned());
    assert!(
        manager
            .unassigned_output_zones(&make_layout(vec![left]))
            .is_empty()
    );
}

#[test]
fn unassigned_output_zones_treats_slot_ids_as_zone_aliases() {
    let device_id = DeviceId::new();
    let mut manager = BackendManager::new();
    manager.map_device("usb:nollie-32", "usb", device_id);
    assert!(manager.set_device_zone_segments(
        "usb:nollie-32",
        &DeviceInfo {
            id: device_id,
            name: "Nollie 32".to_owned(),
            vendor: "Nollie".to_owned(),
            family: DeviceFamily::new_static("nollie", "Nollie"),
            model: Some("nollie_32".to_owned()),
            connection_type: ConnectionType::Usb,
            origin: DeviceOrigin::native("test", "usb", ConnectionType::Usb),
            segments: vec![
                SegmentInfo {
                    name: "Channel 01".to_owned(),
                    led_count: 256,
                    topology: DeviceTopologyHint::Strip,
                    color_format: DeviceColorFormat::Rgb,
                    layout_hint: None,
                },
                SegmentInfo {
                    name: "Channel 02".to_owned(),
                    led_count: 256,
                    topology: DeviceTopologyHint::Strip,
                    color_format: DeviceColorFormat::Rgb,
                    layout_hint: None,
                },
            ],
            firmware_version: None,
            capabilities: DeviceCapabilities {
                led_count: 512,
                supports_direct: true,
                supports_brightness: true,
                has_display: false,
                display_resolution: None,
                max_fps: 60,
                color_space: hypercolor_types::device::DeviceColorSpace::default(),
                features: DeviceFeatures::default(),
            },
        }
    ));

    let mut channel_1 = make_zone("attachment-channel-1", "usb:nollie-32", 20);
    channel_1.zone_name = Some("channel-1".to_owned());
    channel_1.attachment = Some(OutputComponent {
        template_id: "lian-li-sl-infinity-fan".to_owned(),
        slot_id: "channel-1".to_owned(),
        instance: 0,
        led_start: Some(0),
        led_count: Some(20),
        led_mapping: None,
    });
    let layout = make_layout(vec![channel_1]);
    let unassigned = manager.unassigned_output_zones(&layout);

    assert_eq!(unassigned.len(), 1);
    assert_eq!(unassigned[0].zone_name.as_deref(), Some("Channel 02"));
}

#[tokio::test]
async fn write_frame_unmapped_zones_are_silently_skipped() {
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(MockDeviceBackend::new()));

    let layout = make_layout(vec![make_zone("zone_0", "wled:unknown_device", 5)]);

    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[0, 255, 0]; 5],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    // No mapping for "wled:unknown_device" — silently skipped.
    assert_eq!(stats.devices_written, 0);
    assert!(stats.errors.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn write_frame_unmapped_zones_stay_quiet_until_warnings_enabled() {
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(MockDeviceBackend::new()));

    let layout_device_id = "wled:unknown_device";
    let layout = make_layout(vec![make_zone("zone_0", layout_device_id, 5)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[0, 255, 0]; 5],
    }];

    manager.write_frame(&zone_colors, &layout);

    assert_eq!(manager.unmapped_layout_warning_count(), 0);

    manager.enable_unmapped_layout_warnings();
    manager.write_frame(&zone_colors, &layout);

    assert_eq!(manager.unmapped_layout_warning_count(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn write_frame_unmapped_zone_warns_once_until_mapping_changes() {
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(MockDeviceBackend::new()));
    manager.enable_unmapped_layout_warnings();

    let layout_device_id = "wled:unknown_device";
    let layout = make_layout(vec![make_zone("zone_0", layout_device_id, 5)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[0, 255, 0]; 5],
    }];

    manager.write_frame(&zone_colors, &layout);
    manager.write_frame(&zone_colors, &layout);

    assert_eq!(manager.unmapped_layout_warning_count(), 1);

    manager.map_device(layout_device_id, "mock", DeviceId::new());
    assert!(manager.unmap_device(layout_device_id));

    manager.write_frame(&zone_colors, &layout);

    assert_eq!(manager.unmapped_layout_warning_count(), 2);
}

#[tokio::test]
async fn write_frame_missing_backend_reports_error() {
    let device_id = DeviceId::new();
    let mut manager = BackendManager::new();
    // Map a device to a backend that isn't registered.
    manager.map_device("ghost:device_1", "ghost", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "ghost:device_1", 3)]);

    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[0, 0, 255]; 3],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 0);
    assert_eq!(stats.errors.len(), 1);
    assert!(stats.errors[0].contains("ghost"));
}

#[tokio::test]
async fn write_frame_backend_errors_are_not_reported_synchronously() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Failing Strip".into(),
        led_count: 5,
        topology: LedTopology::Strip {
            count: 5,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let mut backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");
    backend.fail_write = true;

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("mock:failing", "mock", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "mock:failing", 5)]);

    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[128, 128, 128]; 5],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert!(
        stats.errors.is_empty(),
        "queueing should succeed even if async write later fails"
    );

    tokio::time::sleep(Duration::from_millis(40)).await;
    let snapshot = manager.debug_snapshot();
    assert_eq!(snapshot.queue_count, 1);

    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.frames_received, 1);
    assert_eq!(queue.frames_sent, 0);
    assert!(
        queue
            .last_error
            .as_deref()
            .unwrap_or_default()
            .contains("mock write failure"),
        "expected async queue error details for debugging"
    );

    let failures = manager.async_write_failures();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].backend_id, "mock");
    assert_eq!(failures[0].device_id, device_id);
    assert_eq!(
        failures[0].delivery_id.queue_generation,
        queue.queue_generation
    );
    assert_eq!(
        failures[0].delivery_id.sequence,
        queue.last_transport_failed_sequence
    );
    assert!(failures[0].is_current());
    assert!(matches!(failures[0].error, DeviceError::WriteError { .. }));
    assert!(failures[0].error.to_string().contains("mock write failure"));

    let failure = failures[0].clone();
    assert!(failure.try_acknowledge());
    assert!(!failure.is_current());
    assert!(manager.async_write_failures().is_empty());
    assert!(
        manager.device_output_statistics()[0]
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("mock write failure"))
    );
}

#[tokio::test]
async fn newer_success_invalidates_exact_async_failure_ticket() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let attempts = Arc::new(AtomicUsize::new(0));
    let backend =
        FailOnceRecordingBackend::new(device_id, Arc::clone(&writes), Arc::clone(&attempts));

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("fail_once:fenced", "fail_once", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "fail_once:fenced", 4)]);
    let first = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[90, 45, 180]; 4],
    }];
    manager.write_frame(&first, &layout);

    let failure = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Some(failure) = manager.async_write_failures().into_iter().next() {
                break failure;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("first delivery should expose its exact failure ticket");
    assert!(failure.is_current());

    let second = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[12, 34, 56]; 4],
    }];
    manager.write_frame(&second, &layout);

    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if manager.device_output_statistics()[0].transport_completed == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("second delivery should complete");

    assert!(!failure.is_current());
    assert!(!failure.try_acknowledge());
    assert!(manager.async_write_failures().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn write_frame_dedupes_repeated_async_write_failure_warnings() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Failing Strip".into(),
        led_count: 5,
        topology: LedTopology::Strip {
            count: 5,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let mut backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");
    backend.fail_write = true;

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("mock:failing", "mock", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "mock:failing", 5)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[128, 128, 128]; 5],
    }];

    for _ in 0..3 {
        manager.write_frame(&zone_colors, &layout);
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    let snapshot = manager.debug_snapshot();
    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.errors_total, 3);
    assert!(
        queue
            .last_error
            .as_deref()
            .unwrap_or_default()
            .contains("mock write failure")
    );

    assert_eq!(queue.write_failure_warnings_total, 1);
}

#[tokio::test]
async fn write_frame_groups_multiple_zones_per_device() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Multi-Zone Device".into(),
        led_count: 8,
        topology: LedTopology::Strip {
            count: 8,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("mock:multi", "mock", device_id);

    // Two zones map to the same device — colors should be concatenated.
    let layout = make_layout(vec![
        make_zone("zone_top", "mock:multi", 4),
        make_zone("zone_bottom", "mock:multi", 4),
    ]);

    let zone_colors = vec![
        ZoneColors {
            zone_id: "zone_top".into(),
            colors: vec![[255, 0, 0]; 4],
        },
        ZoneColors {
            zone_id: "zone_bottom".into(),
            colors: vec![[0, 0, 255]; 4],
        },
    ];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 8); // 4 + 4 grouped into one write.
    assert!(stats.errors.is_empty());
}

#[tokio::test]
async fn write_frame_places_colors_into_configured_segments() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device_with_segment(
        "mock:left-segment",
        "slow",
        device_id,
        Some(SegmentRange::new(0, 2)),
    );
    manager.map_device_with_segment(
        "mock:right-segment",
        "slow",
        device_id,
        Some(SegmentRange::new(4, 2)),
    );

    let layout = make_layout(vec![
        make_zone("zone_left", "mock:left-segment", 2),
        make_zone("zone_right", "mock:right-segment", 2),
    ]);
    let zone_colors = vec![
        ZoneColors {
            zone_id: "zone_left".into(),
            colors: vec![[255, 0, 0], [255, 0, 0]],
        },
        ZoneColors {
            zone_id: "zone_right".into(),
            colors: vec![[0, 0, 255], [0, 0, 255]],
        },
    ];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 6);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.first().expect("one frame should be written");
    assert_eq!(
        frame.as_slice(),
        &[
            [255, 0, 0],
            [255, 0, 0],
            [0, 0, 0],
            [0, 0, 0],
            [0, 0, 255],
            [0, 0, 255],
        ]
    );
}

#[tokio::test]
async fn write_frame_fills_segment_from_single_sampled_color() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device_with_segment(
        "mock:point-zone",
        "slow",
        device_id,
        Some(SegmentRange::new(0, 4)),
    );

    let layout = make_layout(vec![make_zone("zone_point", "mock:point-zone", 1)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_point".into(),
        colors: vec![[24, 48, 96]],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 4);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.first().expect("one frame should be written");
    assert_eq!(frame.len(), 4);
    assert!(
        frame
            .iter()
            .all(|color| *color == expected_led_color([24, 48, 96]))
    );
}

#[tokio::test]
async fn write_frame_resamples_segment_when_sample_count_differs() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device_with_segment(
        "mock:resampled-zone",
        "slow",
        device_id,
        Some(SegmentRange::new(0, 4)),
    );

    let layout = make_layout(vec![make_zone("zone_resampled", "mock:resampled-zone", 2)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_resampled".into(),
        colors: vec![[255, 0, 0], [0, 0, 255]],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 4);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.first().expect("one frame should be written");
    assert_eq!(
        frame.as_slice(),
        &[
            expected_led_color([255, 0, 0]),
            expected_led_color([255, 0, 0]),
            expected_led_color([0, 0, 255]),
            expected_led_color([0, 0, 255]),
        ]
    );
}

#[tokio::test]
async fn write_frame_routes_multi_zone_device_by_zone_name() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device_with_segment(
        "usb:dygma-defy",
        "slow",
        device_id,
        Some(SegmentRange::new(0, 6)),
    );
    assert!(manager.set_device_zone_segments(
        "usb:dygma-defy",
        &DeviceInfo {
            id: device_id,
            name: "Dygma Defy".to_owned(),
            vendor: "Dygma".to_owned(),
            family: DeviceFamily::new_static("dygma", "Dygma"),
            model: Some("defy_wired".to_owned()),
            connection_type: ConnectionType::Usb,
            origin: DeviceOrigin::native("test", "usb", ConnectionType::Usb),
            segments: vec![
                SegmentInfo {
                    name: "Left Keys".to_owned(),
                    led_count: 2,
                    topology: DeviceTopologyHint::Custom,
                    color_format: DeviceColorFormat::Rgb,
                    layout_hint: None,
                },
                SegmentInfo {
                    name: "Right Keys".to_owned(),
                    led_count: 4,
                    topology: DeviceTopologyHint::Custom,
                    color_format: DeviceColorFormat::Rgb,
                    layout_hint: None,
                },
            ],
            firmware_version: None,
            capabilities: DeviceCapabilities {
                led_count: 6,
                supports_direct: true,
                supports_brightness: true,
                has_display: false,
                display_resolution: None,
                max_fps: 10,
                color_space: hypercolor_types::device::DeviceColorSpace::default(),
                features: DeviceFeatures::default(),
            },
        }
    ));

    let mut left_zone = make_zone("zone_left_keys", "usb:dygma-defy", 2);
    left_zone.zone_name = Some("Left Keys".to_owned());
    let mut right_zone = make_zone("zone_right_keys", "usb:dygma-defy", 4);
    right_zone.zone_name = Some("Right Keys".to_owned());

    let layout = make_layout(vec![left_zone, right_zone]);
    let zone_colors = vec![
        ZoneColors {
            zone_id: "zone_left_keys".into(),
            colors: vec![[255, 0, 0]; 2],
        },
        ZoneColors {
            zone_id: "zone_right_keys".into(),
            colors: vec![[0, 0, 255]; 4],
        },
    ];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 6);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.first().expect("one frame should be written");
    assert_eq!(
        frame.as_slice(),
        &[
            [255, 0, 0],
            [255, 0, 0],
            [0, 0, 255],
            [0, 0, 255],
            [0, 0, 255],
            [0, 0, 255],
        ]
    );
}

#[tokio::test]
async fn write_frame_routes_slot_alias_zone_name_to_hardware_segment() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device_with_segment(
        "usb:nollie-32",
        "slow",
        device_id,
        Some(SegmentRange::new(0, 5)),
    );
    assert!(manager.set_device_zone_segments(
        "usb:nollie-32",
        &DeviceInfo {
            id: device_id,
            name: "Nollie 32".to_owned(),
            vendor: "Nollie".to_owned(),
            family: DeviceFamily::new_static("nollie", "Nollie"),
            model: Some("nollie_32".to_owned()),
            connection_type: ConnectionType::Usb,
            origin: DeviceOrigin::native("test", "usb", ConnectionType::Usb),
            segments: vec![
                SegmentInfo {
                    name: "Channel 01".to_owned(),
                    led_count: 2,
                    topology: DeviceTopologyHint::Strip,
                    color_format: DeviceColorFormat::Rgb,
                    layout_hint: None,
                },
                SegmentInfo {
                    name: "Channel 02".to_owned(),
                    led_count: 3,
                    topology: DeviceTopologyHint::Strip,
                    color_format: DeviceColorFormat::Rgb,
                    layout_hint: None,
                },
            ],
            firmware_version: None,
            capabilities: DeviceCapabilities {
                led_count: 5,
                supports_direct: true,
                supports_brightness: true,
                has_display: false,
                display_resolution: None,
                max_fps: 60,
                color_space: hypercolor_types::device::DeviceColorSpace::default(),
                features: DeviceFeatures::default(),
            },
        }
    ));

    let mut channel_2 = make_zone("zone_channel_2", "usb:nollie-32", 3);
    channel_2.zone_name = Some("channel-2".to_owned());
    let layout = make_layout(vec![channel_2]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_channel_2".into(),
        colors: vec![[12, 34, 56]; 3],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 5);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.first().expect("one frame should be written");
    assert_eq!(frame.len(), 5);
    assert!(frame[..2].iter().all(|color| *color == [0, 0, 0]));
    assert!(
        frame[2..]
            .iter()
            .all(|color| *color == expected_led_color([12, 34, 56]))
    );
}

#[tokio::test]
async fn write_frame_pads_single_multi_zone_write_to_full_device_length() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device_with_segment(
        "usb:dygma-defy",
        "slow",
        device_id,
        Some(SegmentRange::new(0, 6)),
    );
    assert!(manager.set_device_zone_segments(
        "usb:dygma-defy",
        &DeviceInfo {
            id: device_id,
            name: "Dygma Defy".to_owned(),
            vendor: "Dygma".to_owned(),
            family: DeviceFamily::new_static("dygma", "Dygma"),
            model: Some("defy_wired".to_owned()),
            connection_type: ConnectionType::Usb,
            origin: DeviceOrigin::native("test", "usb", ConnectionType::Usb),
            segments: vec![
                SegmentInfo {
                    name: "Left Keys".to_owned(),
                    led_count: 2,
                    topology: DeviceTopologyHint::Custom,
                    color_format: DeviceColorFormat::Rgb,
                    layout_hint: None,
                },
                SegmentInfo {
                    name: "Right Keys".to_owned(),
                    led_count: 4,
                    topology: DeviceTopologyHint::Custom,
                    color_format: DeviceColorFormat::Rgb,
                    layout_hint: None,
                },
            ],
            firmware_version: None,
            capabilities: DeviceCapabilities {
                led_count: 6,
                supports_direct: true,
                supports_brightness: true,
                has_display: false,
                display_resolution: None,
                max_fps: 10,
                color_space: hypercolor_types::device::DeviceColorSpace::default(),
                features: DeviceFeatures::default(),
            },
        }
    ));

    let mut left_zone = make_zone("zone_left_keys", "usb:dygma-defy", 2);
    left_zone.zone_name = Some("Left Keys".to_owned());

    let layout = make_layout(vec![left_zone]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_left_keys".into(),
        colors: vec![[255, 0, 0]; 2],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 6);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.first().expect("one frame should be written");
    assert_eq!(
        frame.as_slice(),
        &[
            [255, 0, 0],
            [255, 0, 0],
            [0, 0, 0],
            [0, 0, 0],
            [0, 0, 0],
            [0, 0, 0],
        ]
    );
}

#[tokio::test]
async fn write_frame_applies_zone_led_mapping_before_segment_copy() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device_with_segment(
        "mock:mapped-zone",
        "slow",
        device_id,
        Some(SegmentRange::new(0, 3)),
    );

    let mut zone = make_zone("zone_mapped", "mock:mapped-zone", 3);
    zone.led_mapping = Some(vec![2, 0, 1]);
    let layout = make_layout(vec![zone]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_mapped".into(),
        colors: vec![[10, 0, 0], [20, 0, 0], [30, 0, 0]],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 3);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.first().expect("one frame should be written");
    assert_eq!(
        frame.as_slice(),
        &[
            expected_led_color([20, 0, 0]),
            expected_led_color([30, 0, 0]),
            expected_led_color([10, 0, 0]),
        ]
    );
}

#[tokio::test]
async fn write_frame_treats_identity_zone_led_mapping_as_direct_order() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device_with_segment(
        "mock:identity-mapped-zone",
        "slow",
        device_id,
        Some(SegmentRange::new(0, 3)),
    );

    let mut zone = make_zone("zone_identity_mapped", "mock:identity-mapped-zone", 3);
    zone.led_mapping = Some(vec![0, 1, 2]);
    let layout = make_layout(vec![zone]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_identity_mapped".into(),
        colors: vec![[10, 0, 0], [20, 0, 0], [30, 0, 0]],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 3);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.first().expect("one frame should be written");
    assert_eq!(
        frame.as_slice(),
        &[
            expected_led_color([10, 0, 0]),
            expected_led_color([20, 0, 0]),
            expected_led_color([30, 0, 0]),
        ]
    );
}

#[tokio::test]
async fn write_frame_uses_attachment_led_range_within_mapped_device() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device_with_segment(
        "usb:prismrgb-prism-s",
        "slow",
        device_id,
        Some(SegmentRange::new(0, 282)),
    );

    let mut zone = make_zone("zone_gpu", "usb:prismrgb-prism-s", 160);
    zone.attachment = Some(OutputComponent {
        template_id: "strimer-gpu".into(),
        slot_id: "gpu-strimer".into(),
        instance: 0,
        led_start: Some(120),
        led_count: Some(160),
        led_mapping: None,
    });
    let layout = make_layout(vec![zone]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_gpu".into(),
        colors: vec![[0, 0, 255]; 160],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 280);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.first().expect("one frame should be written");
    assert_eq!(frame.len(), 280);
    assert!(frame[..120].iter().all(|color| *color == [0, 0, 0]));
    assert!(frame[120..280].iter().all(|color| *color == [0, 0, 255]));
}

#[tokio::test]
async fn write_frame_uses_sampled_led_count_when_attachment_metadata_is_stale() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));
    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("usb:corsair-aio", "slow", device_id);

    let mut zone = make_zone("zone_aio", "usb:corsair-aio", 24);
    zone.attachment = Some(OutputComponent {
        template_id: "stale-aio-template".into(),
        slot_id: "pump".into(),
        instance: 0,
        led_start: Some(0),
        led_count: Some(44),
        led_mapping: None,
    });
    let layout = make_layout(vec![zone]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_aio".into(),
        colors: vec![[12, 34, 56]; 24],
    }];

    let stats = manager.write_frame(&zone_colors, &layout);
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 24);
    assert!(stats.errors.is_empty());

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.first().expect("one frame should be written");
    assert_eq!(frame.len(), 24);
    assert!(
        frame
            .iter()
            .all(|color| *color == expected_led_color([12, 34, 56]))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn write_frame_uses_absolute_attachment_coordinates_for_segmented_logical_device() {
    let buffer = SharedLogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buffer.clone())
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));
    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device_with_segment(
        "attachment:gpu",
        "slow",
        device_id,
        Some(SegmentRange::new(120, 108)),
    );

    let mut zone = make_zone("attachment_zone", "attachment:gpu", 108);
    zone.attachment = Some(OutputComponent {
        template_id: "strimer-gpu".into(),
        slot_id: "gpu-strimer".into(),
        instance: 0,
        led_start: Some(120),
        led_count: Some(108),
        led_mapping: None,
    });
    let layout = make_layout(vec![zone]);
    let zone_colors = vec![ZoneColors {
        zone_id: "attachment_zone".into(),
        colors: vec![[0, 0, 255]; 108],
    }];

    manager.write_frame(&zone_colors, &layout);
    manager.write_frame(&zone_colors, &layout);

    let logs = buffer.contents();
    assert_eq!(
        logs.matches("ignoring attachment segment override because it exceeds the mapped segment")
            .count(),
        0
    );
    assert_eq!(
        logs.matches("attachment segment length already matches the mapped segment")
            .count(),
        0
    );

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.last().expect("one frame should be written");
    assert_eq!(frame.len(), 228);
    assert!(frame[..120].iter().all(|color| *color == [0, 0, 0]));
    assert!(frame[120..228].iter().all(|color| *color == [0, 0, 255]));
}

#[tokio::test(flavor = "current_thread")]
async fn write_frame_uses_mapped_segment_when_attachment_length_already_matches() {
    let buffer = SharedLogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(buffer.clone())
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));
    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(10),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device_with_segment(
        "attachment-usb-16d0-1294-a04328385154315431202020ff01332e-gpu-strimer-120-0",
        "slow",
        device_id,
        Some(SegmentRange::new(0, 108)),
    );

    let mut zone = make_zone(
        "attachment-usb-16d0-1294-a04328385154315431202020ff01332e-gpu-strimer-120-0",
        "attachment-usb-16d0-1294-a04328385154315431202020ff01332e-gpu-strimer-120-0",
        108,
    );
    zone.attachment = Some(OutputComponent {
        template_id: "lian-li-gpu-strimer-4x27".into(),
        slot_id: "gpu-strimer".into(),
        instance: 0,
        led_start: Some(120),
        led_count: Some(108),
        led_mapping: None,
    });
    let layout = make_layout(vec![zone]);
    let zone_colors = vec![ZoneColors {
        zone_id: "attachment-usb-16d0-1294-a04328385154315431202020ff01332e-gpu-strimer-120-0"
            .into(),
        colors: vec![[0, 0, 255]; 108],
    }];

    manager.write_frame(&zone_colors, &layout);
    manager.write_frame(&zone_colors, &layout);

    let logs = buffer.contents();
    assert_eq!(
        logs.matches("ignoring attachment segment override because it exceeds the mapped segment")
            .count(),
        0
    );
    assert_eq!(
        logs.matches("attachment segment length already matches the mapped segment")
            .count(),
        0
    );

    tokio::time::sleep(Duration::from_millis(80)).await;
    let writes = writes.lock().await;
    let frame = writes.last().expect("one frame should be written");
    assert_eq!(frame.len(), 108);
    assert!(frame.iter().all(|color| *color == [0, 0, 255]));
}

#[tokio::test]
async fn write_frame_unknown_zone_id_warns_but_continues() {
    let device_id = DeviceId::new();
    let mock_config = MockDeviceConfig {
        name: "Strip".into(),
        led_count: 5,
        topology: LedTopology::Strip {
            count: 5,
            direction: hypercolor_types::spatial::StripDirection::LeftToRight,
        },
        id: Some(device_id),
    };

    let backend = MockDeviceBackend::new().with_device(&mock_config);
    backend.connect(&device_id).await.expect("connect");

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("mock:strip", "mock", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "mock:strip", 5)]);

    // Zone colors include a zone_id that doesn't exist in the layout.
    let zone_colors = vec![
        ZoneColors {
            zone_id: "zone_0".into(),
            colors: vec![[255, 255, 0]; 5],
        },
        ZoneColors {
            zone_id: "nonexistent_zone".into(),
            colors: vec![[0, 0, 0]; 3],
        },
    ];

    let stats = manager.write_frame(&zone_colors, &layout);
    // Only zone_0 is written; nonexistent_zone is skipped.
    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 5);
    assert!(stats.errors.is_empty());
}

#[tokio::test]
async fn write_frame_returns_immediately_with_slow_backend() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(160),
        writes.clone(),
        write_count.clone(),
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("slow:strip", "slow", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "slow:strip", 10)]);
    let zone_colors = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[10, 20, 30]; 10],
    }];

    let started = Instant::now();
    let stats = manager.write_frame(&zone_colors, &layout);
    let elapsed = started.elapsed();

    assert_eq!(stats.devices_written, 1);
    assert!(
        elapsed < Duration::from_millis(110),
        "write_frame should enqueue quickly, elapsed={elapsed:?}"
    );
    assert_eq!(
        write_count.load(Ordering::Relaxed),
        0,
        "async writer should still be running"
    );

    tokio::time::sleep(Duration::from_millis(260)).await;
    assert_eq!(write_count.load(Ordering::Relaxed), 1);
    assert_eq!(writes.lock().await.len(), 1);

    let snapshot = manager.debug_snapshot();
    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.frames_received, 1);
    assert_eq!(queue.frames_sent, 1);
    assert_eq!(queue.frames_dropped, 0);
    assert!(queue.avg_latency_ms > 0);
    assert!(
        queue.avg_write_ms >= 120,
        "expected write timing to reflect slow backend, avg_write_ms={}",
        queue.avg_write_ms
    );
    assert!(
        queue.avg_latency_ms >= queue.avg_write_ms,
        "total latency should include backend write time"
    );
}

#[tokio::test]
async fn shared_backend_output_queues_serialize_without_starving_peers() {
    let left_id = DeviceId::new();
    let right_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<DeviceId>::new()));

    let backend = SharedSlowBackend::new(
        vec![left_id, right_id],
        Duration::from_millis(20),
        Arc::clone(&writes),
        60,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("shared_slow", left_id, "shared:left")
        .await
        .expect("left device should connect");
    manager
        .connect_device("shared_slow", right_id, "shared:right")
        .await
        .expect("right device should connect");

    let layout = make_layout(vec![
        make_zone("zone_left", "shared:left", 4),
        make_zone("zone_right", "shared:right", 4),
    ]);

    let started = Instant::now();
    let mut step = 1_u8;
    // Windows quantizes tokio sleeps to ~15.6ms at the default timer
    // resolution, so each serialized 20ms write round costs ~62ms there.
    // The pump window must fit enough rounds for three writes per device.
    while started.elapsed() < Duration::from_millis(600) {
        let zone_colors = vec![
            ZoneColors {
                zone_id: "zone_left".into(),
                colors: vec![[step, 0, 0]; 4],
            },
            ZoneColors {
                zone_id: "zone_right".into(),
                colors: vec![[0, step, 0]; 4],
            },
        ];
        manager.write_frame(&zone_colors, &layout);
        step = step.wrapping_add(1).max(1);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let writes = writes.lock().await.clone();
            let left_writes = writes.iter().filter(|&&id| id == left_id).count();
            let right_writes = writes.iter().filter(|&&id| id == right_id).count();
            if left_writes >= 3 && right_writes >= 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("both shared backend queues should keep making progress");

    let snapshot = manager.debug_snapshot();
    assert_eq!(snapshot.queue_count, 2);
    assert!(
        snapshot.queues.iter().all(|queue| queue.errors_total == 0),
        "shared backend queues should serialize without write errors: {:?}",
        snapshot.queues
    );
}

#[tokio::test]
async fn device_output_statistics_tracks_payload_bytes_on_success() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::ZERO,
        Arc::clone(&writes),
        Arc::clone(&write_count),
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("slow:bytes", "slow", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "slow:bytes", 4)]);
    let first = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[10, 20, 30]; 4],
    }];
    let second = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[30, 20, 10]; 4],
    }];

    manager.write_frame(&first, &layout);
    tokio::time::sleep(Duration::from_millis(30)).await;
    manager.write_frame(&second, &layout);
    tokio::time::sleep(Duration::from_millis(30)).await;

    let stats = manager.device_output_statistics();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].device_id, device_id);
    assert_eq!(stats[0].accepted, 2);
    assert_eq!(stats[0].transport_started, 2);
    assert_eq!(stats[0].transport_completed, 2);
    assert_eq!(stats[0].transport_failed, 0);
    assert_eq!(stats[0].frames_sent, 2);
    assert_eq!(stats[0].bytes_sent, 24);
    assert_eq!(stats[0].completed_payload_bytes, 24);
    assert_eq!(stats[0].errors_total, 0);
    assert!(stats[0].queue_generation > 0);
    assert_eq!(stats[0].last_transport_started_sequence, 2);
    assert_eq!(stats[0].last_transport_completed_sequence, 2);
    assert_eq!(stats[0].last_transport_failed_sequence, 0);
}

#[tokio::test]
async fn device_output_statistics_tracks_async_write_errors() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let attempts = Arc::new(AtomicUsize::new(0));

    let backend =
        FailOnceRecordingBackend::new(device_id, Arc::clone(&writes), Arc::clone(&attempts));

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("fail_once:errors", "fail_once", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "fail_once:errors", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[90, 45, 180]; 4],
    }];

    manager.write_frame(&frame, &layout);
    tokio::time::sleep(Duration::from_millis(30)).await;

    let stats = manager.device_output_statistics();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].device_id, device_id);
    assert_eq!(stats[0].accepted, 1);
    assert_eq!(stats[0].transport_started, 1);
    assert_eq!(stats[0].transport_completed, 0);
    assert_eq!(stats[0].transport_failed, 1);
    assert_eq!(stats[0].frames_sent, 0);
    assert_eq!(stats[0].bytes_sent, 0);
    assert_eq!(stats[0].errors_total, 1);
    assert_eq!(stats[0].last_transport_started_sequence, 1);
    assert_eq!(stats[0].last_transport_completed_sequence, 0);
    assert_eq!(stats[0].last_transport_failed_sequence, 1);
    let expected_error = format!("write error on {device_id}: transient write failure");
    assert_eq!(
        stats[0].last_error.as_deref(),
        Some(expected_error.as_str())
    );
}

#[tokio::test]
async fn write_frame_drops_stale_intermediate_payloads() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(140),
        writes.clone(),
        write_count,
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("slow:strip", "slow", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "slow:strip", 4)]);

    let first = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[255, 0, 0]; 4],
    }];
    let second = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[0, 255, 0]; 4],
    }];
    let third = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[0, 0, 255]; 4],
    }];

    manager.write_frame(&first, &layout);
    tokio::time::sleep(Duration::from_millis(30)).await;
    manager.write_frame(&second, &layout);
    manager.write_frame(&third, &layout);

    tokio::time::sleep(Duration::from_millis(420)).await;

    let writes = writes.lock().await.clone();
    assert!(
        !writes.is_empty(),
        "slow backend should receive at least one payload"
    );
    assert!(
        writes.len() <= 2,
        "stale intermediate payloads should be dropped"
    );
    let last_frame = writes.last().expect("expected at least one write");
    assert_eq!(
        last_frame[0],
        [0, 0, 255],
        "latest payload should win after overlap"
    );
    assert!(
        !writes.iter().any(|frame| frame[0] == [0, 255, 0]),
        "intermediate frame should have been dropped"
    );

    let snapshot = manager.debug_snapshot();
    assert_eq!(snapshot.queue_count, 1);
    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.frames_received, 3);
    assert!(
        queue.frames_dropped >= 1,
        "debug snapshot should track dropped stale frames"
    );
    assert_eq!(queue.coalesced, queue.frames_dropped);
    assert_eq!(queue.coalesced_target_cadence, 0);
    assert!(queue.coalesced_backend_overrun >= 1);
    assert_eq!(queue.mapped_layout_ids, vec!["slow:strip".to_string()]);
}

#[tokio::test]
async fn write_frame_suppresses_identical_payloads_after_successful_send() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::ZERO,
        Arc::clone(&writes),
        Arc::clone(&write_count),
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("slow:strip", "slow", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "slow:strip", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[12, 34, 56]; 4],
    }];

    manager.write_frame(&frame, &layout);
    tokio::time::sleep(Duration::from_millis(30)).await;
    manager.write_frame(&frame, &layout);
    tokio::time::sleep(Duration::from_millis(30)).await;

    assert_eq!(write_count.load(Ordering::Relaxed), 1);
    assert_eq!(writes.lock().await.len(), 1);

    let snapshot = manager.debug_snapshot();
    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.accepted, 2);
    assert_eq!(queue.frames_received, 1);
    assert_eq!(queue.frames_sent, 1);
    assert_eq!(queue.frames_dropped, 0);
}

#[tokio::test]
async fn output_queue_sends_identical_payloads_up_to_backend_minimum() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::ZERO,
        Arc::clone(&writes),
        Arc::clone(&write_count),
    )
    .with_target_fps(0)
    .with_min_identical_sends(3);

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("slow", device_id, "slow:repeat")
        .await
        .expect("connect should succeed");
    assert_eq!(
        manager
            .cached_output_policy("slow", device_id)
            .map(|policy| policy.copies_before_idle().get()),
        Some(3)
    );

    let layout = make_layout(vec![make_zone("zone_0", "slow:repeat", 4)]);
    let steady = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[12, 34, 56]; 4],
    }];
    for _ in 0..5 {
        manager.write_frame(&steady, &layout);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        write_count.load(Ordering::Relaxed),
        3,
        "an unchanged frame goes out three times, then suppression applies"
    );

    let changed = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[90, 80, 70]; 4],
    }];
    for _ in 0..5 {
        manager.write_frame(&changed, &layout);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        write_count.load(Ordering::Relaxed),
        6,
        "a changed frame restarts the identical-send count"
    );
    let expected_changed = vec![expected_led_color([90, 80, 70]); 4];
    let writes = writes.lock().await.clone();
    assert!(writes[3..].iter().all(|write| write == &expected_changed));
}

#[tokio::test]
async fn output_queue_reasserts_cached_payload_after_max_frame_silence() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));
    let max_frame_silence = Duration::from_millis(40);

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::ZERO,
        Arc::clone(&writes),
        Arc::clone(&write_count),
    )
    .with_target_fps(60)
    .with_replay_after(max_frame_silence);

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("slow", device_id, "slow:reassert")
        .await
        .expect("connect should succeed");

    let layout = make_layout(vec![make_zone("zone_0", "slow:reassert", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[12, 34, 56]; 4],
    }];
    manager.write_frame(&frame, &layout);

    tokio::time::timeout(Duration::from_secs(1), async {
        while manager.device_output_statistics()[0].frames_sent < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("cached payload should be resent when maximum frame silence elapses");

    let expected = vec![expected_led_color([12, 34, 56]); 4];
    let writes = writes.lock().await.clone();
    assert!(writes.len() >= 2);
    assert!(writes.iter().all(|write| write == &expected));

    let cadence = manager
        .cached_output_policy("slow", device_id)
        .expect("connected cadence should be cached");
    assert_eq!(cadence.replay_after(), Some(max_frame_silence));

    let stats = manager.device_output_statistics();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].max_frame_silence_ms, Some(40));
    assert_eq!(stats[0].accepted, 1);
    assert_eq!(stats[0].frames_received, 1);
    assert!(stats[0].cached_payload_reassertions >= 1);
    assert!(stats[0].frames_sent >= 2);
    assert!(stats[0].last_transport_completed_sequence >= 2);

    let debug = manager.debug_snapshot();
    assert_eq!(debug.queues[0].max_frame_silence_ms, Some(40));
}

#[tokio::test]
async fn cached_payload_reassertion_uses_normal_failure_and_ack_telemetry() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let attempts = Arc::new(AtomicUsize::new(0));

    let backend =
        FailOnceRecordingBackend::new(device_id, Arc::clone(&writes), Arc::clone(&attempts))
            .with_replay_after(Duration::from_millis(40));

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("fail_once", device_id, "fail_once:reassert")
        .await
        .expect("connect should succeed");

    let layout = make_layout(vec![make_zone("zone_0", "fail_once:reassert", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[90, 45, 180]; 4],
    }];
    manager.write_frame(&frame, &layout);

    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let stats = manager.device_output_statistics();
            if stats
                .first()
                .is_some_and(|stats| stats.transport_failed >= 1 && stats.transport_completed >= 1)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("cached payload should retry through the normal delivery path");

    assert!(attempts.load(Ordering::Relaxed) >= 2);
    let expected = vec![expected_led_color([90, 45, 180]); 4];
    assert!(writes.lock().await.iter().all(|write| write == &expected));

    let stats = manager.device_output_statistics();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].accepted, 1);
    assert_eq!(stats[0].frames_received, 1);
    assert!(stats[0].cached_payload_reassertions >= 1);
    assert_eq!(stats[0].transport_failed, 1);
    assert!(stats[0].transport_completed >= 1);
    assert!(stats[0].last_transport_failed_sequence > 0);
    assert!(stats[0].last_transport_completed_sequence > stats[0].last_transport_failed_sequence);
    assert_eq!(stats[0].last_error, None);
}

#[tokio::test]
async fn write_frame_retries_identical_payload_after_async_write_error() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let attempts = Arc::new(AtomicUsize::new(0));

    let backend =
        FailOnceRecordingBackend::new(device_id, Arc::clone(&writes), Arc::clone(&attempts));

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("fail_once:strip", "fail_once", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "fail_once:strip", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[90, 45, 180]; 4],
    }];

    manager.write_frame(&frame, &layout);
    tokio::time::sleep(Duration::from_millis(30)).await;
    manager.write_frame(&frame, &layout);
    tokio::time::sleep(Duration::from_millis(30)).await;

    let expected_colors = vec![expected_led_color([90, 45, 180]); 4];

    assert_eq!(attempts.load(Ordering::Relaxed), 2);
    assert_eq!(writes.lock().await.as_slice(), &[expected_colors]);

    let snapshot = manager.debug_snapshot();
    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.frames_received, 2);
    assert_eq!(queue.frames_sent, 1);
    assert_eq!(queue.last_error, None);
}

#[tokio::test]
async fn reuse_routed_frame_outputs_keeps_identical_successful_payload_quiet() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::ZERO,
        Arc::clone(&writes),
        Arc::clone(&write_count),
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("slow:strip", "slow", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "slow:strip", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[12, 34, 56]; 4],
    }];

    manager.write_frame(&frame, &layout);
    tokio::time::sleep(Duration::from_millis(30)).await;

    assert!(manager.can_reuse_routed_frame_outputs(&layout));
    let stats = manager.reuse_routed_frame_outputs(&layout);
    tokio::time::sleep(Duration::from_millis(30)).await;

    assert_eq!(stats.devices_written, 0);
    assert_eq!(stats.total_leds, 0);
    assert_eq!(write_count.load(Ordering::Relaxed), 1);
    assert_eq!(writes.lock().await.len(), 1);

    let snapshot = manager.debug_snapshot();
    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.frames_received, 1);
    assert_eq!(queue.frames_sent, 1);
    assert_eq!(queue.frames_dropped, 0);
}

#[tokio::test]
async fn reuse_routed_frame_outputs_sends_owed_identical_copies() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::ZERO,
        Arc::clone(&writes),
        Arc::clone(&write_count),
    )
    .with_target_fps(0)
    .with_min_identical_sends(3);

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("slow", device_id, "slow:reuse_repeat")
        .await
        .expect("connect should succeed");

    let layout = make_layout(vec![make_zone("zone_0", "slow:reuse_repeat", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[12, 34, 56]; 4],
    }];
    manager.write_frame(&frame, &layout);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(write_count.load(Ordering::Relaxed), 1);

    // The render loop takes the routed-reuse path for an unchanged frame,
    // so the owed copies must go out from there, one per reuse tick.
    let mut written = Vec::new();
    for _ in 0..5 {
        assert!(manager.can_reuse_routed_frame_outputs(&layout));
        written.push(manager.reuse_routed_frame_outputs(&layout).devices_written);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(written, vec![1, 1, 0, 0, 0]);
    assert_eq!(
        write_count.load(Ordering::Relaxed),
        3,
        "three identical deliveries in total, then suppression"
    );
    let expected = vec![expected_led_color([12, 34, 56]); 4];
    assert!(writes.lock().await.iter().all(|write| write == &expected));

    // A changed frame restarts the obligation on the same path.
    let changed = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[1, 2, 3]; 4],
    }];
    manager.write_frame(&changed, &layout);
    tokio::time::sleep(Duration::from_millis(20)).await;
    for _ in 0..4 {
        manager.reuse_routed_frame_outputs(&layout);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(write_count.load(Ordering::Relaxed), 6);
}

#[tokio::test]
async fn reuse_routed_frame_outputs_retries_latest_payload_after_async_write_error() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let attempts = Arc::new(AtomicUsize::new(0));

    let backend =
        FailOnceRecordingBackend::new(device_id, Arc::clone(&writes), Arc::clone(&attempts));

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("fail_once:strip", "fail_once", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "fail_once:strip", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[90, 45, 180]; 4],
    }];

    manager.write_frame(&frame, &layout);
    tokio::time::sleep(Duration::from_millis(30)).await;

    assert!(manager.can_reuse_routed_frame_outputs(&layout));
    let stats = manager.reuse_routed_frame_outputs(&layout);
    tokio::time::sleep(Duration::from_millis(30)).await;

    let expected_colors = vec![expected_led_color([90, 45, 180]); 4];

    assert_eq!(stats.devices_written, 1);
    assert_eq!(stats.total_leds, 4);
    assert_eq!(attempts.load(Ordering::Relaxed), 2);
    assert_eq!(writes.lock().await.as_slice(), &[expected_colors]);

    let snapshot = manager.debug_snapshot();
    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.frames_received, 2);
    assert_eq!(queue.frames_sent, 1);
    assert_eq!(queue.last_error, None);
}

#[tokio::test]
async fn write_frame_uses_interval_pacing_for_cached_display_fps() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));
    let write_times = Arc::new(Mutex::new(Vec::<Instant>::new()));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::ZERO,
        Arc::clone(&writes),
        Arc::clone(&write_count),
    )
    .with_target_fps(10)
    .with_write_times(Arc::clone(&write_times));

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("slow", device_id, "slow:paced")
        .await
        .expect("connect should succeed");

    let layout = make_layout(vec![make_zone("zone_0", "slow:paced", 4)]);
    let first = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[255, 0, 0]; 4],
    }];
    let second = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[0, 0, 255]; 4],
    }];

    manager.write_frame(&first, &layout);
    tokio::time::sleep(Duration::from_millis(20)).await;
    manager.write_frame(&second, &layout);

    tokio::time::sleep(Duration::from_millis(220)).await;

    let write_times = write_times.lock().await.clone();
    assert!(
        write_times.len() >= 2,
        "expected paced backend to receive two writes"
    );
    let delta = write_times[1].saturating_duration_since(write_times[0]);
    assert!(
        delta >= Duration::from_millis(70),
        "expected interval pacing between writes, delta={delta:?}"
    );

    let snapshot = manager.debug_snapshot();
    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.target_fps, 10);
    assert_eq!(queue.frames_sent, 2);
    assert!(
        queue.avg_queue_wait_ms >= 30,
        "expected paced queue to retain payloads before writing, avg_queue_wait_ms={}",
        queue.avg_queue_wait_ms
    );
}

#[tokio::test]
async fn write_frame_sends_latest_pending_payload_at_paced_deadline() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::ZERO,
        Arc::clone(&writes),
        Arc::clone(&write_count),
    )
    .with_target_fps(5);

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("slow", device_id, "slow:latest")
        .await
        .expect("connect should succeed");

    let layout = make_layout(vec![make_zone("zone_0", "slow:latest", 4)]);
    let red = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[255, 0, 0]; 4],
    }];
    let green = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[0, 255, 0]; 4],
    }];
    let blue = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[0, 0, 255]; 4],
    }];

    manager.write_frame(&red, &layout);
    tokio::time::timeout(Duration::from_secs(1), async {
        while write_count.load(Ordering::Relaxed) < 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first paced write should complete");

    manager.write_frame(&green, &layout);
    tokio::time::sleep(Duration::from_millis(80)).await;
    manager.write_frame(&blue, &layout);

    tokio::time::sleep(Duration::from_millis(260)).await;

    let writes = writes.lock().await.clone();
    assert!(
        writes.len() >= 2,
        "expected paced queue to deliver the initial frame and one follow-up write"
    );
    assert_eq!(writes[0][0], [255, 0, 0]);
    assert_eq!(
        writes[1][0],
        [0, 0, 255],
        "paced send should use the freshest pending payload at the send deadline"
    );
    assert!(
        !writes[1..].iter().any(|frame| frame[0] == [0, 255, 0]),
        "older pending payloads should be superseded before the paced write fires"
    );
    let queue = &manager.debug_snapshot().queues[0];
    assert_eq!(queue.coalesced, 1);
    assert_eq!(queue.coalesced_target_cadence, 1);
    assert_eq!(queue.coalesced_backend_overrun, 0);
}

#[tokio::test]
async fn paced_output_queue_sends_fast_frame_sink_while_updates_keep_arriving() {
    let device_id = DeviceId::new();
    let writes = Arc::new(AtomicUsize::new(0));

    let backend = FastFrameSinkBackend::new(device_id, Arc::clone(&writes), 20);

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("fast_sink", device_id, "fast_sink:strip")
        .await
        .expect("connect should succeed");

    let layout = make_layout(vec![make_zone("zone_0", "fast_sink:strip", 4)]);
    let started = Instant::now();
    let mut step = 1_u8;
    while started.elapsed() < Duration::from_millis(220) {
        let frame = vec![ZoneColors {
            zone_id: "zone_0".into(),
            colors: vec![[step, 0, 255_u8.saturating_sub(step)]; 4],
        }];
        manager.write_frame(&frame, &layout);
        step = step.wrapping_add(1).max(1);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    tokio::time::sleep(Duration::from_millis(80)).await;

    let sent = writes.load(Ordering::Relaxed);
    assert!(
        sent >= 4,
        "fast frame sinks should keep sending at the paced deadline while updates arrive, sent={sent}"
    );

    let snapshot = manager.debug_snapshot();
    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.target_fps, 20);
    assert_eq!(
        usize::try_from(queue.frames_sent).expect("frames_sent should fit usize"),
        sent
    );
    assert!(
        queue.frames_received > queue.frames_sent,
        "continuous updates should refresh pending frames between paced writes"
    );
}

#[tokio::test]
async fn output_queue_does_not_count_suppressed_lane_outcomes_as_sent() {
    let device_id = DeviceId::new();
    let attempts = Arc::new(AtomicUsize::new(0));
    let backend = FastFrameSinkBackend::suppressing(device_id, Arc::clone(&attempts));

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("fast_sink", device_id, "fast_sink:suppressed")
        .await
        .expect("connect should succeed");

    let layout = make_layout(vec![make_zone("zone_0", "fast_sink:suppressed", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[128, 64, 32]; 4],
    }];

    manager.write_frame(&frame, &layout);
    tokio::time::sleep(Duration::from_millis(40)).await;

    assert_eq!(attempts.load(Ordering::Relaxed), 1);

    let snapshot = manager.debug_snapshot();
    let queue = snapshot
        .queues
        .first()
        .expect("expected one queue snapshot");
    assert_eq!(queue.frames_received, 1);
    assert_eq!(queue.frames_sent, 0);
    assert_eq!(queue.frames_suppressed, 1);
    assert_eq!(queue.backend_suppressed, 1);
    assert_eq!(queue.transport_started, 0);
    assert_eq!(queue.transport_completed, 0);
    assert_eq!(queue.last_transport_completed_sequence, 0);
    manager.write_frame(&frame, &layout);
    let stats = manager.device_output_statistics();
    assert_eq!(stats[0].accepted, 2);
    assert_eq!(stats[0].frames_received, 1);
    assert_eq!(stats[0].frames_suppressed, 2);
    assert_eq!(stats[0].backend_suppressed, 1);
}

#[tokio::test]
async fn output_queue_reports_transport_start_before_terminal_acknowledgement() {
    let device_id = DeviceId::new();
    let writes = Arc::new(AtomicUsize::new(0));
    let block_release = Arc::new(Notify::new());
    let backend =
        FastFrameSinkBackend::blocking(device_id, Arc::clone(&writes), Arc::clone(&block_release));

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("fast_sink", device_id, "fast_sink:observed")
        .await
        .expect("connect should succeed");

    let layout = make_layout(vec![make_zone("zone_0", "fast_sink:observed", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[128, 64, 32]; 4],
    }];
    manager.write_frame(&frame, &layout);

    tokio::time::timeout(Duration::from_secs(1), async {
        while manager.debug_snapshot().queues[0].transport_started == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("live transport-start observation should arrive");

    let active = manager.debug_snapshot();
    assert_eq!(active.queues[0].transport_started, 1);
    assert_eq!(active.queues[0].transport_completed, 0);
    assert_eq!(active.queues[0].transport_failed, 0);
    assert_eq!(active.queues[0].last_transport_started_sequence, 1);
    assert_eq!(active.queues[0].last_transport_completed_sequence, 0);

    block_release.notify_one();
    tokio::time::timeout(Duration::from_secs(1), async {
        while manager.debug_snapshot().queues[0].transport_completed == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("terminal acknowledgement should follow transport completion");

    let completed = manager.debug_snapshot();
    assert_eq!(completed.queues[0].transport_started, 1);
    assert_eq!(completed.queues[0].transport_completed, 1);
    assert_eq!(completed.queues[0].transport_failed, 0);
    assert_eq!(completed.queues[0].last_transport_started_sequence, 1);
    assert_eq!(completed.queues[0].last_transport_completed_sequence, 1);
    assert_eq!(writes.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn direct_backend_reports_transport_start_while_write_is_blocked() {
    let device_id = DeviceId::new();
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let write_count = Arc::new(AtomicUsize::new(0));
    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::from_millis(100),
        writes,
        Arc::clone(&write_count),
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.map_device("slow:observed", "slow", device_id);
    let layout = make_layout(vec![make_zone("zone_0", "slow:observed", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[128, 64, 32]; 4],
    }];
    manager.write_frame(&frame, &layout);

    tokio::time::timeout(Duration::from_secs(1), async {
        while manager.debug_snapshot().queues[0].transport_started == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("direct backend should publish transport start before completion");

    let active = manager.debug_snapshot();
    assert_eq!(active.queues[0].transport_started, 1);
    assert_eq!(active.queues[0].transport_completed, 0);
    assert_eq!(active.queues[0].transport_failed, 0);

    tokio::time::timeout(Duration::from_secs(1), async {
        while write_count.load(Ordering::Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("direct backend write should complete");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn output_queue_recovers_finished_worker_and_requeues_latest_frame() {
    let device_id = DeviceId::new();
    let write_count = Arc::new(AtomicUsize::new(0));
    let writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let panic_next = Arc::new(AtomicBool::new(true));
    let backend = FastFrameSinkBackend::panicking(
        device_id,
        Arc::clone(&write_count),
        Arc::clone(&writes),
        Arc::clone(&panic_next),
    );

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager
        .connect_device("fast_sink", device_id, "fast_sink:recover")
        .await
        .expect("connect should succeed");

    let layout = make_layout(vec![make_zone("zone_0", "fast_sink:recover", 4)]);
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[128, 64, 32]; 4],
    }];

    manager.write_frame(&frame, &layout);
    tokio::time::timeout(Duration::from_secs(1), async {
        while !manager.debug_snapshot().queues[0].worker_finished {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("injected worker panic should finish the queue task");

    let failed = manager.debug_snapshot();
    let failed_generation = failed.queues[0].queue_generation;
    assert_eq!(failed.queues[0].worker_recoveries, 0);
    assert_eq!(failed.queues[0].frames_received, 1);
    assert_eq!(failed.queues[0].frames_sent, 0);

    assert!(!manager.can_reuse_routed_frame_outputs(&layout));
    let latest_frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[32, 64, 128]; 4],
    }];
    manager.write_frame(&latest_frame, &layout);
    tokio::time::timeout(Duration::from_secs(1), async {
        while writes.lock().await.is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("replacement worker should deliver the retained latest frame");

    assert_eq!(write_count.load(Ordering::Relaxed), 1);
    assert_eq!(
        writes.lock().await.as_slice(),
        &[vec![expected_led_color([32, 64, 128]); 4]]
    );
    let recovered = manager.debug_snapshot();
    assert!(!recovered.queues[0].worker_finished);
    assert_eq!(recovered.queues[0].worker_recoveries, 1);
    assert_eq!(recovered.queues[0].frames_received, 2);
    assert_eq!(recovered.queues[0].frames_sent, 1);
    assert_eq!(recovered.queues[0].frames_dropped, 0);
    assert_ne!(recovered.queues[0].queue_generation, failed_generation);
    assert_eq!(recovered.queues[0].last_transport_started_sequence, 2);
    assert_eq!(recovered.queues[0].last_transport_completed_sequence, 2);
    assert_eq!(recovered.queues[0].last_transport_failed_sequence, 0);
}

#[tokio::test]
async fn output_queue_rebinds_to_frame_sink_registered_after_queue_creation() {
    let device_id = DeviceId::new();
    let backend_writes = Arc::new(Mutex::new(Vec::<Vec<[u8; 3]>>::new()));
    let backend_write_count = Arc::new(AtomicUsize::new(0));
    let sink_writes = Arc::new(AtomicUsize::new(0));

    let backend = SlowRecordingBackend::new(
        device_id,
        Duration::ZERO,
        Arc::clone(&backend_writes),
        Arc::clone(&backend_write_count),
    )
    .with_target_fps(30);

    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(backend));
    manager.set_cached_output_policy("slow", device_id, OutputPolicy::from_fps(30));
    manager.map_device("slow:strip", "slow", device_id);

    let layout = make_layout(vec![make_zone("zone_0", "slow:strip", 4)]);
    let first = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[255, 0, 0]; 4],
    }];
    manager.write_frame(&first, &layout);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(
        backend_write_count.load(Ordering::Relaxed) > 0,
        "initial queue should use the backend path before a direct sink is known"
    );

    manager.set_device_frame_sink(
        "slow",
        device_id,
        Some(Arc::new(FastFrameSink {
            writes: Arc::clone(&sink_writes),
            recorded_writes: None,
            panic_next: None,
            block_release: None,
        })),
    );

    let second = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[0, 255, 0]; 4],
    }];
    manager.write_frame(&second, &layout);
    tokio::time::sleep(Duration::from_millis(80)).await;

    assert!(
        sink_writes.load(Ordering::Relaxed) > 0,
        "queue should be recreated to use the direct frame sink once it is registered"
    );
}

// ── Failure streak accounting ───────────────────────────────────────────────

#[derive(Debug, Clone, Copy)]
enum ScriptedDelivery {
    Complete,
    Decline,
    TransientFailure,
    Failure,
    Defer(Duration),
    Supersede,
    /// Hand the frame to a worker that writes it after this long.
    PendingFor(Duration),
}

struct ScriptedFrameSink {
    script: Arc<StdMutex<std::collections::VecDeque<ScriptedDelivery>>>,
    attempts: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl DeviceFrameSink for ScriptedFrameSink {
    fn is_closed(&self) -> bool {
        false
    }

    async fn submit(&self, frame: Frame) -> Submission {
        let (_, attempt) = frame.into_parts();
        let next = self
            .script
            .lock()
            .expect("delivery script lock should not be poisoned")
            .pop_front()
            .unwrap_or(ScriptedDelivery::Complete);
        let error = DeviceError::write("scripted", "hid write reported a short count");
        if let ScriptedDelivery::PendingFor(hold) = next {
            let transmission = attempt.start();
            tokio::spawn(async move {
                tokio::time::sleep(hold).await;
                transmission.written();
            });
            self.attempts.fetch_add(1, Ordering::SeqCst);
            return Submission::Pending;
        }
        let receipt = match next {
            ScriptedDelivery::PendingFor(_) => unreachable!("handled above"),
            ScriptedDelivery::Defer(wait) => attempt.skip(SkipReason::Deferred {
                retry_at: Instant::now() + wait,
            }),
            ScriptedDelivery::Supersede => attempt.skip(SkipReason::Superseded),
            ScriptedDelivery::Complete => attempt.start().written(),
            ScriptedDelivery::Decline => attempt.start().answered(PeerDisposition::Declined),
            ScriptedDelivery::TransientFailure => attempt.start().failed_transient(error),
            ScriptedDelivery::Failure => attempt.start().failed(error),
        };
        self.attempts.fetch_add(1, Ordering::SeqCst);
        receipt.into()
    }
}

struct ScriptedFrameSinkBackend {
    expected_device_id: DeviceId,
    script: Arc<StdMutex<std::collections::VecDeque<ScriptedDelivery>>>,
    attempts: Arc<AtomicUsize>,
    policy: Option<OutputPolicy>,
}

#[async_trait::async_trait]
impl DeviceBackend for ScriptedFrameSinkBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "scripted_sink".to_owned(),
            name: "Scripted Frame Sink Backend".to_owned(),
            description: "Acknowledges deliveries from a fixed outcome script".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        Ok(())
    }

    async fn disconnect(&self, _id: &DeviceId) -> Result<()> {
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, _id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        bail!("backend-wide write path should not be used when a frame sink is available")
    }

    fn frame_sink(&self, id: &DeviceId) -> Option<Arc<dyn DeviceFrameSink>> {
        (*id == self.expected_device_id).then(|| {
            Arc::new(ScriptedFrameSink {
                script: Arc::clone(&self.script),
                attempts: Arc::clone(&self.attempts),
            }) as Arc<dyn DeviceFrameSink>
        })
    }

    fn output_policy(&self, _id: &DeviceId) -> Option<OutputPolicy> {
        self.policy
    }
}

async fn scripted_sink_manager(
    script: impl IntoIterator<Item = ScriptedDelivery>,
) -> (BackendManager, Arc<AtomicUsize>, SpatialLayout) {
    scripted_sink_manager_with_policy(script, None).await
}

async fn scripted_sink_manager_with_policy(
    script: impl IntoIterator<Item = ScriptedDelivery>,
    policy: Option<OutputPolicy>,
) -> (BackendManager, Arc<AtomicUsize>, SpatialLayout) {
    let device_id = DeviceId::new();
    let attempts = Arc::new(AtomicUsize::new(0));
    let mut manager = BackendManager::new();
    manager.register_backend(Arc::new(ScriptedFrameSinkBackend {
        expected_device_id: device_id,
        script: Arc::new(StdMutex::new(script.into_iter().collect())),
        attempts: Arc::clone(&attempts),
        policy,
    }));
    manager
        .connect_device("scripted_sink", device_id, "scripted_sink:strip")
        .await
        .expect("scripted sink should connect");
    let layout = make_layout(vec![make_zone("zone_0", "scripted_sink:strip", 2)]);
    (manager, attempts, layout)
}

/// Push one distinct frame and wait until the sink has acknowledged it.
async fn deliver_scripted_frame(
    manager: &mut BackendManager,
    attempts: &AtomicUsize,
    layout: &SpatialLayout,
    shade: u8,
) {
    let before = attempts.load(Ordering::SeqCst);
    manager.write_frame(
        &[ZoneColors {
            zone_id: "zone_0".into(),
            colors: vec![[shade, 0, 0]; 2],
        }],
        layout,
    );
    await_scripted_ack(attempts, before, &format!("scripted delivery {shade}")).await;
}

/// Wait until the sink acknowledges one more delivery than `before`.
async fn await_scripted_ack(attempts: &AtomicUsize, before: usize, label: &str) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while attempts.load(Ordering::SeqCst) == before {
        assert!(Instant::now() < deadline, "{label} was never acknowledged");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    // The queue records the acknowledgement just after the sink returns it.
    tokio::time::sleep(Duration::from_millis(10)).await;
}

#[tokio::test]
async fn async_failures_count_consecutive_transient_deliveries_until_a_success() {
    let (mut manager, attempts, layout) = scripted_sink_manager([
        ScriptedDelivery::TransientFailure,
        ScriptedDelivery::TransientFailure,
        ScriptedDelivery::Complete,
        ScriptedDelivery::TransientFailure,
    ])
    .await;

    deliver_scripted_frame(&mut manager, &attempts, &layout, 10).await;
    let first = manager.async_write_failures();
    assert_eq!(first.len(), 1);
    assert!(first[0].transient);
    assert_eq!(first[0].consecutive_failures, 1);

    deliver_scripted_frame(&mut manager, &attempts, &layout, 20).await;
    let second = manager.async_write_failures();
    assert_eq!(second.len(), 1);
    assert!(second[0].transient);
    assert_eq!(second[0].consecutive_failures, 2);
    assert!(
        !first[0].is_current(),
        "a newer failure replaces the retained ticket"
    );

    deliver_scripted_frame(&mut manager, &attempts, &layout, 30).await;
    assert!(
        manager.async_write_failures().is_empty(),
        "a completed delivery clears the retained failure"
    );

    deliver_scripted_frame(&mut manager, &attempts, &layout, 40).await;
    let after_success = manager.async_write_failures();
    assert_eq!(after_success.len(), 1);
    assert_eq!(
        after_success[0].consecutive_failures, 1,
        "a completed delivery restarts the failure run"
    );
}

#[tokio::test]
async fn async_failures_keep_fatal_lane_failures_non_transient() {
    let (mut manager, attempts, layout) = scripted_sink_manager([
        ScriptedDelivery::TransientFailure,
        ScriptedDelivery::Failure,
    ])
    .await;

    deliver_scripted_frame(&mut manager, &attempts, &layout, 10).await;
    deliver_scripted_frame(&mut manager, &attempts, &layout, 20).await;

    let failures = manager.async_write_failures();
    assert_eq!(failures.len(), 1);
    assert!(
        !failures[0].transient,
        "the newest failure carries its own producer classification"
    );
    assert_eq!(failures[0].consecutive_failures, 2);
}

// ── Frames that were not written ────────────────────────────────────────────

#[tokio::test]
async fn a_deferred_frame_comes_back_when_its_lane_said_it_would() {
    let wait = Duration::from_millis(30);
    let (mut manager, attempts, layout) =
        scripted_sink_manager([ScriptedDelivery::Defer(wait), ScriptedDelivery::Complete]).await;
    let frame = vec![ZoneColors {
        zone_id: "zone_0".into(),
        colors: vec![[10, 20, 30]; 2],
    }];

    manager.write_frame(&frame, &layout);

    tokio::time::timeout(Duration::from_secs(1), async {
        while attempts.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("the deferred frame should be offered again with no new frame and no replay window");
    tokio::time::sleep(Duration::from_millis(20)).await;
    let stats = manager.device_output_statistics();
    assert_eq!(stats[0].frames_suppressed, 1);
    assert_eq!(stats[0].frames_sent, 1);
    assert_eq!(stats[0].transport_started, 1, "only the write touched it");
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        2,
        "written once, then quiet"
    );
}

#[tokio::test]
async fn idle_replay_resumes_after_a_pending_frame_outlives_its_window() {
    let replay_after = Duration::from_millis(20);
    let (mut manager, attempts, layout) = scripted_sink_manager_with_policy(
        [ScriptedDelivery::PendingFor(Duration::from_millis(80))],
        Some(OutputPolicy::from_fps(60).with_replay_after(replay_after)),
    )
    .await;

    manager.write_frame(
        &[ZoneColors {
            zone_id: "zone_0".into(),
            colors: vec![[10, 20, 30]; 2],
        }],
        &layout,
    );

    // The replay deadline expires while the frame is still out, which has
    // to leave replay armed for when it settles.
    tokio::time::timeout(Duration::from_secs(1), async {
        while attempts.load(Ordering::SeqCst) < 3 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("idle replay should resume once the pending frame settles");
}

#[tokio::test]
async fn a_superseded_frame_counts_as_dropped_and_still_goes_out_again() {
    let (mut manager, attempts, layout) =
        scripted_sink_manager([ScriptedDelivery::Supersede, ScriptedDelivery::Complete]).await;

    deliver_scripted_frame(&mut manager, &attempts, &layout, 10).await;

    let stats = manager.device_output_statistics();
    assert_eq!(stats[0].frames_dropped, 1);
    assert_eq!(stats[0].coalesced_backend_overrun, 1);
    assert_eq!(stats[0].frames_sent, 0);
    assert_eq!(stats[0].errors_total, 0);
    assert_eq!(stats[0].transport_failed, 0);
    assert!(manager.async_write_failures().is_empty());

    // Whatever replaced it was not a newer queued frame, so the same colors
    // have still not reached the device and must not dedupe away.
    deliver_scripted_frame(&mut manager, &attempts, &layout, 10).await;
    let stats = manager.device_output_statistics();
    assert_eq!(stats[0].frames_sent, 1);
    assert_eq!(stats[0].frames_suppressed, 0);
}

// ── Device declines ─────────────────────────────────────────────────────────

#[tokio::test]
async fn declined_deliveries_count_apart_from_sent_and_failed_and_never_reach_lifecycle() {
    let (mut manager, attempts, layout) =
        scripted_sink_manager([ScriptedDelivery::Decline, ScriptedDelivery::Complete]).await;

    deliver_scripted_frame(&mut manager, &attempts, &layout, 10).await;
    let stats = manager.device_output_statistics();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].transport_started, 1);
    assert_eq!(stats[0].transport_declined, 1);
    assert_eq!(stats[0].frames_sent, 0, "a declined frame is not delivered");
    assert_eq!(stats[0].transport_completed, 0);
    assert_eq!(stats[0].bytes_sent, 0);
    assert_eq!(stats[0].transport_failed, 0, "a decline is not a failure");
    assert_eq!(stats[0].errors_total, 0);
    assert_eq!(stats[0].last_error, None);
    assert!(
        manager.async_write_failures().is_empty(),
        "a decline never reaches device lifecycle, so nothing disconnects"
    );

    // The same colors again: the declined payload never reached the device,
    // so dedupe lets it go out instead of suppressing it.
    deliver_scripted_frame(&mut manager, &attempts, &layout, 10).await;
    let stats = manager.device_output_statistics();
    assert_eq!(stats[0].transport_started, 2);
    assert_eq!(stats[0].transport_declined, 1);
    assert_eq!(stats[0].frames_sent, 1);
    assert_eq!(stats[0].frames_suppressed, 0);
    assert_eq!(
        stats[0].frames_dropped, 0,
        "a declined payload is terminal, so replacing it is not a coalesced drop"
    );
    assert!(manager.async_write_failures().is_empty());
}

#[tokio::test]
async fn a_declined_delivery_neither_extends_nor_resets_a_failure_streak() {
    let (mut manager, attempts, layout) = scripted_sink_manager([
        ScriptedDelivery::TransientFailure,
        ScriptedDelivery::Decline,
        ScriptedDelivery::TransientFailure,
    ])
    .await;

    deliver_scripted_frame(&mut manager, &attempts, &layout, 10).await;
    let first = manager.async_write_failures();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].consecutive_failures, 1);

    deliver_scripted_frame(&mut manager, &attempts, &layout, 20).await;
    let after_decline = manager.async_write_failures();
    assert_eq!(
        after_decline, first,
        "a decline leaves the retained failure alone"
    );
    assert!(first[0].is_current());

    deliver_scripted_frame(&mut manager, &attempts, &layout, 30).await;
    let second = manager.async_write_failures();
    assert_eq!(second.len(), 1);
    assert_eq!(
        second[0].consecutive_failures, 2,
        "the decline between two failures does not restart the run"
    );
}

#[tokio::test]
async fn reuse_routed_frame_outputs_retries_latest_payload_after_decline() {
    let (mut manager, attempts, layout) =
        scripted_sink_manager([ScriptedDelivery::Decline, ScriptedDelivery::Complete]).await;

    deliver_scripted_frame(&mut manager, &attempts, &layout, 10).await;
    assert_eq!(manager.device_output_statistics()[0].transport_declined, 1);

    assert!(manager.can_reuse_routed_frame_outputs(&layout));
    let before = attempts.load(Ordering::SeqCst);
    let retried = manager.reuse_routed_frame_outputs(&layout);
    assert_eq!(retried.devices_written, 1);
    assert_eq!(retried.total_leds, 2);
    await_scripted_ack(&attempts, before, "retried declined payload").await;
    assert_eq!(manager.device_output_statistics()[0].frames_sent, 1);

    let quiet = manager.reuse_routed_frame_outputs(&layout);
    assert_eq!(
        quiet.devices_written, 0,
        "a delivered payload is not retried again"
    );
}
