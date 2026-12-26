use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Barrier, Mutex as StdMutex, OnceLock, PoisonError,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::sync::{Mutex, RwLock, watch};
use tokio::time::timeout;

use hypercolor_core::bus::{
    CanvasFrame, DisplayBackdropFrame, DisplayZoneFrame, DisplayZoneTarget, DisplayZoneViewport,
    HypercolorBus, PreviewKind, screen_backdrop_lane_id,
};
use hypercolor_core::device::{BackendManager, DeviceRegistry};
use hypercolor_core::scene::SceneManager;
use hypercolor_core::spatial::SpatialEngine;
use hypercolor_driver_api::{
    BackendInfo, DeviceBackend, DeviceDeliveryAck, DeviceDeliveryId, DeviceDeliveryObserver,
    DeviceDisplaySink,
};
use hypercolor_types::canvas::{Canvas, PublishedSurface, Rgba};
use hypercolor_types::device::{
    ConnectionType, DeviceCapabilities, DeviceColorFormat, DeviceError, DeviceFamily,
    DeviceFeatures, DeviceFingerprint, DeviceId, DeviceInfo, DeviceOrigin, DeviceState,
    DeviceTopologyHint, DisplayFrameFormat, ErrorRecoverability, OwnedDisplayFramePayload,
    SegmentInfo,
};
use hypercolor_types::layer::BlendMode;
use hypercolor_types::scene::{DisplayFaceTarget, ZoneId};
use hypercolor_types::session::OffOutputBehavior;
use hypercolor_types::spatial::{
    EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
};

use hypercolor_daemon::SceneTransactionQueue;
use hypercolor_daemon::display_frames::{DisplayFrameRuntime, DisplayFrameSnapshot};
use hypercolor_daemon::display_output::{
    DisplayOutputState, DisplayOutputThread, screen_placement,
};
use hypercolor_daemon::domain::layout::LayoutContext;
use hypercolor_daemon::domain::scene::SceneService;
use hypercolor_daemon::domain::spatial::SpatialService;
use hypercolor_daemon::logical_devices::{LogicalDevice, LogicalDeviceKind};
use hypercolor_daemon::output_power::OutputPowerState;
use hypercolor_daemon::preview_runtime::PreviewRuntime;
use hypercolor_daemon::simulators::SIMULATED_DISPLAY_BACKEND_ID;

const DISPLAY_TEST_TIMEOUT: Duration = Duration::from_secs(5);

type Result<T> = std::result::Result<T, DeviceError>;

macro_rules! bail {
    ($($arg:tt)*) => {
        return Err(DeviceError::write("test display", format!($($arg)*)))
    };
}

fn display_output_test_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

async fn display_output_test_guard() -> tokio::sync::MutexGuard<'static, ()> {
    display_output_test_lock().lock().await
}

fn display_zone_frame(canvas: &Canvas, frame_number: u32, timestamp_ms: u32) -> CanvasFrame {
    CanvasFrame::from_canvas(canvas, frame_number, timestamp_ms)
}

async fn insert_default_logical_device(
    logical_devices: &Arc<RwLock<HashMap<String, LogicalDevice>>>,
    device_id: DeviceId,
) -> String {
    let logical_id = format!("display:{device_id}");
    logical_devices.write().await.insert(
        logical_id.clone(),
        LogicalDevice {
            id: logical_id.clone(),
            physical_device_id: device_id,
            name: "Test Display".to_owned(),
            led_start: 0,
            led_count: 64,
            enabled: true,
            kind: LogicalDeviceKind::Default,
        },
    );
    logical_id
}

struct RecordingDisplayBackend {
    expected_device_id: DeviceId,
    backend_id: String,
    connected: AtomicBool,
    display_writes: Arc<Mutex<Vec<Vec<u8>>>>,
    display_write_times: Option<Arc<Mutex<Vec<Instant>>>>,
    display_write_attempt_times: Option<Arc<Mutex<Vec<Instant>>>>,
    backlights: Option<Arc<StdMutex<Vec<Option<u8>>>>>,
    write_delay: Duration,
    transient_display_failures: AtomicUsize,
}

impl RecordingDisplayBackend {
    fn new(expected_device_id: DeviceId, display_writes: Arc<Mutex<Vec<Vec<u8>>>>) -> Self {
        Self {
            expected_device_id,
            backend_id: "usb".to_owned(),
            connected: AtomicBool::new(false),
            display_writes,
            display_write_times: None,
            display_write_attempt_times: None,
            backlights: None,
            write_delay: Duration::ZERO,
            transient_display_failures: AtomicUsize::new(0),
        }
    }

    fn with_backend_id(mut self, backend_id: &str) -> Self {
        backend_id.clone_into(&mut self.backend_id);
        self
    }

    fn with_write_delay(mut self, write_delay: Duration) -> Self {
        self.write_delay = write_delay;
        self
    }

    fn with_timestamps(mut self, display_write_times: Arc<Mutex<Vec<Instant>>>) -> Self {
        self.display_write_times = Some(display_write_times);
        self
    }

    fn with_attempt_timestamps(
        mut self,
        display_write_attempt_times: Arc<Mutex<Vec<Instant>>>,
    ) -> Self {
        self.display_write_attempt_times = Some(display_write_attempt_times);
        self
    }

    /// Record the backlight level each payload carries.
    fn with_backlights(mut self, backlights: Arc<StdMutex<Vec<Option<u8>>>>) -> Self {
        self.backlights = Some(backlights);
        self
    }

    fn with_transient_display_failures(mut self, failure_count: usize) -> Self {
        self.transient_display_failures = AtomicUsize::new(failure_count);
        self
    }

    async fn record_display_write_data(&self, id: &DeviceId, data: &[u8]) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        if !self.connected.load(Ordering::Acquire) {
            bail!("display write while disconnected");
        }

        if let Some(display_write_attempt_times) = &self.display_write_attempt_times {
            display_write_attempt_times
                .lock()
                .await
                .push(Instant::now());
        }
        if self
            .transient_display_failures
            .try_update(Ordering::AcqRel, Ordering::Acquire, |remaining| {
                remaining.checked_sub(1)
            })
            .is_ok()
        {
            bail!("intentional transient display write failure");
        }

        if !self.write_delay.is_zero() {
            tokio::time::sleep(self.write_delay).await;
        }

        self.display_writes.lock().await.push(data.to_vec());
        if let Some(display_write_times) = &self.display_write_times {
            display_write_times.lock().await.push(Instant::now());
        }
        Ok(())
    }
}

struct RecordingDisplaySink {
    writes: Arc<Mutex<Vec<Vec<u8>>>>,
    entered_count: Arc<AtomicUsize>,
    write_count: Arc<AtomicUsize>,
    failures_remaining: Arc<AtomicUsize>,
    delay: Duration,
    actor_release: Option<Arc<Barrier>>,
    actor_threads: StdMutex<Vec<std::thread::JoinHandle<()>>>,
}

impl RecordingDisplaySink {
    fn new(delay: Duration) -> Self {
        Self {
            writes: Arc::new(Mutex::new(Vec::new())),
            entered_count: Arc::new(AtomicUsize::new(0)),
            write_count: Arc::new(AtomicUsize::new(0)),
            failures_remaining: Arc::new(AtomicUsize::new(0)),
            delay,
            actor_release: None,
            actor_threads: StdMutex::new(Vec::new()),
        }
    }

    fn with_transient_failures(self, failure_count: usize) -> Self {
        self.failures_remaining
            .store(failure_count, Ordering::SeqCst);
        self
    }

    fn with_actor_release(mut self, actor_release: Arc<Barrier>) -> Self {
        self.actor_release = Some(actor_release);
        self
    }
}

#[async_trait]
impl DeviceDisplaySink for RecordingDisplaySink {
    async fn write_display_payload_owned(
        &self,
        payload: Arc<OwnedDisplayFramePayload>,
    ) -> Result<()> {
        self.entered_count.fetch_add(1, Ordering::SeqCst);

        if self.failures_remaining.load(Ordering::SeqCst) > 0 {
            self.failures_remaining.fetch_sub(1, Ordering::SeqCst);
            bail!("intentional transient display sink failure");
        }

        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }

        self.writes.lock().await.push(payload.data.to_vec());
        self.write_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn deliver_display_payload_owned_observed(
        &self,
        id: DeviceDeliveryId,
        payload: Arc<OwnedDisplayFramePayload>,
        observer: Arc<dyn DeviceDeliveryObserver>,
    ) -> DeviceDeliveryAck {
        let writes = Arc::clone(&self.writes);
        let entered_count = Arc::clone(&self.entered_count);
        let write_count = Arc::clone(&self.write_count);
        let failures_remaining = Arc::clone(&self.failures_remaining);
        let delay = self.delay;
        let actor_release = self.actor_release.clone();
        let payload_bytes = payload.data.len();
        let (terminal_tx, terminal_rx) = tokio::sync::oneshot::channel();
        let actor = std::thread::Builder::new()
            .name("test-display-actor".to_owned())
            .spawn(move || {
                entered_count.fetch_add(1, Ordering::SeqCst);
                observer.transport_started(id);
                if let Some(actor_release) = actor_release {
                    actor_release.wait();
                }
                let ack = if failures_remaining
                    .try_update(Ordering::AcqRel, Ordering::Acquire, |remaining| {
                        remaining.checked_sub(1)
                    })
                    .is_ok()
                {
                    DeviceDeliveryAck::failed(
                        id,
                        true,
                        Duration::ZERO,
                        DeviceError::write(
                            "test display",
                            "intentional transient display sink failure",
                        ),
                    )
                } else {
                    if !delay.is_zero() {
                        std::thread::sleep(delay);
                    }
                    writes.blocking_lock().push(payload.data.to_vec());
                    write_count.fetch_add(1, Ordering::SeqCst);
                    DeviceDeliveryAck::completed(id, payload_bytes, delay)
                };
                observer.delivery_terminal(&ack);
                let _ = terminal_tx.send(ack);
            })
            .expect("test display actor should spawn");
        self.actor_threads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(actor);
        terminal_rx.await.unwrap_or_else(|_| {
            DeviceDeliveryAck::rejected(
                id,
                DeviceError::Disconnected {
                    device: "test display actor".to_owned(),
                },
            )
        })
    }
}

impl Drop for RecordingDisplaySink {
    fn drop(&mut self) {
        let actors = std::mem::take(
            self.actor_threads
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for actor in actors {
            let _ = actor.join();
        }
    }
}

struct MultiDisplaySinkBackend {
    connected: StdMutex<HashSet<DeviceId>>,
    sinks: HashMap<DeviceId, Arc<RecordingDisplaySink>>,
    sinks_available: Arc<AtomicBool>,
    display_sink_lookup_count: Arc<AtomicUsize>,
    fallback_write_count: Arc<AtomicUsize>,
}

impl MultiDisplaySinkBackend {
    fn new(
        sinks: HashMap<DeviceId, Arc<RecordingDisplaySink>>,
        fallback_write_count: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            connected: StdMutex::new(HashSet::new()),
            sinks,
            sinks_available: Arc::new(AtomicBool::new(true)),
            display_sink_lookup_count: Arc::new(AtomicUsize::new(0)),
            fallback_write_count,
        }
    }

    fn with_sinks_available(mut self, sinks_available: Arc<AtomicBool>) -> Self {
        self.sinks_available = sinks_available;
        self
    }

    fn with_display_sink_lookup_count(mut self, lookup_count: Arc<AtomicUsize>) -> Self {
        self.display_sink_lookup_count = lookup_count;
        self
    }
}

