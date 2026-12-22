use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use ash::{ext, khr, vk};
use wgpu_hal::api::Vulkan;

use super::{DmaBufError, Layout};

// A DRM modifier can restrict the image dimensions below the general
// Vulkan limit. Keep each probed limit alongside its negotiation ID.
#[derive(Debug)]
struct Modifiers {
    ids: Vec<u64>,
    extents: Vec<vk::Extent3D>,
}

/// A Vulkan device dedicated to capture and reduction. It does not change the
/// render device or require the compositor to use a particular backend.
#[derive(Clone, Debug)]
pub struct CaptureDevice {
    device: wgpu::Device,
    queue: wgpu::Queue,
    rgba: Arc<Modifiers>,
    bgra: Arc<Modifiers>,
    failed: Arc<AtomicBool>,
    lost: Arc<AtomicBool>,
}

impl CaptureDevice {
    /// Opens an adapter that can import explicit-modifier DMA-BUF images and
    /// hand ownership back to a non-Vulkan producer via an exported sync file.
    pub fn try_new() -> Result<Self, DmaBufError> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::VULKAN;
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|_| DmaBufError::Unsupported)?;
        let features = wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF;
        if adapter.get_info().device_type == wgpu::DeviceType::Cpu
            || !adapter.features().contains(features)
        {
            return Err(DmaBufError::Unsupported);
        }
        let desc = wgpu::DeviceDescriptor {
            label: Some("hypercolor DMA-BUF capture"),
            required_features: features,
            required_limits: adapter.limits(),
            ..Default::default()
        };
        // SAFETY: the guard only borrows the adapter for capability queries and
        // opening the corresponding HAL device.
        let hal = unsafe { adapter.as_hal::<Vulkan>() }.ok_or(DmaBufError::Unsupported)?;
        let extra = [
            ext::queue_family_foreign::NAME,
            khr::external_semaphore_fd::NAME,
        ];
        let caps = hal.physical_device_capabilities();
        if caps.properties().api_version < vk::API_VERSION_1_1
            || !extra.iter().all(|name| caps.supports_extension(name))
            || !can_export_sync_fd(&hal)
        {
            return Err(DmaBufError::Unsupported);
        }
        let rgba = modifiers(&hal, vk::Format::R8G8B8A8_UNORM);
        let bgra = modifiers(&hal, vk::Format::B8G8R8A8_UNORM);
        if rgba.ids.is_empty() && bgra.ids.is_empty() {
            return Err(DmaBufError::Unsupported);
        }
        // SAFETY: only supported extensions are appended, leaving all required
        // HAL features and queues intact. Limits come from this adapter.
        let opened = unsafe {
            hal.open_with_callback(
                features,
                &desc.required_limits,
                &desc.memory_hints,
                Some(Box::new(move |args| {
                    for name in extra {
                        if !args.extensions.contains(&name) {
                            args.extensions.push(name);
                        }
                    }
                })),
            )
        }?;
        drop(hal);
        // SAFETY: `opened` came from this exact adapter with `desc`'s features.
        let (device, queue) = unsafe { adapter.create_device_from_hal::<Vulkan>(opened, &desc) }
            .map_err(|_| DmaBufError::Unsupported)?;
        let failed = Arc::new(AtomicBool::new(false));
        let error = failed.clone();
        device.on_uncaptured_error(Arc::new(move |_| error.store(true, Ordering::Release)));
        let lost = Arc::new(AtomicBool::new(false));
        let on_loss = lost.clone();
        device.set_device_lost_callback(move |_, _| on_loss.store(true, Ordering::Release));
        Ok(Self {
            device,
            queue,
            rgba: rgba.into(),
            bgra: bgra.into(),
            failed,
            lost,
        })
    }

    /// Device for allocating the capture slots and the reduction pipeline.
    #[must_use]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Queue shared by capture and reduction. A reduction submitted after
    /// a successful copy observes that copy without a CPU wait.
    #[must_use]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Single-plane modifiers importable as transfer sources, in driver order.
    #[must_use]
    pub fn modifiers(&self, format: wgpu::TextureFormat) -> &[u64] {
        self.capabilities(format).map_or(&[], |caps| &caps.ids)
    }

    fn capabilities(&self, format: wgpu::TextureFormat) -> Option<&Modifiers> {
        match format {
            wgpu::TextureFormat::Rgba8Unorm => Some(&self.rgba),
            wgpu::TextureFormat::Bgra8Unorm => Some(&self.bgra),
            _ => None,
        }
    }

    pub(super) fn supports(&self, layout: Layout) -> bool {
        self.capabilities(layout.format).is_some_and(|caps| {
            caps.ids.iter().zip(&caps.extents).any(|(&id, max)| {
                id == layout.modifier
                    && layout.size.width <= max.width
                    && layout.size.height <= max.height
            })
        })
    }

    pub(super) fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    pub(super) fn check(&self) -> Result<(), DmaBufError> {
        if self.failed.load(Ordering::Acquire) || self.is_lost() {
            Err(DmaBufError::DeviceLost)
        } else {
            Ok(())
        }
    }
}

