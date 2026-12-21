use std::alloc::Layout;
use std::mem::size_of;
use std::num::NonZeroU32;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::E_OUTOFMEMORY;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_ASYNC_GETDATA_DONOTFLUSH, D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_TEXTURE2D_DESC,
    ID3D11Device, ID3D11DeviceContext, ID3D11Query, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::BOOL;

use super::{
    BYTES_PER_PIXEL, CaptureMetadata, MappedTexture, RetainedDesktop, checked_rgba_len,
    classify_windows_error, create_staging_texture,
};
use crate::{
    CaptureError, CaptureExtent, CaptureLane, CaptureResult, CpuDesktopFrame,
    CpuDesktopReadbackResourceQuote, DisplayRotation, GpuAdapterLuid, GpuSurfaceSourceColorSpace,
};

struct PendingReadback {
    metadata: CaptureMetadata,
}

struct ReadbackSlot {
    staging: ID3D11Texture2D,
    query: ID3D11Query,
    pending: Option<PendingReadback>,
    progress_kicked: bool,
}

/// Fixed-capacity asynchronous native BGRA readback prepared for one session.
pub struct PreparedCpuDesktopReadback {
    source_id: Arc<str>,
    topology_generation: u64,
    duplication_generation: u64,
    adapter_luid: GpuAdapterLuid,
    source_extent: CaptureExtent,
    source_rotation: DisplayRotation,
    source_color_space: GpuSurfaceSourceColorSpace,
    context: ID3D11DeviceContext,
    slots: Box<[ReadbackSlot]>,
    write_index: usize,
    read_index: usize,
    frame_pool: Arc<Mutex<Vec<Vec<u8>>>>,
    allocation_byte_len: u64,
    metadata_byte_len: u64,
    retained_byte_len: u64,
    mapped_byte_len: u64,
    last_submitted_sequence: Option<u64>,
}

impl std::fmt::Debug for PreparedCpuDesktopReadback {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedCpuDesktopReadback")
            .field("source_id", &self.source_id)
            .field("topology_generation", &self.topology_generation)
            .field("duplication_generation", &self.duplication_generation)
            .field("adapter_luid", &self.adapter_luid)
            .field("source_extent", &self.source_extent)
            .field("slot_count", &self.slots.len())
            .field("allocation_byte_len", &self.allocation_byte_len)
            .field("metadata_byte_len", &self.metadata_byte_len)
            .field("mapped_byte_len", &self.mapped_byte_len)
            .finish_non_exhaustive()
    }
}