#[async_trait]
impl DeviceBackend for MultiDisplaySinkBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "usb".to_owned(),
            name: "USB Multi Display Sink".to_owned(),
            description: "Test backend for isolated display sinks".to_owned(),
        }
    }

    fn adopt_device(
        &self,
        _discovered: &hypercolor_driver_api::DiscoveredDevice,
    ) -> std::result::Result<(), hypercolor_types::device::DeviceError> {
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<()> {
        if !self.sinks.contains_key(id) {
            bail!("unexpected device id {id}");
        }

        self.connected
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(*id);
        Ok(())
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<()> {
        if !self.sinks.contains_key(id) {
            bail!("unexpected device id {id}");
        }

        self.connected
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        Ok(())
    }

    async fn retire(&self) -> Result<()> {
        Ok(())
    }

    async fn write_colors(&self, id: &DeviceId, _colors: &[[u8; 3]]) -> Result<()> {
        if !self.sinks.contains_key(id) {
            bail!("unexpected device id {id}");
        }

        Ok(())
    }

    async fn write_display_payload_owned(
        &self,
        id: &DeviceId,
        _payload: Arc<OwnedDisplayFramePayload>,
    ) -> Result<()> {
        if !self
            .connected
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(id)
        {
            bail!("display write while disconnected");
        }

        self.fallback_write_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn display_sink(&self, id: &DeviceId) -> Option<Arc<dyn DeviceDisplaySink>> {
        self.display_sink_lookup_count
            .fetch_add(1, Ordering::SeqCst);

        if !self
            .connected
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(id)
            || !self.sinks_available.load(Ordering::SeqCst)
        {
            return None;
        }

        self.sinks
            .get(id)
            .map(|sink| Arc::clone(sink) as Arc<dyn DeviceDisplaySink>)
    }
}

struct FailingDisplayBackend {
    expected_device_id: DeviceId,
    connected: AtomicBool,
}

impl FailingDisplayBackend {
    fn new(expected_device_id: DeviceId) -> Self {
        Self {
            expected_device_id,
            connected: AtomicBool::new(false),
        }
    }
}

#[async_trait]
impl DeviceBackend for RecordingDisplayBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: self.backend_id.clone(),
            name: "USB Recording".to_owned(),
            description: "Test backend for display output".to_owned(),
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
        self.record_display_write_data(id, payload.data.as_slice())
            .await?;
        if let Some(backlights) = &self.backlights {
            backlights
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(payload.backlight);
        }
        Ok(())
    }
}

#[async_trait]
impl DeviceBackend for FailingDisplayBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "usb".to_owned(),
            name: "USB Failing".to_owned(),
            description: "Test backend that rejects display writes".to_owned(),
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
        _payload: Arc<OwnedDisplayFramePayload>,
    ) -> Result<()> {
        if *id != self.expected_device_id {
            bail!("unexpected device id {id}");
        }
        if !self.connected.load(Ordering::Acquire) {
            bail!("display write while disconnected");
        }

        bail!("intentional display write failure")
    }
}

fn display_device_info(
    device_id: DeviceId,
    has_display: bool,
    width: u32,
    height: u32,
    circular: bool,
) -> DeviceInfo {
    display_device_info_with_format_and_max_fps(
        device_id,
        has_display,
        width,
        height,
        circular,
        DisplayFrameFormat::Jpeg,
        30,
    )
}

fn simulated_display_device_info(device_id: DeviceId, width: u32, height: u32) -> DeviceInfo {
    let mut info = display_device_info(device_id, true, width, height, true);
    "Simulated Display".clone_into(&mut info.name);
    "Hypercolor".clone_into(&mut info.vendor);
    info.family = DeviceFamily::named(SIMULATED_DISPLAY_BACKEND_ID.to_owned());
    info.connection_type = ConnectionType::Network;
    info.origin = DeviceOrigin::native(
        SIMULATED_DISPLAY_BACKEND_ID,
        SIMULATED_DISPLAY_BACKEND_ID,
        ConnectionType::Network,
    );
    info
}

fn display_device_info_with_max_fps(
    device_id: DeviceId,
    has_display: bool,
    width: u32,
    height: u32,
    circular: bool,
    max_fps: u32,
) -> DeviceInfo {
    display_device_info_with_format_and_max_fps(
        device_id,
        has_display,
        width,
        height,
        circular,
        DisplayFrameFormat::Jpeg,
        max_fps,
    )
}

fn display_device_info_with_format(
    device_id: DeviceId,
    width: u32,
    height: u32,
    format: DisplayFrameFormat,
) -> DeviceInfo {
    display_device_info_with_format_and_max_fps(device_id, true, width, height, false, format, 30)
}

fn display_device_info_with_format_and_max_fps(
    device_id: DeviceId,
    has_display: bool,
    width: u32,
    height: u32,
    circular: bool,
    format: DisplayFrameFormat,
    max_fps: u32,
) -> DeviceInfo {
    let segments = if has_display {
        vec![SegmentInfo {
            name: "Display".to_owned(),
            led_count: 0,
            topology: DeviceTopologyHint::Display {
                width,
                height,
                circular,
                format,
            },
            color_format: DeviceColorFormat::Rgb,
            layout_hint: None,
        }]
    } else {
        vec![SegmentInfo {
            name: "Ring".to_owned(),
            led_count: 24,
            topology: DeviceTopologyHint::Ring { count: 24 },
            color_format: DeviceColorFormat::Rgb,
            layout_hint: None,
        }]
    };

    DeviceInfo {
        id: device_id,
        name: "Corsair Test Device".to_owned(),
        vendor: "Corsair".to_owned(),
        family: DeviceFamily::new_static("corsair", "Corsair"),
        model: None,
        connection_type: ConnectionType::Usb,
        origin: DeviceOrigin::native("corsair", "usb", ConnectionType::Usb),
        segments,
        firmware_version: None,
        capabilities: DeviceCapabilities {
            led_count: if has_display { 0 } else { 24 },
            supports_direct: !has_display,
            supports_brightness: false,
            has_display,
            display_resolution: has_display.then_some((width, height)),
            max_fps,
            color_space: hypercolor_types::device::DeviceColorSpace::default(),
            features: DeviceFeatures::default(),
        },
    }
}

fn layout_with_zones(zones: Vec<Output>) -> SpatialLayout {
    SpatialLayout {
        id: "layout-test".to_owned(),
        name: "Layout Test".to_owned(),
        description: None,
        canvas_width: 320,
        canvas_height: 200,
        zones,

        default_sampling_mode: SamplingMode::Bilinear,
        default_edge_behavior: EdgeBehavior::Clamp,
        version: 1,
    }
}

/// The layout and scene authorities a test places its screens through. The
/// default scene's primary zone follows the layout, so a screen the layout
/// places is placed by that zone.
#[derive(Clone)]
struct TestPlacement {
    spatial: SpatialService,
    scenes: SceneService,
}

impl TestPlacement {
    /// The viewport the scene's owning zone gives the screen on
    /// `device_id`, turned the way the panel is mounted: what the render
    /// thread sends with the zone's canvas. A screen the scene does not
    /// place has no backdrop on a live rig; a test that publishes one anyway
    /// is driving the worker directly, and gets the whole canvas.
    fn screen_viewport(
        &self,
        event_bus: &HypercolorBus,
        device_id: DeviceId,
    ) -> DisplayZoneViewport {
        let (_, routes) = event_bus.screen_backdrop_routes_snapshot();
        let route = routes.get(&device_id);
        let layout_ids = route.map_or_else(
            || vec![format!("display:{device_id}")],
            |route| route.layout_device_ids.clone(),
        );
        let has_led_segments = route.is_some_and(|route| route.has_led_segments);
        let plan = self.scenes.plan_reader().load();
        let mut viewport = screen_placement(&plan.zones, &layout_ids, has_led_segments).map_or(
            DisplayZoneViewport {
                position: NormalizedPosition::new(0.5, 0.5),
                size: NormalizedPosition::new(1.0, 1.0),
                rotation: 0.0,
                scale: 1.0,
                edge_behavior: EdgeBehavior::Clamp,
            },
            |placed| placed.viewport,
        );
        viewport.rotation += route.map_or(0.0, |route| route.output.viewport.rotation);
        viewport
    }
}

fn placement_with_zones(zones: Vec<Output>) -> TestPlacement {
    let layout = layout_with_zones(zones);
    TestPlacement {
        spatial: SpatialService::new(SpatialEngine::new(layout.clone())),
        scenes: SceneService::in_memory(
            SceneManager::with_default_layout(layout),
            Arc::new(HypercolorBus::new()),
        ),
    }
}

async fn publish_spatial_layout(placement: &TestPlacement, layout: SpatialLayout) {
    let state_dir = tempfile::tempdir().expect("layout state dir should be created");
    let transactions = SceneTransactionQueue::default();
    let context = LayoutContext::new_test_context(
        HashMap::new(),
        state_dir.path().join("layouts.json"),
        HashMap::new(),
        state_dir.path().join("layout-auto-exclusions.json"),
        placement.spatial.clone(),
        placement.scenes.clone(),
        transactions.clone(),
        state_dir.path().join("runtime-state.json"),
    );
    let executor = context.layout_publication_test_executor();
    let publication = tokio::spawn(async move { context.test_workflows().publish(layout).await });

    loop {
        if executor
            .execute_next_layout_publication()
            .await
            .expect("layout publication should succeed")
            .is_some()
        {
            break;
        }
        tokio::task::yield_now().await;
    }

    publication
        .await
        .expect("layout publication task should complete")
        .expect("layout publication workflow should succeed");
}

/// Place the screen on `device_id` over its zone's whole canvas, so its
/// backdrop is the zone's whole frame.
async fn full_canvas_placement(
    logical_devices: &Arc<RwLock<HashMap<String, LogicalDevice>>>,
    device_id: DeviceId,
) -> TestPlacement {
    let logical_id = insert_default_logical_device(logical_devices, device_id).await;
    placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )])
}

/// Publish `frame` as the backdrop of the screen on `device_id`, the way a
/// render thread whose compositor leaves the crop to the display worker
/// publishes it: the owning zone's canvas with that zone's viewport for the
/// screen, read from the scene the frame belongs to.
fn publish_screen_backdrop(
    event_bus: &HypercolorBus,
    placement: &TestPlacement,
    device_id: DeviceId,
    frame: CanvasFrame,
) {
    let lane = screen_backdrop_lane_id(device_id);
    let viewport = placement.screen_viewport(event_bus, device_id);
    event_bus.upsert_display_zone_target(
        lane,
        DisplayZoneTarget {
            device_id,
            blend_mode: BlendMode::Replace,
            opacity: 1.0,
            finalized: false,
        },
    );
    event_bus
        .zone_canvas_sender(lane)
        .send_replace(DisplayZoneFrame::Backdrop(DisplayBackdropFrame {
            frame,
            viewport,
            cropped: false,
        }));
}

