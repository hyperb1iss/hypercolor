//! The callback hands analysis an owned texture, never a PipeWire buffer.
//! Both workers submit to the same queue, so a slot released by analysis can
//! be overwritten after its last sampling submission without a device wait.

use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, ensure};
use hypercolor_linux_gpu_interop::{
    dmabuf::{CaptureDevice, DmaBufError, DmaBufImporter, texture_format},
    reduction::{ReductionPipeline, capture_textures},
};
use hypercolor_pipewire_interop::{DmaBufFormat, DmaBufPlane, PackedVideoFormat};

use super::reduction::{PreparedWaylandReduction, ReductionError};
use super::{
    CapturePixelFormat, CaptureRotation, CaptureStorage, ChunkDropReason, CopyError,
    NegotiatedFormat, PixelExtent, PixelRect, PreparedCpuPublicationFanout,
    ScreenByteAdmissionCoordinator, ScreenByteLease, ScreenPublicationHub,
};
use crate::input::screen::{PlatformGpuApi, PlatformGpuSurface};

pub(super) struct Capture {
    device: CaptureDevice,
    pipeline: ReductionPipeline,
    importer: DmaBufImporter,
    formats: Vec<DmaBufFormat>,
    slots: Option<[Arc<Slot>; 2]>,
}

struct Slot {
    texture: wgpu::Texture,
    format: NegotiatedFormat,
    pipeline: ReductionPipeline,
    _lease: ScreenByteLease,
}

fn free_slot(slots: &mut [Arc<Slot>; 2]) -> Option<(usize, &Arc<Slot>)> {
    slots
        .iter_mut()
        .enumerate()
        .find_map(|(index, slot)| Arc::get_mut(slot).is_some().then_some((index, &*slot)))
}

pub(super) struct CopiedFrame {
    pub(super) storage: CaptureStorage,
    pub(super) format: NegotiatedFormat,
    pub(super) crop: Option<PixelRect>,
    pub(super) transform: CaptureRotation,
    pub(super) captured_at: Instant,
}

impl Capture {
    pub(super) fn open() -> Option<Self> {
        let device = CaptureDevice::try_new()
            .inspect_err(|error| tracing::debug!(%error, "Using shared memory for Wayland capture"))
            .ok()?;
        let pipeline = ReductionPipeline::new(device.device(), device.queue())
            .inspect_err(|error| tracing::debug!(%error, "Using shared memory for Wayland capture"))
            .ok()?;
        let formats = [
            PackedVideoFormat::Bgrx,
            PackedVideoFormat::Bgra,
            PackedVideoFormat::Rgbx,
            PackedVideoFormat::Rgba,
        ]
        .into_iter()
        .filter_map(|format| {
            let modifiers = device.modifiers(texture_format(format)?);
            (!modifiers.is_empty()).then(|| DmaBufFormat {
                format,
                modifiers: modifiers.to_vec(),
            })
        })
        .collect();
        Some(Self {
            importer: DmaBufImporter::new(&device),
            device,
            pipeline,
            formats,
            slots: None,
        })
    }

    pub(super) fn formats(&self) -> &[DmaBufFormat] {
        &self.formats
    }

    pub(super) fn active(&self) -> bool {
        self.slots.is_some()
    }

    pub(super) fn prepare(
        &mut self,
        format: NegotiatedFormat,
        modifier: Option<u64>,
        admission: &ScreenByteAdmissionCoordinator,
    ) -> anyhow::Result<()> {
        // A new PipeWire buffer pool can replace the old one at the same size.
        self.importer = DmaBufImporter::new(&self.device);
        let Some(modifier) = modifier else {
            self.slots = None;
            return Ok(());
        };
        let texture_format = texture_format(format.format).context("unsupported DMA-BUF format")?;
        ensure!(
            self.device.modifiers(texture_format).contains(&modifier),
            "PipeWire selected an unsupported DRM modifier {modifier:#x}"
        );
        if self
            .slots
            .as_ref()
            .is_some_and(|slots| slots[0].format == format)
        {
            return Ok(());
        }
        let bytes = u64::from(format.width)
            .checked_mul(u64::from(format.height))
            .and_then(|pixels| pixels.checked_mul(8))
            .context("DMA-BUF capture slots overflow")?;
        let lease = admission.try_acquire(bytes)?.freeze();
        let textures = capture_textures(
            self.device.device(),
            format.width,
            format.height,
            texture_format,
        )?;
        self.slots = Some(textures.map(|texture| {
            Arc::new(Slot {
                texture,
                format,
                pipeline: self.pipeline.clone(),
                _lease: lease.clone(),
            })
        }));
        tracing::info!(?format, modifier, "Negotiated Wayland DMA-BUF capture");
        Ok(())
    }

