use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;

use ash::khr;

use super::*;

#[test]
fn row_pitch_offset_and_last_row_fit_the_exported_allocation() {
    let layout = Layout {
        size: wgpu::Extent3d {
            width: 7,
            height: 3,
            depth_or_array_layers: 1,
        },
        format: wgpu::TextureFormat::Bgra8Unorm,
        modifier: 0,
        stride: 64,
        offset: 16,
    };
    assert!(layout.fits(172));
    assert!(!layout.fits(171));
    assert!(
        !Layout {
            offset: u64::MAX - 3,
            ..layout
        }
        .fits(u64::MAX)
    );
    assert!(
        !Layout {
            stride: 24,
            ..layout
        }
        .fits(172)
    );
    assert!(
        !Layout {
            stride: 29,
            ..layout
        }
        .fits(172)
    );
    assert!(
        !Layout {
            offset: 3,
            ..layout
        }
        .fits(172)
    );
    assert!(
        !Layout {
            size: wgpu::Extent3d::default(),
            stride: 0,
            ..layout
        }
        .fits(172)
    );
}

#[test]
fn producer_fence_rejects_a_non_dma_file() {
    let (file, _writer) = std::io::pipe().expect("non DMA descriptor");
    assert!(matches!(
        sync::wait_for_producer(file.as_fd()),
        Err(DmaBufError::Descriptor(_))
    ));
}

#[test]
#[ignore = "requires a Vulkan device supporting DRM modifier DMA-BUF import and export"]
fn exported_dma_buf_round_trips_every_pixel() {
    let capture = CaptureDevice::try_new().expect("open DMA-BUF capture device");
    let mut importer = DmaBufImporter::new(&capture);
    let size = wgpu::Extent3d {
        width: 67,
        height: 37,
        depth_or_array_layers: 1,
    };
    for format in [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8Unorm,
    ] {
        let modifiers = capture.modifiers(format);
        assert!(!modifiers.is_empty(), "no importable {format:?} modifiers");
        let desc = wgpu::TextureDescriptor {
            label: Some("DMA-BUF test"),
            format,
            size,
            dimension: wgpu::TextureDimension::D2,
            mip_level_count: 1,
            sample_count: 1,
            usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        };
        let target = capture.device().create_texture(&desc);
        let pixels = (0..size.width * size.height * 4)
            .map(|index| (index ^ (index >> 9)) as u8)
            .collect::<Vec<_>>();
        let (fd, layout) = export(&capture, &desc, &pixels);
        let id = identity(&fd);
        let before = importer.imports.len();
        for _ in 0..3 {
            let copy = fd
                .try_clone()
                .expect("different descriptor of one allocation");
            importer
                .copy_plane(copy.as_fd(), id, layout, &target)
                .expect("copy exported image");
            assert_eq!(readback(&capture, &target), pixels);
            assert_eq!(importer.imports.len(), before + 1);
        }
        assert!(matches!(
            importer.copy_plane(
                fd.as_fd(),
                id,
                Layout {
                    stride: 4,
                    ..layout
                },
                &target
            ),
            Err(DmaBufError::InvalidLayout)
        ));
        let changed = pixels.iter().map(|byte| !byte).collect::<Vec<_>>();
        let (replacement, next) = export(&capture, &desc, &changed);
        let replacement_id = identity(&replacement);
        assert_ne!(replacement_id, id);
        importer
            .copy_plane(replacement.as_fd(), replacement_id, next, &target)
            .expect("copy replacement");
        assert_eq!(readback(&capture, &target), changed);
    }
}

fn identity(fd: &OwnedFd) -> (u64, u64) {
    let file = std::fs::File::from(fd.try_clone().expect("clone fd"));
    let meta = file.metadata().expect("DMA-BUF metadata");
    (meta.dev(), meta.ino())
}