/// Wait until the display output thread has routed the screen on
/// `device_id`.
async fn wait_for_screen_backdrop_route(event_bus: &HypercolorBus, device_id: DeviceId) {
    timeout(DISPLAY_TEST_TIMEOUT, async {
        loop {
            if event_bus
                .screen_backdrop_routes_snapshot()
                .1
                .contains_key(&device_id)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("display output should resolve the screen's backdrop route");
}

fn simulated_display_metadata() -> HashMap<String, String> {
    HashMap::from([
        (
            "backend_id".to_owned(),
            SIMULATED_DISPLAY_BACKEND_ID.to_owned(),
        ),
        ("simulator".to_owned(), "true".to_owned()),
    ])
}

fn display_zone(device_id: &str, position: NormalizedPosition, size: NormalizedPosition) -> Output {
    Output {
        id: "zone-display".to_owned(),
        name: "Display Zone".to_owned(),
        device_id: device_id.to_owned(),
        zone_name: None,

        position,
        size,
        rotation: 0.0,
        scale: 1.0,
        orientation: None,
        topology: LedTopology::Point,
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

fn display_zone_with_id(
    zone_id: &str,
    device_id: &str,
    position: NormalizedPosition,
    size: NormalizedPosition,
) -> Output {
    let mut zone = display_zone(device_id, position, size);
    zone_id.clone_into(&mut zone.id);
    zone
}

fn default_power_state_rx() -> watch::Receiver<OutputPowerState> {
    let (tx, rx) = watch::channel(OutputPowerState::default());
    let _ = Box::leak(Box::new(tx));
    rx
}

const TEST_STATIC_HOLD_REFRESH_INTERVAL: Duration = Duration::from_millis(60);

fn led_zone(
    device_id: &str,
    zone_name: &str,
    position: NormalizedPosition,
    size: NormalizedPosition,
) -> Output {
    Output {
        id: format!("zone-{}", zone_name.to_lowercase().replace(' ', "-")),
        name: zone_name.to_owned(),
        device_id: device_id.to_owned(),
        zone_name: Some(zone_name.to_owned()),

        position,
        size,
        rotation: 0.0,
        scale: 1.0,
        orientation: None,
        topology: LedTopology::Strip {
            count: 16,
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

fn sample_canvas() -> Canvas {
    let mut canvas = Canvas::new(320, 200);
    canvas.fill(Rgba::new(8, 16, 24, 255));
    canvas.set_pixel(0, 0, Rgba::new(255, 0, 0, 255));
    canvas.set_pixel(319, 0, Rgba::new(0, 255, 0, 255));
    canvas.set_pixel(0, 199, Rgba::new(0, 0, 255, 255));
    canvas.set_pixel(319, 199, Rgba::new(255, 255, 255, 255));
    canvas
}

fn split_color_canvas() -> Canvas {
    let mut canvas = Canvas::new(320, 200);
    for y in 0..200 {
        for x in 0..320 {
            let color = if x < 160 {
                Rgba::new(255, 0, 0, 255)
            } else {
                Rgba::new(0, 0, 255, 255)
            };
            canvas.set_pixel(x, y, color);
        }
    }
    canvas
}

fn solid_canvas(color: Rgba) -> Canvas {
    let mut canvas = Canvas::new(320, 200);
    canvas.fill(color);
    canvas
}

fn transparent_white_canvas() -> Canvas {
    let mut canvas = Canvas::new(320, 200);
    canvas.fill(Rgba::new(255, 255, 255, 0));
    canvas
}

fn publish_display_face_route(
    event_bus: &HypercolorBus,
    zone_id: ZoneId,
    display_target: DisplayFaceTarget,
) {
    let display_target = display_target.normalized();
    event_bus.upsert_display_zone_target(
        zone_id,
        DisplayZoneTarget {
            device_id: display_target.device_id,
            blend_mode: display_target.blend_mode,
            opacity: display_target.opacity,
            finalized: false,
        },
    );
}

fn publish_direct_display_face_route(
    event_bus: &HypercolorBus,
    device_id: DeviceId,
    zone_id: ZoneId,
) {
    publish_display_face_route(event_bus, zone_id, DisplayFaceTarget::new(device_id));
}

async fn wait_for_display_writes(display_writes: &Arc<Mutex<Vec<Vec<u8>>>>) -> Vec<Vec<u8>> {
    wait_for_display_writes_with_timeout(display_writes, DISPLAY_TEST_TIMEOUT).await
}

async fn wait_for_display_writes_with_timeout(
    display_writes: &Arc<Mutex<Vec<Vec<u8>>>>,
    timeout: Duration,
) -> Vec<Vec<u8>> {
    tokio::time::timeout(timeout, async {
        loop {
            let writes = display_writes.lock().await.clone();
            if !writes.is_empty() {
                return writes;
            }

            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("display output should arrive within timeout")
}

async fn wait_for_display_write_count(
    display_writes: &Arc<Mutex<Vec<Vec<u8>>>>,
    expected_count: usize,
) -> Vec<Vec<u8>> {
    tokio::time::timeout(DISPLAY_TEST_TIMEOUT, async {
        loop {
            let writes = display_writes.lock().await.clone();
            if writes.len() >= expected_count {
                return writes;
            }

            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("display output should reach expected write count within timeout")
}

async fn wait_for_display_attempt_count(
    display_write_attempt_times: &Arc<Mutex<Vec<Instant>>>,
    expected_count: usize,
) -> Vec<Instant> {
    tokio::time::timeout(DISPLAY_TEST_TIMEOUT, async {
        loop {
            let attempt_times = display_write_attempt_times.lock().await.clone();
            if attempt_times.len() >= expected_count {
                return attempt_times;
            }

            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("display output should reach expected attempt count within timeout")
}

async fn wait_for_atomic_count(
    count: &AtomicUsize,
    expected_count: usize,
    timeout: Duration,
) -> usize {
    tokio::time::timeout(timeout, async {
        loop {
            let observed = count.load(Ordering::SeqCst);
            if observed >= expected_count {
                return observed;
            }

            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("counter should reach expected count within timeout")
}

async fn wait_for_display_frame_snapshot(
    display_frames: &Arc<RwLock<DisplayFrameRuntime>>,
    device_id: DeviceId,
) -> DisplayFrameSnapshot {
    tokio::time::timeout(DISPLAY_TEST_TIMEOUT, async {
        loop {
            if let Some(frame) = display_frames.read().await.frame(device_id) {
                return frame;
            }

            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("display preview frame should arrive within timeout")
}

async fn scene_display_write_cadence_for_format(format: DisplayFrameFormat) -> Duration {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let display_write_times = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(
        RecordingDisplayBackend::new(device_id, Arc::clone(&display_writes))
            .with_timestamps(Arc::clone(&display_write_times)),
    ));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info_with_format_and_max_fps(
            device_id, true, 320, 200, false, format, 60,
        ))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(1, 0, 0, 255)), 1, 16),
    );
    let _ = wait_for_display_write_count(&display_writes, 1).await;

    display_writes.lock().await.clear();
    display_write_times.lock().await.clear();

    for frame in 0_u32..100 {
        let red = u8::try_from(frame.saturating_add(2)).unwrap_or(u8::MAX);
        publish_screen_backdrop(
            &event_bus,
            &placement,
            device_id,
            CanvasFrame::from_canvas(
                &solid_canvas(Rgba::new(red, 0, 0, 255)),
                frame.saturating_add(2),
                frame.saturating_add(2).saturating_mul(16),
            ),
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let write_times = tokio::time::timeout(DISPLAY_TEST_TIMEOUT, async {
        loop {
            let write_times = display_write_times.lock().await.clone();
            if write_times.len() >= 7 {
                return write_times;
            }

            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("display output should produce enough writes to measure cadence");

    let interval_nanos = write_times
        .windows(2)
        .skip(1)
        .map(|times| times[1].saturating_duration_since(times[0]).as_nanos())
        .collect::<Vec<_>>();
    let total_nanos = interval_nanos.iter().sum::<u128>();
    let average_nanos = total_nanos / u128::try_from(interval_nanos.len()).unwrap_or(1);
    let cadence = Duration::from_nanos(u64::try_from(average_nanos).unwrap_or(u64::MAX));
    thread.shutdown().await.expect("display thread should stop");
    cadence
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scene_raw_rgb_display_output_uses_30_fps_cadence_on_60_fps_devices() {
    let cadence = scene_display_write_cadence_for_format(DisplayFrameFormat::Rgb).await;

    assert!(
        cadence >= Duration::from_millis(24) && cadence <= Duration::from_millis(55),
        "expected raw RGB scene display cadence near 30 fps, got {cadence:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scene_jpeg_display_output_remains_capped_at_15_fps_on_60_fps_devices() {
    let cadence = scene_display_write_cadence_for_format(DisplayFrameFormat::Jpeg).await;

    assert!(
        cadence >= Duration::from_millis(55),
        "expected JPEG scene display cadence to stay capped near 15 fps, got {cadence:?}"
    );
}

fn decode_jpeg(bytes: &[u8]) -> image::RgbaImage {
    image::load_from_memory(bytes)
        .expect("display output should decode as an image")
        .into_rgba8()
}

fn mixed_led_display_device_info(device_id: DeviceId, width: u32, height: u32) -> DeviceInfo {
    DeviceInfo {
        id: device_id,
        name: "Hybrid Display Device".to_owned(),
        vendor: "Corsair".to_owned(),
        family: DeviceFamily::new_static("corsair", "Corsair"),
        model: Some("hybrid-display".to_owned()),
        connection_type: ConnectionType::Usb,
        origin: DeviceOrigin::native("corsair", "usb", ConnectionType::Usb),
        segments: vec![
            SegmentInfo {
                name: "Pads".to_owned(),
                led_count: 64,
                topology: DeviceTopologyHint::Matrix { rows: 8, cols: 8 },
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
            SegmentInfo {
                name: "Display".to_owned(),
                led_count: 0,
                topology: DeviceTopologyHint::Display {
                    width,
                    height,
                    circular: false,
                    format: DisplayFrameFormat::Jpeg,
                },
                color_format: DeviceColorFormat::Rgb,
                layout_hint: None,
            },
        ],
        firmware_version: None,
        capabilities: DeviceCapabilities {
            led_count: 64,
            supports_direct: true,
            supports_brightness: false,
            has_display: true,
            display_resolution: Some((width, height)),
            max_fps: 30,
            color_space: hypercolor_types::device::DeviceColorSpace::default(),
            features: DeviceFeatures::default(),
        },
    }
}

#[tokio::test]
async fn automatic_display_output_mirrors_canvas_to_layout_mapped_display_devices() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 480, 480, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let canvas = sample_canvas();
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&canvas, 1, 16),
    );

    let writes = wait_for_display_writes(&display_writes).await;
    assert!(!writes[0].is_empty());
    assert_eq!(&writes[0][..3], &[0xFF, 0xD8, 0xFF]);

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_uses_device_display_sinks_without_cross_device_blocking() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let slow_device_id = DeviceId::new();
    let fast_device_id = DeviceId::new();
    let slow_logical_id = insert_default_logical_device(&logical_devices, slow_device_id).await;
    let fast_logical_id = insert_default_logical_device(&logical_devices, fast_device_id).await;
    let slow_sink = Arc::new(RecordingDisplaySink::new(Duration::from_millis(800)));
    let fast_sink = Arc::new(RecordingDisplaySink::new(Duration::ZERO));
    let fallback_write_count = Arc::new(AtomicUsize::new(0));

    let placement = placement_with_zones(vec![
        display_zone_with_id(
            "zone-slow-display",
            slow_logical_id.as_str(),
            NormalizedPosition::new(0.25, 0.5),
            NormalizedPosition::new(0.5, 1.0),
        ),
        display_zone_with_id(
            "zone-fast-display",
            fast_logical_id.as_str(),
            NormalizedPosition::new(0.75, 0.5),
            NormalizedPosition::new(0.5, 1.0),
        ),
    ]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(MultiDisplaySinkBackend::new(
        HashMap::from([
            (slow_device_id, Arc::clone(&slow_sink)),
            (fast_device_id, Arc::clone(&fast_sink)),
        ]),
        Arc::clone(&fallback_write_count),
    )));
    backend_manager
        .connect_device("usb", slow_device_id, "corsair:slow-display")
        .await
        .expect("slow backend device should connect");
    backend_manager
        .connect_device("usb", fast_device_id, "corsair:fast-display")
        .await
        .expect("fast backend device should connect");

    for device_id in [slow_device_id, fast_device_id] {
        let tracked_id = device_registry
            .add(display_device_info(device_id, true, 64, 64, false))
            .await;
        assert_eq!(tracked_id, device_id);
        assert!(
            device_registry
                .set_state(&device_id, DeviceState::Active)
                .await
        );
    }

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    for device_id in [slow_device_id, fast_device_id] {
        wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    }
    for device_id in [slow_device_id, fast_device_id] {
        publish_screen_backdrop(
            &event_bus,
            &placement,
            device_id,
            CanvasFrame::from_canvas(&solid_canvas(Rgba::new(32, 64, 96, 255)), 1, 16),
        );
    }

    wait_for_atomic_count(slow_sink.entered_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;
    wait_for_atomic_count(
        fast_sink.write_count.as_ref(),
        1,
        Duration::from_millis(500),
    )
    .await;

    assert_eq!(
        slow_sink.write_count.load(Ordering::SeqCst),
        0,
        "slow display sink should still be waiting while the fast display writes"
    );
    assert_eq!(
        fallback_write_count.load(Ordering::SeqCst),
        0,
        "display output should bypass the shared backend write path when a sink exists"
    );
    wait_for_atomic_count(slow_sink.write_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_aborts_stale_waiter_without_cancelling_transport() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let slow_device_id = DeviceId::new();
    let fast_device_id = DeviceId::new();
    let slow_logical_id = insert_default_logical_device(&logical_devices, slow_device_id).await;
    let fast_logical_id = insert_default_logical_device(&logical_devices, fast_device_id).await;
    let slow_sink = Arc::new(RecordingDisplaySink::new(Duration::from_millis(700)));
    let fast_sink = Arc::new(RecordingDisplaySink::new(Duration::ZERO));
    let fallback_write_count = Arc::new(AtomicUsize::new(0));

    let placement = placement_with_zones(vec![
        display_zone_with_id(
            "zone-slow-display",
            slow_logical_id.as_str(),
            NormalizedPosition::new(0.25, 0.5),
            NormalizedPosition::new(0.5, 1.0),
        ),
        display_zone_with_id(
            "zone-fast-display",
            fast_logical_id.as_str(),
            NormalizedPosition::new(0.75, 0.5),
            NormalizedPosition::new(0.5, 1.0),
        ),
    ]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(MultiDisplaySinkBackend::new(
        HashMap::from([
            (slow_device_id, Arc::clone(&slow_sink)),
            (fast_device_id, Arc::clone(&fast_sink)),
        ]),
        Arc::clone(&fallback_write_count),
    )));
    backend_manager
        .connect_device("usb", slow_device_id, "corsair:slow-display")
        .await
        .expect("slow backend device should connect");
    backend_manager
        .connect_device("usb", fast_device_id, "corsair:fast-display")
        .await
        .expect("fast backend device should connect");

    for device_id in [slow_device_id, fast_device_id] {
        let tracked_id = device_registry
            .add(display_device_info(device_id, true, 64, 64, false))
            .await;
        assert_eq!(tracked_id, device_id);
        assert!(
            device_registry
                .set_state(&device_id, DeviceState::Active)
                .await
        );
    }

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    for device_id in [slow_device_id, fast_device_id] {
        wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    }
    for device_id in [slow_device_id, fast_device_id] {
        publish_screen_backdrop(
            &event_bus,
            &placement,
            device_id,
            CanvasFrame::from_canvas(&solid_canvas(Rgba::new(32, 64, 96, 255)), 1, 16),
        );
    }

    wait_for_atomic_count(slow_sink.entered_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;
    wait_for_atomic_count(fast_sink.write_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;
    assert!(
        device_registry
            .set_state(&slow_device_id, DeviceState::Known)
            .await
    );

    for device_id in [slow_device_id, fast_device_id] {
        publish_screen_backdrop(
            &event_bus,
            &placement,
            device_id,
            CanvasFrame::from_canvas(&solid_canvas(Rgba::new(96, 32, 160, 255)), 2, 32),
        );
    }

    wait_for_atomic_count(
        fast_sink.write_count.as_ref(),
        2,
        Duration::from_millis(200),
    )
    .await;
    assert_eq!(
        fallback_write_count.load(Ordering::SeqCst),
        0,
        "display output should keep using per-device display sinks"
    );
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(
        slow_sink.write_count.load(Ordering::SeqCst),
        0,
        "stale worker shutdown should remain bounded while transport continues"
    );
    wait_for_atomic_count(slow_sink.write_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn display_thread_shutdown_is_bounded_while_actor_delivery_is_blocked() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let placement = placement_with_zones(Vec::new());
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;
    let actor_release = Arc::new(Barrier::new(2));
    let sink = Arc::new(
        RecordingDisplaySink::new(Duration::ZERO).with_actor_release(Arc::clone(&actor_release)),
    );
    let fallback_write_count = Arc::new(AtomicUsize::new(0));

    publish_spatial_layout(
        &placement,
        layout_with_zones(vec![display_zone_with_id(
            "zone-slow-shutdown-display",
            logical_id.as_str(),
            NormalizedPosition::new(0.5, 0.5),
            NormalizedPosition::new(1.0, 1.0),
        )]),
    )
    .await;

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(MultiDisplaySinkBackend::new(
        HashMap::from([(device_id, Arc::clone(&sink))]),
        fallback_write_count,
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:slow-shutdown-display")
        .await
        .expect("backend device should connect");
    let backend_manager = Arc::new(Mutex::new(backend_manager));

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 64, 64, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::clone(&backend_manager),
        device_registry,
        logical_devices,
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(32, 64, 96, 255)), 1, 16),
    );
    wait_for_atomic_count(sink.entered_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;

    timeout(Duration::from_millis(600), thread.shutdown())
        .await
        .expect("display thread shutdown should not await physical actor completion")
        .expect("display thread should stop");
    assert_eq!(sink.write_count.load(Ordering::SeqCst), 0);
    assert_eq!(
        backend_manager
            .lock()
            .await
            .display_delivery_supervisor_statistics()
            .in_flight,
        1,
        "blocked physical actor should remain manager-supervised after worker shutdown"
    );
    actor_release.wait();
    wait_for_atomic_count(sink.write_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;
    assert_eq!(
        backend_manager
            .lock()
            .await
            .display_delivery_supervisor_statistics()
            .in_flight,
        0,
        "terminal actor completion should drain manager supervision"
    );
}

#[tokio::test]
async fn automatic_display_output_promotes_backend_writer_to_display_sink_after_spawn() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;
    let sink = Arc::new(RecordingDisplaySink::new(Duration::ZERO));
    let fallback_write_count = Arc::new(AtomicUsize::new(0));
    let display_sink_lookup_count = Arc::new(AtomicUsize::new(0));
    let sinks_available = Arc::new(AtomicBool::new(false));

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(
        MultiDisplaySinkBackend::new(
            HashMap::from([(device_id, Arc::clone(&sink))]),
            Arc::clone(&fallback_write_count),
        )
        .with_sinks_available(Arc::clone(&sinks_available))
        .with_display_sink_lookup_count(Arc::clone(&display_sink_lookup_count)),
    ));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend device should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 64, 64, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(96, 64, 32, 255)), 1, 16),
    );
    let fallback_before_promotion =
        wait_for_atomic_count(fallback_write_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;
    assert_eq!(
        display_sink_lookup_count.load(Ordering::SeqCst),
        2,
        "worker should look up once at spawn and once on the first write"
    );
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(64, 96, 32, 255)), 2, 32),
    );
    let fallback_after_cached_negative = wait_for_atomic_count(
        fallback_write_count.as_ref(),
        fallback_before_promotion + 1,
        DISPLAY_TEST_TIMEOUT,
    )
    .await;
    assert_eq!(
        display_sink_lookup_count.load(Ordering::SeqCst),
        2,
        "worker should cache a negative display-sink lookup briefly"
    );

    sinks_available.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(32, 96, 64, 255)), 3, 48),
    );

    wait_for_atomic_count(sink.write_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;
    assert_eq!(
        display_sink_lookup_count.load(Ordering::SeqCst),
        3,
        "worker should re-check for a sink once before promoting"
    );
    assert_eq!(
        fallback_write_count.load(Ordering::SeqCst),
        fallback_after_cached_negative,
        "display output should promote to a sink instead of staying on backend fallback"
    );

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(64, 32, 96, 255)), 4, 64),
    );
    wait_for_atomic_count(sink.write_count.as_ref(), 2, DISPLAY_TEST_TIMEOUT).await;
    assert_eq!(
        display_sink_lookup_count.load(Ordering::SeqCst),
        3,
        "cached display sink should be reused after promotion"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_reacquires_display_sink_on_the_next_frame_after_sink_error() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;
    let sink = Arc::new(RecordingDisplaySink::new(Duration::ZERO).with_transient_failures(1));
    let fallback_write_count = Arc::new(AtomicUsize::new(0));
    let display_sink_lookup_count = Arc::new(AtomicUsize::new(0));

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(
        MultiDisplaySinkBackend::new(
            HashMap::from([(device_id, Arc::clone(&sink))]),
            Arc::clone(&fallback_write_count),
        )
        .with_display_sink_lookup_count(Arc::clone(&display_sink_lookup_count)),
    ));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend device should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 64, 64, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(48, 48, 128, 255)), 1, 16),
    );

    wait_for_atomic_count(sink.entered_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        sink.entered_count.load(Ordering::SeqCst),
        1,
        "daemon worker must not retry a failed sink without a new frame"
    );
    assert_eq!(
        display_sink_lookup_count.load(Ordering::SeqCst),
        1,
        "the initial display lane should resolve its sink exactly once"
    );

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(128, 48, 48, 255)), 2, 32),
    );

    wait_for_atomic_count(sink.entered_count.as_ref(), 2, DISPLAY_TEST_TIMEOUT).await;
    wait_for_atomic_count(sink.write_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;
    wait_for_atomic_count(display_sink_lookup_count.as_ref(), 2, DISPLAY_TEST_TIMEOUT).await;
    assert_eq!(
        display_sink_lookup_count.load(Ordering::SeqCst),
        2,
        "the next frame should re-acquire exactly once after the sink error"
    );
    assert_eq!(
        fallback_write_count.load(Ordering::SeqCst),
        0,
        "sink recovery should avoid the backend-lock fallback"
    );

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(48, 128, 48, 255)), 3, 48),
    );
    wait_for_atomic_count(sink.write_count.as_ref(), 2, DISPLAY_TEST_TIMEOUT).await;
    assert_eq!(
        display_sink_lookup_count.load(Ordering::SeqCst),
        2,
        "cached display sink should be reused after recovery"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_reconciles_replaced_backend_generation() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let placement = placement_with_zones(Vec::new());
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let old_writes = Arc::new(Mutex::new(Vec::new()));
    let new_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    publish_spatial_layout(
        &placement,
        layout_with_zones(vec![display_zone(
            logical_id.as_str(),
            NormalizedPosition::new(0.5, 0.5),
            NormalizedPosition::new(1.0, 1.0),
        )]),
    )
    .await;

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&old_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "usb:test-display")
        .await
        .expect("initial backend should connect");
    let initial_backend_generation = backend_manager
        .backend_generation("usb")
        .expect("initial backend should have a generation");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 64, 64, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let backend_manager = Arc::new(Mutex::new(backend_manager));
    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::clone(&backend_manager),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16),
    );
    let initial_writes = wait_for_display_write_count(&old_writes, 1).await;
    assert_eq!(initial_writes.len(), 1);

    let replacement_backend_generation = {
        let mut manager = backend_manager.lock().await;
        manager.register_backend(Arc::new(RecordingDisplayBackend::new(
            device_id,
            Arc::clone(&new_writes),
        )));
        manager
            .connect_device("usb", device_id, "usb:test-display")
            .await
            .expect("replacement backend should connect");
        manager
            .backend_generation("usb")
            .expect("replacement backend should have a generation")
    };
    assert_ne!(replacement_backend_generation, initial_backend_generation);

    let replacement_writes = wait_for_display_write_count(&new_writes, 1).await;
    assert_eq!(replacement_writes.len(), 1);
    assert_eq!(old_writes.lock().await.len(), 1);

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(0, 255, 0, 255)), 2, 32),
    );
    let replacement_writes = wait_for_display_write_count(&new_writes, 2).await;
    let image = decode_jpeg(
        replacement_writes
            .last()
            .expect("replacement should receive green"),
    );
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);
    assert!(pixel[1] > 200, "replacement backend got {pixel:?}");
    assert_eq!(old_writes.lock().await.len(), 1);

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_sends_raw_rgb_for_rgb_display_zones() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let display_frames = Arc::new(RwLock::new(DisplayFrameRuntime::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "push2:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info_with_format(
            device_id,
            320,
            200,
            DisplayFrameFormat::Rgb,
        ))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::clone(&display_frames),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let canvas = sample_canvas();
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&canvas, 1, 16),
    );

    let writes = wait_for_display_writes(&display_writes).await;
    assert_eq!(writes[0].len(), 320 * 200 * 3);
    assert_eq!(&writes[0][..3], &[255, 0, 0]);
    assert_ne!(&writes[0][..3], &[0xFF, 0xD8, 0xFF]);
    assert!(display_frames.read().await.frame(device_id).is_none());

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn rgb_display_preview_subscriber_stays_attached_without_worker_restart() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let display_frames = Arc::new(RwLock::new(DisplayFrameRuntime::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "push2:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info_with_format(
            device_id,
            320,
            200,
            DisplayFrameFormat::Rgb,
        ))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::clone(&display_frames),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16),
    );
    let writes = wait_for_display_write_count(&display_writes, 1).await;
    assert_eq!(&writes[0][..3], &[255, 0, 0]);
    assert!(display_frames.read().await.frame(device_id).is_none());

    let mut preview_rx = display_frames.write().await.subscribe(device_id);
    assert!(preview_rx.borrow_and_update().is_none());
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(0, 255, 0, 255)), 2, 32),
    );

    tokio::time::timeout(DISPLAY_TEST_TIMEOUT, preview_rx.changed())
        .await
        .expect("display preview subscriber should receive the next frame")
        .expect("display preview watch should stay open");
    let Some(preview) = preview_rx.borrow().clone() else {
        panic!("display preview subscriber should receive a JPEG snapshot");
    };
    assert_eq!(preview.frame_number, 1);
    let image = decode_jpeg(preview.jpeg_data.as_slice());
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);
    assert!(
        pixel[1] > 200,
        "expected RGB display preview JPEG to reflect the green frame, got {pixel:?}"
    );

    let writes = wait_for_display_write_count(&display_writes, 2).await;
    assert_eq!(&writes[1][..3], &[0, 255, 0]);

    thread.shutdown().await.expect("display thread should stop");
}

