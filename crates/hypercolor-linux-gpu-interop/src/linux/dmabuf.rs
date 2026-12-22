//! DMA-BUF capture for single-plane packed PipeWire video. Only the owned
//! copy enters the reduction pipeline. Producer textures never leave here.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use ash::vk;
use hypercolor_pipewire_interop::{DmaBufPlane, MAX_VIDEO_BUFFERS, PackedVideoFormat};
use wgpu_hal::api::Vulkan;

mod device;
mod sync;
#[cfg(test)]
mod tests;

pub use device::CaptureDevice;

/// Maps packed screen channels to the corresponding unorm texture format.
/// Reduction supplies opaque alpha for the two formats with padding.
#[must_use]
pub const fn texture_format(format: PackedVideoFormat) -> Option<wgpu::TextureFormat> {
    match format {
        PackedVideoFormat::Rgba | PackedVideoFormat::Rgbx => Some(wgpu::TextureFormat::Rgba8Unorm),
        PackedVideoFormat::Bgra | PackedVideoFormat::Bgrx => Some(wgpu::TextureFormat::Bgra8Unorm),
        _ => None,
    }
}

/// Failure to negotiate or copy a native capture buffer.
#[derive(Debug, thiserror::Error)]
pub enum DmaBufError {
    /// No Vulkan device with all required DMA-BUF capabilities.
    #[error("Vulkan DMA-BUF capture unavailable")]
    Unsupported,
    /// Unsupported producer image layout or incompatible destination.
    #[error("invalid DMA-BUF capture layout")]
    InvalidLayout,
    /// The producer did not finish its writes within the acquisition budget.
    #[error("DMA-BUF producer fence timed out")]
    ProducerTimeout,
    /// The capture device reported an error or was lost.
    #[error("Vulkan capture device failed")]
    DeviceLost,
    /// File descriptor or sync file operation failed.
    #[error("DMA-BUF descriptor or fence failed: {0}")]
    Descriptor(#[from] std::io::Error),
    /// Failed to open the HAL device or import the external allocation.
    #[error("DMA-BUF Vulkan interop failed: {0:?}")]
    Hal(#[from] wgpu_hal::DeviceError),
    /// A raw Vulkan operation failed.
    #[error("DMA-BUF synchronization failed: {0:?}")]
    Vulkan(vk::Result),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    size: wgpu::Extent3d,
    format: wgpu::TextureFormat,
    modifier: u64,
    stride: u32,
    offset: u64,
}

impl Layout {
    fn from_plane(plane: DmaBufPlane<'_>) -> Result<Self, DmaBufError> {
        let format = texture_format(plane.format()).ok_or(DmaBufError::InvalidLayout)?;
        Ok(Self {
            size: wgpu::Extent3d {
                width: plane.width(),
                height: plane.height(),
                depth_or_array_layers: 1,
            },
            format,
            modifier: plane.modifier(),
            stride: plane.stride(),
            offset: plane.offset(),
        })
    }

    fn fits(self, capacity: u64) -> bool {
        let row = u64::from(self.size.width) * 4;
        let stride = u64::from(self.stride);
        let Some(last) = self.size.height.checked_sub(1) else {
            return false;
        };
        row > 0
            && row <= stride
            && stride.is_multiple_of(4)
            && self.offset.is_multiple_of(4)
            && self
                .offset
                .checked_add(u64::from(last) * stride)
                .and_then(|offset| offset.checked_add(row))
                .is_some_and(|end| end <= capacity)
    }

    fn import(
        self,
        device: &wgpu::Device,
        fd: BorrowedFd<'_>,
    ) -> Result<wgpu::Texture, DmaBufError> {
        let file = std::fs::File::from(fd.try_clone_to_owned()?);
        if !self.fits(file.metadata()?.len()) {
            return Err(DmaBufError::InvalidLayout);
        }
        let desc = wgpu_hal::TextureDescriptor {
            label: Some("PipeWire DMA-BUF"),
            size: self.size,
            format: self.format,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            usage: wgpu::TextureUses::COPY_SRC,
            memory_flags: wgpu_hal::MemoryFlags::empty(),
            view_formats: Vec::new(),
        };
        // SAFETY: the plane is fixed by PipeWire, validated as a DMA-BUF by
        // the sync ioctl and checked against this device's single-plane
        // modifiers, extent, row pitch and allocation size. Only the duplicate
        // passes to the HAL, which consumes it on success or error.
        let raw = unsafe {
            device
                .as_hal::<Vulkan>()
                .ok_or(DmaBufError::Unsupported)?
                .texture_from_dmabuf_fd(
                    file.into(),
                    &desc,
                    self.modifier,
                    u64::from(self.stride),
                    self.offset,
                )
        }?;
        let wgpu_desc = wgpu::TextureDescriptor {
            label: desc.label,
            size: self.size,
            format: self.format,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            usage: wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        };
        // SAFETY: the same device and descriptor are used above. The explicit
        // acquire barrier establishes COPY_SRC before the first wgpu access.
        Ok(unsafe {
            device.create_texture_from_hal::<Vulkan>(raw, &wgpu_desc, wgpu::TextureUses::COPY_SRC)
        })
    }
}

/// Copies capture frames to textures owned by the capture device. It never
/// lends an alias of a producer image to a consumer.
pub struct DmaBufImporter {
    capture: CaptureDevice,
    imports: Vec<Imported>,
}

struct Imported {
    allocation: (u64, u64),
    layout: Layout,
    texture: wgpu::Texture,
    // Vulkan takes its own fd and may close it. Pin the inode so a recycled
    // descriptor or a replacement PipeWire pool cannot alias this entry.
    _pin: OwnedFd,
}

impl DmaBufImporter {
    /// Binds an importer to an existing capture device.
    #[must_use]
    pub fn new(capture: &CaptureDevice) -> Self {
        Self {
            capture: capture.clone(),
            imports: Vec::with_capacity(MAX_VIDEO_BUFFERS),
        }
    }

    /// Copies the whole native frame into a matching, single-sampled COPY_DST.
    /// Success means a subsequent write by the producer must wait for the
    /// transfer. Reduction can be submitted immediately on the capture queue.
    pub fn copy(
        &mut self,
        plane: DmaBufPlane<'_>,
        target: &wgpu::Texture,
    ) -> Result<(), DmaBufError> {
        self.copy_plane(
            plane.as_fd(),
            plane.identity().allocation(),
            Layout::from_plane(plane)?,
            target,
        )
    }

    fn copy_plane(
        &mut self,
        fd: BorrowedFd<'_>,
        allocation: (u64, u64),
        layout: Layout,
        target: &wgpu::Texture,
    ) -> Result<(), DmaBufError> {
        self.capture.check()?;
        let device = self.capture.device();
        if !self.capture.supports(layout)
            || layout.size.width.max(layout.size.height) > device.limits().max_texture_dimension_2d
            || target.format() != layout.format
            || target.size() != layout.size
            || target.dimension() != wgpu::TextureDimension::D2
            || target.sample_count() != 1
            || !target.usage().contains(wgpu::TextureUsages::COPY_DST)
        {
            return Err(DmaBufError::InvalidLayout);
        }

        sync::wait_for_producer(fd)?;
        // A pool may be replaced without a format change. Retain at most one
        // negotiated pool and keep recently seen allocations at the back.
        if let Some(index) = self
            .imports
            .iter()
            .position(|entry| entry.allocation == allocation && entry.layout == layout)
        {
            self.imports[index..].rotate_left(1);
        } else {
            let imported = Imported {
                allocation,
                layout,
                texture: layout.import(device, fd)?,
                _pin: fd.try_clone_to_owned()?,
            };
            if self.imports.len() == MAX_VIDEO_BUFFERS {
                self.imports.remove(0);
            }
            self.imports.push(imported);
        }
        let source = &self
            .imports
            .last()
            .expect("selected DMA-BUF import")
            .texture;
        let acquire = ownership_barrier(device, source, Ownership::Acquire)?;
        let release = ownership_barrier(device, source, Ownership::Release)?;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_texture(
            source.as_image_copy(),
            target.as_image_copy(),
            target.size(),
        );
        let copy = encoder.finish();
        self.capture.check()?;
        sync::submit(&self.capture, fd, [acquire, copy, release])?;
        self.capture.check()
    }
}

enum Ownership {
    Acquire,
    Release,
}

// wgpu does not permit mixing native and tracked commands in one encoder.
// Each native barrier brackets the tracked copy in the same submission.
fn ownership_barrier(
    device: &wgpu::Device,
    image: &wgpu::Texture,
    direction: Ownership,
) -> Result<wgpu::CommandBuffer, DmaBufError> {
    // SAFETY: the device is Vulkan and remains live for command recording.
    let hal = unsafe { device.as_hal::<Vulkan>() }.ok_or(DmaBufError::Unsupported)?;
    let family = hal.queue_family_index();
    // SAFETY: the imported texture is kept alive through queue submission.
    let raw = unsafe {
        image
            .as_hal::<Vulkan>()
            .ok_or(DmaBufError::DeviceLost)?
            .raw_handle()
    };
    let barrier = vk::ImageMemoryBarrier::default()
        .image(raw)
        .subresource_range(
            vk::ImageSubresourceRange::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .level_count(1)
                .layer_count(1),
        );
    let (barrier, src, dst) = match direction {
        Ownership::Acquire => (
            barrier
                .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
                .dst_queue_family_index(family)
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .dst_access_mask(vk::AccessFlags::TRANSFER_READ),
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::TRANSFER,
        ),
        Ownership::Release => (
            barrier
                .src_queue_family_index(family)
                .dst_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
                .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .new_layout(vk::ImageLayout::GENERAL)
                .src_access_mask(vk::AccessFlags::TRANSFER_READ),
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
        ),
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    // SAFETY: the dedicated native encoder and image are on this HAL device.
    // No wgpu commands are recorded here. The transfer and both barriers
    // reference the same subresource until the shared submission completes.
    unsafe {
        encoder.as_hal_mut::<Vulkan, _, _>(|cmd| {
            let cmd = cmd.ok_or(DmaBufError::DeviceLost)?;
            hal.raw_device().cmd_pipeline_barrier(
                cmd.raw_handle(),
                src,
                dst,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier],
            );
            Ok::<_, DmaBufError>(())
        })
    }?;
    Ok(encoder.finish())
}
