//! Lottie animations, rasterized whole through rlottie.

use std::path::Path;

use hypercolor_types::canvas::Canvas;

use super::MediaProducerError;
use super::source::{DEFAULT_FRAME_DURATION_US, DecodedMediaFrame};

const DEFAULT_LOTTIE_CACHE_KEY: &str = "hypercolor-inline-lottie";
const MAX_LOTTIE_DIMENSION: usize = 8_192;
const MAX_LOTTIE_FRAME_COUNT: usize = 600;
const MAX_LOTTIE_DECODED_BYTES: usize = 128 * 1024 * 1024;

pub(super) fn decode(bytes: &[u8]) -> Result<Vec<DecodedMediaFrame>, MediaProducerError> {
    if bytes.contains(&0) {
        return Err(MediaProducerError::LottieContainsNul);
    }

    let cache_key = lottie_cache_key(bytes);
    let mut animation =
        rlottie::Animation::from_data(bytes.to_vec(), cache_key.as_str(), Path::new("."))
            .ok_or(MediaProducerError::LottieDecode)?;
    let size = animation.size();
    validate_lottie_size(size)?;

    let frame_count = animation.totalframe().max(1);
    validate_lottie_decode_budget(size, frame_count)?;
    let duration_us = lottie_frame_duration_us(&animation, frame_count);
    let mut surface = rlottie::Surface::new(size);
    let mut frames = Vec::with_capacity(frame_count);
    for frame_index in 0..frame_count {
        animation.render(frame_index, &mut surface);
        frames.push(DecodedMediaFrame {
            canvas: canvas_from_lottie_surface(&surface),
            duration_us,
        });
    }
    Ok(frames)
}

/// rlottie caches parsed animations by this key, so it must be derived from
/// the content — a fixed key makes every distinct inline Lottie collide.
fn lottie_cache_key(bytes: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("{DEFAULT_LOTTIE_CACHE_KEY}-{:016x}", hasher.finish())
}

fn validate_lottie_size(size: rlottie::Size) -> Result<(), MediaProducerError> {
    if size.width == 0
        || size.height == 0
        || size.width > MAX_LOTTIE_DIMENSION
        || size.height > MAX_LOTTIE_DIMENSION
    {
        return Err(MediaProducerError::InvalidLottieSize {
            width: size.width,
            height: size.height,
        });
    }

    Ok(())
}

fn validate_lottie_decode_budget(
    size: rlottie::Size,
    frame_count: usize,
) -> Result<(), MediaProducerError> {
    if frame_count > MAX_LOTTIE_FRAME_COUNT {
        return Err(MediaProducerError::LottieFrameCountExceeded {
            frame_count,
            max: MAX_LOTTIE_FRAME_COUNT,
        });
    }

    let decoded_bytes = size
        .width
        .checked_mul(size.height)
        .and_then(|pixels_per_frame| pixels_per_frame.checked_mul(4))
        .and_then(|bytes_per_frame| bytes_per_frame.checked_mul(frame_count))
        .ok_or(MediaProducerError::LottieDecodedBudgetExceeded {
            decoded_bytes: usize::MAX,
            max_bytes: MAX_LOTTIE_DECODED_BYTES,
        })?;

    if decoded_bytes > MAX_LOTTIE_DECODED_BYTES {
        return Err(MediaProducerError::LottieDecodedBudgetExceeded {
            decoded_bytes,
            max_bytes: MAX_LOTTIE_DECODED_BYTES,
        });
    }

    Ok(())
}

fn lottie_frame_duration_us(animation: &rlottie::Animation, frame_count: usize) -> u64 {
    let framerate = animation.framerate();
    if framerate.is_finite() && framerate > 0.0 {
        return (1_000_000.0 / framerate).round().max(1.0) as u64;
    }

    let duration = animation.duration();
    if duration.is_finite() && duration > 0.0 && frame_count > 0 {
        return (duration * 1_000_000.0 / frame_count as f64)
            .round()
            .max(1.0) as u64;
    }

    DEFAULT_FRAME_DURATION_US
}

fn canvas_from_lottie_surface(surface: &rlottie::Surface) -> Canvas {
    let mut rgba = Vec::with_capacity(surface.width() * surface.height() * 4);
    for pixel in surface.data() {
        rgba.extend_from_slice(&[pixel.r, pixel.g, pixel.b, pixel.a]);
    }
    Canvas::from_vec(rgba, surface.width() as u32, surface.height() as u32)
}
