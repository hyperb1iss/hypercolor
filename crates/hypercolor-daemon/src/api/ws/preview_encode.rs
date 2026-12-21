use anyhow::{Context, Result};
use image::ImageEncoder as _;
use turbojpeg::{
    Compressor as TurboJpegCompressor, Image as TurboJpegImage,
    PixelFormat as TurboJpegPixelFormat, Subsamp as TurboJpegSubsamp,
    compressed_buf_len as turbojpeg_compressed_buf_len,
};

use hypercolor_core::bus::CanvasFrame;
use hypercolor_types::canvas::{linear_to_srgb_u8, srgb_u8_to_linear};

use hypercolor_leptos_ext::ws::registry::CanvasFormat;

use super::preview_scale::{PreviewScaleFormat, PreviewScaleWorkspace};
use super::protocol::{validate_preview_surface_bytes, validate_preview_surface_resource};

const PREVIEW_JPEG_QUALITY: u8 = 80;
const PREVIEW_JPEG_SUBSAMP: TurboJpegSubsamp = TurboJpegSubsamp::Sub2x2;

pub(super) struct PreviewRawEncoder {
    scale_workspace: PreviewScaleWorkspace,
    brightness_bits: u32,
    brightness_lut: [u8; 256],
}

impl PreviewRawEncoder {
    pub(super) fn new() -> Self {
        Self {
            scale_workspace: PreviewScaleWorkspace::new(),
            brightness_bits: 1.0_f32.to_bits(),
            brightness_lut: identity_brightness_lut(),
        }
    }

    pub(super) fn encode_scaled_body(
        &mut self,
        frame: &CanvasFrame,
        format: CanvasFormat,
        brightness: f32,
        requested_width: u32,
        requested_height: u32,
    ) -> Result<Vec<u8>> {
        let brightness = brightness.clamp(0.0, 1.0);
        let (target_width, target_height) = resolve_preview_dimensions(
            frame.width,
            frame.height,
            requested_width,
            requested_height,
        )?;
        let out_bpp = preview_format_bytes_per_pixel(format);
        let target_len = checked_pixel_bytes(target_width, target_height, out_bpp)?;
        let mut body = Vec::new();
        resize_buffer(&mut body, target_len)?;
        self.write_pixels(
            frame,
            format,
            brightness,
            target_width,
            target_height,
            &mut body,
        )?;
        Ok(body)
    }

    pub(super) fn write_pixels(
        &mut self,
        frame: &CanvasFrame,
        format: CanvasFormat,
        brightness: f32,
        target_width: u32,
        target_height: u32,
        out: &mut [u8],
    ) -> Result<()> {
        let brightness_lut = if brightness < 0.999 {
            refresh_brightness_lut(
                brightness,
                &mut self.brightness_bits,
                &mut self.brightness_lut,
            );
            Some(&self.brightness_lut)
        } else {
            None
        };

        self.scale_workspace.scale_rgba_bilinear(
            frame.rgba_bytes(),
            frame.width,
            frame.height,
            target_width,
            target_height,
            brightness_lut,
            preview_scale_format(format),
            out,
        )
    }
}

pub(super) struct PreviewJpegEncoder {
    rgb_buffer: Vec<u8>,
    jpeg_buffer: Vec<u8>,
    jpeg_compressor: TurboJpegCompressor,
    scale_workspace: PreviewScaleWorkspace,
    brightness_bits: u32,
    brightness_lut: [u8; 256],
}

impl PreviewJpegEncoder {
    pub(super) fn new() -> Result<Self> {
        let mut jpeg_compressor =
            TurboJpegCompressor::new().context("failed to initialize preview JPEG encoder")?;
        jpeg_compressor
            .set_quality(i32::from(PREVIEW_JPEG_QUALITY))
            .context("failed to configure preview JPEG quality")?;
        jpeg_compressor
            .set_subsamp(PREVIEW_JPEG_SUBSAMP)
            .context("failed to configure preview JPEG subsampling")?;

        Ok(Self {
            rgb_buffer: Vec::new(),
            jpeg_buffer: Vec::new(),
            jpeg_compressor,
            scale_workspace: PreviewScaleWorkspace::new(),
            brightness_bits: 1.0_f32.to_bits(),
            brightness_lut: identity_brightness_lut(),
        })
    }