/// A screen's frames arrive on its own lane, so the display output thread
/// asks the render thread for no scene canvas or preview on a screen's
/// behalf, and neither is read back for it.
#[tokio::test]
async fn automatic_display_output_drives_a_screen_without_reading_any_scene_canvas() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let preview_runtime = Arc::new(PreviewRuntime::new(Arc::clone(&event_bus)));
    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let canvas = sample_canvas();
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&canvas, 1, 16),
    );
    let _ = wait_for_display_writes(&display_writes).await;

    assert_eq!(event_bus.scene_canvas_receiver_count(), 0);
    assert_eq!(event_bus.canvas_receiver_count(), 0);
    assert_eq!(preview_runtime.scene_canvas_receiver_count(), 0);
    assert_eq!(preview_runtime.canvas_receiver_count(), 0);
    assert_eq!(preview_runtime.tracked_canvas_receiver_count(), 0);
    let preview_snapshot = preview_runtime.snapshot();
    for kind in [PreviewKind::Canvas, PreviewKind::SceneCanvas] {
        let preview = preview_snapshot.preview(kind);
        assert_eq!(preview.receivers, 0);
        assert_eq!(preview.frames_published, 0);
    }

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_skips_simulators_without_display_preview_subscribers() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let display_frames = Arc::new(RwLock::new(DisplayFrameRuntime::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(
        RecordingDisplayBackend::new(device_id, Arc::clone(&display_writes))
            .with_backend_id(SIMULATED_DISPLAY_BACKEND_ID),
    ));
    backend_manager
        .connect_device(
            SIMULATED_DISPLAY_BACKEND_ID,
            device_id,
            "simulator:test-display",
        )
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add_with_fingerprint_and_metadata(
            simulated_display_device_info(device_id, 480, 480),
            DeviceFingerprint::from_persisted(format!("simulator:{device_id}")),
            simulated_display_metadata(),
        )
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::clone(&display_frames),
    });

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&sample_canvas(), 1, 16),
    );
    tokio::time::sleep(Duration::from_millis(120)).await;

    assert!(display_writes.lock().await.is_empty());
    assert!(display_frames.read().await.frame(device_id).is_none());

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_reacts_when_simulator_preview_subscriber_appears() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let display_frames = Arc::new(RwLock::new(DisplayFrameRuntime::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(
        RecordingDisplayBackend::new(device_id, Arc::clone(&display_writes))
            .with_backend_id(SIMULATED_DISPLAY_BACKEND_ID),
    ));
    backend_manager
        .connect_device(
            SIMULATED_DISPLAY_BACKEND_ID,
            device_id,
            "simulator:test-display",
        )
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add_with_fingerprint_and_metadata(
            simulated_display_device_info(device_id, 480, 480),
            DeviceFingerprint::from_persisted(format!("simulator:{device_id}")),
            simulated_display_metadata(),
        )
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::clone(&display_frames),
    });

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16),
    );
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(display_writes.lock().await.is_empty());

    let _preview_rx = display_frames.write().await.subscribe(device_id);
    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(0, 255, 0, 255)), 2, 32),
    );

    let writes = wait_for_display_writes(&display_writes).await;
    assert!(!writes.is_empty());
    assert!(display_frames.read().await.frame(device_id).is_some());

    thread.shutdown().await.expect("display thread should stop");
}