impl PreparedCpuDesktopReadback {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        source_id: Arc<str>,
        topology_generation: u64,
        duplication_generation: u64,
        adapter_luid: GpuAdapterLuid,
        source_extent: CaptureExtent,
        source_rotation: DisplayRotation,
        source_color_space: GpuSurfaceSourceColorSpace,
        slot_count: NonZeroU32,
    ) -> CaptureResult<Self> {
        let quote = CpuDesktopReadbackResourceQuote::try_new(source_extent, slot_count)?;
        let frame_bytes = quote.frame_byte_len();
        let slot_count =
            usize::try_from(slot_count.get()).map_err(|_| CaptureError::ResourceExhausted {
                operation: "allocate native CPU readback slots",
                requested_bytes: usize::MAX,
            })?;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: source_extent.width(),
            Height: source_extent.height(),
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..D3D11_TEXTURE2D_DESC::default()
        };
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(slot_count)
            .map_err(|_| CaptureError::ResourceExhausted {
                operation: "allocate native CPU readback slots",
                requested_bytes: slot_count.saturating_mul(size_of::<ReadbackSlot>()),
            })?;
        for _ in 0..slot_count {
            slots.push(ReadbackSlot {
                staging: create_staging_texture(device, &desc)?,
                query: create_event_query(device)?,
                pending: None,
                progress_kicked: false,
            });
        }
        let slots = slots.into_boxed_slice();

        let mut buffers = Vec::new();
        buffers
            .try_reserve_exact(slot_count)
            .map_err(|_| CaptureError::ResourceExhausted {
                operation: "allocate native CPU frame pool",
                requested_bytes: slot_count.saturating_mul(size_of::<Vec<u8>>()),
            })?;
        for _ in 0..slot_count {
            let mut buffer = Vec::new();
            buffer
                .try_reserve_exact(frame_bytes)
                .map_err(|_| CaptureError::ResourceExhausted {
                    operation: "allocate native CPU capture frame",
                    requested_bytes: frame_bytes,
                })?;
            buffer.resize(frame_bytes, 0);
            let mut buffer = buffer.into_boxed_slice().into_vec();
            buffer.clear();
            buffers.push(buffer);
        }
        let buffers = buffers.into_boxed_slice().into_vec();

        Ok(Self {
            source_id,
            topology_generation,
            duplication_generation,
            adapter_luid,
            source_extent,
            source_rotation,
            source_color_space,
            context: context.clone(),
            slots,
            write_index: 0,
            read_index: 0,
            frame_pool: Arc::new(Mutex::new(buffers)),
            allocation_byte_len: quote.allocation_byte_len(),
            metadata_byte_len: quote.metadata_byte_len(),
            retained_byte_len: quote.retained_byte_len(),
            mapped_byte_len: 0,
            last_submitted_sequence: None,
        })
    }

    /// Fixed number of independently pending GPU readbacks.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// Checked bytes reserved by staging textures and pooled output planes.
    #[must_use]
    pub const fn allocation_byte_len(&self) -> u64 {
        self.allocation_byte_len
    }

    /// Rust-owned slot array, frame-pool array, and pool payload.
    #[must_use]
    pub const fn metadata_byte_len(&self) -> u64 {
        self.metadata_byte_len
    }

    /// Logical staging/output bytes plus Rust-owned metadata.
    #[must_use]
    pub const fn retained_byte_len(&self) -> u64 {
        self.retained_byte_len
    }

    #[cfg(test)]
    pub(super) fn actual_metadata_byte_len_for_test(&self) -> u64 {
        let pool = self
            .frame_pool
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        checked_heap_payload_bytes::<ReadbackSlot>(
            self.slots.len(),
            "account prepared native CPU readback slots",
        )
        .and_then(|bytes| {
            checked_heap_payload_bytes::<Vec<u8>>(
                pool.capacity(),
                "account prepared native CPU frame-pool slots",
            )
            .and_then(|buffers| {
                bytes
                    .checked_add(buffers)
                    .ok_or(CaptureError::ResourceExhausted {
                        operation: "account prepared native CPU readback metadata",
                        requested_bytes: usize::MAX,
                    })
            })
        })
        .and_then(|bytes| {
            checked_arc_allocation_bytes::<Mutex<Vec<Vec<u8>>>>(
                "account prepared native CPU frame-pool owner",
            )
            .ok()
            .and_then(|pool| bytes.checked_add(pool))
            .ok_or(CaptureError::ResourceExhausted {
                operation: "account prepared native CPU readback metadata",
                requested_bytes: usize::MAX,
            })
        })
        .expect("prepared native CPU metadata was quoted before allocation")
    }

    #[cfg(test)]
    pub(super) fn actual_allocation_byte_len_for_test(&self) -> u64 {
        let frame_bytes = checked_rgba_len(
            self.source_extent.width(),
            self.source_extent.height(),
            "account prepared native CPU capture frames",
        )
        .expect("prepared native CPU frame geometry was quoted before allocation");
        let staging_bytes = u64::try_from(frame_bytes)
            .ok()
            .and_then(|bytes| {
                u64::try_from(self.slots.len())
                    .ok()
                    .and_then(|slots| bytes.checked_mul(slots))
            })
            .expect("prepared native CPU staging bytes were quoted before allocation");
        let output_bytes = self
            .frame_pool
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .try_fold(0_u64, |total, buffer| {
                u64::try_from(buffer.capacity())
                    .ok()
                    .and_then(|bytes| total.checked_add(bytes))
            })
            .expect("prepared native CPU output bytes were quoted before allocation");
        staging_bytes
            .checked_add(output_bytes)
            .expect("prepared native CPU allocation bytes were quoted before allocation")
    }

    #[cfg(test)]
    pub(super) fn frame_pool_capacity_for_test(&self) -> usize {
        self.frame_pool
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .capacity()
    }

    #[cfg(test)]
    pub(super) fn frame_plane_capacities_for_test(&self) -> Box<[usize]> {
        self.frame_pool
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(Vec::capacity)
            .collect()
    }

    /// Cumulative bytes copied from mapped staging surfaces.
    #[must_use]
    pub const fn mapped_byte_len(&self) -> u64 {
        self.mapped_byte_len
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn matches_source(
        &self,
        source_id: &str,
        topology_generation: u64,
        duplication_generation: u64,
        adapter_luid: GpuAdapterLuid,
        source_extent: CaptureExtent,
        source_rotation: DisplayRotation,
        source_color_space: GpuSurfaceSourceColorSpace,
    ) -> bool {
        self.source_id.as_ref() == source_id
            && self.topology_generation == topology_generation
            && self.duplication_generation == duplication_generation
            && self.adapter_luid == adapter_luid
            && self.source_extent == source_extent
            && self.source_rotation == source_rotation
            && self.source_color_space == source_color_space
    }

    pub(super) fn submit(&mut self, clean: &RetainedDesktop) -> CaptureResult<bool> {
        let slot = &mut self.slots[self.write_index];
        if slot.pending.is_some() {
            return Ok(false);
        }
        let mut observed = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: GetDesc fills caller-owned storage and cannot fail.
        unsafe { clean.texture.GetDesc(&mut observed) };
        if observed.Width != self.source_extent.width()
            || observed.Height != self.source_extent.height()
            || observed.Format != DXGI_FORMAT_B8G8R8A8_UNORM
        {
            return Err(CaptureError::GpuSurfacePlanInvalidated);
        }
        // SAFETY: staging and clean share exact geometry and format.
        unsafe {
            self.context.CopyResource(&slot.staging, &clean.texture);
            self.context.End(&slot.query);
        }
        slot.pending = Some(PendingReadback {
            metadata: clean.metadata.clone(),
        });
        self.last_submitted_sequence = Some(clean.metadata.sequence);
        slot.progress_kicked = false;
        self.write_index = (self.write_index + 1) % self.slots.len();
        Ok(true)
    }

    pub(super) fn needs_progress(&self, clean: Option<&RetainedDesktop>) -> bool {
        self.has_pending() || clean.is_some_and(|clean| self.should_submit(clean))
    }

    pub(super) fn should_submit(&self, clean: &RetainedDesktop) -> bool {
        self.last_submitted_sequence != Some(clean.metadata.sequence)
    }

    /// Whether at least one submitted readback still awaits mapping.
    #[must_use]
    pub fn has_pending(&self) -> bool {
        self.slots.iter().any(|slot| slot.pending.is_some())
    }

    pub(super) fn poll(&mut self) -> CaptureLane<CpuDesktopFrame> {
        match self.poll_inner() {
            Ok(outcome) => outcome,
            Err(error) => CaptureLane::Failed(error),
        }
    }

    fn poll_inner(&mut self) -> CaptureResult<CaptureLane<CpuDesktopFrame>> {
        let slot = &mut self.slots[self.read_index];
        if slot.pending.is_none() {
            return Ok(CaptureLane::Idle);
        }
        let mut ready = BOOL::default();
        let flags = if slot.progress_kicked {
            D3D11_ASYNC_GETDATA_DONOTFLUSH.0.cast_unsigned()
        } else {
            slot.progress_kicked = true;
            0
        };
        // SAFETY: the event query is live and ready is valid BOOL storage.
        unsafe {
            self.context.GetData(
                &slot.query,
                Some((&raw mut ready).cast()),
                u32::try_from(size_of::<BOOL>()).unwrap_or(u32::MAX),
                flags,
            )
        }
        .map_err(|source| classify_windows_error("poll native CPU readback", source))?;
        if !ready.as_bool() {
            return Ok(CaptureLane::Idle);
        }

        let Some(mut bgra) = self
            .frame_pool
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop()
        else {
            return Ok(CaptureLane::Busy);
        };
        let copy = copy_mapped_rows(&self.context, &slot.staging, self.source_extent, &mut bgra);
        if let Err(error) = copy {
            bgra.clear();
            self.frame_pool
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(bgra);
            return Err(error);
        }
        let pending = slot
            .pending
            .take()
            .expect("a ready native CPU query has pending metadata");
        slot.progress_kicked = false;
        self.read_index = (self.read_index + 1) % self.slots.len();
        self.mapped_byte_len = self
            .mapped_byte_len
            .saturating_add(u64::try_from(bgra.len()).unwrap_or(u64::MAX));
        let metadata = pending.metadata;
        Ok(CaptureLane::Ready(CpuDesktopFrame::new(
            metadata.source_id,
            metadata.topology_generation,
            self.duplication_generation,
            metadata.sequence,
            metadata.captured_at,
            metadata.cursor,
            metadata.source_width,
            metadata.source_height,
            metadata.origin_x,
            metadata.origin_y,
            metadata.rotation,
            metadata.source_color_space,
            bgra,
            Arc::clone(&self.frame_pool),
        )))
    }
}