fn can_export_sync_fd(adapter: &wgpu_hal::vulkan::Adapter) -> bool {
    let mut properties = vk::ExternalSemaphoreProperties::default();
    let request = vk::PhysicalDeviceExternalSemaphoreInfo::default()
        .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
    // SAFETY: the adapter and the instance are paired and support Vulkan 1.1.
    unsafe {
        adapter
            .shared_instance()
            .raw_instance()
            .get_physical_device_external_semaphore_properties(
                adapter.raw_physical_device(),
                &request,
                &mut properties,
            );
    }
    properties
        .external_semaphore_features
        .contains(vk::ExternalSemaphoreFeatureFlags::EXPORTABLE)
}

fn modifiers(adapter: &wgpu_hal::vulkan::Adapter, format: vk::Format) -> Modifiers {
    let instance = adapter.shared_instance().raw_instance();
    let physical = adapter.raw_physical_device();
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
    // SAFETY: the first call passes a null list to query the element count.
    unsafe {
        instance.get_physical_device_format_properties2(
            physical,
            format,
            &mut vk::FormatProperties2::default().push_next(&mut list),
        );
    }
    let mut values = vec![
        vk::DrmFormatModifierPropertiesEXT::default();
        list.drm_format_modifier_count as usize
    ];
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
        .drm_format_modifier_properties(&mut values);
    // SAFETY: the list borrows a live, writable slice of the queried size.
    unsafe {
        instance.get_physical_device_format_properties2(
            physical,
            format,
            &mut vk::FormatProperties2::default().push_next(&mut list),
        );
    }
    let count = list.drm_format_modifier_count as usize;
    let (ids, extents) = values
        .into_iter()
        .take(count)
        .filter(|entry| {
            entry.drm_format_modifier_plane_count == 1
                && entry
                    .drm_format_modifier_tiling_features
                    .contains(vk::FormatFeatureFlags::TRANSFER_SRC)
        })
        .map(|entry| entry.drm_format_modifier)
        .filter_map(|id| import_extent(instance, physical, format, id).map(|limit| (id, limit)))
        .unzip();
    Modifiers { ids, extents }
}

fn import_extent(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    format: vk::Format,
    modifier: u64,
) -> Option<vk::Extent3D> {
    let mut drm = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
        .drm_format_modifier(modifier)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let request = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(format)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(vk::ImageUsageFlags::TRANSFER_SRC)
        .push_next(&mut drm)
        .push_next(&mut external);
    let mut properties = vk::ExternalImageFormatProperties::default();
    let mut limits = vk::ImageFormatProperties2::default().push_next(&mut properties);
    // SAFETY: the instance owns this physical device and every chained query
    // structure stays live for the duration of the call.
    unsafe {
        instance.get_physical_device_image_format_properties2(physical, &request, &mut limits)
    }
    .ok()?;
    let max = limits.image_format_properties.max_extent;
    properties
        .external_memory_properties
        .external_memory_features
        .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
        .then_some(max)
}