/// A simulator somebody previews has no lane until the render thread makes
/// it one, and a render thread with nothing else to render is parked. The
/// preview is the demand: display output holds it while the lane is
/// pending, or the two would wait on each other for good.
#[tokio::test]
async fn previewed_simulator_awaiting_its_lane_holds_render_demand() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_frames = Arc::new(RwLock::new(DisplayFrameRuntime::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "simulator:test-display")
        .await
        .expect("backend should connect");
    let tracked_id = device_registry
        .add_with_fingerprint_and_metadata(
            simulated_display_device_info(device_id, 320, 200),
            DeviceFingerprint::from_persisted(format!("simulator:{device_id}")),
            simulated_display_metadata(),
        )
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::clone(&display_frames),
    });

    // Nobody previews it: nothing asks the render thread for frames.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(event_bus.output_demand().hold_count(), 0);

    let _preview_rx = display_frames.write().await.subscribe(device_id);
    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    timeout(DISPLAY_TEST_TIMEOUT, async {
        while event_bus.output_demand().hold_count() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("a previewed simulator with no lane yet should hold render demand");

    thread.shutdown().await.expect("display thread should stop");
}

/// The hold is for a lane that is coming. Once the render thread has placed
/// the screens it was handed and is making the simulator no lane, nothing
/// is coming and the hold goes. A new set of screens is a new question, so
/// the hold comes back until that one is answered, and an answer that names
/// the simulator is a lane on its way.
#[tokio::test]
async fn previewed_simulator_no_lane_is_made_for_releases_render_demand() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_frames = Arc::new(RwLock::new(DisplayFrameRuntime::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "simulator:test-display")
        .await
        .expect("backend should connect");
    device_registry
        .add_with_fingerprint_and_metadata(
            simulated_display_device_info(device_id, 320, 200),
            DeviceFingerprint::from_persisted(format!("simulator:{device_id}")),
            simulated_display_metadata(),
        )
        .await;
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::clone(&display_frames),
    });
    let holds = |expected: usize, why: &'static str| {
        let event_bus = Arc::clone(&event_bus);
        async move {
            timeout(DISPLAY_TEST_TIMEOUT, async {
                while event_bus.output_demand().hold_count() != expected {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{why}"));
        }
    };

    let _preview_rx = display_frames.write().await.subscribe(device_id);
    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    holds(
        1,
        "a previewed simulator nobody has placed yet should hold demand",
    )
    .await;

    // The render thread placed these screens: no zone has the simulator.
    let routes_revision = event_bus.screen_backdrop_routes_revision();
    event_bus.publish_screen_lane_plan(routes_revision, std::iter::empty());
    holds(
        0,
        "a simulator that gets no lane should stop holding demand",
    )
    .await;

    // The set of screens changes, and the old answer is for the old set.
    insert_default_logical_device(&logical_devices, device_id).await;
    timeout(DISPLAY_TEST_TIMEOUT, async {
        while event_bus.screen_backdrop_routes_revision() == routes_revision {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("a new layout id should republish the simulator's route");
    holds(1, "a changed set of screens should be asked about again").await;

    let routes_revision = event_bus.screen_backdrop_routes_revision();
    event_bus.publish_screen_lane_plan(routes_revision, std::iter::empty());
    holds(0, "the new set gets the simulator no lane either").await;

    // A zone places the simulator: its lane is on the way.
    event_bus.publish_screen_lane_plan(routes_revision, std::iter::once(device_id));
    holds(1, "a simulator whose lane is being made should hold demand").await;

    thread.shutdown().await.expect("display thread should stop");
    assert!(display_writes.lock().await.is_empty());
}

#[tokio::test]
async fn automatic_display_output_skips_devices_without_display_capabilities() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let placement = placement_with_zones(Vec::new());
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));

    let tracked_id = device_registry
        .add(display_device_info(device_id, false, 480, 480, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    let canvas = sample_canvas();
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&canvas, 1, 16),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(display_writes.lock().await.is_empty());

    thread.shutdown().await.expect("display thread should stop");
}

/// The render thread decides what a screen shows and publishes it on a lane.
/// A screen no zone places and no face targets has no lane, and display
/// output leaves it alone however long it stays connected.
#[tokio::test]
async fn automatic_display_output_leaves_a_screen_with_no_lane_alone() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    // Routed means display output has seen the screen and told the render
    // thread about it; the render thread, placing it nowhere, publishes
    // nothing for it.
    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(display_writes.lock().await.is_empty());

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_uses_layout_zone_viewport() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.25, 0.5),
        NormalizedPosition::new(0.5, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let canvas = split_color_canvas();
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&canvas, 1, 16),
    );

    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);

    assert!(
        pixel[0] > 200,
        "expected red-dominant viewport, got {pixel:?}"
    );
    assert!(
        pixel[2] < 80,
        "expected viewport to exclude blue half, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_uses_logical_device_viewport_alias() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = "desk-left-display".to_owned();

    {
        let mut store = logical_devices.write().await;
        store.insert(
            logical_id.clone(),
            LogicalDevice {
                id: logical_id.clone(),
                physical_device_id: device_id,
                name: "Desk Left Display".to_owned(),
                led_start: 0,
                led_count: 0,
                enabled: true,
                kind: LogicalDeviceKind::Default,
            },
        );
    }

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.25, 0.5),
        NormalizedPosition::new(0.5, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let canvas = split_color_canvas();
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&canvas, 1, 16),
    );

    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);

    assert!(
        pixel[0] > 200,
        "expected logical-device viewport to keep the red half, got {pixel:?}"
    );
    assert!(
        pixel[2] < 80,
        "expected logical-device viewport to exclude the blue half, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_defaults_mixed_devices_to_full_canvas_without_display_zone() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![led_zone(
        logical_id.as_str(),
        "Pads",
        NormalizedPosition::new(0.25, 0.5),
        NormalizedPosition::new(0.5, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "push2:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(mixed_led_display_device_info(device_id, 320, 200))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let canvas = split_color_canvas();
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&canvas, 1, 16),
    );

    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let left_pixel = image.get_pixel(image.width() / 4, image.height() / 2);
    let right_pixel = image.get_pixel((image.width() * 3) / 4, image.height() / 2);

    assert!(
        left_pixel[0] > 200 && left_pixel[2] < 80,
        "expected left side to stay red under full-canvas fallback, got {left_pixel:?}"
    );
    assert!(
        right_pixel[2] > 200 && right_pixel[0] < 80,
        "expected right side to stay blue under full-canvas fallback, got {right_pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn display_zone_canvas_routes_to_device_worker() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let placement = placement_with_zones(Vec::new());
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let zone_id = ZoneId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 320, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    publish_direct_display_face_route(event_bus.as_ref(), device_id, zone_id);

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &solid_canvas(Rgba::new(0, 0, 255, 255)),
            1,
            16,
        )));
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16),
    );

    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);

    assert!(
        pixel[2] > 200,
        "expected direct display-face canvas to win over the red scene canvas, got {pixel:?}"
    );
    assert!(
        pixel[0] < 80,
        "expected direct display-face canvas to bypass the scene canvas path, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_updates_direct_faces_without_scene_canvas_ticks() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let zone_id = ZoneId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 320, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    publish_direct_display_face_route(event_bus.as_ref(), device_id, zone_id);

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &solid_canvas(Rgba::new(0, 0, 255, 255)),
            1,
            16,
        )));
    let first_writes = wait_for_display_write_count(&display_writes, 1).await;
    let first_image = decode_jpeg(&first_writes[0]);
    let first_pixel = first_image.get_pixel(first_image.width() / 2, first_image.height() / 2);
    assert!(first_pixel[2] > 200);

    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &solid_canvas(Rgba::new(0, 255, 0, 255)),
            2,
            32,
        )));
    let writes = wait_for_display_write_count(&display_writes, 2).await;
    let second_image = decode_jpeg(&writes[1]);
    let second_pixel = second_image.get_pixel(second_image.width() / 2, second_image.height() / 2);

    assert!(
        second_pixel[1] > 200,
        "expected direct face updates to keep flowing without scene canvas wakeups, got {second_pixel:?}"
    );
    assert!(
        second_pixel[2] < 80,
        "expected the newer green face frame to replace the stale blue frame, got {second_pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn display_preview_survives_display_face_worker_config_restart() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let display_frames = Arc::new(RwLock::new(DisplayFrameRuntime::new()));
    let device_id = DeviceId::new();
    let zone_id = ZoneId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 320, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    publish_direct_display_face_route(event_bus.as_ref(), device_id, zone_id);

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::clone(&display_frames),
    });

    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &solid_canvas(Rgba::new(0, 0, 255, 255)),
            1,
            16,
        )));
    let initial = wait_for_display_frame_snapshot(&display_frames, device_id).await;
    assert_eq!(initial.frame_number, 1);

    let mut preview_rx = display_frames.write().await.subscribe(device_id);
    assert!(preview_rx.borrow_and_update().is_some());
    event_bus.upsert_display_zone_target(
        zone_id,
        DisplayZoneTarget {
            device_id,
            blend_mode: BlendMode::Alpha,
            opacity: 0.5,
            finalized: false,
        },
    );

    let updated = tokio::time::timeout(DISPLAY_TEST_TIMEOUT, async {
        loop {
            preview_rx
                .changed()
                .await
                .expect("display preview watch should stay open across config restart");
            let frame = preview_rx.borrow().clone();
            let Some(frame) = frame else {
                panic!("display preview should not blank during config restart");
            };
            if frame.frame_number > initial.frame_number {
                return frame;
            }
        }
    })
    .await
    .expect("display preview should republish after config restart");

    assert!(updated.frame_number > initial.frame_number);
    let image = decode_jpeg(updated.jpeg_data.as_slice());
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);
    assert!(
        pixel[2] > 70,
        "expected restarted display worker to republish the retained face, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn display_zone_alpha_blends_face_with_effect_canvas() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let placement = full_canvas_placement(&logical_devices, device_id).await;
    let zone_id = ZoneId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 320, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    publish_display_face_route(
        event_bus.as_ref(),
        zone_id,
        DisplayFaceTarget {
            device_id,
            blend_mode: BlendMode::Alpha,
            opacity: 0.5,
        },
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16),
    );
    tokio::time::sleep(Duration::from_millis(40)).await;
    display_writes.lock().await.clear();
    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &solid_canvas(Rgba::new(0, 0, 255, 255)),
            2,
            32,
        )));

    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);

    assert!(
        pixel[0] > 70 && pixel[2] > 70,
        "expected alpha blend to preserve both effect and face colors, got {pixel:?}"
    );
    assert!(
        pixel[1] < 60,
        "expected the red/blue blend to stay magenta rather than drifting green, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn display_zone_alpha_composes_against_black_before_effect_frame() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let placement = full_canvas_placement(&logical_devices, device_id).await;
    let zone_id = ZoneId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 320, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    publish_display_face_route(
        event_bus.as_ref(),
        zone_id,
        DisplayFaceTarget {
            device_id,
            blend_mode: BlendMode::Alpha,
            opacity: 0.5,
        },
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &solid_canvas(Rgba::new(0, 0, 255, 255)),
            1,
            16,
        )));
    let first_writes = wait_for_display_writes(&display_writes).await;
    let first_image = decode_jpeg(&first_writes[0]);
    let first_pixel = first_image.get_pixel(first_image.width() / 2, first_image.height() / 2);

    assert!(
        first_pixel[2] > 70,
        "expected blended display face to publish over black before effect frame, got {first_pixel:?}"
    );
    assert!(
        first_pixel[0] < 60 && first_pixel[1] < 60,
        "expected black fallback to avoid stale effect color, got {first_pixel:?}"
    );
    display_writes.lock().await.clear();

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 2, 32),
    );
    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);

    assert!(
        pixel[0] > 70 && pixel[2] > 70,
        "expected the first published blended frame to include both effect and face colors, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn display_output_uses_render_published_face_route_metadata() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let placement = placement_with_zones(Vec::new());
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let zone_id = ZoneId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 320, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    event_bus.upsert_display_zone_target(
        zone_id,
        DisplayZoneTarget {
            device_id,
            blend_mode: BlendMode::Replace,
            opacity: 1.0,
            finalized: false,
        },
    );

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16),
    );
    tokio::time::sleep(Duration::from_millis(40)).await;
    display_writes.lock().await.clear();
    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &solid_canvas(Rgba::new(0, 0, 255, 255)),
            2,
            32,
        )));

    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);

    assert!(
        pixel[2] > 200,
        "expected render-published replace metadata to preserve the direct face color, got {pixel:?}"
    );
    assert!(
        pixel[0] < 80,
        "expected render-published replace metadata to keep display routing deterministic, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn display_zone_replace_keeps_transparent_face_pixels_from_bleeding_effect_canvas() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let placement = placement_with_zones(Vec::new());
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let zone_id = ZoneId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 320, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    // Replace is an explicit composition choice now — the seed target
    // blends — so this isolation contract publishes it deliberately.
    let mut replace_target = DisplayFaceTarget::new(device_id);
    replace_target.blend_mode = BlendMode::Replace;
    publish_display_face_route(event_bus.as_ref(), zone_id, replace_target);

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16),
    );
    tokio::time::sleep(Duration::from_millis(40)).await;
    display_writes.lock().await.clear();
    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &transparent_white_canvas(),
            2,
            32,
        )));

    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);

    assert!(
        pixel[0] < 40 && pixel[1] < 40 && pixel[2] < 40,
        "expected replace mode to isolate the face and keep fully transparent pixels dark, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn alpha_display_faces_keep_default_30_fps_cadence_on_60_fps_devices() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let display_write_times = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let placement = full_canvas_placement(&logical_devices, device_id).await;
    let zone_id = ZoneId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(
        RecordingDisplayBackend::new(device_id, Arc::clone(&display_writes))
            .with_timestamps(Arc::clone(&display_write_times)),
    ));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info_with_max_fps(
            device_id, true, 320, 320, true, 60,
        ))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    publish_display_face_route(
        event_bus.as_ref(),
        zone_id,
        DisplayFaceTarget {
            device_id,
            blend_mode: BlendMode::Alpha,
            opacity: 0.5,
        },
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &solid_canvas(Rgba::new(0, 0, 255, 255)),
            1,
            16,
        )));
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16),
    );
    let _ = wait_for_display_write_count(&display_writes, 1).await;

    display_writes.lock().await.clear();
    display_write_times.lock().await.clear();

    // A single gap between writes jitters with the OS timer: on Windows a
    // late dispatch tick can be followed by a prompt one, so two writes can
    // land closer together than the cap while the pacer still holds 30 fps.
    // Keep fresh content flowing and judge the mean over many writes.
    const MEASURED_WRITES: usize = 11;
    tokio::time::timeout(DISPLAY_TEST_TIMEOUT, async {
        let mut frame = 0_u32;
        while display_write_times.lock().await.len() < MEASURED_WRITES {
            let red =
                u8::try_from((frame % 12).saturating_add(1).saturating_mul(20)).unwrap_or(u8::MAX);
            publish_screen_backdrop(
                &event_bus,
                &placement,
                device_id,
                CanvasFrame::from_canvas(
                    &solid_canvas(Rgba::new(red, 0, 0, 255)),
                    frame.saturating_add(2),
                    frame.saturating_add(2).saturating_mul(16),
                ),
            );
            frame = frame.saturating_add(1);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("display output should produce enough writes within timeout");

    let write_times = display_write_times.lock().await.clone();
    let span = write_times[MEASURED_WRITES - 1].saturating_duration_since(write_times[0]);
    let intervals = u32::try_from(MEASURED_WRITES - 1).expect("interval count fits in u32");
    let mean_cadence = span / intervals;
    assert!(
        mean_cadence >= Duration::from_millis(30),
        "expected alpha display-face cadence to stay near 30 fps on a 60 fps device, got a mean of {mean_cadence:?} over {intervals} writes"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn display_zone_screen_blends_face_color_with_effect_canvas() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let placement = full_canvas_placement(&logical_devices, device_id).await;
    let zone_id = ZoneId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 320, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    publish_display_face_route(
        event_bus.as_ref(),
        zone_id,
        DisplayFaceTarget {
            device_id,
            blend_mode: BlendMode::Screen,
            opacity: 1.0,
        },
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16),
    );
    tokio::time::sleep(Duration::from_millis(40)).await;
    display_writes.lock().await.clear();
    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &solid_canvas(Rgba::new(0, 0, 255, 255)),
            2,
            32,
        )));

    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);

    assert!(
        pixel[0] > 200 && pixel[2] > 200,
        "expected screen blend to saturate both effect and face channels, got {pixel:?}"
    );
    assert!(
        pixel[1] < 50,
        "expected screen blend to keep the red/blue mix magenta, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn display_zone_tint_turns_face_into_effect_tinted_material() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let placement = full_canvas_placement(&logical_devices, device_id).await;
    let zone_id = ZoneId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 320, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    publish_display_face_route(
        event_bus.as_ref(),
        zone_id,
        DisplayFaceTarget {
            device_id,
            blend_mode: BlendMode::Tint,
            opacity: 1.0,
        },
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 255, 255, 255)), 1, 16),
    );
    tokio::time::sleep(Duration::from_millis(40)).await;
    display_writes.lock().await.clear();
    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &solid_canvas(Rgba::new(0, 0, 255, 255)),
            2,
            32,
        )));

    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);

    assert!(
        pixel[2] > pixel[0] + 35 && pixel[2] > pixel[1] + 35,
        "expected tint blend to bias the effect toward the face chroma, got {pixel:?}"
    );
    assert!(
        pixel[0] > 35 && pixel[1] > 35,
        "expected tint blend to behave like filtered material rather than hard replace, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn display_zone_luma_reveal_lets_bright_face_regions_adopt_effect_color() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let placement = full_canvas_placement(&logical_devices, device_id).await;
    let zone_id = ZoneId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 320, true))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    publish_display_face_route(
        event_bus.as_ref(),
        zone_id,
        DisplayFaceTarget {
            device_id,
            blend_mode: BlendMode::LumaReveal,
            opacity: 1.0,
        },
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16),
    );
    tokio::time::sleep(Duration::from_millis(40)).await;
    display_writes.lock().await.clear();
    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(
            &solid_canvas(Rgba::new(255, 255, 255, 255)),
            2,
            32,
        )));

    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);

    assert!(
        pixel[0] > pixel[1] + 50 && pixel[0] > pixel[2] + 50,
        "expected luma reveal to let bright face pixels inherit the effect hue, got {pixel:?}"
    );
    assert!(
        pixel[1] < 190 && pixel[2] < 190,
        "expected luma reveal to avoid a flat white replace result, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_drops_stale_frames_for_slow_displays() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(
        RecordingDisplayBackend::new(device_id, Arc::clone(&display_writes))
            .with_write_delay(Duration::from_millis(180)),
    ));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    let red = solid_canvas(Rgba::new(255, 0, 0, 255));
    let green = solid_canvas(Rgba::new(0, 255, 0, 255));
    let blue = solid_canvas(Rgba::new(0, 0, 255, 255));

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 1, 16),
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&green, 2, 32),
    );
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&blue, 3, 48),
    );

    tokio::time::sleep(Duration::from_millis(550)).await;

    let writes = display_writes.lock().await.clone();
    assert!(
        !writes.is_empty(),
        "slow display backend should still receive frames"
    );
    assert!(
        writes.len() <= 2,
        "expected latest-only display worker to drop stale frames, got {} writes",
        writes.len()
    );

    let final_image = decode_jpeg(writes.last().expect("expected at least one display frame"));
    let pixel = final_image.get_pixel(final_image.width() / 2, final_image.height() / 2);
    assert!(
        pixel[2] > 200,
        "expected final display frame to be blue, got {pixel:?}"
    );
    assert!(
        pixel[0] < 80,
        "expected final display frame to drop stale red, got {pixel:?}"
    );
    assert!(
        pixel[1] < 80,
        "expected final display frame to drop stale green, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_uses_latest_pending_frame_for_paced_writes() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    // Hold the first write after the backend records red. The dispatcher can
    // keep publishing while the worker waits for the write to finish.
    let completions = Arc::new(Mutex::new(Vec::new()));
    let first_write = completions.lock().await;
    backend_manager.register_backend(Arc::new(
        RecordingDisplayBackend::new(device_id, Arc::clone(&display_writes))
            .with_timestamps(Arc::clone(&completions)),
    ));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    let red = solid_canvas(Rgba::new(255, 0, 0, 255));
    let green = solid_canvas(Rgba::new(0, 255, 0, 255));
    let blue = solid_canvas(Rgba::new(0, 0, 255, 255));

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 1, 16),
    );
    let writes = wait_for_display_write_count(&display_writes, 1).await;
    let first_image = decode_jpeg(
        writes
            .first()
            .expect("expected initial paced display frame"),
    );
    let first_pixel = first_image.get_pixel(first_image.width() / 2, first_image.height() / 2);
    assert!(
        first_pixel[0] > 200,
        "expected first paced frame to be red, got {first_pixel:?}"
    );

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_owned_canvas(green.clone(), 2, 32),
    );
    // The canvas and the backdrop lane each own one reference. Wait for
    // dispatch to take green, then for blue to displace every pending copy.
    timeout(DISPLAY_TEST_TIMEOUT, async {
        while green.shared_ref_count() <= 2 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("green should reach the dispatcher");
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&blue, 3, 48),
    );

    timeout(DISPLAY_TEST_TIMEOUT, async {
        while green.is_shared() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("blue should replace pending green before red completes");
    drop(first_write);

    let writes = wait_for_display_write_count(&display_writes, 2).await;
    let second_image = decode_jpeg(&writes[1]);
    let second_pixel = second_image.get_pixel(second_image.width() / 2, second_image.height() / 2);
    assert!(
        second_pixel[2] > 200,
        "expected paced display update to use the latest pending blue frame, got {second_pixel:?}"
    );
    assert!(
        second_pixel[1] < 80,
        "expected stale green frame to be superseded before the paced write, got {second_pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_keeps_paced_writes_moving_while_scene_keeps_changing() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info_with_max_fps(
            device_id, true, 64, 64, false, 15,
        ))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let started = Instant::now();
    let mut frame_number = 1_u32;
    let mut channel = 1_u8;
    while started.elapsed() < Duration::from_millis(360) {
        let canvas = solid_canvas(Rgba::new(channel, 0, 255_u8.saturating_sub(channel), 255));
        publish_screen_backdrop(
            &event_bus,
            &placement,
            device_id,
            CanvasFrame::from_canvas(&canvas, frame_number, frame_number.saturating_mul(16)),
        );
        frame_number = frame_number.saturating_add(1);
        channel = channel.wrapping_add(7).max(1);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    tokio::time::sleep(Duration::from_millis(120)).await;

    let write_count = display_writes.lock().await.len();
    assert!(
        write_count >= 4,
        "display output should keep writing at paced deadlines while scene frames arrive, writes={write_count}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_keeps_preview_frame_when_backend_write_fails() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_frames = Arc::new(RwLock::new(DisplayFrameRuntime::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(FailingDisplayBackend::new(device_id)));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::clone(&display_frames),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let red = solid_canvas(Rgba::new(255, 0, 0, 255));
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 1, 16),
    );

    let frame = wait_for_display_frame_snapshot(&display_frames, device_id).await;
    let image = decode_jpeg(frame.jpeg_data.as_slice());
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);
    assert!(
        pixel[0] > 200,
        "expected preview frame to preserve the rendered red image, got {pixel:?}"
    );
    assert_eq!(frame.width, 320);
    assert_eq!(frame.height, 200);

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_routes_failures_through_the_core_lifecycle_fence() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let display_write_attempt_times = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(
        RecordingDisplayBackend::new(device_id, Arc::clone(&display_writes))
            .with_attempt_timestamps(Arc::clone(&display_write_attempt_times))
            .with_transient_display_failures(3),
    ));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info_with_max_fps(
            device_id, true, 320, 200, false, 10,
        ))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let display_frames = Arc::new(RwLock::new(DisplayFrameRuntime::new()));
    let backend_manager = Arc::new(Mutex::new(backend_manager));
    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::clone(&backend_manager),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::clone(&display_frames),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let red = solid_canvas(Rgba::new(255, 0, 0, 255));
    // Repeated publications share one pixel allocation. A failed attempt
    // still consumes a slot in the panel's 10 Hz write schedule.
    for frame in 1..=3_u16 {
        publish_screen_backdrop(
            &event_bus,
            &placement,
            device_id,
            CanvasFrame::from_canvas(&red, u32::from(frame), u32::from(frame) * 16),
        );
        wait_for_display_attempt_count(&display_write_attempt_times, usize::from(frame)).await;
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        display_write_attempt_times.lock().await.len(),
        3,
        "daemon worker must not run a private display retry loop"
    );

    let failure = backend_manager
        .lock()
        .await
        .async_write_failures()
        .into_iter()
        .next()
        .expect("display failure should enter the shared lifecycle fence");
    assert!(failure.is_current());
    assert_eq!(
        failure.error.recoverability(),
        ErrorRecoverability::Reconnect
    );

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 4, 64),
    );

    let writes = wait_for_display_write_count(&display_writes, 1).await;
    let attempt_times = wait_for_display_attempt_count(&display_write_attempt_times, 4).await;
    assert_eq!(writes.len(), 1);
    assert_eq!(attempt_times.len(), 4);
    assert!(attempt_times[2].duration_since(attempt_times[0]) >= Duration::from_millis(100));
    assert!(!failure.is_current());
    assert!(
        backend_manager
            .lock()
            .await
            .async_write_failures()
            .is_empty()
    );

    let image = decode_jpeg(writes.first().expect("expected retried display frame"));
    let pixel = image.get_pixel(image.width() / 2, image.height() / 2);
    assert!(
        pixel[0] > 200,
        "expected the next published display frame to be red, got {pixel:?}"
    );

    let metrics = display_frames.read().await.metrics_snapshot();
    assert_eq!(metrics.write_attempts_total, 4);
    assert_eq!(metrics.write_successes_total, 1);
    assert_eq!(metrics.write_failures_total, 3);
    assert_eq!(metrics.retry_attempts_total, 0);
    assert!(metrics.last_failure_age_ms.is_some());

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn static_hold_refresh_recovers_without_a_private_retry_pipeline() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;
    let sink = Arc::new(RecordingDisplaySink::new(Duration::ZERO));
    let fallback_write_count = Arc::new(AtomicUsize::new(0));

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(MultiDisplaySinkBackend::new(
        HashMap::from([(device_id, Arc::clone(&sink))]),
        Arc::clone(&fallback_write_count),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend device should connect");

    let tracked_id = device_registry
        .add(display_device_info_with_max_fps(
            device_id, true, 320, 200, false, 10,
        ))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let display_frames = Arc::new(RwLock::new(DisplayFrameRuntime::new()));
    let (_power_tx, power_state) = watch::channel(OutputPowerState {
        session_sleeping: true,
        ..OutputPowerState::default()
    });
    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state,
        static_hold_refresh_interval: Duration::from_millis(20),
        face_fps_cap: 30,
        display_frames: Arc::clone(&display_frames),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let red = solid_canvas(Rgba::new(255, 0, 0, 255));
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 1, 16),
    );
    wait_for_atomic_count(sink.write_count.as_ref(), 1, DISPLAY_TEST_TIMEOUT).await;

    sink.failures_remaining.store(1, Ordering::SeqCst);
    wait_for_atomic_count(sink.entered_count.as_ref(), 2, DISPLAY_TEST_TIMEOUT).await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 2, 32),
    );

    let metrics = tokio::time::timeout(DISPLAY_TEST_TIMEOUT, async {
        loop {
            let metrics = display_frames.read().await.metrics_snapshot();
            if metrics.write_failures_total >= 1 && metrics.write_successes_total >= 2 {
                return metrics;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("static hold refresh should recover the display lane");
    assert_eq!(metrics.write_failures_total, 1);
    assert_eq!(metrics.retry_attempts_total, 0);
    assert_eq!(fallback_write_count.load(Ordering::SeqCst), 0);

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_skips_unchanged_frames() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let red = solid_canvas(Rgba::new(255, 0, 0, 255));
    let blue = solid_canvas(Rgba::new(0, 0, 255, 255));

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 1, 16),
    );
    let writes = wait_for_display_write_count(&display_writes, 1).await;
    assert_eq!(writes.len(), 1);

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 2, 32),
    );
    tokio::time::sleep(Duration::from_millis(140)).await;
    assert_eq!(
        display_writes.lock().await.len(),
        1,
        "identical frame should not trigger another LCD write"
    );

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&blue, 3, 48),
    );
    let writes = wait_for_display_write_count(&display_writes, 2).await;
    assert_eq!(writes.len(), 2);

    let final_image = decode_jpeg(writes.last().expect("expected changed display frame"));
    let pixel = final_image.get_pixel(final_image.width() / 2, final_image.height() / 2);
    assert!(
        pixel[2] > 200,
        "expected changed frame to be blue, got {pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_skips_metadata_only_owned_surface_updates() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let surface =
        PublishedSurface::from_owned_canvas(solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16);
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_surface(surface.clone()),
    );
    let writes = wait_for_display_write_count(&display_writes, 1).await;
    assert_eq!(writes.len(), 1);

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_surface(surface.with_frame_metadata(2, 32)),
    );
    tokio::time::sleep(Duration::from_millis(140)).await;
    assert_eq!(
        display_writes.lock().await.len(),
        1,
        "metadata-only updates for owned surfaces should not trigger another LCD write"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_applies_device_brightness_before_encoding() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let red = solid_canvas(Rgba::new(255, 0, 0, 255));

    let _ = device_registry
        .update_user_settings(&device_id, None, None, Some(0.0), None)
        .await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 1, 16),
    );
    let writes = wait_for_display_write_count(&display_writes, 1).await;
    let black_image = decode_jpeg(
        writes
            .last()
            .expect("expected zero-brightness display frame"),
    );
    let black_pixel = black_image.get_pixel(black_image.width() / 2, black_image.height() / 2);
    assert!(
        black_pixel[0] <= 8 && black_pixel[1] <= 8 && black_pixel[2] <= 8,
        "expected zero-brightness display output to stay black, got {black_pixel:?}"
    );

    let _ = device_registry
        .update_user_settings(&device_id, None, None, Some(0.5), None)
        .await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 2, 32),
    );
    let writes = wait_for_display_write_count(&display_writes, 2).await;
    let dimmed_image = decode_jpeg(
        writes
            .last()
            .expect("expected dimmed display frame after brightness update"),
    );
    let dimmed_pixel = dimmed_image.get_pixel(dimmed_image.width() / 2, dimmed_image.height() / 2);
    assert!(
        (90..=170).contains(&dimmed_pixel[0]) && dimmed_pixel[1] <= 32 && dimmed_pixel[2] <= 32,
        "expected half-bright red display output, got {dimmed_pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_turns_with_the_device_mount_rotation() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );
    // The panel is mounted upside down: a device-level fact, not a face
    // or scene property, so it turns a plain scene sample with no face.
    device_registry
        .update_user_settings(
            &device_id,
            None,
            None,
            None,
            Some(hypercolor_types::scene::DisplayRotation::Deg180),
        )
        .await
        .expect("device settings should update");

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let canvas = split_color_canvas();
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&canvas, 1, 16),
    );

    let writes = wait_for_display_writes(&display_writes).await;
    let image = decode_jpeg(&writes[0]);
    let left = image.get_pixel(image.width() / 4, image.height() / 2);
    let right = image.get_pixel(image.width() * 3 / 4, image.height() / 2);
    assert!(
        left[2] > 200 && left[0] < 80,
        "expected the red half to land on the right after a half turn, got left {left:?}"
    );
    assert!(
        right[0] > 200 && right[2] < 80,
        "expected the blue half to land on the left after a half turn, got right {right:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

/// A screen turned down to zero goes black whatever its lane holds. A frame
/// the render thread finalized carries the brightness it was finalized at,
/// and one from before the panel was turned down is still bright.
#[tokio::test]
async fn zero_brightness_screen_goes_black_over_a_frame_finalized_bright() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");
    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );
    let _ = device_registry
        .update_user_settings(&device_id, None, None, Some(0.0), None)
        .await;

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    // The lane holds a backdrop finalized while the panel was still lit.
    let lane = screen_backdrop_lane_id(device_id);
    event_bus.upsert_display_zone_target(
        lane,
        DisplayZoneTarget {
            device_id,
            blend_mode: BlendMode::Replace,
            opacity: 1.0,
            finalized: true,
        },
    );
    let bright = solid_canvas(Rgba::new(255, 255, 255, 255));
    event_bus
        .zone_canvas_sender(lane)
        .send_replace(DisplayZoneFrame::Canvas(CanvasFrame::from_canvas(
            &bright, 1, 16,
        )));

    let writes = wait_for_display_write_count(&display_writes, 1).await;
    let shown = decode_jpeg(&writes[0]);
    let brightest = shown
        .pixels()
        .map(|pixel| pixel.0[0].max(pixel.0[1]).max(pixel.0[2]))
        .max()
        .unwrap_or(0);
    assert!(
        brightest <= 8,
        "a screen at zero brightness was sent a lit frame: brightest channel {brightest}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

/// Nothing new comes from a screen that shows nothing, so a black frame its
/// panel refused goes out again at the refresh, and only until it is taken.
#[tokio::test]
async fn a_refused_black_frame_is_sent_again() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let backlights = Arc::new(StdMutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;
    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(
        RecordingDisplayBackend::new(device_id, Arc::clone(&display_writes))
            .with_backlights(Arc::clone(&backlights))
            .with_transient_display_failures(2),
    ));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");
    let mut info = display_device_info(device_id, true, 320, 200, false);
    info.capabilities.features.display_backlight = true;
    let tracked_id = device_registry.add(info).await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );
    let _ = device_registry
        .update_user_settings(&device_id, None, None, Some(0.0), None)
        .await;

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: Duration::from_millis(20),
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });
    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&solid_canvas(Rgba::new(255, 0, 0, 255)), 1, 16),
    );

    wait_for_display_write_count(&display_writes, 1).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        display_writes.lock().await.len(),
        1,
        "a black frame the panel took needs no refresh"
    );
    assert_eq!(
        backlights
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last(),
        Some(&Some(0))
    );
    thread.shutdown().await.expect("display thread should stop");
}