pub(crate) fn cpu_readback_metadata_byte_len(slot_count: NonZeroU32) -> CaptureResult<u64> {
    let slot_count =
        usize::try_from(slot_count.get()).map_err(|_| CaptureError::ResourceExhausted {
            operation: "quote native CPU readback metadata",
            requested_bytes: usize::MAX,
        })?;
    checked_heap_payload_bytes::<ReadbackSlot>(slot_count, "quote native CPU readback slots")?
        .checked_add(checked_heap_payload_bytes::<Vec<u8>>(
            slot_count,
            "quote native CPU frame-pool slots",
        )?)
        .and_then(|bytes| {
            checked_arc_allocation_bytes::<Mutex<Vec<Vec<u8>>>>("quote native CPU frame-pool owner")
                .ok()
                .and_then(|pool| bytes.checked_add(pool))
        })
        .ok_or(CaptureError::ResourceExhausted {
            operation: "quote native CPU readback metadata",
            requested_bytes: usize::MAX,
        })
}

fn checked_heap_payload_bytes<T>(count: usize, operation: &'static str) -> CaptureResult<u64> {
    count
        .checked_mul(size_of::<T>())
        .and_then(|bytes| u64::try_from(bytes).ok())
        .ok_or(CaptureError::ResourceExhausted {
            operation,
            requested_bytes: usize::MAX,
        })
}