#[test]
#[ignore = "requires Vulkan DMA-BUF export and implicit read fences"]
fn producer_cannot_overwrite_the_dma_buf_while_the_gpu_is_reading_it() {
    use std::os::fd::AsRawFd;

    let capture = CaptureDevice::try_new().expect("Vulkan capture");
    let mut importer = DmaBufImporter::new(&capture);
    let desc = wgpu::TextureDescriptor {
        label: Some("DMA-BUF delayed transfer"),
        format: wgpu::TextureFormat::Bgra8Unorm,
        size: wgpu::Extent3d {
            width: 32,
            height: 32,
            depth_or_array_layers: 1,
        },
        dimension: wgpu::TextureDimension::D2,
        mip_level_count: 1,
        sample_count: 1,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    };
    let device = capture.device();
    let target = device.create_texture(&desc);
    let pixels = [33; 32 * 32 * 4];
    let (fd, layout) = export(&capture, &desc, &pixels);
    let id = identity(&fd);
    importer
        .copy_plane(fd.as_fd(), id, layout, &target)
        .expect("warm import");
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("first copy");
    let writable = |timeout_ms| {
        let mut poll = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: poll borrows one kernel allocation descriptor for the call.
        let result = unsafe { libc::poll(&mut poll, 1, timeout_ms) };
        assert!(result >= 0, "{}", std::io::Error::last_os_error());
        assert_eq!(poll.revents & !libc::POLLOUT, 0);
        result == 1
    };
    // The kernel can publish readiness just after device.poll returns.
    assert!(writable(1_000));
    // Load the isolated capture queue so the consumer returns while the
    // transfer is still pending. The kernel must then block writes, but a
    // second reader can proceed immediately.
    let scratch = wgpu::BufferDescriptor {
        label: Some("DMA-BUF transfer backlog"),
        size: 16 << 20,
        usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    };
    let a = device.create_buffer(&scratch);
    let b = device.create_buffer(&scratch);
    // With validation enabled, the CPU can take longer to record a frame
    // than the GPU takes to drain the smaller backlogs.
    let pending = [16, 64, 256].into_iter().any(|copies| {
        let mut backlog = device.create_command_encoder(&Default::default());
        for _ in 0..copies {
            backlog.copy_buffer_to_buffer(&a, 0, &b, 0, scratch.size);
            backlog.copy_buffer_to_buffer(&b, 0, &a, 0, scratch.size);
        }
        capture.queue().submit([backlog.finish()]);
        importer
            .copy_plane(fd.as_fd(), id, layout, &target)
            .expect("enqueue copy behind backlog");
        !writable(0)
    });
    assert!(pending, "no pending read fence on the producer's DMA-BUF");
    sync::wait_for_producer(fd.as_fd()).expect("concurrent read");
    assert!(writable(1_000), "the read fence did not retire");
    assert_eq!(readback(&capture, &target), pixels);
}

#[test]
#[ignore = "synthetic 4K Vulkan DMA-BUF copy benchmark"]
fn benchmark_transfer() {
    let capture = CaptureDevice::try_new().expect("Vulkan capture");
    let mut importer = DmaBufImporter::new(&capture);
    let desc = wgpu::TextureDescriptor {
        label: Some("DMA-BUF transfer benchmark"),
        format: wgpu::TextureFormat::Bgra8Unorm,
        size: wgpu::Extent3d {
            width: 3840,
            height: 2160,
            depth_or_array_layers: 1,
        },
        dimension: wgpu::TextureDimension::D2,
        mip_level_count: 1,
        sample_count: 1,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    };
    let source = (0..3840 * 2160 * 4)
        .map(|index: u32| (index ^ (index >> 11)) as u8)
        .collect::<Vec<_>>();
    let target = capture.device().create_texture(&desc);
    let (fd, layout) = export(&capture, &desc, &source);
    eprintln!(
        "Adapter {} layout {layout:?}",
        capture.device().adapter_info().name
    );
    let mut submitted = Vec::new();
    let mut done = Vec::new();
    let id = identity(&fd);
    for n in 0..132 {
        let start = std::time::Instant::now();
        importer
            .copy_plane(fd.as_fd(), id, layout, &target)
            .expect("DMA-BUF transfer");
        let callback = start.elapsed().as_micros();
        capture
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("transfer complete");
        if n >= 12 {
            submitted.push(callback);
            done.push(start.elapsed().as_micros());
        }
    }
    for (metric, values) in [
        ("callback", submitted.as_mut_slice()),
        ("retired", done.as_mut_slice()),
    ] {
        values.sort_unstable();
        eprintln!(
            "{metric} n=120 p50={}us p95={}us p99={}us",
            values[59], values[113], values[118]
        );
    }
    assert!(readback(&capture, &target) == source);
}

