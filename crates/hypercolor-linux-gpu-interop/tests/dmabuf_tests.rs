//! Public capture-device guarantees for DMA-BUF negotiation.

#[cfg(target_os = "linux")]
use hypercolor_linux_gpu_interop::dmabuf::DmaBufImporter;
use hypercolor_linux_gpu_interop::dmabuf::{CaptureDevice, texture_format};
use hypercolor_pipewire_interop::PackedVideoFormat;
#[cfg(target_os = "linux")]
use wgpu::TextureFormat;

#[cfg(target_os = "linux")]
#[test]
fn only_packed_four_byte_formats_with_trailing_alpha_or_padding_are_offered() {
    use PackedVideoFormat::{Abgr, Argb, Bgr, Bgra, Bgrx, Rgb, Rgba, Rgbx, Xbgr, Xrgb};
    for format in [Bgra, Bgrx] {
        assert_eq!(texture_format(format), Some(TextureFormat::Bgra8Unorm));
    }
    for format in [Rgba, Rgbx] {
        assert_eq!(texture_format(format), Some(TextureFormat::Rgba8Unorm));
    }
    for format in [Abgr, Argb, Bgr, Rgb, Xbgr, Xrgb] {
        assert_eq!(texture_format(format), None);
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires Vulkan DMA-BUF import and DRM format modifiers"]
fn capture_opens_a_transfer_capable_device_for_negotiation() {
    let capture = CaptureDevice::try_new().expect("open a Vulkan capture device");
    let _importer = DmaBufImporter::new(&capture);
    assert!(
        capture
            .device()
            .features()
            .contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF)
    );
    let index = capture.queue().submit([]);
    capture
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: Some(index),
            timeout: Some(std::time::Duration::from_secs(5)),
        })
        .expect("the capture queue belongs to the capture device");
    assert!(capture.modifiers(TextureFormat::Rgba16Float).is_empty());
    assert!(
        [TextureFormat::Rgba8Unorm, TextureFormat::Bgra8Unorm]
            .iter()
            .any(|format| !capture.modifiers(*format).is_empty())
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn non_linux_capture_does_not_offer_dma_buf() {
    assert!(CaptureDevice::try_new().is_err());
    assert!(texture_format(PackedVideoFormat::Bgra).is_none());
}