    pub(super) fn encode_scaled_body(
        &mut self,
        frame: &CanvasFrame,
        brightness: f32,
        requested_width: u32,
        requested_height: u32,
    ) -> Result<Vec<u8>> {
        let brightness = brightness.clamp(0.0, 1.0);
        let (target_width, target_height) = resolve_preview_dimensions(
            frame.width,
            frame.height,
            requested_width,
            requested_height,
        )?;
        let jpeg = self.compress_scaled_jpeg(frame, brightness, target_width, target_height)?;
        let mut body = Vec::new();
        body.try_reserve_exact(jpeg.len())
            .context("failed to allocate JPEG body")?;
        body.extend_from_slice(jpeg);
        Ok(body)
    }

    pub(super) fn compress_scaled_jpeg(
        &mut self,
        frame: &CanvasFrame,
        brightness: f32,
        target_width: u32,
        target_height: u32,
    ) -> Result<&[u8]> {
        validate_preview_surface_resource(target_width, target_height, CanvasFormat::Jpeg)
            .map_err(anyhow::Error::msg)?;
        let width = usize::try_from(target_width).context("preview width exceeds address space")?;
        let height =
            usize::try_from(target_height).context("preview height exceeds address space")?;
        let required_len = turbojpeg_compressed_buf_len(width, height, PREVIEW_JPEG_SUBSAMP)
            .context("failed to size preview JPEG buffer")?;
        resize_buffer(&mut self.jpeg_buffer, required_len)?;

        let (pixels, pixel_format) = if brightness >= 0.999
            && target_width == frame.width
            && target_height == frame.height
        {
            (frame.rgba_bytes(), TurboJpegPixelFormat::RGBA)
        } else {
            self.refresh_brightness_lut(brightness);
            self.copy_scaled_rgb_pixels(frame, target_width, target_height, brightness)?;
            (self.rgb_buffer.as_slice(), TurboJpegPixelFormat::RGB)
        };
        let pitch = width
            .checked_mul(pixel_format.size())
            .context("preview JPEG row pitch overflow")?;
        let image = TurboJpegImage {
            pixels,
            width,
            pitch,
            height,
            format: pixel_format,
        };
        let jpeg_len = self
            .jpeg_compressor
            .compress_to_slice(image, self.jpeg_buffer.as_mut_slice())
            .context("failed to encode preview JPEG frame")?;
        Ok(&self.jpeg_buffer[..jpeg_len])
    }

    fn copy_scaled_rgb_pixels(
        &mut self,
        frame: &CanvasFrame,
        target_width: u32,
        target_height: u32,
        brightness: f32,
    ) -> Result<()> {
        let brightness_lut = (brightness < 0.999).then_some(&self.brightness_lut);
        resize_buffer(
            &mut self.rgb_buffer,
            checked_pixel_bytes(target_width, target_height, 3)?,
        )?;
        self.scale_workspace.scale_rgba_bilinear(
            frame.rgba_bytes(),
            frame.width,
            frame.height,
            target_width,
            target_height,
            brightness_lut,
            PreviewScaleFormat::Rgb,
            &mut self.rgb_buffer,
        )
    }

    fn refresh_brightness_lut(&mut self, brightness: f32) {
        refresh_brightness_lut(
            brightness,
            &mut self.brightness_bits,
            &mut self.brightness_lut,
        );
    }
}

fn preview_scale_format(format: CanvasFormat) -> PreviewScaleFormat {
    match format {
        CanvasFormat::Rgb => PreviewScaleFormat::Rgb,
        CanvasFormat::Rgba => PreviewScaleFormat::Rgba,
        CanvasFormat::Jpeg => unreachable!("JPEG previews use the JPEG encoder"),
    }
}

fn preview_format_bytes_per_pixel(format: CanvasFormat) -> usize {
    match format {
        CanvasFormat::Rgb => 3,
        CanvasFormat::Rgba => 4,
        CanvasFormat::Jpeg => unreachable!("JPEG previews use the JPEG encoder"),
    }
}