// The producer intentionally uses a native Vulkan image. A host allocation
// or a fake FD would never exercise foreign queue ownership or sync files.
fn export(
    capture: &CaptureDevice,
    desc: &wgpu::TextureDescriptor<'_>,
    pixels: &[u8],
) -> (OwnedFd, Layout) {
    let device = capture.device();
    // SAFETY: the guard covers all native calls made on the capture device.
    let hal = unsafe { device.as_hal::<Vulkan>() }.expect("Vulkan adapter");
    let raw = hal.raw_device();
    let instance = hal.shared_instance().raw_instance();
    let size = desc.size;
    let format = match desc.format {
        wgpu::TextureFormat::Bgra8Unorm => vk::Format::B8G8R8A8_UNORM,
        wgpu::TextureFormat::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
        _ => unreachable!(),
    };
    let handle_type = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;
    let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(handle_type);
    let mut list = vk::ImageDrmFormatModifierListCreateInfoEXT::default()
        .drm_format_modifiers(capture.modifiers(desc.format));
    let image_info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(format)
        .extent(vk::Extent3D {
            width: size.width,
            height: size.height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .push_next(&mut external)
        .push_next(&mut list);
    // SAFETY: the create info borrows a stable list of supported modifiers.
    let image = unsafe { raw.create_image(&image_info, None) }.expect("create external image");
    // SAFETY: image belongs to this device and is live.
    let requirements = unsafe { raw.get_image_memory_requirements(image) };
    // SAFETY: the adapter belongs to this Vulkan instance.
    let memory_types =
        unsafe { instance.get_physical_device_memory_properties(hal.raw_physical_device()) };
    let index = memory_types
        .memory_types_as_slice()
        .iter()
        .enumerate()
        .find(|(index, kind)| {
            requirements.memory_type_bits & (1u32 << index) != 0
                && kind
                    .property_flags
                    .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
        })
        .map(|(index, _)| index as u32)
        .expect("device-local DMA-BUF memory");
    let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
    let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(handle_type);
    let allocation = vk::MemoryAllocateInfo::default()
        .allocation_size(requirements.size)
        .memory_type_index(index)
        .push_next(&mut dedicated)
        .push_next(&mut export);
    // SAFETY: compatible memory for the sole image with a dedicated allocation.
    let memory =
        unsafe { raw.allocate_memory(&allocation, None) }.expect("allocate exportable backing");
    // SAFETY: both handles belong to this device and the allocation meets all requirements.
    unsafe { raw.bind_image_memory(image, memory, 0) }.expect("bind external allocation");
    let properties = ash::ext::image_drm_format_modifier::Device::new(instance, raw);
    let mut selected = vk::ImageDrmFormatModifierPropertiesEXT::default();
    // SAFETY: image was created with DRM_FORMAT_MODIFIER_EXT tiling.
    unsafe { properties.get_image_drm_format_modifier_properties(image, &mut selected) }
        .expect("read selected modifier");
    let plane =
        vk::ImageSubresource::default().aspect_mask(vk::ImageAspectFlags::MEMORY_PLANE_0_EXT);
    // SAFETY: the selected modifier has one memory plane.
    let layout = unsafe { raw.get_image_subresource_layout(image, plane) };
    let fd_info = vk::MemoryGetFdInfoKHR::default()
        .memory(memory)
        .handle_type(handle_type);
    // SAFETY: this allocation uses the requested DMA-BUF handle type.
    let fd = unsafe { khr::external_memory_fd::Device::new(instance, raw).get_memory_fd(&fd_info) }
        .expect("export DMA-BUF");
    // SAFETY: export returned a new file descriptor owned by the caller.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let hal_desc = wgpu_hal::TextureDescriptor {
        label: desc.label,
        size,
        format: desc.format,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        usage: wgpu::TextureUses::COPY_SRC | wgpu::TextureUses::COPY_DST,
        memory_flags: wgpu_hal::MemoryFlags::empty(),
        view_formats: Vec::new(),
    };
    // SAFETY: hand the texture and its dedicated allocation to the creating device.
    let texture = unsafe {
        hal.texture_from_raw(
            image,
            &hal_desc,
            None,
            wgpu_hal::vulkan::TextureMemory::Dedicated(memory),
        )
    };
    // SAFETY: descriptor matches and the first operation writes all pixels.
    let texture = unsafe {
        device.create_texture_from_hal::<Vulkan>(texture, desc, wgpu::TextureUses::UNINITIALIZED)
    };
    capture.queue().write_texture(
        texture.as_image_copy(),
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.width * 4),
            rows_per_image: None,
        },
        size,
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.transition_resources(
        std::iter::empty(),
        std::iter::once(wgpu::TextureTransition {
            texture: &texture,
            selector: None,
            state: wgpu::TextureUses::COPY_SRC,
        }),
    );
    let release =
        ownership_barrier(device, &texture, Ownership::Release).expect("transfer to foreign queue");
    capture.queue().submit([encoder.finish(), release]);
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("finish producer write");
    capture.check().expect("valid exporter submission");
    (
        fd,
        Layout {
            size,
            format: desc.format,
            modifier: selected.drm_format_modifier,
            stride: u32::try_from(layout.row_pitch).expect("test pitch fits"),
            offset: layout.offset,
        },
    )
}

fn readback(capture: &CaptureDevice, texture: &wgpu::Texture) -> Vec<u8> {
    let row = texture.width() * 4;
    let padded = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = capture.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("DMA-BUF verification"),
        size: u64::from(padded) * u64::from(texture.height()),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = capture.device().create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    capture.queue().submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |result| {
        result.expect("mapped readback")
    });
    capture
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("submit readback");
    let bytes = buffer
        .slice(..)
        .get_mapped_range()
        .expect("read copied pixels");
    bytes
        .chunks_exact(padded as usize)
        .flat_map(|chunk| chunk[..row as usize].iter().copied())
        .collect()
}
