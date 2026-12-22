//! Wayland screen capture source powered by XDG Desktop Portal + PipeWire.
//!
//! This source keeps the portal session and PipeWire stream on a dedicated
//! worker thread that publishes every committed exact branch into the
//! publication hub, while capture demand is toggled at runtime by the
//! daemon depending on the active effect.

#[cfg(feature = "screen-gpu-import")]
mod gpu;
#[cfg(feature = "screen-gpu-import")]
mod reduction;

use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::num::NonZeroU32;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};
#[cfg(feature = "screen-gpu-import")]
use hypercolor_linux_gpu_interop::dmabuf::DmaBufError;
pub use hypercolor_pipewire_interop::PackedVideoFormat;
use hypercolor_pipewire_interop::{
    BufferFault, CallbackAction, CaptureFormatRequest, D4Transform, DequeueOutcome, FormatEvent,
    FormatFault, FormatOffer, LoopReceiver, LoopSender, MetaFault, NegotiatedVideoFormat,
    PixelCrop, PortalRemote, PortalRequest, PortalSession, PortalStreamDescriptor, ProcessBuffer,
    SpaBufferView, StateChange, StreamControl, StreamEventHandler, StreamState, connect_stream,
    loop_channel, open_portal_session,
};
use hypercolor_types::source_status::SourceDiagnosticsEnvelope;
use serde_json::{Map, Value, json};
use tracing::{debug, info, warn};

use crate::input::screen::{
    CaptureBackendId, CaptureCadence, CaptureColorimetry, CaptureConfig, CaptureCursor,
    CaptureDamage, CaptureEpoch, CaptureFrame, CaptureFrameError, CaptureFrameMetadata,
    CaptureGeometry, CapturePacer, CapturePixelFormat, CapturePlanePool, CaptureRotation,
    CaptureSourceId, CaptureStorage, CpuCaptureStorage, CpuExactReductionWorkPlan, ExactBoxList,
    ExactBoxNode, PhysicalOrigin, PixelExtent, PixelRect, PooledCapturePlane,
    PreparedCpuPublicationFanout, PreparedCpuPublicationFanoutCandidate, RawCaptureSurface,
    RegisteredScreenBranchDemand, ResolvedScreenBranchDemand, ResolvedScreenSource,
    ResolvedScreenSourceConfig, ScreenAdmissionCapacity, ScreenBackendResourceIdentity,
    ScreenByteAdmissionCoordinator, ScreenByteLease, ScreenCaptureDemand,
    ScreenColorTransformCapabilities, ScreenCommittedState, ScreenComputeCapacityPolicy,
    ScreenPreparedWorkerToken, ScreenProcessingProfile, ScreenPublicationHealth,
    ScreenPublicationHub, ScreenRequiredResourceMinimum, ScreenResourceApi, ScreenResourceKind,
    ScreenResourceLifetime, ScreenSourceReflection, ScreenSourceSelector, ScreenWorkerBinding,
    ScreenWorkerExactLedgerBuilder, ScreenWorkerPreparation, ScreenWorkerPreparationTicket,
    ScreenWorkerRetirement, SourceScale,
};
use crate::input::traits::{
    CapabilityActionDisposition, CapabilityActionIdentity, InputData, ManagedSource, ScreenSource,
    ScreenSourcePickerAction, ScreenSourceRole, SourceRoleBinding,
};
use crate::input::{
    SourceIssue, SourceKind, SourceSessionSlot, SourceSessionWriter, SourceStatusHandle,
    SourceStatusReporter,
};
use hypercolor_worker_retention::{retain_worker, spawn_worker};

use super::adapter::{
    CaptureActivity, CaptureBackend, CaptureBackendHandles, CaptureCommandEndpoint,
    CaptureCommandSender, CaptureExactCommand, CaptureExactCommandRejected,
    CaptureExactPublicationShared, CaptureExactRuntimeOwner, CaptureExactState,
    CaptureOwnedSourceRecord, CapturePublicationFence, CapturePublicationSource,
    CaptureRetirementCause, CaptureSession, CaptureSessionAuthority, CaptureSessionDeadline,
    CaptureSessionExit, CaptureSessionReadiness, CaptureSessionTransaction, CaptureSettingsAdopter,
    CaptureSettingsAdoption, CaptureSourceShell, CaptureSuccessorPolicy, CaptureWorkerCommand,
    CpuExecutorSlot, ReservedCaptureSessionAuthority, ScreenCaptureAdapterAssembly,
    VersionedCaptureSettings, begin_capture_settings_adoption, bind_current_capture_exact_runtime,
    execute_capture_exact_command, finish_removed_capture_exact_source,
    preflight_capture_exact_scope_bytes,
};

const WORKER_READY_TIMEOUT: Duration = Duration::from_secs(1);
const WORKER_STOP_TIMEOUT: Duration = Duration::from_secs(1);
const FORMAT_ADOPTION_TIMEOUT: Duration = Duration::from_secs(5);
const WORKER_POLL_INTERVAL: Duration = Duration::from_millis(25);
const CAPTURE_DIAGNOSTICS_INTERVAL: Duration = Duration::from_secs(1);
const RECONNECT_DELAY: Duration = Duration::from_millis(250);

/// Borrowed, negotiated SPA chunk presented to the synchronous copy seam.
#[derive(Clone, Copy, Debug)]
pub struct SpaChunkView<'a> {
    data: &'a [u8],
    offset: usize,
    size: usize,
    stride: i32,
    width: u32,
    height: u32,
    format: PackedVideoFormat,
    crop: Option<PixelRect>,
    transform: CaptureRotation,
}

impl<'a> SpaChunkView<'a> {
    /// Construct one negotiated chunk view. [`decode_chunk`] validates every bound.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub const fn new(
        data: &'a [u8],
        offset: usize,
        size: usize,
        stride: i32,
        width: u32,
        height: u32,
        format: PackedVideoFormat,
        crop: Option<PixelRect>,
        transform: CaptureRotation,
    ) -> Self {
        Self {
            data,
            offset,
            size,
            stride,
            width,
            height,
            format,
            crop,
            transform,
        }
    }
}

/// Precise reason a callback chunk was rejected without touching published data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkDropReason {
    /// PipeWire had no buffer ready when the process callback fired.
    MissingBuffer,
    /// The dequeued PipeWire buffer did not contain a pixel plane.
    MissingPlane,
    /// The dequeued wrapper did not retain its native buffer.
    MissingNativeBuffer,
    /// The first pixel plane did not retain a chunk descriptor.
    MissingChunk,
    /// A pixel buffer arrived before a supported format was negotiated.
    MissingFormat,
    /// The first PipeWire pixel plane was not mapped into this process.
    UnmappedPlane,
    /// The negotiated dimensions are empty or overflow addressable storage.
    InvalidExtent,
    /// The SPA chunk offset or size escapes the mapped plane.
    InvalidChunkBounds,
    /// Native buffer counts or pointers could not form bounded views.
    InvalidBufferLayout,
    /// A DMA-BUF plane did not have a stable kernel allocation identity.
    InvalidDmaBuf,
    /// The signed stride cannot contain one negotiated row.
    InvalidStride,
    /// The chunk ends before the final row is complete.
    TruncatedChunk,
    /// The SPA crop escapes the negotiated native extent.
    InvalidCrop,
    /// The SPA transform metadata carried an invalid value.
    InvalidTransform,
    /// Core policy panicked inside the guarded native visitor.
    VisitorPanicked,
    /// Both preallocated buffers are still owned by analysis or publication.
    BufferUnavailable,
    /// The negotiated frame exceeds the capacity prepared outside the callback.
    BufferTooSmall,
    /// The producer did not finish writing the DMA-BUF in time.
    ProducerTimeout,
}

impl ChunkDropReason {
    const ALL: [Self; 18] = [
        Self::MissingBuffer,
        Self::MissingPlane,
        Self::MissingNativeBuffer,
        Self::MissingChunk,
        Self::MissingFormat,
        Self::UnmappedPlane,
        Self::InvalidExtent,
        Self::InvalidChunkBounds,
        Self::InvalidBufferLayout,
        Self::InvalidDmaBuf,
        Self::InvalidStride,
        Self::TruncatedChunk,
        Self::InvalidCrop,
        Self::InvalidTransform,
        Self::VisitorPanicked,
        Self::BufferUnavailable,
        Self::BufferTooSmall,
        Self::ProducerTimeout,
    ];
    const COUNT: usize = Self::ALL.len();

    const fn index(self) -> usize {
        self as usize
    }

    const fn name(self) -> &'static str {
        match self {
            Self::MissingBuffer => "missing_buffer",
            Self::MissingPlane => "missing_plane",
            Self::MissingNativeBuffer => "missing_native_buffer",
            Self::MissingChunk => "missing_chunk",
            Self::MissingFormat => "missing_format",
            Self::UnmappedPlane => "unmapped_plane",
            Self::InvalidExtent => "invalid_extent",
            Self::InvalidChunkBounds => "invalid_chunk_bounds",
            Self::InvalidBufferLayout => "invalid_buffer_layout",
            Self::InvalidDmaBuf => "invalid_dma_buf",
            Self::InvalidStride => "invalid_stride",
            Self::TruncatedChunk => "truncated_chunk",
            Self::InvalidCrop => "invalid_crop",
            Self::InvalidTransform => "invalid_transform",
            Self::VisitorPanicked => "visitor_panicked",
            Self::BufferUnavailable => "buffer_unavailable",
            Self::BufferTooSmall => "buffer_too_small",
            Self::ProducerTimeout => "producer_timeout",
        }
    }
}

/// Allocation-free result counters returned by [`decode_chunk`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CopyStats {
    bytes_copied: usize,
    rows_copied: u32,
    drop_reason: Option<ChunkDropReason>,
}

impl CopyStats {
    /// Number of source bytes copied into tightly packed storage.
    #[must_use]
    pub const fn bytes_copied(self) -> usize {
        self.bytes_copied
    }

    /// Number of complete rows copied.
    #[must_use]
    pub const fn rows_copied(self) -> u32 {
        self.rows_copied
    }

    /// Rejection reason, or `None` when the copy completed.
    #[must_use]
    pub const fn drop_reason(self) -> Option<ChunkDropReason> {
        self.drop_reason
    }

    const fn dropped(reason: ChunkDropReason) -> Self {
        Self {
            bytes_copied: 0,
            rows_copied: 0,
            drop_reason: Some(reason),
        }
    }
}

#[derive(Debug)]
struct DoubleBufferInner {
    available: Mutex<Vec<Vec<u8>>>,
    capacity: usize,
    _admission: Option<ScreenByteLease>,
}

/// Fixed two-plane pool used by the PipeWire process callback.
pub struct DoubleBuffer {
    inner: Arc<DoubleBufferInner>,
    completed: Option<DecodedChunk>,
}

impl DoubleBuffer {
    /// Preallocate both callback planes to the negotiated maximum byte size.
    ///
    /// # Errors
    ///
    /// Returns a typed allocation failure when either callback plane cannot
    /// reserve `capacity` bytes.
    pub fn try_with_capacity(capacity: usize) -> Result<Self, CaptureFrameError> {
        Self::try_with_capacity_and_lease(capacity, None)
    }

    fn try_with_capacity_and_admission(
        capacity: usize,
        admission_coordinator: &ScreenByteAdmissionCoordinator,
    ) -> Result<Self, CaptureFrameError> {
        let bytes = u64::try_from(capacity)
            .ok()
            .and_then(|capacity| capacity.checked_mul(2))
            .ok_or(CaptureFrameError::StorageSizeOverflow)?;
        let reservation =
            admission_coordinator
                .try_acquire(bytes)
                .map_err(|error| match error {
                    crate::input::screen::ScreenByteAdmissionError::CapacityExceeded {
                        requested_bytes,
                        available_bytes,
                    } => CaptureFrameError::PlaneCapacityExceeded {
                        requested_bytes,
                        available_bytes,
                    },
                    crate::input::screen::ScreenByteAdmissionError::CapacityShrinkRejected {
                        ..
                    }
                    | crate::input::screen::ScreenByteAdmissionError::RevisionExhausted => {
                        CaptureFrameError::PlaneAllocationFailed { byte_len: capacity }
                    }
                })?;
        Self::try_with_capacity_and_lease(capacity, Some(reservation.freeze()))
    }

    fn try_with_capacity_and_lease(
        capacity: usize,
        admission: Option<ScreenByteLease>,
    ) -> Result<Self, CaptureFrameError> {
        let mut available = Vec::new();
        available
            .try_reserve_exact(2)
            .map_err(|_| CaptureFrameError::PlaneAllocationFailed { byte_len: capacity })?;
        for _ in 0..2 {
            let mut plane = Vec::new();
            plane
                .try_reserve_exact(capacity)
                .map_err(|_| CaptureFrameError::PlaneAllocationFailed { byte_len: capacity })?;
            plane.resize(capacity, 0);
            available.push(plane);
        }
        Ok(Self {
            inner: Arc::new(DoubleBufferInner {
                available: Mutex::new(available),
                capacity,
                _admission: admission,
            }),
            completed: None,
        })
    }

    /// Bytes copied by the most recent successful decode.
    #[must_use]
    pub fn latest_bytes(&self) -> Option<&[u8]> {
        self.completed.as_ref().map(DecodedChunk::bytes)
    }

    /// Negotiated extent attached to the most recent successful decode.
    #[must_use]
    pub fn latest_extent(&self) -> Option<(u32, u32)> {
        self.completed
            .as_ref()
            .map(|chunk| (chunk.width, chunk.height))
    }

    /// Crop metadata retained without applying it in the callback.
    #[must_use]
    pub fn latest_crop(&self) -> Option<PixelRect> {
        self.completed.as_ref().and_then(|chunk| chunk.crop)
    }

    /// Transform metadata retained without applying it in the callback.
    #[must_use]
    pub fn latest_transform(&self) -> Option<CaptureRotation> {
        self.completed.as_ref().map(|chunk| chunk.transform)
    }

    /// Negotiated pixel encoding attached to the most recent successful decode.
    #[must_use]
    pub fn latest_format(&self) -> Option<PackedVideoFormat> {
        self.completed.as_ref().map(|chunk| chunk.format)
    }

    fn capacity(&self) -> usize {
        self.inner.capacity
    }

    fn acquire(&self) -> Option<Vec<u8>> {
        self.inner
            .available
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop()
    }

    fn take_completed(&mut self) -> Option<DecodedChunk> {
        self.completed.take()
    }
}

#[derive(Debug)]
struct DoubleBufferedPlane {
    buffer: Option<Vec<u8>>,
    pool: Arc<DoubleBufferInner>,
}

impl AsRef<[u8]> for DoubleBufferedPlane {
    fn as_ref(&self) -> &[u8] {
        self.buffer
            .as_deref()
            .expect("double-buffered plane owns its storage")
    }
}

impl Drop for DoubleBufferedPlane {
    fn drop(&mut self) {
        let Some(buffer) = self.buffer.take() else {
            return;
        };
        self.pool
            .available
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(buffer);
    }
}

#[derive(Debug)]
struct DecodedChunk {
    plane: DoubleBufferedPlane,
    byte_len: usize,
    width: u32,
    height: u32,
    format: PackedVideoFormat,
    crop: Option<PixelRect>,
    transform: CaptureRotation,
    captured_at: Instant,
}

impl DecodedChunk {
    fn bytes(&self) -> &[u8] {
        &self.plane.as_ref()[..self.byte_len]
    }
}

enum CallbackFrame {
    Shared(DecodedChunk),
    #[cfg(feature = "screen-gpu-import")]
    Texture(gpu::CopiedFrame),
}

enum CopyError {
    Drop(ChunkDropReason),
    #[cfg(feature = "screen-gpu-import")]
    Import(DmaBufError),
}

impl From<ChunkDropReason> for CopyError {
    fn from(reason: ChunkDropReason) -> Self {
        Self::Drop(reason)
    }
}

impl From<DecodedChunk> for CallbackFrame {
    fn from(frame: DecodedChunk) -> Self {
        Self::Shared(frame)
    }
}

fn crop_fits(crop: PixelRect, width: u32, height: u32) -> bool {
    crop.x()
        .checked_add(crop.extent().width())
        .is_some_and(|right| right <= width)
        && crop
            .y()
            .checked_add(crop.extent().height())
            .is_some_and(|bottom| bottom <= height)
}

/// Validate and copy one SPA chunk without allocating or performing analysis.
pub fn decode_chunk(view: &SpaChunkView<'_>, buffers: &mut DoubleBuffer) -> CopyStats {
    let Some(width) = usize::try_from(view.width).ok().filter(|width| *width > 0) else {
        return CopyStats::dropped(ChunkDropReason::InvalidExtent);
    };
    let Some(height) = usize::try_from(view.height)
        .ok()
        .filter(|height| *height > 0)
    else {
        return CopyStats::dropped(ChunkDropReason::InvalidExtent);
    };
    let Some(row_bytes) = width.checked_mul(view.format.bytes_per_pixel()) else {
        return CopyStats::dropped(ChunkDropReason::InvalidExtent);
    };
    let Some(total_bytes) = row_bytes.checked_mul(height) else {
        return CopyStats::dropped(ChunkDropReason::InvalidExtent);
    };
    let Some(chunk_end) = view.offset.checked_add(view.size) else {
        return CopyStats::dropped(ChunkDropReason::InvalidChunkBounds);
    };
    if view.size == 0 || chunk_end > view.data.len() {
        return CopyStats::dropped(ChunkDropReason::InvalidChunkBounds);
    }

    let stride = if view.stride == 0 {
        row_bytes
    } else {
        let Some(stride) = view
            .stride
            .checked_abs()
            .and_then(|value| usize::try_from(value).ok())
        else {
            return CopyStats::dropped(ChunkDropReason::InvalidStride);
        };
        stride
    };
    if stride < row_bytes {
        return CopyStats::dropped(ChunkDropReason::InvalidStride);
    }
    let Some(required) = stride
        .checked_mul(height.saturating_sub(1))
        .and_then(|span| span.checked_add(row_bytes))
    else {
        return CopyStats::dropped(ChunkDropReason::InvalidExtent);
    };
    if required > view.size {
        return CopyStats::dropped(ChunkDropReason::TruncatedChunk);
    }
    if view
        .crop
        .is_some_and(|crop| !crop_fits(crop, view.width, view.height))
    {
        return CopyStats::dropped(ChunkDropReason::InvalidCrop);
    }
    if total_bytes > buffers.inner.capacity {
        return CopyStats::dropped(ChunkDropReason::BufferTooSmall);
    }
    let Some(mut output) = buffers.acquire() else {
        return CopyStats::dropped(ChunkDropReason::BufferUnavailable);
    };
    let chunk = &view.data[view.offset..chunk_end];
    if view.stride >= 0 && stride == row_bytes {
        output[..total_bytes].copy_from_slice(&chunk[..total_bytes]);
    } else {
        for row in 0..height {
            let source_row = if view.stride < 0 {
                height - 1 - row
            } else {
                row
            };
            let source_start = source_row * stride;
            let destination_start = row * row_bytes;
            output[destination_start..destination_start + row_bytes]
                .copy_from_slice(&chunk[source_start..source_start + row_bytes]);
        }
    }
    buffers.completed = Some(DecodedChunk {
        plane: DoubleBufferedPlane {
            buffer: Some(output),
            pool: Arc::clone(&buffers.inner),
        },
        byte_len: total_bytes,
        width: view.width,
        height: view.height,
        format: view.format,
        crop: view.crop,
        transform: view.transform,
        captured_at: Instant::now(),
    });
    CopyStats {
        bytes_copied: total_bytes,
        rows_copied: view.height,
        drop_reason: None,
    }
}