fn checked_arc_allocation_bytes<T>(operation: &'static str) -> CaptureResult<u64> {
    let (layout, _) = Layout::new::<[AtomicUsize; 2]>()
        .extend(Layout::new::<T>())
        .map_err(|_| CaptureError::ResourceExhausted {
            operation,
            requested_bytes: usize::MAX,
        })?;
    u64::try_from(layout.pad_to_align().size()).map_err(|_| CaptureError::ResourceExhausted {
        operation,
        requested_bytes: usize::MAX,
    })
}

fn create_event_query(device: &ID3D11Device) -> CaptureResult<ID3D11Query> {
    let desc = D3D11_QUERY_DESC {
        Query: D3D11_QUERY_EVENT,
        MiscFlags: 0,
    };
    let mut query = None;
    // SAFETY: the query descriptor and out-pointer remain live.
    unsafe { device.CreateQuery(&desc, Some(&mut query)) }.map_err(|source| {
        if source.code() == E_OUTOFMEMORY {
            CaptureError::ResourceExhausted {
                operation: "create native CPU readback query",
                requested_bytes: size_of::<D3D11_QUERY_DESC>(),
            }
        } else {
            classify_windows_error("create native CPU readback query", source)
        }
    })?;
    query.ok_or_else(|| {
        CaptureError::windows(
            "create native CPU readback query",
            "D3D11 returned no query",
        )
    })
}