fn refresh_brightness_lut(
    brightness: f32,
    brightness_bits: &mut u32,
    brightness_lut: &mut [u8; 256],
) {
    let next_brightness_bits = brightness.to_bits();
    if *brightness_bits == next_brightness_bits {
        return;
    }

    *brightness_bits = next_brightness_bits;
    if brightness <= 0.0 {
        *brightness_lut = [0; 256];
        return;
    }
    if brightness >= 0.999 {
        *brightness_lut = identity_brightness_lut();
        return;
    }

    *brightness_lut = std::array::from_fn(|channel| {
        linear_to_srgb_u8(
            srgb_u8_to_linear(
                u8::try_from(channel).expect("preview brightness LUT indices should fit in a byte"),
            ) * brightness,
        )
    });
}

/// Standalone image encodings a one-shot canvas capture can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CanvasStillFormat {
    Jpeg,
    Png,
}

/// One canvas frame encoded as a standalone image file.
#[derive(Debug)]
pub(crate) struct EncodedCanvasStill {
    pub(crate) bytes: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// Encode one canvas frame as a standalone JPEG or PNG at full brightness.
///
/// Dimensions follow the preview stream rules: zero on both sides keeps the
/// source size, and zero on one side preserves the source aspect ratio.
pub(crate) fn encode_canvas_still(
    frame: &CanvasFrame,
    format: CanvasStillFormat,
    requested_width: u32,
    requested_height: u32,
) -> Result<EncodedCanvasStill> {
    let (width, height) =
        resolve_preview_dimensions(frame.width, frame.height, requested_width, requested_height)?;
    let bytes = match format {
        CanvasStillFormat::Jpeg => {
            PreviewJpegEncoder::new()?.encode_scaled_body(frame, 1.0, width, height)?
        }
        CanvasStillFormat::Png => {
            let rgb = PreviewRawEncoder::new().encode_scaled_body(
                frame,
                CanvasFormat::Rgb,
                1.0,
                width,
                height,
            )?;
            let mut png = Vec::new();
            image::codecs::png::PngEncoder::new(&mut png)
                .write_image(&rgb, width, height, image::ExtendedColorType::Rgb8)
                .context("failed to encode canvas PNG")?;
            png
        }
    };
    Ok(EncodedCanvasStill {
        bytes,
        width,
        height,
    })
}

fn identity_brightness_lut() -> [u8; 256] {
    std::array::from_fn(|channel| {
        u8::try_from(channel)
            .expect("preview JPEG brightness LUT indices should remain within byte range")
    })
}

fn resolve_preview_dimensions(
    source_width: u32,
    source_height: u32,
    requested_width: u32,
    requested_height: u32,
) -> Result<(u32, u32)> {
    let dimensions = if source_width == 0
        || source_height == 0
        || (requested_width == 0 && requested_height == 0)
    {
        (source_width, source_height)
    } else if requested_width == 0 {
        let height = requested_height.max(1);
        let width = u32::try_from(
            (u64::from(source_width) * u64::from(height))
                .checked_div(u64::from(source_height))
                .context("preview aspect division failed")?,
        )
        .context("preview aspect width exceeds u32")?
        .max(1);
        (width, height)
    } else if requested_height == 0 {
        let width = requested_width.max(1);
        let height = u32::try_from(
            (u64::from(source_height) * u64::from(width))
                .checked_div(u64::from(source_width))
                .context("preview aspect division failed")?,
        )
        .context("preview aspect height exceeds u32")?
        .max(1);
        (width, height)
    } else {
        (requested_width.max(1), requested_height.max(1))
    };
    validate_preview_surface_bytes(dimensions.0, dimensions.1).map_err(anyhow::Error::msg)?;
    Ok(dimensions)
}

fn checked_pixel_bytes(width: u32, height: u32, bytes_per_pixel: usize) -> Result<usize> {
    usize::try_from(width)
        .context("preview width exceeds platform address space")?
        .checked_mul(
            usize::try_from(height).context("preview height exceeds platform address space")?,
        )
        .and_then(|pixels| pixels.checked_mul(bytes_per_pixel))
        .context("preview byte length overflow")
}

fn resize_buffer(buffer: &mut Vec<u8>, required_len: usize) -> Result<()> {
    if required_len > buffer.len() {
        buffer
            .try_reserve_exact(required_len - buffer.len())
            .with_context(|| format!("failed to reserve {required_len} preview bytes"))?;
    }
    buffer.resize(required_len, 0);
    Ok(())
}