/// A screen with a backlight carries its brightness setting there: the
/// picture stays at full range, and zero turns the backlight off.
#[tokio::test]
async fn a_backlight_carries_the_screens_brightness_setting() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let backlights = Arc::new(StdMutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;
    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(
        RecordingDisplayBackend::new(device_id, Arc::clone(&display_writes))
            .with_backlights(Arc::clone(&backlights)),
    ));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");
    let mut info = display_device_info(device_id, true, 320, 200, false);
    info.capabilities.features.display_backlight = true;
    let tracked_id = device_registry.add(info).await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });
    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let red = solid_canvas(Rgba::new(255, 0, 0, 255));
    let mut written = 0;
    for (step, (brightness, level)) in [(1.0, 100), (0.4, 40), (0.003, 1), (0.0, 0), (1.0, 100)]
        .into_iter()
        .enumerate()
    {
        let _ = device_registry
            .update_user_settings(&device_id, None, None, Some(brightness), None)
            .await;
        let frame_number = u32::try_from(step + 1).expect("few steps");
        publish_screen_backdrop(
            &event_bus,
            &placement,
            device_id,
            CanvasFrame::from_canvas(&red, frame_number, frame_number * 16),
        );
        let shown = timeout(Duration::from_secs(5), async {
            loop {
                let writes = display_writes.lock().await.clone();
                let latest = backlights
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .last()
                    .copied();
                if writes.len() > written && latest == Some(Some(level)) {
                    written = writes.len();
                    break decode_jpeg(writes.last().expect("a frame was written"));
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("brightness {brightness} never sent backlight {level}"));
        let red_channel = shown.get_pixel(shown.width() / 2, shown.height() / 2)[0];
        if level == 0 {
            assert!(red_channel <= 8, "an unlit screen was sent {red_channel}");
        } else {
            assert!(
                red_channel >= 245,
                "the picture was dimmed as well as the backlight: {red_channel}"
            );
        }
    }

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_skips_repeated_zero_brightness_frames() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    let red = solid_canvas(Rgba::new(255, 0, 0, 255));
    let blue = solid_canvas(Rgba::new(0, 0, 255, 255));

    let _ = device_registry
        .update_user_settings(&device_id, None, None, Some(0.0), None)
        .await;
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 1, 16),
    );
    let writes = wait_for_display_write_count(&display_writes, 1).await;
    assert_eq!(writes.len(), 1);

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&blue, 2, 32),
    );
    tokio::time::sleep(Duration::from_millis(140)).await;
    assert_eq!(
        display_writes.lock().await.len(),
        1,
        "zero-brightness output should reuse the cached black frame",
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_refreshes_cached_targets_when_layout_changes() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.25, 0.5),
        NormalizedPosition::new(0.5, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    let canvas = split_color_canvas();
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&canvas, 1, 16),
    );
    let writes = wait_for_display_write_count(&display_writes, 1).await;
    let first_image = decode_jpeg(writes.first().expect("expected initial display frame"));
    let first_pixel = first_image.get_pixel(first_image.width() / 2, first_image.height() / 2);
    assert!(
        first_pixel[0] > 200,
        "expected initial viewport to be red, got {first_pixel:?}"
    );

    publish_spatial_layout(
        &placement,
        layout_with_zones(vec![display_zone(
            logical_id.as_str(),
            NormalizedPosition::new(0.75, 0.5),
            NormalizedPosition::new(0.5, 1.0),
        )]),
    )
    .await;

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&canvas, 2, 32),
    );
    let writes = wait_for_display_write_count(&display_writes, 2).await;
    let second_image = decode_jpeg(writes.last().expect("expected refreshed display frame"));
    let second_pixel = second_image.get_pixel(second_image.width() / 2, second_image.height() / 2);
    assert!(
        second_pixel[2] > 200,
        "expected refreshed viewport to be blue after layout change, got {second_pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_refreshes_cached_targets_when_display_face_route_changes() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let zone_id = ZoneId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state: default_power_state_rx(),
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    let red = solid_canvas(Rgba::new(255, 0, 0, 255));
    let blue = solid_canvas(Rgba::new(0, 0, 255, 255));

    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 1, 16),
    );
    let writes = wait_for_display_write_count(&display_writes, 1).await;
    let first_image = decode_jpeg(writes.first().expect("expected initial display frame"));
    let first_pixel = first_image.get_pixel(first_image.width() / 2, first_image.height() / 2);
    assert!(
        first_pixel[0] > 200,
        "expected scene canvas route to start red, got {first_pixel:?}"
    );

    publish_direct_display_face_route(event_bus.as_ref(), device_id, zone_id);
    event_bus
        .zone_canvas_sender(zone_id)
        .send_replace(DisplayZoneFrame::Canvas(display_zone_frame(&blue, 2, 32)));
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&red, 3, 48),
    );

    let writes = wait_for_display_write_count(&display_writes, 2).await;
    let second_image = decode_jpeg(writes.last().expect("expected refreshed direct-face frame"));
    let second_pixel = second_image.get_pixel(second_image.width() / 2, second_image.height() / 2);
    assert!(
        second_pixel[2] > 200,
        "expected face-route refresh to switch the cached target to blue, got {second_pixel:?}"
    );

    thread.shutdown().await.expect("display thread should stop");
}