fn copy_mapped_rows(
    context: &ID3D11DeviceContext,
    staging: &ID3D11Texture2D,
    extent: CaptureExtent,
    bgra: &mut Vec<u8>,
) -> CaptureResult<()> {
    let output_len = checked_rgba_len(extent.width(), extent.height(), "copy native CPU readback")?;
    if bgra.capacity() < output_len {
        return Err(CaptureError::ResourceExhausted {
            operation: "reuse native CPU capture frame",
            requested_bytes: output_len,
        });
    }
    let mapped = MappedTexture::map(context, staging)?;
    let rows = mapped.rows(extent.width(), extent.height())?;
    let row_bytes = extent.width() as usize * BYTES_PER_PIXEL;
    bgra.resize(output_len, 0);
    for row in 0..extent.height() as usize {
        let source = row * rows.row_pitch;
        let target = row * row_bytes;
        bgra[target..target + row_bytes].copy_from_slice(&rows.bytes[source..source + row_bytes]);
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn packed_readback_for_test(
    bgra: &[u8],
    width: u32,
    height: u32,
) -> CaptureResult<CpuDesktopFrame> {
    let (device, context) = super::gpu_reduction::test_device()
        .map_err(|error| CaptureError::windows("create CPU readback fixture", error))?;
    let source = super::gpu_reduction::test_source(&device, bgra, width, height)
        .map_err(|error| CaptureError::windows("create CPU readback fixture source", error))?;
    let metadata = test_metadata(width, height, 1);
    let clean = RetainedDesktop {
        srv: super::gpu_reduction::create_srv(&device, &source)
            .map_err(|error| CaptureError::windows("create CPU readback fixture view", error))?,
        texture: source,
        metadata,
        _resource_lease: None,
    };
    let mut readback = PreparedCpuDesktopReadback::prepare(
        &device,
        &context,
        Arc::from("fixture:cpu-readback"),
        3,
        5,
        GpuAdapterLuid::new(0, 0),
        CaptureExtent::try_new(width, height)?,
        DisplayRotation::Identity,
        GpuSurfaceSourceColorSpace::RgbFullG22P709,
        NonZeroU32::MIN,
    )?;
    assert!(readback.submit(&clean)?);
    await_frame(&mut readback)
}

#[cfg(test)]
pub(super) struct CpuReadbackPoolProof {
    pub(super) busy: bool,
    pub(super) mapped_while_busy: u64,
    pub(super) final_mapped: u64,
    pub(super) pool_capacity: usize,
    pub(super) plane_capacities: Box<[usize]>,
}

#[cfg(test)]
pub(super) fn retained_frame_exhausts_bounded_pool_for_test() -> CaptureResult<CpuReadbackPoolProof>
{
    let (device, context) = super::gpu_reduction::test_device()
        .map_err(|error| CaptureError::windows("create CPU pool fixture", error))?;
    let pixels = [10, 20, 30, 0xFF].repeat(15);
    let source = super::gpu_reduction::test_source(&device, &pixels, 5, 3)
        .map_err(|error| CaptureError::windows("create CPU pool fixture source", error))?;
    let mut clean = RetainedDesktop {
        srv: super::gpu_reduction::create_srv(&device, &source)
            .map_err(|error| CaptureError::windows("create CPU pool fixture view", error))?,
        texture: source,
        metadata: test_metadata(5, 3, 1),
        _resource_lease: None,
    };
    let mut readback = PreparedCpuDesktopReadback::prepare(
        &device,
        &context,
        Arc::from("fixture:cpu-readback"),
        3,
        5,
        GpuAdapterLuid::new(0, 0),
        CaptureExtent::try_new(5, 3)?,
        DisplayRotation::Identity,
        GpuSurfaceSourceColorSpace::RgbFullG22P709,
        NonZeroU32::MIN,
    )?;
    assert!(readback.submit(&clean)?);
    let first = await_frame(&mut readback)?;
    let first_mapped = readback.mapped_byte_len();

    clean.metadata = test_metadata(5, 3, 2);
    assert!(readback.submit(&clean)?);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let busy = loop {
        match readback.poll() {
            CaptureLane::Busy => break true,
            CaptureLane::Idle if std::time::Instant::now() < deadline => {
                std::thread::yield_now();
            }
            CaptureLane::Failed(error) => return Err(error),
            CaptureLane::Ready(_) => break false,
            CaptureLane::Idle | CaptureLane::NotRequested => {
                return Err(CaptureError::windows(
                    "poll CPU pool fixture",
                    "readback did not complete within two seconds",
                ));
            }
        }
    };
    let still_mapped = readback.mapped_byte_len();
    drop(first);
    let second = await_frame(&mut readback)?;
    drop(second);
    Ok(CpuReadbackPoolProof {
        busy,
        mapped_while_busy: still_mapped.saturating_sub(first_mapped),
        final_mapped: readback.mapped_byte_len(),
        pool_capacity: readback.frame_pool_capacity_for_test(),
        plane_capacities: readback.frame_plane_capacities_for_test(),
    })
}

#[cfg(test)]
pub(super) struct HybridSequenceProof {
    pub(super) gpu_sequence: u64,
    pub(super) cpu_sequence: u64,
    pub(super) gpu_captured_at: std::time::Instant,
    pub(super) cpu_captured_at: std::time::Instant,
    pub(super) gpu_source_id: Arc<str>,
    pub(super) cpu_source_id: String,
    pub(super) gpu_duplication_generation: u64,
    pub(super) cpu_duplication_generation: u64,
}

#[cfg(test)]
pub(super) fn hybrid_sequence_proof_for_test() -> CaptureResult<HybridSequenceProof> {
    use std::num::NonZeroU64;

    use crate::{
        CaptureRegion, GpuSurfaceAdmission, GpuSurfacePlanGeneration, GpuSurfacePublishOutcome,
    };

    let (device, context) = super::gpu_reduction::test_device()
        .map_err(|error| CaptureError::windows("create hybrid pump fixture", error))?;
    let width = 7;
    let height = 5;
    let pixels = [17, 83, 149, 0xFF].repeat((width * height) as usize);
    let source = super::gpu_reduction::test_source(&device, &pixels, width, height)
        .map_err(|error| CaptureError::windows("create hybrid pump fixture source", error))?;
    let mut metadata = test_metadata(width, height, 71);
    metadata.captured_at = std::time::Instant::now();
    let clean = RetainedDesktop {
        srv: super::gpu_reduction::create_srv(&device, &source)
            .map_err(|error| CaptureError::windows("create hybrid pump fixture view", error))?,
        texture: source,
        metadata,
        _resource_lease: None,
    };
    let source_extent = CaptureExtent::try_new(width, height)?;
    let descriptor = super::gpu_surface::fixture::descriptor(
        73,
        CaptureRegion::full(width, height),
        source_extent,
    );
    let adapter_luid = GpuAdapterLuid::new(0, 0);
    let duplication_generation = 5;
    let mut gpu = super::PreparedGpuSurfacePlan::prepare(
        &device,
        &context,
        GpuSurfacePlanGeneration::new(
            NonZeroU64::new(79).expect("fixture plan generation is non-zero"),
        ),
        Arc::clone(&clean.metadata.source_id),
        clean.metadata.topology_generation,
        duplication_generation,
        adapter_luid,
        source_extent,
        source_extent,
        DisplayRotation::Identity,
        GpuSurfaceSourceColorSpace::RgbFullG22P709,
        std::slice::from_ref(&descriptor),
        GpuSurfaceAdmission::new(
            u64::MAX,
            NonZeroU32::new(2).expect("fixture GPU slot count is non-zero"),
        ),
    )?;
    let mut cpu = PreparedCpuDesktopReadback::prepare(
        &device,
        &context,
        Arc::clone(&clean.metadata.source_id),
        clean.metadata.topology_generation,
        duplication_generation,
        adapter_luid,
        source_extent,
        DisplayRotation::Identity,
        GpuSurfaceSourceColorSpace::RgbFullG22P709,
        NonZeroU32::MIN,
    )?;
    let mut report = super::CapturePumpReport {
        acquired: true,
        gpu: CaptureLane::Idle,
        reduction: CaptureLane::Idle,
        cpu: CaptureLane::Idle,
    };
    let mut publication = None;
    report.gpu = match gpu.publish_with_feedback(&clean, None, duplication_generation, |outcome| {
        if let GpuSurfacePublishOutcome::Published(published) = outcome {
            publication = Some(published);
        }
        super::GpuSurfacePublicationDisposition::Accepted
    }) {
        Ok(info) => CaptureLane::Ready(info),
        Err(error) => CaptureLane::Failed(error),
    };
    assert!(!cpu.has_pending());
    assert!(!cpu.needs_progress(None));
    assert!(cpu.needs_progress(Some(&clean)));
    super::advance_cpu_clean(&clean, Some(&mut cpu), &mut report.cpu);
    let publication = publication.ok_or_else(|| {
        CaptureError::windows(
            "publish hybrid pump fixture",
            "GPU lane emitted no publication",
        )
    })?;
    if let CaptureLane::Failed(error) = report.gpu {
        return Err(error);
    }
    let frame = match report.cpu {
        CaptureLane::Ready(frame) => frame,
        CaptureLane::Failed(error) => return Err(error),
        CaptureLane::Idle | CaptureLane::Busy => await_frame(&mut cpu)?,
        CaptureLane::NotRequested => {
            return Err(CaptureError::windows(
                "read hybrid pump fixture",
                "CPU lane was not requested",
            ));
        }
    };
    assert!(!cpu.needs_progress(Some(&clean)));
    let provenance = publication.provenance();
    Ok(HybridSequenceProof {
        gpu_sequence: provenance.source_sequence,
        cpu_sequence: frame.sequence(),
        gpu_captured_at: provenance.captured_at,
        cpu_captured_at: frame.captured_at(),
        gpu_source_id: Arc::clone(&provenance.source_id),
        cpu_source_id: frame.source_id().to_owned(),
        gpu_duplication_generation: provenance.duplication_generation,
        cpu_duplication_generation: frame.duplication_generation(),
    })
}

#[cfg(test)]
fn await_frame(readback: &mut PreparedCpuDesktopReadback) -> CaptureResult<CpuDesktopFrame> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match readback.poll() {
            CaptureLane::Ready(frame) => return Ok(frame),
            CaptureLane::Failed(error) => return Err(error),
            CaptureLane::Idle if std::time::Instant::now() < deadline => {
                std::thread::yield_now();
            }
            CaptureLane::Busy => {
                return Err(CaptureError::windows(
                    "poll CPU readback fixture",
                    "bounded output pool is unexpectedly busy",
                ));
            }
            CaptureLane::Idle | CaptureLane::NotRequested => {
                return Err(CaptureError::windows(
                    "poll CPU readback fixture",
                    "readback did not complete within two seconds",
                ));
            }
        }
    }
}

#[cfg(test)]
pub(super) fn test_metadata(width: u32, height: u32, sequence: u64) -> CaptureMetadata {
    CaptureMetadata {
        source_id: Arc::from("fixture:cpu-readback"),
        topology_generation: 3,
        sequence,
        captured_at: std::time::Instant::now(),
        cursor: crate::CursorInfo::default(),
        pointer: super::PointerState::default(),
        source_width: width,
        source_height: height,
        origin_x: -17,
        origin_y: 23,
        rotation: DisplayRotation::Identity,
        source_color_space: GpuSurfaceSourceColorSpace::RgbFullG22P709,
        region: crate::CaptureRegion::full(width, height),
    }
}