    pub(super) fn copy(
        &mut self,
        plane: DmaBufPlane<'_>,
        crop: Option<PixelRect>,
        transform: CaptureRotation,
    ) -> Result<CopiedFrame, CopyError> {
        let captured_at = Instant::now();
        let slots = self.slots.as_mut().ok_or(DmaBufError::InvalidLayout)?;
        let (index, slot) =
            free_slot(slots).ok_or(CopyError::Drop(ChunkDropReason::BufferUnavailable))?;
        if plane.format() != slot.format.format
            || plane.width() != slot.format.width
            || plane.height() != slot.format.height
        {
            return Err(DmaBufError::InvalidLayout.into());
        }
        self.importer.copy(plane, &slot.texture)?;
        let format = slot.format;
        let pixel_format = match format.format {
            PackedVideoFormat::Bgra | PackedVideoFormat::Bgrx => CapturePixelFormat::Bgra8,
            _ => CapturePixelFormat::Rgba8,
        };
        let surface = PlatformGpuSurface::new(
            PlatformGpuApi::Vulkan,
            index as u64 + 1,
            PixelExtent::new(format.width, format.height)
                .map_err(|_| CopyError::Drop(ChunkDropReason::InvalidExtent))?,
            pixel_format,
            Arc::clone(slot),
        )
        .map_err(|_| DmaBufError::InvalidLayout)?;
        Ok(CopiedFrame {
            storage: CaptureStorage::Gpu(surface),
            format,
            crop,
            transform,
            captured_at,
        })
    }
}

impl From<DmaBufError> for CopyError {
    fn from(value: DmaBufError) -> Self {
        Self::Import(value)
    }
}

/// The committed fanout remains executable on shared memory after an
/// import or reduction failure. Its GPU resources live only while used.
pub(super) struct Reduction {
    batch: PreparedWaylandReduction,
    _lease: ScreenByteLease,
}

#[derive(Debug, thiserror::Error)]
#[error("Wayland GPU reduction failed: {0}")]
pub(super) struct Failed(#[source] anyhow::Error);

impl Reduction {
    fn prepare(
        slot: &Slot,
        fanout: &PreparedCpuPublicationFanout,
        admission: &ScreenByteAdmissionCoordinator,
    ) -> anyhow::Result<Self> {
        let quote = PreparedWaylandReduction::quote(fanout.batch())?;
        let lease = admission.try_acquire(quote)?.freeze();
        let batch = PreparedWaylandReduction::new(&slot.pipeline, fanout.batch())?;
        Ok(Self {
            batch,
            _lease: lease,
        })
    }

    pub(super) fn publish(
        active: &mut Option<Self>,
        admission: &ScreenByteAdmissionCoordinator,
        surface: &PlatformGpuSurface,
        fanout: &mut PreparedCpuPublicationFanout,
        hub: &ScreenPublicationHub,
        sequence: u64,
        captured_at: Instant,
    ) -> anyhow::Result<u64> {
        let slot = surface.owner::<Slot>().context("missing Wayland texture")?;
        let reduction = match active {
            Some(reduction) => reduction,
            None => active.insert(Self::prepare(&slot, fanout, admission).map_err(Failed)?),
        };
        let opaque = matches!(
            slot.format.format,
            PackedVideoFormat::Rgbx | PackedVideoFormat::Bgrx
        );
        match reduction
            .batch
            .publish(&slot.texture, opaque, fanout, hub, sequence, captured_at)
        {
            Ok(bytes) => Ok(bytes),
            Err(ReductionError::Gpu(error)) => {
                *active = None;
                Err(Failed(error.into()).into())
            }
            Err(ReductionError::Publication(error)) => Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::screen::ScreenAdmissionCapacity;

    #[test]
    #[ignore = "requires Vulkan DMA-BUF support, no desktop session"]
    fn an_inflight_frame_pins_its_slot_and_budget_across_renegotiation() -> anyhow::Result<()> {
        let mut capture = Capture::open().context("DMA-BUF device")?;
        let offer = capture.formats().first().context("capture format")?;
        let modifier = Some(offer.modifiers[0]);
        let format = NegotiatedFormat {
            width: 67,
            height: 37,
            format: offer.format,
        };
        let bytes = 67 * 37 * 8;
        let short =
            ScreenByteAdmissionCoordinator::new(ScreenAdmissionCapacity::new(bytes - 1, bytes - 1));
        assert!(capture.prepare(format, modifier, &short).is_err());
        assert_eq!(short.snapshot().reserved_bytes(), 0);
        assert!(!capture.active());

        let resized = NegotiatedFormat {
            width: 101,
            height: 53,
            ..format
        };
        let resized_bytes = 101 * 53 * 8;
        let capacity = bytes + resized_bytes;
        let budget =
            ScreenByteAdmissionCoordinator::new(ScreenAdmissionCapacity::new(capacity, capacity));
        capture.prepare(format, modifier, &budget)?;
        let slots = capture.slots.as_mut().context("two admitted textures")?;
        let first = Arc::clone(free_slot(slots).context("free first slot")?.1);
        let second = Arc::clone(free_slot(slots).context("free second slot")?.1);
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(free_slot(slots).is_none());
        drop(second);
        assert_eq!(free_slot(slots).context("released slot")?.0, 1);

        capture.prepare(format, modifier, &budget)?;
        assert!(Arc::ptr_eq(
            &first,
            &capture.slots.as_ref().context("reused pair")?[0]
        ));
        capture.prepare(resized, modifier, &budget)?;
        let replacement = Arc::clone(&capture.slots.as_ref().context("replacement pair")?[0]);
        assert_eq!(first.format, format);
        assert_eq!(replacement.format, resized);
        assert_eq!(budget.snapshot().reserved_bytes(), capacity);
        drop(first);
        assert_eq!(budget.snapshot().reserved_bytes(), resized_bytes);
        capture.prepare(resized, None, &budget)?;
        assert!(!capture.active());
        assert_eq!(budget.snapshot().reserved_bytes(), resized_bytes);
        drop(replacement);
        assert_eq!(budget.snapshot().reserved_bytes(), 0);
        Ok(())
    }
}