/// Callback invoked when the portal hands back a new restore token (or the
/// token is cleared before a re-pick). The daemon persists it to config so
/// the picked source survives restarts without re-prompting.
/// Invoked under the session-epoch guard, which serializes token grants
/// and clears; persistence authorizes tokens by epoch alone.
pub type RestoreTokenSink = Arc<dyn Fn(Option<String>) + Send + Sync>;

/// Settings shared between the input source handle and the capture worker.
///
/// The config lives behind a mutex while the generation counter is atomic:
/// the worker polls the counter once per frame and only takes the lock when
/// a reconfiguration actually happened.
struct SharedSettings {
    values: Arc<VersionedCaptureSettings<CaptureConfig>>,
    admission_coordinator: ScreenByteAdmissionCoordinator,
    compute_capacity_policy: ScreenComputeCapacityPolicy,
    topology_generation: AtomicU64,
    topology: Mutex<Option<WaylandTopologyState>>,
    /// Serializes session transitions against publication and settings
    /// writes so "is this session still current" and the write it guards
    /// observe one consistent authority.
    session_guard: Mutex<()>,
    publication: Arc<Mutex<WaylandCaptureActivity>>,
    exact: Arc<WaylandExactPublicationShared>,
}

struct WaylandSessionCommitGuard<'a> {
    settings: &'a SharedSettings,
    session_guard: std::sync::MutexGuard<'a, ()>,
    publication: std::sync::MutexGuard<'a, WaylandCaptureActivity>,
}