#[tokio::test]
async fn automatic_display_output_refreshes_static_hold_frames_while_sleeping() {
    let _guard = display_output_test_guard().await;
    let event_bus = Arc::new(HypercolorBus::new());
    let device_registry = DeviceRegistry::new();
    let logical_devices = Arc::new(RwLock::new(HashMap::<String, LogicalDevice>::new()));
    let display_writes = Arc::new(Mutex::new(Vec::new()));
    let device_id = DeviceId::new();
    let logical_id = insert_default_logical_device(&logical_devices, device_id).await;
    let (power_tx, power_state) = watch::channel(OutputPowerState::default());

    let placement = placement_with_zones(vec![display_zone(
        logical_id.as_str(),
        NormalizedPosition::new(0.5, 0.5),
        NormalizedPosition::new(1.0, 1.0),
    )]);

    let mut backend_manager = BackendManager::new();
    backend_manager.register_backend(Arc::new(RecordingDisplayBackend::new(
        device_id,
        Arc::clone(&display_writes),
    )));
    backend_manager
        .connect_device("usb", device_id, "corsair:test-display")
        .await
        .expect("backend should connect");

    let tracked_id = device_registry
        .add(display_device_info(device_id, true, 320, 200, false))
        .await;
    assert_eq!(tracked_id, device_id);
    assert!(
        device_registry
            .set_state(&device_id, DeviceState::Active)
            .await
    );

    let mut thread = DisplayOutputThread::spawn(DisplayOutputState {
        backend_manager: Arc::new(Mutex::new(backend_manager)),
        device_registry: device_registry.clone(),
        logical_devices: Arc::clone(&logical_devices),
        event_bus: Arc::clone(&event_bus),
        power_state,
        static_hold_refresh_interval: TEST_STATIC_HOLD_REFRESH_INTERVAL,
        face_fps_cap: 30,
        display_frames: Arc::new(RwLock::new(DisplayFrameRuntime::new())),
    });

    wait_for_screen_backdrop_route(event_bus.as_ref(), device_id).await;

    let black = solid_canvas(Rgba::BLACK);
    publish_screen_backdrop(
        &event_bus,
        &placement,
        device_id,
        CanvasFrame::from_canvas(&black, 1, 16),
    );
    let _ = wait_for_display_write_count(&display_writes, 1).await;

    power_tx.send_replace(OutputPowerState {
        session_sleeping: true,
        off_output_behavior: OffOutputBehavior::Static,
        ..OutputPowerState::default()
    });

    let writes = wait_for_display_write_count(&display_writes, 2).await;
    assert_eq!(
        writes.len(),
        2,
        "expected static hold refresh to re-send the last LCD frame while sleeping"
    );

    thread.shutdown().await.expect("display thread should stop");
}