impl WaylandSessionCommitGuard<'_> {
    fn commit(mut self, reservation: ReservedCaptureSessionAuthority) {
        let displaced = self
            .publication
            .replace_fence(WaylandPublicationFence(None));
        let displaced_exact = self
            .settings
            .exact
            .activate_reserved_authority(reservation)
            .expect("reserved Wayland capture authority remains current");
        drop(self.publication);
        drop(self.session_guard);
        drop((displaced, displaced_exact));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WaylandPublicationSource {
    epoch: CaptureEpoch,
    config: ResolvedScreenSourceConfig,
}

impl WaylandPublicationSource {
    fn matches_selector(&self, selector: &ScreenSourceSelector) -> bool {
        match selector {
            ScreenSourceSelector::Configured | ScreenSourceSelector::Primary => true,
            ScreenSourceSelector::Exact(source_id) => source_id == &self.epoch.source_id,
        }
    }

    fn resolved(&self, selector: ScreenSourceSelector) -> ResolvedScreenSource {
        ResolvedScreenSource::new(selector, self.epoch.clone(), self.config.clone())
    }
}

impl CapturePublicationSource for WaylandPublicationSource {
    fn source_id(&self) -> &CaptureSourceId {
        &self.epoch.source_id
    }
}

type WaylandOwnedSource = CaptureOwnedSourceRecord;

#[derive(Default)]
struct WaylandExactPublicationShared {
    common: CaptureExactPublicationShared<WaylandPublicationSource, WaylandOwnedSource>,
    cpu_executor: CpuExecutorSlot,
}

impl Deref for WaylandExactPublicationShared {
    type Target = CaptureExactPublicationShared<WaylandPublicationSource, WaylandOwnedSource>;

    fn deref(&self) -> &Self::Target {
        &self.common
    }
}

impl WaylandExactPublicationShared {
    #[cfg(test)]
    fn register_test_owned_source(&self, source: Box<ExactBoxNode<WaylandOwnedSource>>) -> bool {
        let authority = self
            .current_authority()
            .expect("test owned sources register under a committed authority");
        self.register_owned_source_if_current(authority, source)
    }
}

struct CaptureRuntimeSettings {
    config: CaptureConfig,
    demand: ScreenCaptureDemand,
}

struct PreparedPipeWireFormat {
    offer: FormatOffer,
    request: PipeWireFormatRequest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PipeWireFormatRequest {
    extent: PixelExtent,
    target_fps: u32,
}

impl PipeWireFormatRequest {
    const fn new(extent: PixelExtent, config: &CaptureConfig) -> Self {
        Self {
            extent,
            target_fps: config.target_fps,
        }
    }

    fn offer(self) -> Result<FormatOffer, hypercolor_pipewire_interop::FormatOfferError> {
        FormatOffer::new(CaptureFormatRequest {
            width: self.extent.width(),
            height: self.extent.height(),
            target_fps: self.target_fps,
        })
    }

    fn matches(self, negotiated: NegotiatedVideoFormat) -> bool {
        // The transport tick rate is advisory: compositors negotiate 0/1
        // (variable) or their own display rate, and CapturePacer governs the
        // capture cadence regardless. Extent stays exact.
        let rate = negotiated.framerate;
        negotiated.width == self.extent.width()
            && negotiated.height == self.extent.height()
            && rate.denominator != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PipeWireFormatAcknowledgment {
    Pending,
    Current,
    Resized,
    Restored,
    Restoring,
    CancelledCurrent,
    Cancelled,
    Rejected,
}

struct PendingPipeWireAdoption {
    id: u64,
    request: PipeWireFormatRequest,
    offer: FormatOffer,
    analysis: CaptureSettingsAdopter<bool>,
    done: mpsc::SyncSender<Result<(), String>>,
    authority: Arc<AdoptionAuthority>,
}

struct RestoringPipeWireAdoption {
    pending: PendingPipeWireAdoption,
    failure: String,
}

struct PipeWireFormatState {
    current: PipeWireFormatRequest,
    current_offer: FormatOffer,
    current_acknowledged: bool,
    pending: Option<PendingPipeWireAdoption>,
    restoring: Option<RestoringPipeWireAdoption>,
}

impl PipeWireFormatState {
    fn acknowledge(&mut self, negotiated: NegotiatedVideoFormat) -> PipeWireFormatAcknowledgment {
        if self.restoring.is_some() {
            return if self.current.matches(negotiated) {
                PipeWireFormatAcknowledgment::Restored
            } else {
                PipeWireFormatAcknowledgment::Restoring
            };
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.authority.is_cancelled())
        {
            return if self.current.matches(negotiated) {
                PipeWireFormatAcknowledgment::CancelledCurrent
            } else {
                PipeWireFormatAcknowledgment::Cancelled
            };
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.request.matches(negotiated))
        {
            PipeWireFormatAcknowledgment::Pending
        } else if self.current.matches(negotiated) {
            PipeWireFormatAcknowledgment::Current
        } else if self.can_begin_adoption()
            && negotiated.framerate.denominator != 0
            && let Ok(extent) = PixelExtent::new(negotiated.width, negotiated.height)
        {
            let request = PipeWireFormatRequest {
                extent,
                ..self.current
            };
            let Ok(offer) = request.offer() else {
                return PipeWireFormatAcknowledgment::Rejected;
            };
            // The producer replaced its buffer pool on the live grant. A
            // shared-memory retry must use the new size even if import fails.
            self.current = request;
            self.current_offer = offer;
            PipeWireFormatAcknowledgment::Resized
        } else {
            PipeWireFormatAcknowledgment::Rejected
        }
    }

    fn cancel(&mut self, adoption_id: u64) -> Option<PendingPipeWireAdoption> {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.id == adoption_id)
        {
            self.pending.take()
        } else {
            None
        }
    }

    fn begin_restoring(
        &mut self,
        pending: PendingPipeWireAdoption,
        failure: String,
    ) -> FormatOffer {
        self.restoring = Some(RestoringPipeWireAdoption { pending, failure });
        self.current_offer
    }

    fn restoring_id(&self) -> Option<u64> {
        self.restoring
            .as_ref()
            .map(|restoring| restoring.pending.id)
    }

    fn can_begin_adoption(&self) -> bool {
        self.current_acknowledged && self.pending.is_none() && self.restoring.is_none()
    }

    fn prepare_cadence(
        &self,
        config: &CaptureConfig,
    ) -> Result<Option<PreparedPipeWireFormat>, String> {
        if self.current.target_fps == config.target_fps {
            return Ok(None);
        }
        if !self.current_acknowledged {
            return Err("PipeWire has not acknowledged the initial exact format".to_owned());
        }
        if !self.can_begin_adoption() {
            return Err("PipeWire already has an unsettled format adoption".to_owned());
        }
        // A resize can precede its first published frame. Only the stream
        // knows the native dimensions to use for the new cadence.
        let request = PipeWireFormatRequest::new(self.current.extent, config);
        Ok(Some(PreparedPipeWireFormat {
            offer: request.offer().map_err(|error| error.to_string())?,
            request,
        }))
    }

    fn settle_restoration(&mut self) -> Option<RestoringPipeWireAdoption> {
        let restoring = self.restoring.take()?;
        self.current_acknowledged = true;
        Some(restoring)
    }
}

struct PreparedAnalysisSettings {
    config: CaptureConfig,
    cadence: CaptureCadence,
    demand: ScreenCaptureDemand,
}

const ADOPTION_OPEN: u8 = 0;
const ADOPTION_COMMITTING: u8 = 1;
const ADOPTION_CANCELLED: u8 = 2;
const ADOPTION_COMMITTED: u8 = 3;
const ADOPTION_ANALYSIS_APPLIED: u8 = 4;

#[derive(Default)]
struct AdoptionAuthority {
    phase: AtomicU8,
    transition: Mutex<()>,
    settled: Condvar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdoptionSettlement {
    Cancelled,
    Committed,
}

impl AdoptionAuthority {
    fn claim_commit(&self) -> bool {
        let _transition = self
            .transition
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.phase
            .compare_exchange(
                ADOPTION_OPEN,
                ADOPTION_COMMITTING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    fn cancel(&self) -> bool {
        let _transition = self
            .transition
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let cancelled = self
            .phase
            .compare_exchange(
                ADOPTION_OPEN,
                ADOPTION_CANCELLED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok();
        if cancelled {
            self.settled.notify_all();
        }
        cancelled
    }

    fn prepare_if_open<R>(&self, prepare: impl FnOnce() -> R) -> Option<R> {
        let _transition = self
            .transition
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (self.phase.load(Ordering::Acquire) == ADOPTION_OPEN).then(prepare)
    }

    fn is_cancelled(&self) -> bool {
        self.phase.load(Ordering::Acquire) == ADOPTION_CANCELLED
    }

    fn complete_commit(&self) {
        let _transition = self
            .transition
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let phase = self.phase.load(Ordering::Acquire);
        let result = if matches!(phase, ADOPTION_COMMITTING | ADOPTION_ANALYSIS_APPLIED) {
            self.phase.compare_exchange(
                phase,
                ADOPTION_COMMITTED,
                Ordering::Release,
                Ordering::Acquire,
            )
        } else {
            Err(phase)
        };
        debug_assert!(
            result.is_ok(),
            "only the commit winner can complete adoption"
        );
        if result.is_ok() {
            self.settled.notify_all();
        }
    }

    fn complete_analysis(&self) {
        let _transition = self
            .transition
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let result = self.phase.compare_exchange(
            ADOPTION_COMMITTING,
            ADOPTION_ANALYSIS_APPLIED,
            Ordering::Release,
            Ordering::Acquire,
        );
        debug_assert!(
            result.is_ok(),
            "only the commit winner can complete analysis adoption"
        );
        if result.is_ok() {
            self.settled.notify_all();
        }
    }

    #[cfg(test)]
    fn committed(&self) -> bool {
        self.phase.load(Ordering::Acquire) == ADOPTION_COMMITTED
    }

    fn is_committing(&self) -> bool {
        matches!(
            self.phase.load(Ordering::Acquire),
            ADOPTION_COMMITTING | ADOPTION_ANALYSIS_APPLIED
        )
    }

    fn cancel_or_wait_for_commit(&self) -> AdoptionSettlement {
        let mut transition = self
            .transition
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            match self.phase.load(Ordering::Acquire) {
                ADOPTION_OPEN => {
                    self.phase.store(ADOPTION_CANCELLED, Ordering::Release);
                    self.settled.notify_all();
                    return AdoptionSettlement::Cancelled;
                }
                ADOPTION_CANCELLED => return AdoptionSettlement::Cancelled,
                ADOPTION_COMMITTED => return AdoptionSettlement::Committed,
                ADOPTION_COMMITTING | ADOPTION_ANALYSIS_APPLIED => {
                    transition = self
                        .settled
                        .wait(transition)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                phase => unreachable!("invalid adoption authority phase {phase}"),
            }
        }
    }

    fn cancel_or_wait_for_analysis(&self) -> AdoptionSettlement {
        let mut transition = self
            .transition
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            match self.phase.load(Ordering::Acquire) {
                ADOPTION_OPEN => {
                    self.phase.store(ADOPTION_CANCELLED, Ordering::Release);
                    self.settled.notify_all();
                    return AdoptionSettlement::Cancelled;
                }
                ADOPTION_CANCELLED => return AdoptionSettlement::Cancelled,
                ADOPTION_ANALYSIS_APPLIED | ADOPTION_COMMITTED => {
                    return AdoptionSettlement::Committed;
                }
                ADOPTION_COMMITTING => {
                    transition = self
                        .settled
                        .wait(transition)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                phase => unreachable!("invalid adoption authority phase {phase}"),
            }
        }
    }
}

#[cfg(test)]
fn commit_if_authorized(
    authority: &AdoptionAuthority,
    finalize: bool,
    commit: impl FnOnce(),
) -> bool {
    if !authority.claim_commit() {
        return false;
    }
    commit();
    if finalize {
        authority.complete_commit();
    } else {
        authority.complete_analysis();
    }
    true
}

fn commit_claimed(authority: &AdoptionAuthority, finalize: bool, commit: impl FnOnce()) -> bool {
    if !authority.is_committing() {
        return false;
    }
    commit();
    if finalize {
        authority.complete_commit();
    } else {
        authority.complete_analysis();
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdoptionWaitError {
    Disconnected,
    CancellationUnsettled(mpsc::RecvTimeoutError),
}

fn wait_for_adoption_result(
    done: &mpsc::Receiver<Result<(), String>>,
    adoption_timeout: Duration,
    cancellation_timeout: Duration,
    authority: &AdoptionAuthority,
    cancel: impl FnOnce(),
) -> Result<Result<(), String>, AdoptionWaitError> {
    match done.recv_timeout(adoption_timeout) {
        Ok(result) => match authority.cancel_or_wait_for_commit() {
            AdoptionSettlement::Committed => Ok(Ok(())),
            AdoptionSettlement::Cancelled => Ok(result.and_then(|()| {
                Err("Wayland capture reported adoption success without commit authority".to_owned())
            })),
        },
        Err(first_error) => match authority.cancel_or_wait_for_commit() {
            AdoptionSettlement::Committed => Ok(Ok(())),
            AdoptionSettlement::Cancelled => {
                cancel();
                if first_error == mpsc::RecvTimeoutError::Disconnected {
                    return Err(AdoptionWaitError::Disconnected);
                }
                done.recv_timeout(cancellation_timeout)
                    .map_err(AdoptionWaitError::CancellationUnsettled)
            }
        },
    }
}

const WORKER_DEMAND_INACTIVE: u64 = 0;
const WORKER_DEMAND_ACTIVE: u64 = 1;
const WORKER_DEMAND_PARKED: u64 = 2;
const WORKER_DEMAND_MODE_MASK: u64 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnavailablePark {
    Parked,
    Rearmed,
    Inactive,
}

fn worker_demand_mode(state: u64) -> u64 {
    state & WORKER_DEMAND_MODE_MASK
}

fn worker_demand_epoch(state: u64) -> u64 {
    state >> 2
}

fn initial_worker_demand(active: bool) -> u64 {
    u64::from(active)
}

fn request_active_worker_demand(state: &AtomicU64) -> bool {
    let mut current = state.load(Ordering::Acquire);
    loop {
        let next_epoch = worker_demand_epoch(current).wrapping_add(1);
        let next = (next_epoch << 2) | WORKER_DEMAND_ACTIVE;
        match state.compare_exchange(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return worker_demand_mode(current) == WORKER_DEMAND_PARKED,
            Err(observed) => current = observed,
        }
    }
}

fn set_worker_demand(state: &AtomicU64, active: bool) {
    if active {
        request_active_worker_demand(state);
        return;
    }
    let mut current = state.load(Ordering::Acquire);
    loop {
        let next_epoch = worker_demand_epoch(current).wrapping_add(1);
        let next = (next_epoch << 2) | WORKER_DEMAND_INACTIVE;
        match state.compare_exchange(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return,
            Err(observed) => current = observed,
        }
    }
}

fn worker_demanded(state: &AtomicU64) -> bool {
    worker_demand_mode(state.load(Ordering::Acquire)) == WORKER_DEMAND_ACTIVE
}

fn park_unavailable_worker(state: &AtomicU64, session_epoch: u64) -> UnavailablePark {
    let mut current = state.load(Ordering::Acquire);
    loop {
        match worker_demand_mode(current) {
            WORKER_DEMAND_INACTIVE => return UnavailablePark::Inactive,
            WORKER_DEMAND_PARKED => return UnavailablePark::Parked,
            WORKER_DEMAND_ACTIVE if worker_demand_epoch(current) != session_epoch => {
                return UnavailablePark::Rearmed;
            }
            WORKER_DEMAND_ACTIVE => {
                let parked = (current & !WORKER_DEMAND_MODE_MASK) | WORKER_DEMAND_PARKED;
                match state.compare_exchange(current, parked, Ordering::AcqRel, Ordering::Acquire) {
                    Ok(_) => return UnavailablePark::Parked,
                    Err(observed) => current = observed,
                }
            }
            mode => unreachable!("invalid worker demand mode {mode}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WaylandTopologySignature {
    source_id: CaptureSourceId,
    origin: PhysicalOrigin,
    logical_extent: Option<PixelExtent>,
    native_extent: Option<PixelExtent>,
    transform: CaptureRotation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ResolvedWaylandTopology {
    generation: u64,
    native_extent: PixelExtent,
}

#[derive(Debug)]
struct WaylandTopologyState {
    signature: WaylandTopologySignature,
    resolved: ResolvedWaylandTopology,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct WaylandPublicationFence(Option<CaptureEpoch>);

impl CapturePublicationFence<CaptureEpoch> for WaylandPublicationFence {
    fn admits(&self, epoch: &CaptureEpoch) -> bool {
        self.0.as_ref() == Some(epoch)
    }
}

type WaylandCaptureActivity = CaptureActivity<WaylandPublicationFence, CaptureEpoch>;

impl SharedSettings {
    fn demand(&self) -> ScreenCaptureDemand {
        self.values.demand()
    }

    fn config_snapshot(&self) -> CaptureConfig {
        self.values.lock_config().clone()
    }

    fn commit_runtime(&self, next: &PreparedAnalysisSettings) -> u64 {
        self.commit_values(&next.config, next.demand)
    }

    fn commit_values(&self, next_config: &CaptureConfig, demand: ScreenCaptureDemand) -> u64 {
        let mut values = self.values.lock();
        let granted_token = values.config_mut().restore_token.take();
        values.config_mut().clone_from(next_config);
        if values.config().restore_token.is_none() {
            values.config_mut().restore_token = granted_token;
        }
        *values.demand_mut() = demand;
        values.commit()
    }

    fn snapshot_for_session(
        &self,
        session_generation: u64,
        cancel: &AtomicBool,
    ) -> Option<CaptureRuntimeSettings> {
        let _session_guard = self
            .session_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cancel.load(Ordering::Acquire)
            || !self
                .exact
                .is_current_authority(CaptureSessionAuthority::new(session_generation))
        {
            return None;
        }
        let snapshot = self.values.snapshot();
        Some(CaptureRuntimeSettings {
            config: snapshot.config,
            demand: snapshot.demand,
        })
    }

    fn expected_epoch(&self) -> Option<CaptureEpoch> {
        let _session_guard = self
            .session_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .fence()
            .0
            .clone()
    }

    fn prepare_reserved_session_commit(
        &self,
        reservation: &ReservedCaptureSessionAuthority,
    ) -> Option<WaylandSessionCommitGuard<'_>> {
        let session_guard = self
            .session_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let publication = self
            .publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.exact
            .can_activate_reserved_authority(reservation)
            .then_some(WaylandSessionCommitGuard {
                settings: self,
                session_guard,
                publication,
            })
    }

    #[cfg(test)]
    fn begin_session(&self) -> u64 {
        let reservation = self
            .exact
            .reserve_authority()
            .expect("Wayland capture session generation exhausted");
        let session_generation = reservation.authority().generation();
        self.prepare_reserved_session_commit(&reservation)
            .expect("reserved Wayland capture session authority must advance")
            .commit(reservation);
        session_generation
    }

    fn begin_successor_session(
        &self,
        session_generation: u64,
        cancel: &AtomicBool,
        active_session_generation: &AtomicU64,
    ) -> Option<u64> {
        let session_guard = self
            .session_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut publication = self
            .publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        if !self
            .exact
            .is_current_authority(CaptureSessionAuthority::new(session_generation))
        {
            return None;
        }
        let reservation = self.exact.reserve_authority().ok()?;
        let successor_generation = reservation.authority().generation();
        let displaced = publication.replace_fence(WaylandPublicationFence(None));
        let displaced_exact = self
            .exact
            .activate_reserved_authority(reservation)
            .expect("reserved Wayland successor authority remains current");
        active_session_generation.store(successor_generation, Ordering::Release);
        drop(publication);
        drop(session_guard);
        drop((displaced, displaced_exact));
        Some(successor_generation)
    }

    fn cancel_worker_session(&self, cancel: &AtomicBool, active_session_generation: &AtomicU64) {
        let session_guard = self
            .session_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut publication = self
            .publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cancel.store(true, Ordering::SeqCst);
        let session_generation = active_session_generation.load(Ordering::Acquire);
        if !self
            .exact
            .is_current_authority(CaptureSessionAuthority::new(session_generation))
        {
            return;
        }
        let displaced = if publication
            .fence()
            .0
            .as_ref()
            .is_some_and(|epoch| epoch.session_generation == session_generation)
        {
            Some(publication.replace_fence(WaylandPublicationFence(None)))
        } else {
            None
        };
        let Some(retirement) = self
            .exact
            .retire_authority_if_current(CaptureSessionAuthority::new(session_generation))
            .expect("Wayland capture session generation exhausted during retirement")
        else {
            return;
        };
        let displaced_exact = retirement.into_displaced();
        drop(publication);
        drop(session_guard);
        drop((displaced, displaced_exact));
    }

    fn persist_restore_token_for_session(
        &self,
        session_generation: u64,
        cancel: &AtomicBool,
        restore_token: Option<String>,
        token_sink: Option<&RestoreTokenSink>,
    ) -> bool {
        let _session_guard = self
            .session_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cancel.load(Ordering::Acquire)
            || !self
                .exact
                .is_current_authority(CaptureSessionAuthority::new(session_generation))
        {
            return false;
        }
        self.values
            .lock_config()
            .restore_token
            .clone_from(&restore_token);
        if let Some(sink) = token_sink {
            sink(restore_token);
        }
        true
    }

    fn session_is_current(&self, session_generation: u64, cancel: &AtomicBool) -> bool {
        !cancel.load(Ordering::Acquire)
            && self
                .exact
                .is_current_authority(CaptureSessionAuthority::new(session_generation))
    }

    fn publish_status_for_session(
        &self,
        session_generation: u64,
        cancel: &AtomicBool,
        status: &SourceSessionWriter,
        publish: impl FnOnce(&SourceSessionWriter) -> bool,
    ) -> bool {
        let _session_guard = self
            .session_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cancel.load(Ordering::Acquire)
            || !self
                .exact
                .is_current_authority(CaptureSessionAuthority::new(session_generation))
        {
            return false;
        }
        publish(status)
    }

    fn activate_topology(
        &self,
        signature: &WaylandTopologySignature,
        native_extent: PixelExtent,
        session_generation: u64,
    ) -> Option<ResolvedWaylandTopology> {
        let session_guard = self
            .session_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut publication = self
            .publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !self
            .exact
            .is_current_authority(CaptureSessionAuthority::new(session_generation))
        {
            return None;
        }

        let mut topology = self
            .topology
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let resolved = match topology.as_ref() {
            Some(state) if state.signature == *signature => state.resolved,
            _ => {
                let resolved = ResolvedWaylandTopology {
                    generation: self
                        .topology_generation
                        .fetch_add(1, Ordering::AcqRel)
                        .wrapping_add(1),
                    native_extent,
                };
                *topology = Some(WaylandTopologyState {
                    signature: signature.clone(),
                    resolved,
                });
                resolved
            }
        };
        let epoch = CaptureEpoch {
            source_id: signature.source_id.clone(),
            topology_generation: resolved.generation,
            session_generation,
        };
        let displaced_fence =
            publication.replace_fence_if_changed(WaylandPublicationFence(Some(epoch.clone())));
        let displaced_activation = publication
            .activate(epoch)
            .expect("the active Wayland epoch matches its installed publication fence");
        drop(topology);
        drop(publication);
        drop(session_guard);
        drop((displaced_fence, displaced_activation));
        Some(resolved)
    }

    fn clear_expected_epoch(&self) {
        let session_guard = self
            .session_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let displaced = {
            self.publication
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .replace_fence(WaylandPublicationFence(None))
        };
        let displaced_source = self
            .exact
            .current_authority()
            .map(|authority| self.exact.replace_source_if_current(authority, None));
        drop(session_guard);
        drop((displaced, displaced_source));
    }

    fn invalidate_session(&self, session_generation: u64) -> bool {
        let session_guard = self
            .session_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut publication = self
            .publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if publication
            .fence()
            .0
            .as_ref()
            .is_none_or(|epoch| epoch.session_generation != session_generation)
        {
            return false;
        }
        let displaced = publication.replace_fence(WaylandPublicationFence(None));
        self.exact
            .replace_source_if_current(CaptureSessionAuthority::new(session_generation), None);
        drop(publication);
        drop(session_guard);
        drop(displaced);
        true
    }
}

/// Wayland-only live screen capture input source.
pub struct WaylandScreenCaptureInput {
    settings: Arc<SharedSettings>,
    shell: CaptureSourceShell<WaylandCaptureBackend>,
    token_sink: Option<RestoreTokenSink>,
    next_adoption_id: u64,
}

impl WaylandScreenCaptureInput {
    /// Create a new Wayland screen capture source.
    #[must_use]
    pub fn new(config: CaptureConfig) -> Self {
        let capacity = ScreenAdmissionCapacity::new(
            config.analysis_memory_bytes,
            config.analysis_memory_bytes,
        );
        Self::with_admission_and_compute_capacity(
            config,
            ScreenByteAdmissionCoordinator::new(capacity),
            ScreenComputeCapacityPolicy::UNBOUNDED,
        )
    }

    /// Create a Wayland source inside an existing process-wide screen byte fence.
    #[must_use]
    pub fn with_admission_coordinator(
        config: CaptureConfig,
        admission_coordinator: ScreenByteAdmissionCoordinator,
    ) -> Self {
        Self::with_admission_and_compute_capacity(
            config,
            admission_coordinator,
            ScreenComputeCapacityPolicy::UNBOUNDED,
        )
    }

    /// Create a source with caller-calibrated compatibility and exact CPU fences.
    #[must_use]
    pub fn with_compute_capacity_policy(
        config: CaptureConfig,
        compute_capacity_policy: ScreenComputeCapacityPolicy,
    ) -> Self {
        let capacity = ScreenAdmissionCapacity::new(
            config.analysis_memory_bytes,
            config.analysis_memory_bytes,
        );
        Self::with_admission_and_compute_capacity(
            config,
            ScreenByteAdmissionCoordinator::new(capacity),
            compute_capacity_policy,
        )
    }

    /// Create a source with shared memory and caller-calibrated CPU fences.
    #[must_use]
    pub fn with_admission_and_compute_capacity(
        config: CaptureConfig,
        admission_coordinator: ScreenByteAdmissionCoordinator,
        compute_capacity_policy: ScreenComputeCapacityPolicy,
    ) -> Self {
        let exact = Arc::new(WaylandExactPublicationShared::default());
        let assembly =
            ScreenCaptureAdapterAssembly::<WaylandCaptureBackend>::new(exact, config.clone());
        let handles = assembly.handles();
        let publication = handles.activity_handle();
        let exact = handles.exact_state_handle();
        let settings = Arc::new(SharedSettings {
            values: assembly.handles().settings_handle(),
            admission_coordinator,
            compute_capacity_policy,
            topology_generation: AtomicU64::new(0),
            topology: Mutex::new(None),
            session_guard: Mutex::new(()),
            publication: Arc::clone(&publication),
            exact,
        });
        let status_session = SourceSessionSlot::new();
        let adapter = assembly.finish(WaylandCaptureBackend {
            settings: Arc::clone(&settings),
            status_session: status_session.clone(),
        });
        Self {
            settings,
            shell: CaptureSourceShell::new(
                adapter,
                SourceStatusReporter::new(
                    "wayland_screen_capture",
                    SourceKind::Screen,
                    CaptureBackendId::PipeWire.wire_name(),
                    true,
                    true,
                    false,
                ),
                status_session,
            ),
            token_sink: None,
            next_adoption_id: 0,
        }
    }

    /// Attach a sink that persists portal restore tokens.
    #[must_use]
    pub fn with_restore_token_sink(mut self, sink: RestoreTokenSink) -> Self {
        self.token_sink = Some(sink);
        self
    }

    fn adopt_worker_settings(&mut self, prepared: PreparedAnalysisSettings) -> anyhow::Result<()> {
        self.next_adoption_id = self.next_adoption_id.wrapping_add(1).max(1);
        let adoption_id = self.next_adoption_id;
        let worker =
            self.shell.adapter.active_worker().ok_or_else(|| {
                anyhow!("Wayland capture worker is unavailable for live adoption")
            })?;
        if worker.portal_pending.load(Ordering::SeqCst) {
            anyhow::bail!("Wayland capture worker cannot adopt settings while the portal is open");
        }
        let (adoption, adopter) = begin_capture_settings_adoption(prepared);
        let authority = Arc::new(AdoptionAuthority::default());
        worker
            .command_tx
            .send(WorkerCommand::Backend(
                BackendWorkerCommand::AdoptSettings {
                    adoption_id,
                    adoption,
                    authority: Arc::clone(&authority),
                },
            ))
            .map_err(|_| anyhow!("Wayland capture worker rejected prepared settings"))?;
        if let Err(error) = adopter.wait_ready(WORKER_READY_TIMEOUT) {
            authority.cancel();
            let _ = worker.command_tx.send(WorkerCommand::Backend(
                BackendWorkerCommand::CancelAdoption { adoption_id },
            ));
            anyhow::bail!("Wayland capture worker adoption timed out: {error}");
        }
        if !adopter.commit() {
            authority.cancel();
            anyhow::bail!("Wayland capture worker exited before settings commit");
        }
        let cancellation_sent = Cell::new(false);
        match wait_for_adoption_result(
            adopter.done(),
            FORMAT_ADOPTION_TIMEOUT,
            WORKER_STOP_TIMEOUT,
            &authority,
            || {
                cancellation_sent.set(self.shell.adapter.active_worker().is_some_and(|worker| {
                    worker
                        .command_tx
                        .send(WorkerCommand::Backend(
                            BackendWorkerCommand::CancelAdoption { adoption_id },
                        ))
                        .is_ok()
                }));
            },
        ) {
            Ok(result) => result.map_err(anyhow::Error::msg),
            Err(error) => {
                self.shutdown_worker();
                let restart_error = self.restart_worker().err();
                let mut reason = match error {
                    AdoptionWaitError::Disconnected => {
                        "Wayland capture worker exited during settings commit".to_owned()
                    }
                    AdoptionWaitError::CancellationUnsettled(cancel_error) => format!(
                        "Wayland capture adoption was cancelled but did not settle: {cancel_error}"
                    ),
                };
                if !cancellation_sent.get() {
                    reason.push_str("; cancellation command was rejected");
                }
                if let Some(error) = restart_error {
                    write!(reason, "; failed to restart prior capture: {error}")
                        .expect("writing to a String cannot fail");
                }
                Err(anyhow!(reason))
            }
        }
    }

    /// Apply new capture settings to the running pipeline.
    ///
    /// Analysis settings and PipeWire format changes are prepared together,
    /// then adopted by both workers without interrupting the portal session.
    fn reconfigure(&mut self, config: CaptureConfig) -> anyhow::Result<()> {
        let cadence = CaptureCadence::new(config.target_fps)?;
        config.exact_processing_profile(&ScreenProcessingProfile::default())?;
        let current = self.settings.config_snapshot();
        let processing_changed = current.processing_controls_differ(&config);
        let demand = self.settings.demand();
        let reconnecting =
            self.shell.running && demand.is_active() && self.request_active_worker_demand();
        if !reconnecting && current == config {
            return Ok(());
        }
        if demand.is_active() {
            let prepared = PreparedAnalysisSettings {
                config,
                cadence,
                demand,
            };
            if self.shell.running && !reconnecting {
                self.adopt_worker_settings(prepared)?;
            } else {
                self.settings.commit_runtime(&prepared);
            }
            if processing_changed {
                self.settings.exact.advance_resolution_revision();
            }
            return Ok(());
        }
        self.settings.commit_values(&config, demand);
        Ok(())
    }

    /// Drop the persisted portal token and re-open the source picker.
    fn reselect_source(&mut self) -> anyhow::Result<()> {
        if self.portal_pending() {
            debug!("Portal source picker is already open; ignoring re-pick request");
            return Ok(());
        }

        clear_restore_token(&self.settings, self.token_sink.as_ref());

        if !self.shell.running || !self.settings.demand().is_active() {
            return Ok(());
        }

        info!("Re-opening Wayland screencast source picker");
        self.restart_worker()
    }

    fn detached_reselect_action(&self) -> ScreenSourcePickerAction {
        let settings = Arc::clone(&self.settings);
        let token_sink = self.token_sink.clone();
        let worker = self.shell.adapter.active_worker().map(|worker| {
            (
                Arc::clone(&worker.portal_pending),
                worker.command_tx.clone(),
            )
        });
        ScreenSourcePickerAction::new(
            Arc::new(move || {
                if worker
                    .as_ref()
                    .is_some_and(|(portal_pending, _)| portal_pending.load(Ordering::SeqCst))
                {
                    debug!("Portal source picker is already open; ignoring re-pick request");
                    return Ok(());
                }
                clear_restore_token(&settings, token_sink.as_ref());
                if let Some((_, command_tx)) = &worker {
                    command_tx
                        .send(WorkerCommand::Backend(BackendWorkerCommand::Reselect))
                        .map_err(|_| anyhow!("Wayland capture worker rejected source reselect"))?;
                }
                Ok(())
            }),
            CapabilityActionIdentity::new("platform_backend", CapabilityActionDisposition::Local),
        )
    }

    fn portal_pending(&self) -> bool {
        self.shell
            .adapter
            .active_worker()
            .is_some_and(|worker| worker.portal_pending.load(Ordering::SeqCst))
    }

    fn restart_worker(&mut self) -> anyhow::Result<()> {
        self.shutdown_worker();
        let demand = self.settings.demand();
        if !self.shell.running || !demand.is_active() {
            return Ok(());
        }
        self.spawn_worker()?;
        self.send_worker_command(BackendWorkerCommand::SetDemand(demand))
    }

    fn set_capture_demand_state(&mut self, demand: ScreenCaptureDemand) -> anyhow::Result<()> {
        let previous = self.settings.demand();
        if previous == demand {
            if demand.is_active() && self.shell.running {
                self.request_active_worker_demand();
            }
            if demand.is_active()
                && self.shell.running
                && self.shell.adapter.active_worker().is_none()
            {
                self.spawn_worker()?;
                self.send_worker_command(BackendWorkerCommand::SetDemand(demand))?;
            }
            return Ok(());
        }

        if previous.is_active() && demand.is_active() {
            let config = self.settings.config_snapshot();
            let prepared = PreparedAnalysisSettings {
                cadence: CaptureCadence::new(config.target_fps)?,
                config,
                demand,
            };
            if self.shell.running {
                self.adopt_worker_settings(prepared)?;
            } else {
                self.settings.commit_runtime(&prepared);
            }
            return Ok(());
        }

        if demand.is_active() {
            CaptureCadence::new(self.settings.config_snapshot().target_fps)?;
        }

        *self.settings.values.lock_demand() = demand;
        self.settings.values.bump_revision();

        if !self.shell.running {
            if !demand.is_active() {
                self.settings.clear_expected_epoch();
            }
            return Ok(());
        }

        let result = if demand.is_active() {
            self.spawn_worker()
                .and_then(|()| self.send_worker_command(BackendWorkerCommand::SetDemand(demand)))
        } else if self.shell.adapter.active_worker().is_some() {
            self.shutdown_worker();
            Ok(())
        } else {
            self.settings.clear_expected_epoch();
            Ok(())
        };

        if let Err(error) = result {
            *self.settings.values.lock_demand() = previous;
            self.settings.values.bump_revision();
            let rollback = if previous.is_active() {
                self.spawn_worker().and_then(|()| {
                    self.send_worker_command(BackendWorkerCommand::SetDemand(previous))
                })
            } else {
                self.shutdown_worker();
                Ok(())
            };
            if let Err(rollback_error) = rollback {
                return Err(error.context(format!(
                    "failed to restore previous Wayland capture demand: {rollback_error}"
                )));
            }
            return Err(error);
        }

        Ok(())
    }

    fn request_active_worker_demand(&self) -> bool {
        let Some(worker) = self.shell.adapter.active_worker() else {
            return false;
        };
        request_active_worker_demand(&worker.demand_state)
    }

    fn spawn_worker(&mut self) -> anyhow::Result<()> {
        self.shell.adapter.reap_retired_workers();
        if self.shell.adapter.active_worker().is_some() {
            return Ok(());
        }
        self.shell.adapter.spawn_successor(WaylandWorkerSpawn {
            token_sink: self.token_sink.clone(),
        })?;
        if self.observe_worker_exit(true) {
            anyhow::bail!("Wayland screen capture worker exited during startup");
        }
        Ok(())
    }

    fn send_worker_command(&mut self, command: BackendWorkerCommand) -> anyhow::Result<()> {
        let BackendWorkerCommand::SetDemand(demand) = command else {
            anyhow::bail!("only demand commands use the restartable Wayland dispatch path");
        };
        let Some(worker) = self.shell.adapter.active_worker() else {
            return Ok(());
        };

        set_worker_demand(&worker.demand_state, demand.is_active());
        if worker
            .command_tx
            .send(WorkerCommand::Backend(BackendWorkerCommand::SetDemand(
                demand,
            )))
            .is_ok()
        {
            return Ok(());
        }

        warn!("Wayland screen capture worker is no longer accepting commands");
        self.shutdown_worker();

        if demand.is_active() {
            self.spawn_worker()?;
            let replacement_accepted = self.shell.adapter.active_worker().is_some_and(|worker| {
                set_worker_demand(&worker.demand_state, true);
                worker
                    .command_tx
                    .send(WorkerCommand::Backend(BackendWorkerCommand::SetDemand(
                        demand,
                    )))
                    .is_ok()
            });
            if !replacement_accepted {
                self.shutdown_worker();
                anyhow::bail!("failed to restart Wayland screen capture worker");
            }
        }

        Ok(())
    }

    fn shutdown_worker(&mut self) {
        let portal_pending = self
            .shell
            .adapter
            .active_worker()
            .is_some_and(|worker| worker.portal_pending.load(Ordering::SeqCst));
        if self.shell.adapter.shutdown() && portal_pending {
            debug!("Retaining Wayland capture worker until the portal request terminates");
        }
    }

    fn observe_worker_exit(&mut self, publish_failure: bool) -> bool {
        let settings = Arc::clone(&self.settings);
        self.shell
            .adapter
            .observe_exit(|_, exit| {
                let failure = exit.failure();
                if !publish_failure {
                    if let Some(failure) = failure {
                        warn!(failure, "Wayland screen capture worker failed");
                    }
                    return;
                }
                let reason = failure.map_or_else(
                    || "Wayland screen capture worker exited unexpectedly".to_owned(),
                    |failure| format!("Wayland screen capture {failure}"),
                );
                if let Some(status) = exit.status_writer.as_ref() {
                    publish_unexpected_exit_status(
                        &settings,
                        &exit.session_generation,
                        &exit.cancel,
                        status,
                        reason,
                    );
                }
            })
            .is_some()
    }
}

impl CaptureSessionExit for WaylandCaptureExit {
    fn failure(&self) -> Option<String> {
        self.thread_result.failure()
    }
}

impl ManagedSource for WaylandScreenCaptureInput {
    fn name(&self) -> &'static str {
        "wayland_screen_capture"
    }

    fn start(&mut self) -> anyhow::Result<()> {
        if self.shell.running {
            return Ok(());
        }
        CaptureCadence::new(self.settings.config_snapshot().target_fps)?;

        let demand = self.settings.demand();
        if demand.is_active() {
            self.shell.arm_status_session()?;
            if let Err(error) = self
                .spawn_worker()
                .and_then(|()| self.send_worker_command(BackendWorkerCommand::SetDemand(demand)))
            {
                self.shell.fail_start();
                return Err(error);
            }
        } else {
            debug!(
                "Wayland screen capture armed but idle until a screen-reactive effect requests capture"
            );
        }

        self.shell.running = true;
        Ok(())
    }

    fn stop(&mut self) {
        self.shell.begin_stop();
        let mut settings = self.settings.values.lock();
        *settings.demand_mut() = ScreenCaptureDemand::Inactive;
        settings.commit();
        if self.shell.adapter.active_worker().is_some() {
            self.shutdown_worker();
        } else {
            self.settings.clear_expected_epoch();
        }
        self.shell.adapter.reap_retired_workers();
        if let Some(authority) = self.settings.exact.current_authority() {
            self.settings
                .exact
                .clear_owned_sources_if_current(authority);
            self.settings
                .exact
                .replace_source_if_current(authority, None);
        }
    }

    fn sample(&mut self) -> anyhow::Result<InputData> {
        let demand = self.settings.demand();
        let worker_exited = self.observe_worker_exit(self.shell.running && demand.is_active());
        if !self.shell.running || !demand.is_active() {
            return Ok(InputData::None);
        }
        if worker_exited {
            self.spawn_worker()?;
            self.send_worker_command(BackendWorkerCommand::SetDemand(demand))?;
        }
        Ok(InputData::None)
    }

    fn is_running(&self) -> bool {
        self.shell.running
    }

    fn source_status_handle(&self) -> Option<SourceStatusHandle> {
        Some(self.shell.status_handle())
    }

    fn source_status_reporter(&mut self) -> Option<&mut SourceStatusReporter> {
        Some(&mut self.shell.status)
    }
}

impl ScreenSource for WaylandScreenCaptureInput {
    fn screen_capture_demand(&self) -> ScreenCaptureDemand {
        self.settings.demand()
    }

    /// A portal rebuild is a D-Bus round trip plus PipeWire negotiation; a
    /// restore-token reconnect settles in one to three seconds, so a 500ms
    /// budget rejected every live capture reconfiguration on Wayland while
    /// the last-good publication stayed correctly retained.
    fn startup_usability_budget(&self) -> std::time::Duration {
        std::time::Duration::from_secs(6)
    }

    fn set_screen_capture_demand(&mut self, demand: ScreenCaptureDemand) -> anyhow::Result<()> {
        let was_active = self.settings.demand().is_active();
        self.shell
            .begin_demand_status(was_active, demand.is_active())?;
        if let Err(error) = self.set_capture_demand_state(demand) {
            self.shell.rollback_demand_status(was_active)?;
            return Err(error);
        }
        Ok(())
    }

    fn set_screen_publication_hub(&mut self, hub: Arc<ScreenPublicationHub>) {
        self.shell.adapter.install_publication_hub(hub);
    }

    fn screen_publication_resolution_revision(&self) -> u64 {
        self.shell.adapter.exact_resolution_revision()
    }

    fn resolve_screen_publication_branch(
        &self,
        demand: &RegisteredScreenBranchDemand,
    ) -> anyhow::Result<Option<ResolvedScreenBranchDemand>> {
        self.shell.adapter.resolve_exact_publication_branch(demand)
    }

    fn owns_screen_publication_source(&self, source_id: &CaptureSourceId) -> bool {
        self.shell.adapter.owns_exact_source(source_id)
    }

    fn begin_screen_publication_preparation(
        &mut self,
        ticket: ScreenWorkerPreparationTicket,
    ) -> anyhow::Result<ScreenWorkerPreparation> {
        self.shell.adapter.begin_exact_preparation(ticket)
    }

    fn begin_screen_publication_retirement(&mut self) -> Option<ScreenWorkerRetirement> {
        self.shell.adapter.begin_exact_retirement()
    }

    fn reconfigure_screen_capture(&mut self, config: &CaptureConfig) -> anyhow::Result<()> {
        self.reconfigure(config.clone())
    }

    fn reselect_screen_source(&mut self) -> anyhow::Result<()> {
        self.reselect_source()
    }

    fn screen_source_picker_action(&self) -> Option<ScreenSourcePickerAction> {
        Some(self.detached_reselect_action())
    }
}

impl SourceRoleBinding for WaylandScreenCaptureInput {
    type Role = ScreenSourceRole;
}

/// Stream extent offered before the portal reports the source's logical size.
///
/// Exact branches carry their own geometry through the hub; this value only
/// seeds the first PipeWire format offer, which the negotiated native extent
/// replaces on the next iteration.
fn default_acquisition_extent() -> PixelExtent {
    PixelExtent::new(super::DEFAULT_CANVAS_WIDTH, super::DEFAULT_CANVAS_HEIGHT)
        .expect("default canvas extent is non-empty")
}

fn clear_restore_token(settings: &SharedSettings, token_sink: Option<&RestoreTokenSink>) {
    let _session_guard = settings
        .session_guard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    settings.values.lock_config().restore_token = None;
    if let Some(sink) = token_sink {
        sink(None);
    }
}

struct WaylandCaptureWorker {
    command_tx: LoopSender<WorkerCommand>,
    start_tx: mpsc::SyncSender<()>,
    join_handle: Option<thread::JoinHandle<()>>,
    /// Tells the worker to exit at its next checkpoint without touching
    /// shared state (snapshot, settings, restore token).
    cancel: Arc<AtomicBool>,
    /// True while the worker is awaiting the portal source picker — the
    /// phase during which it cannot see commands and must not be joined.
    portal_pending: Arc<AtomicBool>,
    demand_state: Arc<AtomicU64>,
    status_writer: Option<SourceSessionWriter>,
    session_generation: Arc<AtomicU64>,
    settings: Arc<SharedSettings>,
}

struct WaylandCaptureBackend {
    settings: Arc<SharedSettings>,
    status_session: SourceSessionSlot,
}

struct WaylandWorkerSpawn {
    token_sink: Option<RestoreTokenSink>,
}

struct WaylandCaptureExit {
    status_writer: Option<SourceSessionWriter>,
    session_generation: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    thread_result: thread::Result<()>,
}

struct WaylandSessionReadiness(mpsc::Receiver<()>);

impl CaptureSessionReadiness for WaylandSessionReadiness {
    fn wait(self, deadline: CaptureSessionDeadline) -> anyhow::Result<()> {
        self.0
            .recv_timeout(deadline.remaining())
            .map_err(|error| anyhow!("Wayland screen capture worker readiness timed out: {error}"))
    }
}

impl CaptureBackend for WaylandCaptureBackend {
    type Worker = WaylandCaptureWorker;
    type Readiness = WaylandSessionReadiness;
    type SpawnRequest = WaylandWorkerSpawn;
    type SettingsConfig = CaptureConfig;
    type ExactState = WaylandExactPublicationShared;
    type ActivityFence = WaylandPublicationFence;
    type ActivityEpoch = CaptureEpoch;
    type AuthorityCommitCheckpoint<'a> = WaylandSessionCommitGuard<'a>;

    const NAME: &'static str = "Wayland capture";
    const READINESS_TIMEOUT: Duration = WORKER_READY_TIMEOUT;

    fn resolve_publication_branch(
        &self,
        settings: &VersionedCaptureSettings<Self::SettingsConfig>,
        source: &<Self::ExactState as CaptureExactState>::Source,
        demand: &RegisteredScreenBranchDemand,
    ) -> anyhow::Result<Option<ResolvedScreenBranchDemand>> {
        if !source.matches_selector(demand.request().selector()) {
            return Ok(None);
        }
        let configured = settings
            .snapshot()
            .config
            .bind_exact_processing_profile(demand)?;
        let resolved = source.resolved(demand.request().selector().clone());
        Ok(Some(configured.resolve_with_color_capabilities(
            &resolved,
            ScreenColorTransformCapabilities::new(true, false, false, NonZeroU32::MIN),
        )?))
    }

    fn spawn_worker(
        &self,
        request: Self::SpawnRequest,
        _handles: CaptureBackendHandles<'_, Self>,
        reservation: ReservedCaptureSessionAuthority,
    ) -> anyhow::Result<CaptureSessionTransaction<Self::Worker, Self::Readiness>> {
        let WaylandWorkerSpawn { token_sink } = request;
        let settings = Arc::clone(&self.settings);
        let status_writer = self.status_session.load();
        let reserved_generation = reservation.authority().generation();
        let cancel = Arc::new(AtomicBool::new(false));
        let demand_state = Arc::new(AtomicU64::new(initial_worker_demand(false)));
        // Born true: the worker is portal-bound from its first instruction,
        // and a shutdown landing before the thread even stores the flag must
        // detach rather than join into the picker freeze.
        let portal_pending = Arc::new(AtomicBool::new(true));
        let worker_flags = WorkerFlags {
            cancel: Arc::clone(&cancel),
            portal_pending: Arc::clone(&portal_pending),
            demand_state: Arc::clone(&demand_state),
        };
        let (command_tx, command_rx) = loop_channel();
        let worker_command_tx = command_tx.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (start_tx, start_rx) = mpsc::sync_channel(1);
        let worker_status_writer = status_writer.clone();
        let session_generation = Arc::new(AtomicU64::new(reserved_generation));
        let capture_session_generation = Arc::clone(&session_generation);
        let worker_settings = Arc::clone(&settings);
        let join_handle = hypercolor_worker_retention::spawn_worker(
            thread::Builder::new().name("hypercolor-screen-capture".to_owned()),
            move || {
                let _ = ready_tx.send(());
                if start_rx.recv().is_err() {
                    return;
                }
                run_capture_worker(
                    settings,
                    command_rx,
                    worker_command_tx,
                    token_sink,
                    worker_flags,
                    status_writer,
                    capture_session_generation,
                );
            },
        )
        .context("failed to spawn Wayland screen capture worker")?;

        Ok(CaptureSessionTransaction::new(
            WaylandCaptureWorker {
                command_tx,
                start_tx,
                join_handle: Some(join_handle),
                cancel,
                portal_pending,
                demand_state,
                status_writer: worker_status_writer,
                session_generation,
                settings: worker_settings,
            },
            WaylandSessionReadiness(ready_rx),
            reservation,
        ))
    }

    fn prepare_authority_commit<'a>(
        &'a self,
        _handles: CaptureBackendHandles<'a, Self>,
        reservation: &ReservedCaptureSessionAuthority,
    ) -> Option<Self::AuthorityCommitCheckpoint<'a>> {
        self.settings.prepare_reserved_session_commit(reservation)
    }

    fn commit_authority(
        reservation: ReservedCaptureSessionAuthority,
        checkpoint: Self::AuthorityCommitCheckpoint<'_>,
    ) {
        checkpoint.commit(reservation);
    }

    fn retire_authority(
        &self,
        _handles: CaptureBackendHandles<'_, Self>,
        authority: CaptureSessionAuthority,
        cause: CaptureRetirementCause,
    ) {
        match cause {
            CaptureRetirementCause::ActiveStop | CaptureRetirementCause::ExclusiveSettlement => {}
            CaptureRetirementCause::ObservedExit => {
                self.settings.invalidate_session(authority.generation());
            }
        }
    }
}

impl WaylandCaptureWorker {
    fn exact_command_endpoint(&self) -> WaylandExactCommandEndpoint {
        WaylandExactCommandEndpoint::new(
            "Wayland capture",
            Arc::clone(&self.session_generation),
            self.command_tx.clone(),
        )
    }
}

impl CaptureSession for WaylandCaptureWorker {
    type Exit = WaylandCaptureExit;
    type ExactEndpoint = WaylandExactCommandEndpoint;

    const SUCCESSOR_POLICY: CaptureSuccessorPolicy = CaptureSuccessorPolicy::AllowOverlap;

    fn authority(&self) -> CaptureSessionAuthority {
        CaptureSessionAuthority::new(self.session_generation.load(Ordering::Acquire))
    }

    fn exact_endpoint(&self) -> Self::ExactEndpoint {
        self.exact_command_endpoint()
    }

    fn abort(&self) {
        self.cancel_session();
    }

    fn retire_for_successor(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    fn wake(&self) {
        let _ = self.command_tx.send(WorkerCommand::Stop);
    }

    fn start(&self) {
        let _ = self.start_tx.send(());
    }

    fn is_finished(&self) -> bool {
        self.join_handle
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }

    fn finish(mut self) -> Self::Exit {
        let thread_result = self
            .join_handle
            .take()
            .expect("finished Wayland worker retains its thread handle")
            .join();
        WaylandCaptureExit {
            status_writer: self.status_writer.take(),
            session_generation: Arc::clone(&self.session_generation),
            cancel: Arc::clone(&self.cancel),
            thread_result,
        }
    }

    fn detach(mut self) {
        if let Some(join_handle) = self.join_handle.take() {
            retain_worker(join_handle, "Wayland capture worker");
        }
    }
}

impl WaylandCaptureWorker {
    fn cancel_session(&self) {
        self.settings
            .cancel_worker_session(&self.cancel, &self.session_generation);
    }
}

impl Drop for WaylandCaptureWorker {
    fn drop(&mut self) {
        let Some(join_handle) = self.join_handle.take() else {
            return;
        };
        self.cancel_session();
        let _ = self.command_tx.send(WorkerCommand::Stop);
        retain_worker(join_handle, "Wayland capture worker");
    }
}

/// Cancellation and phase flags shared with a capture worker thread.
struct WorkerFlags {
    cancel: Arc<AtomicBool>,
    portal_pending: Arc<AtomicBool>,
    demand_state: Arc<AtomicU64>,
}

enum BackendWorkerCommand {
    SetDemand(ScreenCaptureDemand),
    Reselect,
    AdoptSettings {
        adoption_id: u64,
        adoption: CaptureSettingsAdoption<PreparedAnalysisSettings, Result<(), String>>,
        authority: Arc<AdoptionAuthority>,
    },
    CancelAdoption {
        adoption_id: u64,
    },
    AnalysisExited,
    #[cfg(feature = "screen-gpu-import")]
    UseSharedMemory {
        session_generation: u64,
    },
}

type WorkerCommand = CaptureWorkerCommand<BackendWorkerCommand>;
type WaylandExactCommandEndpoint =
    CaptureCommandEndpoint<BackendWorkerCommand, LoopSender<WorkerCommand>, Arc<AtomicU64>>;

impl<C: Send + 'static> CaptureCommandSender<C> for LoopSender<CaptureWorkerCommand<C>> {
    fn send_command(
        &self,
        command: CaptureWorkerCommand<C>,
    ) -> Result<(), CaptureExactCommandRejected> {
        self.send(command).map_err(|_| CaptureExactCommandRejected)
    }
}

fn publish_unexpected_exit_status(
    settings: &SharedSettings,
    active_session_generation: &AtomicU64,
    cancel: &AtomicBool,
    status: &SourceSessionWriter,
    reason: String,
) -> bool {
    settings.publish_status_for_session(
        active_session_generation.load(Ordering::Acquire),
        cancel,
        status,
        |status| {
            status.degraded(SourceIssue::new(
                "wayland_screen_worker_exited",
                reason,
                true,
            ))
        },
    )
}

#[derive(Clone)]
struct WaylandSourceMetadata {
    signature: WaylandTopologySignature,
    session_generation: u64,
    topology: Option<ResolvedWaylandTopology>,
    portal_scale: Option<SourceScale>,
}

impl WaylandSourceMetadata {
    fn from_stream(
        stream: &PortalStreamDescriptor,
        session_generation: u64,
    ) -> anyhow::Result<Self> {
        let source_name = stream.source_name();
        let source_id =
            CaptureSourceId::new(Arc::<str>::from(format!("wayland:portal:{source_name}")))?;
        let (x, y) = stream.position();
        let logical_extent = stream
            .logical_size()
            .and_then(|(width, height)| PixelExtent::new(width, height).ok());
        Ok(Self {
            signature: WaylandTopologySignature {
                source_id,
                origin: PhysicalOrigin { x, y },
                logical_extent,
                native_extent: None,
                transform: CaptureRotation::Identity,
            },
            session_generation,
            topology: None,
            portal_scale: None,
        })
    }

    fn logical_geometry(
        &mut self,
        native: PixelExtent,
        crop: Option<PixelRect>,
        transform: CaptureRotation,
    ) -> (PixelExtent, SourceScale) {
        // The portal describes the output once. Derive a uniform scale from
        // the first oriented frame, then follow the producer's visible area.
        let scale = *self.portal_scale.get_or_insert_with(|| {
            let physical = transform.apply_to_extent(native);
            self.signature
                .logical_extent
                .and_then(|logical| {
                    let scale = SourceScale::new(logical.width(), physical.width()).ok()?;
                    (scaled_extent(physical, scale) == Some(logical)).then_some(scale)
                })
                .unwrap_or(SourceScale::ONE)
        });
        let visible = transform.apply_to_extent(crop.map_or(native, PixelRect::extent));
        // A fractional crop or a rounded portal size may have no exact pair
        // of logical axes. Keep every visible pixel in that case.
        scaled_extent(visible, scale).map_or((visible, SourceScale::ONE), |extent| (extent, scale))
    }
}

fn scaled_extent(extent: PixelExtent, scale: SourceScale) -> Option<PixelExtent> {
    if scale.numerator() == scale.denominator() {
        return Some(extent);
    }
    let axis = |value: u32| {
        let product = u64::from(value) * u64::from(scale.numerator());
        let divisor = u64::from(scale.denominator());
        if !product.is_multiple_of(divisor) {
            return None;
        }
        u32::try_from(product / divisor).ok()
    };
    PixelExtent::new(axis(extent.width())?, axis(extent.height())?).ok()
}

struct WaylandCaptureUserData {
    negotiated: Option<NegotiatedFormat>,
    buffers: DoubleBuffer,
    exchange: Arc<AnalysisExchange>,
    metrics: Arc<CaptureCallbackMetrics>,
    decoding_enabled: Arc<AtomicBool>,
    admission_coordinator: ScreenByteAdmissionCoordinator,
    #[cfg(feature = "screen-gpu-import")]
    gpu: Option<gpu::Capture>,
}

impl WaylandCaptureUserData {
    #[cfg(test)]
    fn new(exchange: Arc<AnalysisExchange>, metrics: Arc<CaptureCallbackMetrics>) -> Self {
        Self {
            negotiated: None,
            buffers: DoubleBuffer::try_with_capacity(0)
                .expect("empty callback planes require no pixel allocation"),
            exchange,
            metrics,
            decoding_enabled: Arc::new(AtomicBool::new(false)),
            admission_coordinator: ScreenByteAdmissionCoordinator::default(),
            #[cfg(feature = "screen-gpu-import")]
            gpu: None,
        }
    }

    fn with_buffers(
        exchange: Arc<AnalysisExchange>,
        metrics: Arc<CaptureCallbackMetrics>,
        buffers: DoubleBuffer,
        decoding_enabled: Arc<AtomicBool>,
        admission_coordinator: ScreenByteAdmissionCoordinator,
        #[cfg(feature = "screen-gpu-import")] gpu: Option<gpu::Capture>,
    ) -> Self {
        Self {
            negotiated: None,
            buffers,
            exchange,
            metrics,
            decoding_enabled,
            admission_coordinator,
            #[cfg(feature = "screen-gpu-import")]
            gpu,
        }
    }

    // Wait for fixation to choose the actual storage and byte width. A
    // cadence-only change can keep the existing pool on either path.
    fn prepare_planes(
        &self,
        format: NegotiatedFormat,
    ) -> Result<Option<DoubleBuffer>, CaptureFrameError> {
        #[cfg(feature = "screen-gpu-import")]
        if self.gpu.as_ref().is_some_and(gpu::Capture::active) {
            return (self.buffers.capacity() != 0)
                .then(|| DoubleBuffer::try_with_capacity(0))
                .transpose();
        }
        let capacity = format
            .byte_len()
            .ok_or(CaptureFrameError::StorageSizeOverflow)?;
        (self.buffers.capacity() < capacity)
            .then(|| {
                DoubleBuffer::try_with_capacity_and_admission(capacity, &self.admission_coordinator)
            })
            .transpose()
    }

    fn install_prepared_format(&mut self, format: NegotiatedFormat, buffers: Option<DoubleBuffer>) {
        if let Some(buffers) = buffers {
            self.buffers = buffers;
        }
        self.negotiated = Some(format);
        self.decoding_enabled.store(true, Ordering::Release);
    }

    fn activate_negotiated_format(
        &mut self,
        format: NegotiatedFormat,
    ) -> Result<(), CaptureFrameError> {
        let buffers = self.prepare_planes(format)?;
        self.install_prepared_format(format, buffers);
        Ok(())
    }

    fn fence_decoding(&mut self) {
        self.decoding_enabled.store(false, Ordering::Release);
        self.negotiated = None;
        self.exchange.discard_latest_frame();
    }

    fn record_drop(&self, reason: ChunkDropReason) {
        self.metrics.record(CopyStats::dropped(reason));
    }

    fn copy_frame(&mut self, native: SpaBufferView<'_>) -> Result<CallbackFrame, CopyError> {
        if !self.decoding_enabled.load(Ordering::Acquire) {
            return Err(ChunkDropReason::MissingFormat.into());
        }
        let negotiated = self.negotiated.ok_or(ChunkDropReason::MissingFormat)?;
        let crop = native
            .crop()
            .transpose()
            .map_err(|error| meta_drop_reason(error, true))?
            .map(pixel_rect_from_native)
            .transpose()?;
        let transform = native
            .transform()
            .transpose()
            .map_err(|error| meta_drop_reason(error, false))?
            .map_or(CaptureRotation::Identity, capture_rotation);
        #[cfg(feature = "screen-gpu-import")]
        if let Some(plane) = native.dma_buf() {
            if crop.is_some_and(|crop| !crop_fits(crop, negotiated.width, negotiated.height)) {
                return Err(ChunkDropReason::InvalidCrop.into());
            }
            let gpu = self.gpu.as_mut().ok_or(DmaBufError::InvalidLayout)?;
            return gpu.copy(plane, crop, transform).map(CallbackFrame::Texture);
        }
        let chunk = native.chunk();
        let view = SpaChunkView::new(
            native.bytes(),
            chunk.offset,
            chunk.size,
            chunk.stride,
            negotiated.width,
            negotiated.height,
            negotiated.format,
            crop,
            transform,
        );
        if let Some(reason) = decode_chunk(&view, &mut self.buffers).drop_reason() {
            return Err(reason.into());
        }
        self.buffers
            .take_completed()
            .map(CallbackFrame::Shared)
            .ok_or(CopyError::Drop(ChunkDropReason::BufferUnavailable))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NegotiatedFormat {
    width: u32,
    height: u32,
    format: PackedVideoFormat,
}

impl NegotiatedFormat {
    fn byte_len(self) -> Option<usize> {
        usize::try_from(self.width)
            .ok()?
            .checked_mul(usize::try_from(self.height).ok()?)?
            .checked_mul(self.format.bytes_per_pixel())
    }

    const fn from_native(format: NegotiatedVideoFormat) -> Self {
        Self {
            width: format.width,
            height: format.height,
            format: format.format,
        }
    }
}

struct WaylandStreamEvents {
    callback: WaylandCaptureUserData,
    format_state: Arc<Mutex<PipeWireFormatState>>,
    loop_exit: Arc<Mutex<Option<PipeWireLoopExit>>>,
}

impl StreamEventHandler for WaylandStreamEvents {
    #[cfg(feature = "screen-gpu-import")]
    fn dma_buf_formats(&self) -> &[hypercolor_pipewire_interop::DmaBufFormat] {
        self.callback
            .gpu
            .as_ref()
            .map_or(&[], gpu::Capture::formats)
    }

    fn format_changed(
        &mut self,
        control: &StreamControl<'_>,
        event: FormatEvent,
    ) -> CallbackAction {
        let negotiated = match event {
            FormatEvent::Removed => {
                return self.reject_format(
                    control,
                    "PipeWire removed the negotiated video format".to_owned(),
                );
            }
            FormatEvent::Invalid(fault) => {
                return self.reject_format(control, format_fault_reason(fault));
            }
            FormatEvent::Negotiated(negotiated) => negotiated,
        };
        if let Err(error) = control.acknowledge_format(negotiated) {
            return terminate_pipewire_loop(
                &self.loop_exit,
                PipeWireLoopExit::Terminal(format!(
                    "failed to advertise PipeWire buffer metadata: {error}"
                )),
            );
        }
        let frame = NegotiatedFormat::from_native(negotiated);
        let acknowledgment = self
            .format_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .acknowledge(negotiated);
        if acknowledgment == PipeWireFormatAcknowledgment::Resized {
            self.callback.fence_decoding();
        }
        #[cfg(feature = "screen-gpu-import")]
        if matches!(
            acknowledgment,
            PipeWireFormatAcknowledgment::Current
                | PipeWireFormatAcknowledgment::Resized
                | PipeWireFormatAcknowledgment::Pending
                | PipeWireFormatAcknowledgment::Restored
                | PipeWireFormatAcknowledgment::CancelledCurrent
        ) && let Some(gpu) = &mut self.callback.gpu
            && let Err(error) = gpu.prepare(
                frame,
                control.dma_buf_modifier(),
                &self.callback.admission_coordinator,
            )
        {
            return self.fallback(control, error);
        }
        match acknowledgment {
            PipeWireFormatAcknowledgment::Current | PipeWireFormatAcknowledgment::Resized => {
                if let Err(error) = self.callback.activate_negotiated_format(frame) {
                    return terminate_pipewire_loop(
                        &self.loop_exit,
                        PipeWireLoopExit::Unavailable(format!(
                            "failed to activate authoritative PipeWire format: {error}"
                        )),
                    );
                }
                self.format_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .current_acknowledged = true;
                debug!(
                    format = ?negotiated.format,
                    width = negotiated.width,
                    height = negotiated.height,
                    "Accepted authoritative Wayland screen capture format"
                );
            }
            PipeWireFormatAcknowledgment::Pending => {
                if let Err(reason) = commit_pending_pipewire_adoption(
                    control,
                    &mut self.callback,
                    &self.format_state,
                    negotiated,
                ) {
                    return terminate_pipewire_loop(
                        &self.loop_exit,
                        PipeWireLoopExit::Terminal(reason),
                    );
                }
            }
            PipeWireFormatAcknowledgment::Restored => {
                if let Err(reason) =
                    settle_pipewire_restoration(&mut self.callback, &self.format_state, frame)
                {
                    return terminate_pipewire_loop(
                        &self.loop_exit,
                        PipeWireLoopExit::Terminal(reason),
                    );
                }
            }
            PipeWireFormatAcknowledgment::Restoring => {
                self.callback.fence_decoding();
                debug!(
                    format = ?negotiated.format,
                    width = negotiated.width,
                    height = negotiated.height,
                    "Ignored stale PipeWire format while awaiting restoration"
                );
            }
            PipeWireFormatAcknowledgment::CancelledCurrent => {
                self.callback.fence_decoding();
                let pending = self
                    .format_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .pending
                    .take();
                let Some(pending) = pending else {
                    return terminate_pipewire_loop(
                        &self.loop_exit,
                        PipeWireLoopExit::Terminal(
                            "cancelled PipeWire adoption had no owner".to_owned(),
                        ),
                    );
                };
                let _ = self
                    .format_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .begin_restoring(pending, "PipeWire format adoption timed out".to_owned());
                if let Err(reason) =
                    settle_pipewire_restoration(&mut self.callback, &self.format_state, frame)
                {
                    return terminate_pipewire_loop(
                        &self.loop_exit,
                        PipeWireLoopExit::Terminal(reason),
                    );
                }
            }
            PipeWireFormatAcknowledgment::Cancelled | PipeWireFormatAcknowledgment::Rejected => {
                if acknowledgment == PipeWireFormatAcknowledgment::Rejected
                    && let Some(extent) =
                        initial_native_extent_correction(&self.format_state, negotiated)
                {
                    self.callback.fence_decoding();
                    return terminate_pipewire_loop(
                        &self.loop_exit,
                        PipeWireLoopExit::RequiresNativeExtent(extent),
                    );
                }
                return self.reject_format(
                    control,
                    format!(
                        "PipeWire negotiated {}x{} {:?} at {:?} instead of the exact requested format",
                        negotiated.width,
                        negotiated.height,
                        negotiated.format,
                        negotiated.framerate
                    ),
                );
            }
        }
        CallbackAction::Continue
    }

    fn state_changed(&mut self, event: StateChange) -> CallbackAction {
        debug!(
            previous = ?event.previous,
            current = ?event.current,
            "Wayland screen capture stream state changed"
        );
        let terminal = match event.current {
            StreamState::Error(error) => {
                Some(format!("PipeWire stream entered error state: {error}"))
            }
            StreamState::Unconnected if event.previous != StreamState::Unconnected => {
                Some("PipeWire stream disconnected".to_owned())
            }
            StreamState::Unconnected
            | StreamState::Connecting
            | StreamState::Paused
            | StreamState::Streaming => None,
        };
        terminal.map_or(CallbackAction::Continue, |reason| {
            terminate_pipewire_loop(&self.loop_exit, PipeWireLoopExit::Terminal(reason))
        })
    }

    fn process(&mut self, buffer: ProcessBuffer<'_>) -> CallbackAction {
        let (outcome, control) =
            buffer.visit_with_control(|native| self.callback.copy_frame(native));
        #[cfg(not(feature = "screen-gpu-import"))]
        let _ = control;
        match outcome {
            DequeueOutcome::Empty => self.callback.record_drop(ChunkDropReason::MissingBuffer),
            DequeueOutcome::Faulted(error) => {
                self.callback.record_drop(buffer_drop_reason(error));
                #[cfg(feature = "screen-gpu-import")]
                if error == BufferFault::InvalidDmaBuf && control.dma_buf_modifier().is_some() {
                    return self.fallback(&control, "unusable DMA-BUF layout");
                }
            }
            DequeueOutcome::Visited(Ok(frame)) => {
                self.callback.metrics.record_frame(&frame);
                self.callback.exchange.publish(frame);
            }
            DequeueOutcome::Visited(Err(CopyError::Drop(reason))) => {
                self.callback.record_drop(reason);
            }
            #[cfg(feature = "screen-gpu-import")]
            DequeueOutcome::Visited(Err(CopyError::Import(DmaBufError::ProducerTimeout))) => {
                self.callback.record_drop(ChunkDropReason::ProducerTimeout);
            }
            #[cfg(feature = "screen-gpu-import")]
            DequeueOutcome::Visited(Err(CopyError::Import(error))) => {
                self.callback.record_drop(ChunkDropReason::InvalidDmaBuf);
                return self.fallback(&control, error);
            }
            DequeueOutcome::VisitorPanicked => {
                self.callback.record_drop(ChunkDropReason::VisitorPanicked);
                return terminate_pipewire_loop(
                    &self.loop_exit,
                    PipeWireLoopExit::Terminal(
                        "Wayland frame policy panicked inside the guarded PipeWire visitor"
                            .to_owned(),
                    ),
                );
            }
        }
        CallbackAction::Continue
    }
}

impl WaylandStreamEvents {
    #[cfg(feature = "screen-gpu-import")]
    fn fallback(
        &mut self,
        control: &StreamControl<'_>,
        error: impl std::fmt::Display,
    ) -> CallbackAction {
        warn!(%error, "Switching Wayland capture to shared memory");
        self.callback.gpu = None;
        self.callback.fence_decoding();
        request_shared_memory(
            control,
            &self.format_state,
            &self.loop_exit,
            &self.callback.metrics,
        )
    }

    fn reject_format(&mut self, control: &StreamControl<'_>, reason: String) -> CallbackAction {
        reject_pipewire_format(control, &mut self.callback, &self.format_state, reason)
            .map_or(CallbackAction::Continue, |outcome| {
                terminate_pipewire_loop(&self.loop_exit, outcome)
            })
    }
}

#[cfg(feature = "screen-gpu-import")]
fn request_shared_memory(
    control: &StreamControl<'_>,
    state: &Mutex<PipeWireFormatState>,
    loop_exit: &Mutex<Option<PipeWireLoopExit>>,
    metrics: &CaptureCallbackMetrics,
) -> CallbackAction {
    let offer = {
        let state = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .pending
            .as_ref()
            .map_or(state.current_offer, |pending| pending.offer)
    };
    metrics.dma_buf_fallbacks.fetch_add(1, Ordering::Relaxed);
    if let Err(error) = control.use_shared_memory(&offer) {
        return terminate_pipewire_loop(
            loop_exit,
            PipeWireLoopExit::Terminal(format!(
                "PipeWire shared memory renegotiation failed: {error}"
            )),
        );
    }
    CallbackAction::Continue
}

fn format_fault_reason(fault: FormatFault) -> String {
    match fault {
        FormatFault::Unreadable => "PipeWire returned an unreadable video format".to_owned(),
        FormatFault::NonRawVideo => "PipeWire returned a non-raw video format".to_owned(),
        FormatFault::InvalidRawVideo => "PipeWire returned an invalid raw video format".to_owned(),
        FormatFault::UnsupportedPixelFormat => {
            "PipeWire negotiated an unsupported packed video format".to_owned()
        }
    }
}

const fn capture_rotation(transform: D4Transform) -> CaptureRotation {
    match transform {
        D4Transform::Identity => CaptureRotation::Identity,
        D4Transform::Clockwise90 => CaptureRotation::Clockwise90,
        D4Transform::Clockwise180 => CaptureRotation::Clockwise180,
        D4Transform::Clockwise270 => CaptureRotation::Clockwise270,
        D4Transform::Flipped => CaptureRotation::Flipped,
        D4Transform::Flipped90 => CaptureRotation::Flipped90,
        D4Transform::Flipped180 => CaptureRotation::Flipped180,
        D4Transform::Flipped270 => CaptureRotation::Flipped270,
    }
}

fn pixel_rect_from_native(crop: PixelCrop) -> Result<PixelRect, ChunkDropReason> {
    PixelRect::new(crop.x, crop.y, crop.width, crop.height)
        .map_err(|_| ChunkDropReason::InvalidCrop)
}

const fn meta_drop_reason(error: MetaFault, crop: bool) -> ChunkDropReason {
    match (crop, error) {
        (true, _) => ChunkDropReason::InvalidCrop,
        (false, _) => ChunkDropReason::InvalidTransform,
    }
}

const fn buffer_drop_reason(error: BufferFault) -> ChunkDropReason {
    match error {
        BufferFault::MissingBuffer => ChunkDropReason::MissingBuffer,
        BufferFault::MissingNativeBuffer => ChunkDropReason::MissingNativeBuffer,
        BufferFault::MissingPlane => ChunkDropReason::MissingPlane,
        BufferFault::MissingChunk => ChunkDropReason::MissingChunk,
        BufferFault::UnmappedPlane => ChunkDropReason::UnmappedPlane,
        BufferFault::InvalidLayout => ChunkDropReason::InvalidBufferLayout,
        BufferFault::InvalidChunkBounds => ChunkDropReason::InvalidChunkBounds,
        BufferFault::InvalidDmaBuf => ChunkDropReason::InvalidDmaBuf,
    }
}

struct CaptureCallbackMetrics {
    copied_frames: AtomicU64,
    copied_bytes: AtomicU64,
    dma_buf_frames: AtomicU64,
    dma_buf_fallbacks: AtomicU64,
    gpu_readback_bytes: AtomicU64,
    drop_reasons: [AtomicU64; ChunkDropReason::COUNT],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CaptureCallbackMetricsSnapshot {
    copied_frames: u64,
    dropped_frames: u64,
    copied_bytes: u64,
    dma_buf_frames: u64,
    dma_buf_fallbacks: u64,
    gpu_readback_bytes: u64,
    drop_reasons: [u64; ChunkDropReason::COUNT],
}

impl Default for CaptureCallbackMetrics {
    fn default() -> Self {
        Self {
            copied_frames: AtomicU64::new(0),
            copied_bytes: AtomicU64::new(0),
            dma_buf_frames: AtomicU64::new(0),
            dma_buf_fallbacks: AtomicU64::new(0),
            gpu_readback_bytes: AtomicU64::new(0),
            drop_reasons: std::array::from_fn(|_| AtomicU64::new(0)),
        }
    }
}

impl CaptureCallbackMetrics {
    fn record_frame(&self, frame: &CallbackFrame) {
        match frame {
            CallbackFrame::Shared(decoded) => self.record(CopyStats {
                bytes_copied: decoded.byte_len,
                rows_copied: decoded.height,
                drop_reason: None,
            }),
            #[cfg(feature = "screen-gpu-import")]
            CallbackFrame::Texture(_) => {
                self.dma_buf_frames.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn record(&self, stats: CopyStats) {
        if let Some(reason) = stats.drop_reason() {
            self.drop_reasons[reason.index()].fetch_add(1, Ordering::Relaxed);
        } else {
            self.copied_frames.fetch_add(1, Ordering::Relaxed);
            self.copied_bytes.fetch_add(
                u64::try_from(stats.bytes_copied()).unwrap_or(u64::MAX),
                Ordering::Relaxed,
            );
        }
    }

    fn snapshot(&self) -> CaptureCallbackMetricsSnapshot {
        let drop_reasons =
            std::array::from_fn(|index| self.drop_reasons[index].load(Ordering::Relaxed));
        CaptureCallbackMetricsSnapshot {
            copied_frames: self.copied_frames.load(Ordering::Relaxed),
            dropped_frames: drop_reasons.iter().copied().sum(),
            copied_bytes: self.copied_bytes.load(Ordering::Relaxed),
            dma_buf_frames: self.dma_buf_frames.load(Ordering::Relaxed),
            dma_buf_fallbacks: self.dma_buf_fallbacks.load(Ordering::Relaxed),
            gpu_readback_bytes: self.gpu_readback_bytes.load(Ordering::Relaxed),
            drop_reasons,
        }
    }
}

impl CaptureCallbackMetricsSnapshot {
    fn diagnostics(self) -> SourceDiagnosticsEnvelope {
        let mut drop_reasons = Map::with_capacity(ChunkDropReason::COUNT);
        for reason in ChunkDropReason::ALL {
            drop_reasons.insert(
                reason.name().to_owned(),
                Value::from(self.drop_reasons[reason.index()]),
            );
        }
        SourceDiagnosticsEnvelope::try_new(
            "wayland.pipewire.capture",
            1,
            Vec::new(),
            json!({
                "copied_frames": self.copied_frames,
                "dropped_frames": self.dropped_frames,
                "copied_bytes": self.copied_bytes,
                "dma_buf_frames": self.dma_buf_frames,
                "dma_buf_fallbacks": self.dma_buf_fallbacks,
                "gpu_readback_bytes": self.gpu_readback_bytes,
                "drop_reasons": drop_reasons,
            }),
        )
        .expect("fixed Wayland callback diagnostics satisfy envelope bounds")
    }
}

fn publish_callback_diagnostics(
    status_writer: Option<&SourceSessionWriter>,
    metrics: &CaptureCallbackMetrics,
) {
    if let Some(status) = status_writer {
        status.publish_status_diagnostics(Some(metrics.snapshot().diagnostics()));
    }
}

#[derive(Default)]
struct AnalysisExchangeState {
    latest: Option<CallbackFrame>,
    adoption: Option<AnalysisAdoption>,
    exact_commands: VecDeque<CaptureExactCommand>,
    stopped: bool,
}

struct AnalysisAdoption {
    adoption: CaptureSettingsAdoption<PreparedAnalysisSettings, bool>,
    authority: Arc<AdoptionAuthority>,
    finalize_authority: bool,
}

enum AnalysisEvent {
    Frame(CallbackFrame),
    Adoption(AnalysisAdoption),
    Exact(CaptureExactCommand),
    Diagnostics,
}

#[derive(Default)]
struct AnalysisExchange {
    state: Mutex<AnalysisExchangeState>,
    wake: Condvar,
}

fn analysis_wait_timeout(
    frame_deadline: Instant,
    diagnostics_deadline: Instant,
    now: Instant,
) -> Duration {
    let next_wake = if now >= frame_deadline {
        diagnostics_deadline
    } else {
        frame_deadline.min(diagnostics_deadline)
    };
    next_wake.saturating_duration_since(now)
}

impl AnalysisExchange {
    fn publish(&self, frame: impl Into<CallbackFrame>) {
        let frame = frame.into();
        let replaced = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.stopped {
                Some(frame)
            } else {
                state.latest.replace(frame)
            }
        };
        drop(replaced);
        self.wake.notify_one();
    }

    fn prepare_adoption(&self, adoption: AnalysisAdoption) -> Result<(), String> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.stopped {
            return Err("Wayland analysis worker is stopped".to_owned());
        }
        if state.adoption.is_some() {
            return Err("Wayland analysis worker already has a pending adoption".to_owned());
        }
        state.adoption = Some(adoption);
        drop(state);
        self.wake.notify_one();
        Ok(())
    }

    fn send_exact(&self, command: CaptureExactCommand) -> Result<(), Box<CaptureExactCommand>> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.stopped {
            return Err(Box::new(command));
        }
        state.exact_commands.push_back(command);
        drop(state);
        self.wake.notify_one();
        Ok(())
    }

    fn discard_latest_frame(&self) {
        let discarded = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .latest
            .take();
        drop(discarded);
    }

    fn wait_for_event(
        &self,
        deadline: Instant,
        diagnostics_deadline: Instant,
        cancel: &AtomicBool,
    ) -> Option<AnalysisEvent> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if state.stopped || cancel.load(Ordering::Acquire) {
                return None;
            }
            if let Some(adoption) = state.adoption.take() {
                return Some(AnalysisEvent::Adoption(adoption));
            }
            if let Some(command) = state.exact_commands.pop_front() {
                return Some(AnalysisEvent::Exact(command));
            }
            let now = Instant::now();
            // A full-rate producer can keep a frame ready on every turn.
            if now >= diagnostics_deadline {
                return Some(AnalysisEvent::Diagnostics);
            }
            if now >= deadline
                && let Some(frame) = state.latest.take()
            {
                return Some(AnalysisEvent::Frame(frame));
            }
            let timeout = analysis_wait_timeout(deadline, diagnostics_deadline, now);
            let waited = self
                .wake
                .wait_timeout(state, timeout.min(WORKER_POLL_INTERVAL))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = waited.0;
        }
    }

    fn stop(&self) {
        let (discarded_frame, discarded_adoption, discarded_exact) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.stopped = true;
            (
                state.latest.take(),
                state.adoption.take(),
                std::mem::take(&mut state.exact_commands),
            )
        };
        drop(discarded_frame);
        drop(discarded_adoption);
        drop(discarded_exact);
        self.wake.notify_all();
    }
}

struct WaylandExactRuntime {
    source: WaylandPublicationSource,
    binding: ScreenWorkerBinding,
    _lifetimes: Box<[ScreenResourceLifetime]>,
    fanout_candidate: Option<PreparedCpuPublicationFanoutCandidate>,
    fanout: Option<PreparedCpuPublicationFanout>,
    #[cfg(feature = "screen-gpu-import")]
    reduction: Option<gpu::Reduction>,
}

type WaylandExactRuntimes = ExactBoxList<WaylandExactRuntime>;

impl CaptureExactRuntimeOwner for WaylandExactRuntime {
    type Source = WaylandPublicationSource;

    const BACKEND_NAME: &'static str = "Wayland";
    const ABORTED_BINDING_ERROR: &'static str =
        "Wayland exact runtime binding was aborted after commit";

    fn source(&self) -> &Self::Source {
        &self.source
    }

    fn binding(&self) -> &ScreenWorkerBinding {
        &self.binding
    }

    fn bind_routes(&mut self, authority: &ScreenCommittedState) -> anyhow::Result<bool> {
        let was_bound = self.fanout.is_some();
        if was_bound {
            return Ok(false);
        }
        let candidate = self
            .fanout_candidate
            .take()
            .ok_or_else(|| anyhow!("Wayland CPU fanout candidate was already consumed"))?;
        self.fanout = Some(candidate.bind(authority, &self.binding)?);
        Ok(true)
    }

    fn is_bound(&self) -> bool {
        self.fanout.is_some()
    }
}

fn checked_wayland_metadata_bytes<T>(count: usize, resource: &str) -> anyhow::Result<u64> {
    u64::try_from(count)
        .ok()
        .and_then(|count| {
            u64::try_from(std::mem::size_of::<T>())
                .ok()
                .and_then(|size| count.checked_mul(size))
        })
        .ok_or_else(|| anyhow!("Wayland exact {resource} metadata accounting overflow"))
}

fn prepare_wayland_exact_runtime(
    ticket: ScreenWorkerPreparationTicket,
    source: Option<&WaylandPublicationSource>,
    exact: &WaylandExactPublicationShared,
    compute_capacity_policy: ScreenComputeCapacityPolicy,
) -> anyhow::Result<(
    ScreenPreparedWorkerToken,
    Option<(WaylandExactRuntime, WaylandOwnedSource)>,
)> {
    let candidate = ticket.candidate_plan().clone();
    let has_source_branches = candidate
        .branches()
        .iter()
        .any(|branch| branch.descriptor().source_epoch().source_id == *ticket.source_id());
    if !has_source_branches {
        return Ok((finish_removed_capture_exact_source(ticket)?, None));
    }

    let source = source
        .filter(|source| &source.epoch.source_id == ticket.source_id())
        .ok_or_else(|| anyhow!("Wayland exact publication source changed before preparation"))?;
    let worker_count = exact.cpu_executor.worker_count();
    let compute_plan =
        CpuExactReductionWorkPlan::try_for_source(&candidate, ticket.source_id(), |_| true)?;
    let capacity = compute_capacity_policy.exact(worker_count);
    let compute_plan = match capacity {
        Some(capacity) => compute_plan.admit(capacity)?,
        None => compute_plan,
    };
    debug!(
        cpu_reductions = compute_plan.cpu_reduction_count(),
        weighted_work_units_per_second = compute_plan.weighted_work_units_per_second(),
        workers = worker_count.get(),
        capacity_enforced = capacity.is_some(),
        "planned Wayland exact CPU reduction compute"
    );

    let resolved_source =
        source.resolved(ScreenSourceSelector::Exact(source.epoch.source_id.clone()));
    let executor = exact.cpu_executor.executor()?;
    let mut ledger = ScreenWorkerExactLedgerBuilder::new(ticket)?;
    let mut processing_minimum_remaining = ledger
        .ticket()
        .required_minimums()
        .iter()
        .find(|minimum| minimum.resource() == ScreenResourceKind::ProcessingProfileState)
        .map_or(0, ScreenRequiredResourceMinimum::minimum_bytes);
    let mut worker_minimum_remaining = ledger
        .ticket()
        .required_minimums()
        .iter()
        .find(|minimum| minimum.resource() == ScreenResourceKind::WorkerAdditional)
        .map_or(0, ScreenRequiredResourceMinimum::minimum_bytes);
    let plane_minimum_bytes = ledger
        .ticket()
        .required_minimums()
        .iter()
        .filter(|minimum| minimum.resource() == ScreenResourceKind::PhysicalPlane)
        .try_fold(0_u64, |total, minimum| {
            total
                .checked_add(minimum.minimum_bytes())
                .ok_or_else(|| anyhow!("Wayland exact physical-plane accounting overflow"))
        })?;
    let runtime_node_bytes =
        checked_wayland_metadata_bytes::<ExactBoxNode<WaylandExactRuntime>>(1, "runtime node")?
            .checked_add(checked_wayland_metadata_bytes::<
                ExactBoxNode<WaylandOwnedSource>,
            >(1, "owned source node")?)
            .ok_or_else(|| anyhow!("Wayland exact runtime node accounting overflow"))?;
    preflight_capture_exact_scope_bytes(
        &mut ledger,
        &mut worker_minimum_remaining,
        runtime_node_bytes,
    )?;

    let batch_quote = executor.batch_allocation_quote(&resolved_source, &candidate)?;
    preflight_capture_exact_scope_bytes(
        &mut ledger,
        &mut processing_minimum_remaining,
        batch_quote,
    )?;
    let batch = executor.prepare_batch(&resolved_source, &candidate)?;
    let workspace_quote = batch.materialization_workspace_allocation_quote(&candidate)?;
    let workspace_additional_bytes = workspace_quote
        .checked_sub(plane_minimum_bytes)
        .ok_or_else(|| anyhow!("Wayland workspace quote understates physical-plane minima"))?;
    preflight_capture_exact_scope_bytes(
        &mut ledger,
        &mut worker_minimum_remaining,
        workspace_additional_bytes,
    )?;
    let workspace = batch.prepare_materialization_workspace(&candidate)?;
    let workspace_bytes = workspace.allocation_byte_len();
    let fanout_quote =
        PreparedCpuPublicationFanout::candidate_allocation_quote(&batch, &workspace, &candidate)?;
    let fanout_additional_bytes = fanout_quote
        .checked_sub(batch_quote)
        .ok_or_else(|| anyhow!("Wayland fanout quote understates retained batch backing"))?;
    preflight_capture_exact_scope_bytes(
        &mut ledger,
        &mut processing_minimum_remaining,
        fanout_additional_bytes,
    )?;
    let fanout_candidate = PreparedCpuPublicationFanout::prepare_executable_candidate(
        &executor, &batch, workspace, &candidate,
    )?;
    let fanout_bytes = fanout_candidate.allocation_byte_len();
    let processing_scope = ledger
        .ticket()
        .required_minimums()
        .iter()
        .find(|minimum| minimum.resource() == ScreenResourceKind::ProcessingProfileState)
        .map(|minimum| Arc::clone(minimum.name()));
    if fanout_bytes > 0 && processing_scope.is_none() {
        ledger.report_scoped("wayland-cpu-fanout", "worker-runtime-total", fanout_bytes)?;
    }
    let expected_lifetime_count = ledger.prospective_resource_count()?;
    let lifetime_metadata_bytes = checked_wayland_metadata_bytes::<ScreenResourceLifetime>(
        expected_lifetime_count,
        "runtime lifetimes",
    )?;
    preflight_capture_exact_scope_bytes(
        &mut ledger,
        &mut worker_minimum_remaining,
        lifetime_metadata_bytes,
    )?;
    let worker_metadata_bytes = workspace_bytes
        .checked_sub(plane_minimum_bytes)
        .ok_or_else(|| anyhow!("Wayland workspace accounting understates physical-plane minima"))?
        .checked_add(runtime_node_bytes)
        .and_then(|bytes| bytes.checked_add(lifetime_metadata_bytes))
        .ok_or_else(|| anyhow!("Wayland exact worker accounting overflow"))?;
    let resource_count = ledger.ticket().required_minimums().len();
    for index in 0..resource_count {
        let (name, resource, minimum) = {
            let minimum = &ledger.ticket().required_minimums()[index];
            (
                Arc::clone(minimum.name()),
                minimum.resource(),
                minimum.minimum_bytes(),
            )
        };
        let actual = match resource {
            ScreenResourceKind::ProcessingProfileState
                if processing_scope.as_ref() == Some(&name) =>
            {
                fanout_bytes.max(minimum)
            }
            ScreenResourceKind::WorkerAdditional => worker_metadata_bytes.max(minimum),
            _ => minimum,
        };
        ledger.report(&name, actual)?;
    }
    let exact = ledger.finish()?;
    if exact.lifetimes().len() != expected_lifetime_count {
        anyhow::bail!("Wayland exact lifetime metadata accounting changed during preparation");
    }
    let binding = exact.token().binding().clone();
    let (token, lifetimes) = exact.into_parts();
    let runtime_lifetime = lifetimes
        .iter()
        .find(|lifetime| lifetime.resource().name().as_ref() == "worker-runtime-total")
        .cloned()
        .ok_or_else(|| anyhow!("Wayland worker runtime lifetime is missing from exact ledger"))?;
    Ok((
        token,
        Some((
            WaylandExactRuntime {
                source: source.clone(),
                binding: binding.clone(),
                _lifetimes: lifetimes,
                fanout_candidate: Some(fanout_candidate),
                fanout: None,
                #[cfg(feature = "screen-gpu-import")]
                reduction: None,
            },
            WaylandOwnedSource::new(source.epoch.source_id.clone(), binding, runtime_lifetime),
        )),
    ))
}

struct WaylandAnalysisState {
    cadence: CaptureCadence,
    pacer: CapturePacer,
    next_analysis_at: Instant,
    plane_pool: Option<CapturePlanePool>,
    settings: Arc<SharedSettings>,
    applied_generation: u64,
    applied_demand: ScreenCaptureDemand,
    source: WaylandSourceMetadata,
    sequence: u64,
    exact_runtimes: WaylandExactRuntimes,
}

fn rgba_storage(width: u32, plane: PooledCapturePlane) -> CaptureStorage {
    CaptureStorage::Cpu(CpuCaptureStorage::from_owner(
        plane,
        CapturePixelFormat::Rgba8,
        i64::from(width) * 4,
        0,
    ))
}

impl WaylandAnalysisState {
    fn new(
        settings: Arc<SharedSettings>,
        source: WaylandSourceMetadata,
        config: CaptureConfig,
        demand: ScreenCaptureDemand,
    ) -> anyhow::Result<Self> {
        let applied_generation = settings.values.revision();
        let cadence = CaptureCadence::new(config.target_fps)?;

        Ok(Self {
            cadence,
            pacer: cadence.pacer(),
            next_analysis_at: Instant::now(),
            plane_pool: None,
            settings,
            applied_generation,
            applied_demand: demand,
            source,
            sequence: 0,
            exact_runtimes: WaylandExactRuntimes::default(),
        })
    }

    fn sync_settings(&mut self, cancel: &AtomicBool) -> bool {
        let generation = self.settings.values.revision();
        if generation == self.applied_generation {
            return self
                .settings
                .session_is_current(self.source.session_generation, cancel);
        }
        let Some(runtime) = self
            .settings
            .snapshot_for_session(self.source.session_generation, cancel)
        else {
            return false;
        };
        let next_cadence = match CaptureCadence::new(runtime.config.target_fps) {
            Ok(cadence) => cadence,
            Err(error) => {
                warn!(%error, generation, "Retaining prior Wayland capture cadence");
                return true;
            }
        };
        self.cadence = next_cadence;
        self.pacer = next_cadence.pacer();
        self.next_analysis_at = Instant::now();
        self.applied_demand = runtime.demand;
        self.applied_generation = generation;
        debug!(generation, "Applied live screen capture settings");
        true
    }

    fn adopt_settings(&mut self, adoption: AnalysisAdoption) {
        let Some(committed_adoption) = adoption
            .adoption
            .rendezvous(Some(FORMAT_ADOPTION_TIMEOUT + WORKER_STOP_TIMEOUT))
        else {
            return;
        };
        let (prepared, done) = committed_adoption.into_parts();
        let PreparedAnalysisSettings {
            mut config,
            cadence,
            demand,
        } = prepared;
        let mut current_values = self.settings.values.lock();
        let generation = Cell::new(0);
        let committed = adoption.authority.claim_commit()
            && commit_claimed(&adoption.authority, adoption.finalize_authority, || {
                let granted_token = current_values.config_mut().restore_token.take();
                if config.restore_token.is_none() {
                    config.restore_token = granted_token;
                }
                *current_values.config_mut() = config;
                *current_values.demand_mut() = demand;
                let committed_generation = self.settings.values.commit_revision();
                generation.set(committed_generation);
                self.cadence = cadence;
                self.pacer = cadence.pacer();
                self.next_analysis_at = Instant::now();
                self.applied_demand = demand;
                self.applied_generation = committed_generation;
            });
        let _ = done.send(committed);
        if !committed {
            return;
        }
        debug!(
            generation = generation.get(),
            "Adopted prepared Wayland screen analysis settings"
        );
    }

    fn handle_exact_command(&mut self, command: CaptureExactCommand) {
        execute_capture_exact_command(
            command,
            &self.settings.exact,
            &mut self.exact_runtimes,
            |ticket, source| {
                prepare_wayland_exact_runtime(
                    ticket,
                    source,
                    &self.settings.exact,
                    self.settings.compute_capacity_policy,
                )
            },
        );
    }

    fn publish_exact(&mut self, frame: &CaptureFrame<RawCaptureSurface>) -> anyhow::Result<u64> {
        let Some(hub) = self.settings.exact.hub() else {
            return Ok(0);
        };
        let Some(source) = self.settings.exact.source() else {
            return Ok(0);
        };
        let Some(runtime) =
            bind_current_capture_exact_runtime(&mut self.exact_runtimes, &source, &hub, |_, _| {
                Ok(())
            })?
        else {
            return Ok(0);
        };
        let fanout = runtime
            .fanout
            .as_mut()
            .ok_or_else(|| anyhow!("Wayland exact CPU fanout is not bound"))?;
        fanout.note_capture_tick(self.cadence);
        #[cfg(feature = "screen-gpu-import")]
        if let CaptureStorage::Gpu(surface) = frame.storage() {
            return gpu::Reduction::publish(
                &mut runtime.reduction,
                &self.settings.admission_coordinator,
                surface,
                fanout,
                &hub,
                frame.metadata().sequence,
                frame.metadata().captured_at,
            );
        }
        fanout.publish_due(
            &hub,
            Some(frame),
            Instant::now(),
            ScreenPublicationHealth::Healthy,
        )?;
        Ok(0)
    }

    fn plane_pool(&mut self) -> &CapturePlanePool {
        self.plane_pool.get_or_insert_with(|| {
            // Return GPU reservations before requesting native CPU storage.
            #[cfg(feature = "screen-gpu-import")]
            for runtime in self.exact_runtimes.iter_mut() {
                runtime.reduction = None;
            }
            CapturePlanePool::with_admission_coordinator(
                self.settings.admission_coordinator.clone(),
            )
        })
    }

    fn analyze(&mut self, frame: CallbackFrame) -> anyhow::Result<CaptureFrame<RawCaptureSurface>> {
        // All advertised formats are 8-bit raw SDR. Without explicit
        // colorimetry, PipeWire raw video defaults to sRGB.
        match frame {
            CallbackFrame::Shared(decoded) => {
                let rgba_len = NegotiatedFormat {
                    width: decoded.width,
                    height: decoded.height,
                    format: PackedVideoFormat::Rgba,
                }
                .byte_len()
                .ok_or(CaptureFrameError::StorageSizeOverflow)?;
                let plane = self
                    .plane_pool()
                    .try_overwrite(rgba_len, |rgba| convert_packed_to_rgba(&decoded, rgba))?;
                drop(decoded.plane);
                self.capture_frame(
                    decoded.captured_at,
                    decoded.width,
                    decoded.height,
                    decoded.crop,
                    decoded.transform,
                    rgba_storage(decoded.width, plane),
                    CaptureColorimetry::SRGB,
                )
            }
            #[cfg(feature = "screen-gpu-import")]
            CallbackFrame::Texture(frame) => {
                self.plane_pool = None;
                self.capture_frame(
                    frame.captured_at,
                    frame.format.width,
                    frame.format.height,
                    frame.crop,
                    frame.transform,
                    frame.storage,
                    CaptureColorimetry::SRGB,
                )
            }
        }
    }

    fn capture_frame(
        &mut self,
        captured_at: Instant,
        width: u32,
        height: u32,
        crop: Option<PixelRect>,
        transform: CaptureRotation,
        storage: CaptureStorage,
        colorimetry: CaptureColorimetry,
    ) -> anyhow::Result<CaptureFrame<RawCaptureSurface>> {
        self.sequence = self.sequence.wrapping_add(1).max(1);
        let storage_extent = PixelExtent::new(width, height)?;
        let signature = WaylandTopologySignature {
            native_extent: Some(storage_extent),
            transform,
            ..self.source.signature.clone()
        };
        let topology = if self.source.signature == signature {
            self.source
                .topology
                .ok_or_else(|| anyhow!("Wayland topology signature had no resolved generation"))?
        } else {
            let topology = self
                .settings
                .activate_topology(&signature, storage_extent, self.source.session_generation)
                .ok_or_else(|| {
                    anyhow!("Wayland capture session became stale during topology activation")
                })?;
            self.source.signature = signature;
            self.source.topology = Some(topology);
            topology
        };
        if topology.native_extent != storage_extent {
            return Err(anyhow!(
                "Wayland frame storage extent disagreed with its resolved topology"
            ));
        }
        let freshness_deadline = self.cadence.freshness_deadline(captured_at)?;
        let (logical_extent, scale) = self
            .source
            .logical_geometry(storage_extent, crop, transform);
        let geometry = CaptureGeometry::new(
            self.source.signature.origin,
            topology.native_extent,
            storage_extent,
            transform,
            crop,
            scale,
        )?;
        let epoch = CaptureEpoch {
            source_id: self.source.signature.source_id.clone(),
            topology_generation: topology.generation,
            session_generation: self.source.session_generation,
        };
        let publication_source = WaylandPublicationSource {
            epoch: epoch.clone(),
            config: ResolvedScreenSourceConfig::new(
                geometry,
                logical_extent,
                ScreenSourceReflection::None,
                CapturePixelFormat::Rgba8,
                colorimetry,
                ScreenBackendResourceIdentity::new(
                    CaptureBackendId::PipeWire,
                    ScreenResourceApi::Cpu,
                    self.source.session_generation,
                    topology.generation,
                ),
            ),
        };
        let frame = CaptureFrame::new(
            CaptureFrameMetadata {
                source_id: epoch.source_id,
                topology_generation: epoch.topology_generation,
                session_generation: epoch.session_generation,
                sequence: self.sequence,
                captured_at,
                fresh_until: freshness_deadline,
                geometry,
                colorimetry,
                cursor: CaptureCursor::default(),
            },
            storage,
            CaptureDamage::default(),
        )?;
        let expected = self
            .settings
            .expected_epoch()
            .ok_or_else(|| anyhow!("Wayland capture epoch is not active"))?;
        frame.validate_epoch(&expected)?;
        self.settings.exact.replace_source_if_current(
            CaptureSessionAuthority::new(self.source.session_generation),
            Some(publication_source),
        );
        Ok(frame)
    }

    fn advance_deadline(&mut self, now: Instant) -> anyhow::Result<()> {
        // A late capture must not shift every subsequent wake. If the next
        // tick is already due, the exchange can deliver its newest frame
        // immediately without replaying the intervening ticks.
        self.next_analysis_at = self
            .next_analysis_at
            .checked_add(self.pacer.next_interval())
            .context("capture clock overflow")?
            .max(now);
        Ok(())
    }
}

impl Drop for WaylandAnalysisState {
    fn drop(&mut self) {
        // Owned sources only ever belong to the current authority (activating
        // a successor displaces the whole ledger), so releasing this
        // session's sources is releasing all of them.
        self.settings
            .exact
            .clear_owned_sources_if_current(CaptureSessionAuthority::new(
                self.source.session_generation,
            ));
    }
}

fn run_analysis_worker(
    exchange: &AnalysisExchange,
    settings: Arc<SharedSettings>,
    source: WaylandSourceMetadata,
    config: CaptureConfig,
    demand: ScreenCaptureDemand,
    cancel: &AtomicBool,
    status_writer: Option<SourceSessionWriter>,
    callback_metrics: &CaptureCallbackMetrics,
    #[cfg(feature = "screen-gpu-import")] command_tx: &LoopSender<WorkerCommand>,
) {
    let mut state = match WaylandAnalysisState::new(settings, source, config, demand) {
        Ok(state) => state,
        Err(error) => {
            warn!(%error, "Failed to start the Wayland screen publication worker");
            return;
        }
    };
    let mut analysis_failure_latched = false;
    let mut exact_failure_latched = false;
    let mut diagnostics_deadline = Instant::now();
    while let Some(event) =
        exchange.wait_for_event(state.next_analysis_at, diagnostics_deadline, cancel)
    {
        let decoded = match event {
            AnalysisEvent::Frame(decoded) => decoded,
            AnalysisEvent::Adoption(adoption) => {
                state.adopt_settings(adoption);
                continue;
            }
            AnalysisEvent::Exact(command) => {
                state.handle_exact_command(command);
                continue;
            }
            AnalysisEvent::Diagnostics => {
                publish_callback_diagnostics(status_writer.as_ref(), callback_metrics);
                diagnostics_deadline = Instant::now() + CAPTURE_DIAGNOSTICS_INTERVAL;
                continue;
            }
        };
        if !state.sync_settings(cancel) {
            return;
        }
        if let Err(error) = state.advance_deadline(Instant::now()) {
            warn!(%error, "Wayland screen analysis cadence deadline is unrepresentable");
            return;
        }
        let frame = match state.analyze(decoded) {
            Ok(frame) => frame,
            Err(error) => {
                latch_wayland_analysis_failure(
                    status_writer.as_ref(),
                    &mut analysis_failure_latched,
                    &error,
                );
                continue;
            }
        };
        let captured_at = frame.metadata().captured_at;
        let fresh_until = frame.metadata().fresh_until;
        match state.publish_exact(&frame) {
            Ok(readback_bytes) => {
                if readback_bytes > 0 {
                    callback_metrics
                        .gpu_readback_bytes
                        .fetch_add(readback_bytes, Ordering::Relaxed);
                }
                exact_failure_latched = false;
                analysis_failure_latched = false;
                if let Some(status) = status_writer.as_ref() {
                    let _ = status.record_sample(captured_at, fresh_until, 1);
                }
            }
            Err(error) => {
                #[cfg(feature = "screen-gpu-import")]
                if error.is::<gpu::Failed>() {
                    let _ = command_tx.send(WorkerCommand::Backend(
                        BackendWorkerCommand::UseSharedMemory {
                            session_generation: state.source.session_generation,
                        },
                    ));
                }
                if !exact_failure_latched {
                    warn!(%error, "Wayland exact publication rejected a frame");
                    exact_failure_latched = true;
                }
                if let Some(status) = status_writer.as_ref() {
                    let _ = status.record_degraded_sample(
                        captured_at,
                        fresh_until,
                        1,
                        SourceIssue::new(
                            "wayland_exact_publication_rejected",
                            error.to_string(),
                            true,
                        ),
                    );
                }
            }
        }
    }
}

fn latch_wayland_analysis_failure(
    status_writer: Option<&SourceSessionWriter>,
    latched: &mut bool,
    error: &anyhow::Error,
) {
    if *latched {
        return;
    }
    warn!(%error, "Wayland screen capture rejected a frame; retaining last good publication");
    if let Some(status) = status_writer {
        status.degraded(SourceIssue::new(
            "wayland_screen_frame_rejected",
            error.to_string(),
            true,
        ));
    }
    *latched = true;
}

fn run_capture_worker(
    settings: Arc<SharedSettings>,
    command_rx: LoopReceiver<WorkerCommand>,
    command_tx: LoopSender<WorkerCommand>,
    token_sink: Option<RestoreTokenSink>,
    flags: WorkerFlags,
    status_writer: Option<SourceSessionWriter>,
    active_session_generation: Arc<AtomicU64>,
) {
    let mut session_generation = active_session_generation.load(Ordering::Acquire);
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            warn!(%error, "Failed to create Wayland capture runtime");
            if let Some(status) = status_writer.as_ref() {
                settings.publish_status_for_session(
                    session_generation,
                    &flags.cancel,
                    status,
                    |status| {
                        status.failed(SourceIssue::new(
                            "wayland_runtime_start_failed",
                            error.to_string(),
                            true,
                        ))
                    },
                );
            }
            return;
        }
    };

    let mut command_rx = Some(command_rx);
    let mut native_extent_override: Option<PixelExtent> = None;
    let mut extent_corrections: u8 = 0;
    loop {
        flags.portal_pending.store(false, Ordering::SeqCst);
        if !wait_for_demand(&flags) {
            return;
        }
        let session_demand_epoch = worker_demand_epoch(flags.demand_state.load(Ordering::Acquire));

        let Some(startup) = settings.snapshot_for_session(session_generation, &flags.cancel) else {
            return;
        };
        flags.portal_pending.store(true, Ordering::SeqCst);
        let portal_result =
            runtime.block_on(open_portal_session_while_demanded(&startup.config, &flags));
        let Some(portal_result) = portal_result else {
            flags.portal_pending.store(false, Ordering::SeqCst);
            if !settings.session_is_current(session_generation, &flags.cancel) {
                return;
            }
            continue;
        };
        let portal = match portal_result {
            Ok(portal) => portal,
            Err(error) => {
                flags.portal_pending.store(false, Ordering::SeqCst);
                if !settings.session_is_current(session_generation, &flags.cancel) {
                    return;
                }
                warn!(%error, "Failed to establish Wayland screencast session");
                if let Some(status) = status_writer.as_ref() {
                    settings.publish_status_for_session(
                        session_generation,
                        &flags.cancel,
                        status,
                        |status| {
                            status.unavailable(
                                SourceIssue::new(
                                    "wayland_portal_unavailable",
                                    error.to_string(),
                                    true,
                                )
                                .with_remediation(
                                    "grant screen-sharing permission in the desktop portal",
                                ),
                            )
                        },
                    );
                }
                if !wait_for_retry(&flags) {
                    return;
                }
                let Some(successor_generation) = settings.begin_successor_session(
                    session_generation,
                    &flags.cancel,
                    &active_session_generation,
                ) else {
                    return;
                };
                session_generation = successor_generation;
                continue;
            }
        };

        if !settings.session_is_current(session_generation, &flags.cancel) {
            return;
        }

        let (portal_guard, portal_remote, restore_token) = portal.into_parts();
        if restore_token != startup.config.restore_token
            && !settings.persist_restore_token_for_session(
                session_generation,
                &flags.cancel,
                restore_token,
                token_sink.as_ref(),
            )
        {
            return;
        }
        // Cleared only after the granted token persists: a re-pick arriving
        // between portal grant and persist would otherwise clear state the
        // worker immediately rewrites, silently reconnecting the old source.
        flags.portal_pending.store(false, Ordering::SeqCst);

        let loop_outcome = run_pipewire_loop(
            &startup.config,
            startup.demand,
            Arc::clone(&settings),
            portal_remote,
            &mut command_rx,
            command_tx.clone(),
            Arc::clone(&flags.cancel),
            session_generation,
            status_writer.clone(),
            native_extent_override,
        );
        settings.invalidate_session(session_generation);
        if let Err(error) = runtime.block_on(portal_guard.close()) {
            warn!(%error, "Wayland screencast session close reported an error");
        }
        if !settings.session_is_current(session_generation, &flags.cancel) {
            return;
        }

        let reason = match loop_outcome {
            Ok(PipeWireLoopExit::Stopped) => return,
            Ok(PipeWireLoopExit::Reselect) => {
                extent_corrections = 0;
                native_extent_override = None;
                info!("Re-opening Wayland screencast source picker");
                continue;
            }
            Ok(PipeWireLoopExit::RequiresNativeExtent(extent)) => {
                if extent_corrections >= 3 {
                    let parking =
                        park_unavailable_worker(&flags.demand_state, session_demand_epoch);
                    warn!(
                        ?extent,
                        "Wayland native extent kept changing; parking capture"
                    );
                    if let Some(status) = status_writer.as_ref() {
                        settings.publish_status_for_session(
                            session_generation,
                            &flags.cancel,
                            status,
                            |status| {
                                status.unavailable(
                                    SourceIssue::new(
                                        "wayland_exact_format_unavailable",
                                        "PipeWire kept fixating new native extents \
                                         during initial negotiation"
                                            .to_owned(),
                                        true,
                                    )
                                    .with_remediation(
                                        "check for display configuration churn and retry",
                                    ),
                                )
                            },
                        );
                    }
                    debug!(?parking, "Settled unavailable Wayland capture demand");
                    extent_corrections = 0;
                    native_extent_override = None;
                    continue;
                }
                extent_corrections += 1;
                native_extent_override = Some(extent);
                info!(
                    ?extent,
                    attempt = extent_corrections,
                    "Adopting native extent fixated by PipeWire for the next \
                     capture session"
                );
                continue;
            }
            Ok(PipeWireLoopExit::Unavailable(reason)) => {
                extent_corrections = 0;
                native_extent_override = None;
                let parking = park_unavailable_worker(&flags.demand_state, session_demand_epoch);
                warn!(%reason, "Wayland screen capture format is unavailable");
                if let Some(status) = status_writer.as_ref() {
                    settings.publish_status_for_session(
                        session_generation,
                        &flags.cancel,
                        status,
                        |status| {
                            status.unavailable(
                                SourceIssue::new(
                                    "wayland_exact_format_unavailable",
                                    reason,
                                    true,
                                )
                                .with_remediation(
                                    "select a capture extent and cadence supported by the PipeWire source",
                                ),
                            )
                        },
                    );
                }
                debug!(?parking, "Settled unavailable Wayland capture demand");
                continue;
            }
            Ok(PipeWireLoopExit::Terminal(reason)) => reason,
            Err(error) => error.to_string(),
        };
        // Any outcome other than a correction ends the discovery dance: the
        // next session lineage re-derives its extent from portal truth so a
        // stale override cannot burn the correction budget or retry a
        // topology that no longer exists.
        extent_corrections = 0;
        native_extent_override = None;
        warn!(%reason, "Wayland screen capture stream terminated; reconnecting");
        if let Some(status) = status_writer.as_ref() {
            settings.publish_status_for_session(
                session_generation,
                &flags.cancel,
                status,
                |status| {
                    status.degraded(SourceIssue::new(
                        "wayland_stream_reconnecting",
                        reason,
                        true,
                    ))
                },
            );
        }
        if !wait_for_retry(&flags) {
            return;
        }
        let Some(successor_generation) = settings.begin_successor_session(
            session_generation,
            &flags.cancel,
            &active_session_generation,
        ) else {
            return;
        };
        session_generation = successor_generation;
    }
}

fn wait_for_demand(flags: &WorkerFlags) -> bool {
    while !flags.cancel.load(Ordering::Acquire) {
        if worker_demanded(&flags.demand_state) {
            return true;
        }
        thread::park_timeout(WORKER_POLL_INTERVAL);
    }
    false
}

fn wait_for_retry(flags: &WorkerFlags) -> bool {
    let deadline = Instant::now()
        .checked_add(RECONNECT_DELAY)
        .unwrap_or_else(Instant::now);
    while !flags.cancel.load(Ordering::Acquire)
        && worker_demanded(&flags.demand_state)
        && Instant::now() < deadline
    {
        thread::park_timeout(
            WORKER_POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())),
        );
    }
    !flags.cancel.load(Ordering::Acquire) && worker_demanded(&flags.demand_state)
}

async fn open_portal_session_while_demanded(
    config: &CaptureConfig,
    flags: &WorkerFlags,
) -> Option<Result<PortalSession, hypercolor_pipewire_interop::PortalError>> {
    let request = PortalRequest {
        restore_token: config.restore_token.clone(),
    };
    tokio::select! {
        result = open_portal_session(&request) => Some(result),
        () = wait_until_worker_inactive(flags) => None,
    }
}

async fn wait_until_worker_inactive(flags: &WorkerFlags) {
    while !flags.cancel.load(Ordering::Acquire) && worker_demanded(&flags.demand_state) {
        tokio::time::sleep(WORKER_POLL_INTERVAL).await;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PipeWireLoopExit {
    Stopped,
    Reselect,
    Terminal(String),
    Unavailable(String),
    /// Initial negotiation fixated a different native extent than requested
    /// (fractionally scaled outputs report logical size through the portal
    /// while the node streams physical pixels). The worker replans the next
    /// session iteration around this extent.
    RequiresNativeExtent(PixelExtent),
}

/// Detect an initial-negotiation fixation whose only disagreement is extent.
///
/// Before the first acknowledgment the worker can restart discovery. Live
/// resizes keep the portal grant and advance the topology on the first frame.
fn initial_native_extent_correction(
    format_state: &Mutex<PipeWireFormatState>,
    negotiated: NegotiatedVideoFormat,
) -> Option<PixelExtent> {
    let state = format_state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.current_acknowledged || state.pending.is_some() || state.restoring.is_some() {
        return None;
    }
    let fixated = PixelExtent::new(negotiated.width, negotiated.height).ok()?;
    (fixated != state.current.extent).then_some(fixated)
}

fn unavailable_format_outcome(current_acknowledged: bool, reason: String) -> PipeWireLoopExit {
    let phase = if current_acknowledged {
        "authoritative"
    } else {
        "initial"
    };
    PipeWireLoopExit::Unavailable(format!(
        "PipeWire rejected the {phase} exact screen format: {reason}"
    ))
}

fn request_pipewire_restoration(
    stream: &StreamControl<'_>,
    format_state: &Mutex<PipeWireFormatState>,
    pending: PendingPipeWireAdoption,
    reason: String,
) -> Result<(), String> {
    if !pending.authority.is_cancelled() && !pending.authority.cancel() {
        return Err("PipeWire adoption claimed commit authority before restoration".to_owned());
    }
    let restore = format_state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .begin_restoring(pending, reason);
    stream
        .update_format(&restore)
        .map_err(|error| format!("failed to request prior PipeWire format: {error}"))
}

fn reject_pipewire_format(
    stream: &StreamControl<'_>,
    user_data: &mut WaylandCaptureUserData,
    format_state: &Mutex<PipeWireFormatState>,
    reason: String,
) -> Option<PipeWireLoopExit> {
    user_data.fence_decoding();
    let (pending, restoring, current_acknowledged) = {
        let mut state = format_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (
            state.pending.take(),
            state.restoring.is_some(),
            state.current_acknowledged,
        )
    };
    if let Some(pending) = pending {
        return request_pipewire_restoration(stream, format_state, pending, reason)
            .err()
            .map(PipeWireLoopExit::Terminal);
    }
    if restoring {
        debug!(%reason, "Ignored stale PipeWire acknowledgment while restoring format");
        return None;
    }
    Some(unavailable_format_outcome(current_acknowledged, reason))
}

fn settle_pipewire_restoration(
    user_data: &mut WaylandCaptureUserData,
    format_state: &Mutex<PipeWireFormatState>,
    frame: NegotiatedFormat,
) -> Result<(), String> {
    let restoring = format_state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .settle_restoration()
        .ok_or_else(|| "PipeWire restoration acknowledgment had no owner".to_owned())?;
    user_data
        .activate_negotiated_format(frame)
        .map_err(|error| format!("failed to reactivate prior PipeWire format: {error}"))?;
    let PendingPipeWireAdoption { done, .. } = restoring.pending;
    let _ = done.send(Err(restoring.failure));
    Ok(())
}

fn terminate_pipewire_loop(
    loop_exit: &Mutex<Option<PipeWireLoopExit>>,
    outcome: PipeWireLoopExit,
) -> CallbackAction {
    let mut exit = loop_exit
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if exit.is_none() {
        *exit = Some(outcome);
    }
    CallbackAction::Quit
}

fn commit_pending_pipewire_adoption(
    stream: &StreamControl<'_>,
    user_data: &mut WaylandCaptureUserData,
    format_state: &Mutex<PipeWireFormatState>,
    negotiated: NegotiatedVideoFormat,
) -> Result<(), String> {
    let Some(pending) = format_state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .pending
        .take()
    else {
        return Ok(());
    };
    if pending.authority.is_cancelled() {
        user_data.fence_decoding();
        return request_pipewire_restoration(
            stream,
            format_state,
            pending,
            "PipeWire format adoption timed out".to_owned(),
        );
    }
    let frame = NegotiatedFormat::from_native(negotiated);
    let callback_buffers = match user_data.prepare_planes(frame) {
        Ok(buffers) => buffers,
        Err(error) => {
            user_data.fence_decoding();
            return request_pipewire_restoration(
                stream,
                format_state,
                pending,
                format!("could not prepare the negotiated PipeWire planes: {error}"),
            );
        }
    };

    let analysis_committed = if pending.analysis.commit() {
        match pending.analysis.done().recv_timeout(WORKER_STOP_TIMEOUT) {
            Ok(committed) => committed,
            Err(_) => {
                pending.authority.cancel_or_wait_for_analysis() == AdoptionSettlement::Committed
            }
        }
    } else {
        pending.authority.cancel();
        false
    };
    if !analysis_committed {
        user_data.fence_decoding();
        return request_pipewire_restoration(
            stream,
            format_state,
            pending,
            "Wayland analysis worker exited during acknowledged adoption".to_owned(),
        );
    }

    let PendingPipeWireAdoption {
        request,
        offer,
        done,
        authority,
        ..
    } = pending;
    if !commit_claimed(&authority, true, || {
        user_data.install_prepared_format(frame, callback_buffers);
        let mut state = format_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.current = request;
        state.current_offer = offer;
        state.current_acknowledged = true;
    }) {
        return Err("PipeWire format install lost its claimed commit authority".to_owned());
    }
    info!(
        width = negotiated.width,
        height = negotiated.height,
        target_fps = request.target_fps,
        "Adopted acknowledged Wayland screen capture format"
    );
    let _ = done.send(Ok(()));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_pipewire_loop(
    config: &CaptureConfig,
    demand: ScreenCaptureDemand,
    settings: Arc<SharedSettings>,
    portal_remote: PortalRemote,
    command_rx: &mut Option<LoopReceiver<WorkerCommand>>,
    command_tx: LoopSender<WorkerCommand>,
    cancel: Arc<AtomicBool>,
    session_generation: u64,
    status_writer: Option<SourceSessionWriter>,
    native_extent_override: Option<PixelExtent>,
) -> anyhow::Result<PipeWireLoopExit> {
    let source =
        WaylandSourceMetadata::from_stream(portal_remote.descriptor(), session_generation)?;
    let exchange = Arc::new(AnalysisExchange::default());
    let callback_metrics = Arc::new(CaptureCallbackMetrics::default());
    let loop_exit = Arc::new(Mutex::new(None::<PipeWireLoopExit>));
    // A fixated native extent from a prior iteration outranks the portal's
    // logical size: scaled outputs stream physical pixels.
    let requested_extent = native_extent_override
        .or(source.signature.logical_extent)
        .unwrap_or_else(default_acquisition_extent);
    let initial_request = PipeWireFormatRequest::new(requested_extent, config);
    let offer = initial_request.offer()?;
    let callback_capacity = NegotiatedFormat {
        width: requested_extent.width(),
        height: requested_extent.height(),
        format: PackedVideoFormat::Rgba,
    }
    .byte_len()
    .ok_or(CaptureFrameError::StorageSizeOverflow)?;
    #[cfg(feature = "screen-gpu-import")]
    let gpu = gpu::Capture::open();
    // When modifiers are offered, wait for fixation to choose either two
    // textures or two CPU planes. Never reserve both at native resolution.
    #[cfg(feature = "screen-gpu-import")]
    let callback_capacity = if gpu.is_some() { 0 } else { callback_capacity };
    let callback_buffers = match DoubleBuffer::try_with_capacity_and_admission(
        callback_capacity,
        &settings.admission_coordinator,
    ) {
        Ok(buffers) => buffers,
        Err(error) => {
            return Ok(unavailable_format_outcome(
                false,
                format!("capture admission rejected extent {requested_extent:?}: {error}"),
            ));
        }
    };
    let decoding_enabled = Arc::new(AtomicBool::new(false));
    let format_state = Arc::new(Mutex::new(PipeWireFormatState {
        current: initial_request,
        current_offer: offer,
        current_acknowledged: false,
        pending: None,
        restoring: None,
    }));

    let handler = WaylandStreamEvents {
        callback: WaylandCaptureUserData::with_buffers(
            Arc::clone(&exchange),
            Arc::clone(&callback_metrics),
            callback_buffers,
            Arc::clone(&decoding_enabled),
            settings.admission_coordinator.clone(),
            #[cfg(feature = "screen-gpu-import")]
            gpu,
        ),
        format_state: Arc::clone(&format_state),
        loop_exit: Arc::clone(&loop_exit),
    };
    let receiver = command_rx
        .take()
        .context("PipeWire command receiver was not returned by the previous stream")?;
    let command_handler = {
        let loop_exit = Arc::clone(&loop_exit);
        let command_exchange = Arc::clone(&exchange);
        let command_format_state = Arc::clone(&format_state);
        let command_decoding_enabled = Arc::clone(&decoding_enabled);
        #[cfg(feature = "screen-gpu-import")]
        let command_metrics = Arc::clone(&callback_metrics);
        move |control: &StreamControl<'_>, command| {
            match command {
                WorkerCommand::Backend(BackendWorkerCommand::SetDemand(demand)) => {
                    let active = demand.is_active();
                    if let Err(error) = control.set_active(active) {
                        warn!(active, %error, "Failed to update PipeWire stream active state");
                    }
                }
                WorkerCommand::Backend(BackendWorkerCommand::Reselect) => {
                    return terminate_pipewire_loop(&loop_exit, PipeWireLoopExit::Reselect);
                }
                WorkerCommand::Exact(command) => {
                    if let Err(command) = command_exchange.send_exact(command) {
                        match *command {
                            CaptureExactCommand::Prepare { completion, .. } => {
                                let _ = completion.send(Err(anyhow!(
                                    "Wayland analysis worker rejected exact publication preparation"
                                )));
                            }
                            CaptureExactCommand::Reap { completion, .. } => {
                                let Some(completion) = completion else {
                                    return CallbackAction::Continue;
                                };
                                let _ = completion.send(Err(anyhow!(
                                    "Wayland analysis worker rejected exact publication retirement"
                                )));
                            }
                        }
                    }
                }
                WorkerCommand::Backend(BackendWorkerCommand::AdoptSettings {
                    adoption_id,
                    adoption,
                    authority,
                }) => {
                    let Some(committed_adoption) = adoption.rendezvous(Some(WORKER_READY_TIMEOUT))
                    else {
                        authority.cancel();
                        return CallbackAction::Continue;
                    };
                    if authority.is_cancelled() {
                        return CallbackAction::Continue;
                    }
                    let (prepared, done) = committed_adoption.into_parts();
                    let pipewire_format = match command_format_state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .prepare_cadence(&prepared.config)
                    {
                        Ok(format) => format,
                        Err(error) => {
                            authority.cancel();
                            let _ = done.send(Err(error));
                            return CallbackAction::Continue;
                        }
                    };
                    let (analysis_adoption, analysis) = begin_capture_settings_adoption(prepared);
                    let finalize_authority = pipewire_format.is_none();
                    let adoption = AnalysisAdoption {
                        adoption: analysis_adoption,
                        authority: Arc::clone(&authority),
                        finalize_authority,
                    };
                    if let Err(error) = command_exchange.prepare_adoption(adoption) {
                        authority.cancel();
                        let _ = done.send(Err(error));
                        return CallbackAction::Continue;
                    }
                    if analysis.wait_ready(WORKER_READY_TIMEOUT).is_err() {
                        authority.cancel();
                        let _ = done.send(Err(
                            "Wayland analysis worker exited before adoption".to_owned()
                        ));
                        return CallbackAction::Continue;
                    }

                    if let Some(PreparedPipeWireFormat { offer, request }) = pipewire_format {
                        let cancellation_done = done.clone();
                        let pending = PendingPipeWireAdoption {
                            id: adoption_id,
                            request,
                            offer,
                            analysis,
                            done,
                            authority: Arc::clone(&authority),
                        };
                        let update_offer = pending.offer;
                        let armed = authority.prepare_if_open(|| {
                            command_decoding_enabled.store(false, Ordering::Release);
                            command_exchange.discard_latest_frame();
                            command_format_state
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .pending = Some(pending);
                        });
                        if armed.is_none() {
                            let _ = cancellation_done.send(Err(
                                "Wayland format adoption was cancelled before negotiation"
                                    .to_owned(),
                            ));
                            return CallbackAction::Continue;
                        }
                        if let Err(error) = control.update_format(&update_offer) {
                            let pending = command_format_state
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .cancel(adoption_id)
                                .expect("failed PipeWire update retains pending adoption");
                            command_decoding_enabled.store(false, Ordering::Release);
                            command_exchange.discard_latest_frame();
                            if let Err(restore_error) = request_pipewire_restoration(
                                control,
                                &command_format_state,
                                pending,
                                error.to_string(),
                            ) {
                                return terminate_pipewire_loop(
                                    &loop_exit,
                                    PipeWireLoopExit::Terminal(restore_error),
                                );
                            }
                        }
                        return CallbackAction::Continue;
                    }

                    if !analysis.commit() {
                        authority.cancel();
                        let _ = done.send(Err(
                            "Wayland analysis worker exited during adoption".to_owned()
                        ));
                        return CallbackAction::Continue;
                    }
                    let committed = match analysis.done().recv_timeout(WORKER_STOP_TIMEOUT) {
                        Ok(committed) => committed,
                        Err(_) => {
                            authority.cancel_or_wait_for_commit() == AdoptionSettlement::Committed
                        }
                    };
                    if committed {
                        let _ = done.send(Ok(()));
                    } else {
                        let _ = done.send(Err(
                            "Wayland analysis adoption lost commit authority".to_owned()
                        ));
                    }
                }
                WorkerCommand::Backend(BackendWorkerCommand::CancelAdoption { adoption_id }) => {
                    let (pending, already_restoring) = {
                        let mut state = command_format_state
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let pending = state.cancel(adoption_id);
                        (pending, state.restoring_id() == Some(adoption_id))
                    };
                    if let Some(pending) = pending {
                        command_decoding_enabled.store(false, Ordering::Release);
                        command_exchange.discard_latest_frame();
                        if let Err(reason) = request_pipewire_restoration(
                            control,
                            &command_format_state,
                            pending,
                            "PipeWire format adoption timed out".to_owned(),
                        ) {
                            return terminate_pipewire_loop(
                                &loop_exit,
                                PipeWireLoopExit::Terminal(reason),
                            );
                        }
                    } else if !already_restoring {
                        debug!(
                            adoption_id,
                            "Ignored stale Wayland format-adoption cancellation"
                        );
                    }
                }
                #[cfg(feature = "screen-gpu-import")]
                WorkerCommand::Backend(BackendWorkerCommand::UseSharedMemory {
                    session_generation: requested,
                }) => {
                    if requested == session_generation && control.dma_buf_modifier().is_some() {
                        command_decoding_enabled.store(false, Ordering::Release);
                        command_exchange.discard_latest_frame();
                        return request_shared_memory(
                            control,
                            &command_format_state,
                            &loop_exit,
                            &command_metrics,
                        );
                    }
                }
                WorkerCommand::Backend(BackendWorkerCommand::AnalysisExited) => {
                    return terminate_pipewire_loop(
                        &loop_exit,
                        PipeWireLoopExit::Terminal("Wayland analysis worker panicked".to_owned()),
                    );
                }
                WorkerCommand::Stop => {
                    return terminate_pipewire_loop(&loop_exit, PipeWireLoopExit::Stopped);
                }
            }
            CallbackAction::Continue
        }
    };
    let mut session =
        match connect_stream(portal_remote, &offer, receiver, handler, command_handler) {
            Ok(session) => session,
            Err(error) => {
                let (error, receiver) = error.into_parts();
                *command_rx = Some(receiver);
                return Err(error.into());
            }
        };

    let analysis_exchange = Arc::clone(&exchange);
    let analysis_metrics = Arc::clone(&callback_metrics);
    let analysis_cancel = Arc::clone(&cancel);
    let analysis_config = config.clone();
    let analysis_demand = demand;
    let analysis_spawn = spawn_worker(
        thread::Builder::new().name("hypercolor-screen-analysis".to_owned()),
        move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_analysis_worker(
                    &analysis_exchange,
                    settings,
                    source,
                    analysis_config,
                    analysis_demand,
                    &analysis_cancel,
                    status_writer,
                    &analysis_metrics,
                    #[cfg(feature = "screen-gpu-import")]
                    &command_tx,
                );
            }));
            if result.is_err() {
                let _ =
                    command_tx.send(WorkerCommand::Backend(BackendWorkerCommand::AnalysisExited));
            }
        },
    );
    let analysis_handle = match analysis_spawn {
        Ok(handle) => handle,
        Err(error) => {
            exchange.stop();
            let (receiver, disconnect_result) = session.disconnect();
            *command_rx = Some(receiver);
            let spawn_error =
                anyhow::Error::new(error).context("failed to spawn Wayland screen analysis worker");
            return match disconnect_result {
                Ok(()) => Err(spawn_error),
                Err(disconnect_error) => Err(spawn_error.context(format!(
                    "PipeWire stream disconnect after analysis spawn failure also failed: \
                     {disconnect_error}"
                ))),
            };
        }
    };

    let run_result = session.run();
    exchange.stop();
    let (receiver, disconnect_result) = session.disconnect();
    *command_rx = Some(receiver);
    analysis_handle
        .join()
        .map_err(|panic| anyhow!("Wayland analysis worker join failed: {panic:?}"))?;
    run_result
        .and(disconnect_result)
        .context("PipeWire stream session failed")?;
    let metrics = callback_metrics.snapshot();
    debug!(
        copied_frames = metrics.copied_frames,
        dropped_frames = metrics.dropped_frames,
        copied_bytes = metrics.copied_bytes,
        "Wayland capture callback totals"
    );
    Ok(loop_exit
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .unwrap_or_else(|| {
            PipeWireLoopExit::Terminal("PipeWire main loop exited unexpectedly".to_owned())
        }))
}

fn convert_packed_to_rgba(decoded: &DecodedChunk, rgba: &mut [u8]) {
    let width = usize::try_from(decoded.width).expect("validated width fits usize");
    let height = usize::try_from(decoded.height).expect("validated height fits usize");
    let source_row_bytes = width * decoded.format.bytes_per_pixel();
    let destination_row_bytes = width * 4;
    for row in 0..height {
        let source_start = row * source_row_bytes;
        let destination_start = row * destination_row_bytes;
        convert_row_to_rgba(
            &decoded.bytes()[source_start..source_start + source_row_bytes],
            &mut rgba[destination_start..destination_start + destination_row_bytes],
            decoded.format,
        );
    }
}

fn convert_row_to_rgba(src: &[u8], dst: &mut [u8], format: PackedVideoFormat) {
    match format {
        PackedVideoFormat::Rgba => {
            dst.copy_from_slice(src);
        }
        PackedVideoFormat::Bgra => {
            for (src_px, dst_px) in src
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                dst_px[0] = src_px[2];
                dst_px[1] = src_px[1];
                dst_px[2] = src_px[0];
                dst_px[3] = src_px[3];
            }
        }
        PackedVideoFormat::Rgbx => {
            for (src_px, dst_px) in src
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                dst_px[0] = src_px[0];
                dst_px[1] = src_px[1];
                dst_px[2] = src_px[2];
                dst_px[3] = 255;
            }
        }
        PackedVideoFormat::Bgrx => {
            for (src_px, dst_px) in src
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                dst_px[0] = src_px[2];
                dst_px[1] = src_px[1];
                dst_px[2] = src_px[0];
                dst_px[3] = 255;
            }
        }
        PackedVideoFormat::Argb => {
            for (src_px, dst_px) in src
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                dst_px[0] = src_px[1];
                dst_px[1] = src_px[2];
                dst_px[2] = src_px[3];
                dst_px[3] = src_px[0];
            }
        }
        PackedVideoFormat::Abgr => {
            for (src_px, dst_px) in src
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                dst_px[0] = src_px[3];
                dst_px[1] = src_px[2];
                dst_px[2] = src_px[1];
                dst_px[3] = src_px[0];
            }
        }
        PackedVideoFormat::Xrgb => {
            for (src_px, dst_px) in src
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                dst_px[0] = src_px[1];
                dst_px[1] = src_px[2];
                dst_px[2] = src_px[3];
                dst_px[3] = 255;
            }
        }
        PackedVideoFormat::Xbgr => {
            for (src_px, dst_px) in src
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                dst_px[0] = src_px[3];
                dst_px[1] = src_px[2];
                dst_px[2] = src_px[1];
                dst_px[3] = 255;
            }
        }
        PackedVideoFormat::Rgb => {
            for (src_px, dst_px) in src
                .as_chunks::<3>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                dst_px[0] = src_px[0];
                dst_px[1] = src_px[1];
                dst_px[2] = src_px[2];
                dst_px[3] = 255;
            }
        }
        PackedVideoFormat::Bgr => {
            for (src_px, dst_px) in src
                .as_chunks::<3>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                dst_px[0] = src_px[2];
                dst_px[1] = src_px[1];
                dst_px[2] = src_px[0];
                dst_px[3] = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests;
