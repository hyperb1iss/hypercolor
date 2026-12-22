//! Where media frames come from: a file or a buffer, decoded one frame at a
//! time.

use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Seek};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hypercolor_types::canvas::Canvas;
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, Frames, ImageDecoder, ImageReader};

use super::MediaProducerError;

pub(super) const DEFAULT_FRAME_DURATION_US: u64 = 100_000;
const MAX_ANIMATION_DIMENSION: u32 = 8_192;
/// The most a decoder may allocate for one frame and its own scratch. A
/// frame's descriptor can ask for far more than the image it belongs to.
const MAX_DECODER_ALLOCATION_BYTES: u64 = 1024 * 1024 * 1024;

/// One decoded frame and how long it stays on screen.
#[derive(Debug, Clone)]
pub(super) struct DecodedMediaFrame {
    pub(super) canvas: Canvas,
    pub(super) duration_us: u64,
}

impl DecodedMediaFrame {
    pub(super) fn byte_len(&self) -> u64 {
        frame_byte_len(self.canvas.width(), self.canvas.height())
    }
}

pub(super) fn frame_byte_len(width: u32, height: u32) -> u64 {
    u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4)
}

/// What one whole run of a source decodes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RunSize {
    pub(super) bytes: u64,
    pub(super) frames: u64,
}

/// Frames in presentation order, decoded as they are asked for.
pub(super) trait FrameSource {
    /// Smallest delay the format can encode, when it has a fixed unit.
    fn delay_unit(&self) -> Duration {
        Duration::ZERO
    }

    /// What one whole run decodes to, when the source can say without
    /// decoding it.
    fn run_size(&self) -> Option<RunSize>;

    /// The next frame, or `None` past the last one.
    fn next_frame(&mut self) -> Result<Option<DecodedMediaFrame>, MediaProducerError>;

    /// Start over from the first frame.
    fn rewind(&mut self) -> Result<(), MediaProducerError>;
}

/// The bytes a producer decodes.
#[derive(Debug, Clone)]
pub(super) enum MediaInput {
    Path(PathBuf),
    Bytes(Arc<[u8]>),
}

trait MediaRead: BufRead + Seek {}
impl<T: BufRead + Seek> MediaRead for T {}

impl MediaInput {
    fn reader(&self) -> Result<Box<dyn MediaRead>, MediaProducerError> {
        match self {
            Self::Path(path) => File::open(path)
                .map(|file| Box::new(BufReader::new(file)) as Box<dyn MediaRead>)
                .map_err(|source| read_error(path, source)),
            Self::Bytes(bytes) => Ok(Box::new(Cursor::new(Arc::clone(bytes)))),
        }
    }

    pub(super) fn bytes(&self) -> Result<Arc<[u8]>, MediaProducerError> {
        match self {
            Self::Path(path) => std::fs::read(path)
                .map(Arc::from)
                .map_err(|source| read_error(path, source)),
            Self::Bytes(bytes) => Ok(Arc::clone(bytes)),
        }
    }

    fn path(&self) -> &Path {
        match self {
            Self::Path(path) => path,
            Self::Bytes(_) => Path::new("<memory>"),
        }
    }
}

pub(super) fn read_error(path: &Path, source: std::io::Error) -> MediaProducerError {
    MediaProducerError::Read {
        path: path.to_path_buf(),
        source: Arc::new(source),
    }
}

/// The animated image formats, each decoded frame by frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AnimationFormat {
    Gif,
    Apng,
    WebP,
}

/// What an animation holds, read from its container without decoding a
/// frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationInfo {
    pub width: u32,
    pub height: u32,
    pub frame_count: u32,
    /// One run through every frame. `None` where the container does not say
    /// without decoding.
    pub duration_us: Option<u64>,
}

impl AnimationInfo {
    fn run_size(self) -> RunSize {
        let frames = u64::from(self.frame_count);
        RunSize {
            bytes: frame_byte_len(self.width, self.height).saturating_mul(frames),
            frames,
        }
    }
}

/// Read an animated image's frame count, size, and duration from its
/// container.
///
/// `None` for any other media type, a still image, and bytes that do not
/// parse.
#[must_use]
pub fn animation_info(reader: impl BufRead + Seek, mime_type: &str) -> Option<AnimationInfo> {
    let format = match mime_type {
        "image/gif" => AnimationFormat::Gif,
        "image/apng" => AnimationFormat::Apng,
        "image/webp" => AnimationFormat::WebP,
        _ => return None,
    };
    probe(format, reader)
        .ok()
        .flatten()
        .filter(|info| info.frame_count > 1)
}

/// `None` for an image of the format that is not animated.
fn probe(
    format: AnimationFormat,
    reader: impl BufRead + Seek,
) -> Result<Option<AnimationInfo>, MediaProducerError> {
    match format {
        AnimationFormat::Gif => probe_gif(reader).map(Some),
        AnimationFormat::Apng => probe_apng(reader),
        AnimationFormat::WebP => probe_webp(reader),
    }
}

fn probe_gif(reader: impl BufRead) -> Result<AnimationInfo, MediaProducerError> {
    let mut options = gif::DecodeOptions::new();
    options.skip_frame_decoding(true);
    let mut decoder = options.read_info(reader).map_err(probe_error)?;
    let mut frame_count = 0_u32;
    let mut duration_us = 0_u64;
    while let Some(frame) = decoder.next_frame_info().map_err(probe_error)? {
        frame_count = frame_count.saturating_add(1);
        duration_us = duration_us.saturating_add(gif_delay_us(frame.delay));
    }
    Ok(AnimationInfo {
        width: u32::from(decoder.width()),
        height: u32::from(decoder.height()),
        frame_count,
        duration_us: Some(duration_us),
    })
}

/// A GIF delay counts hundredths of a second; none means the default.
fn gif_delay_us(delay: u16) -> u64 {
    if delay == 0 {
        DEFAULT_FRAME_DURATION_US
    } else {
        u64::from(delay) * 10_000
    }
}

fn probe_apng(reader: impl BufRead + Seek) -> Result<Option<AnimationInfo>, MediaProducerError> {
    // Text and color profile chunks can be large and say nothing the probe
    // reads. Skipping them keeps it inside the decoder's default budget for
    // any file the frame decoder itself accepts.
    let mut decoder = png::Decoder::new(reader);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let reader = decoder.read_info().map_err(probe_error)?;
    let info = reader.info();
    Ok(info.animation_control.map(|animation| AnimationInfo {
        width: info.width,
        height: info.height,
        frame_count: animation.num_frames,
        duration_us: None,
    }))
}

fn probe_webp(reader: impl BufRead + Seek) -> Result<Option<AnimationInfo>, MediaProducerError> {
    let decoder = image_webp::WebPDecoder::new(reader).map_err(probe_error)?;
    if !decoder.is_animated() {
        return Ok(None);
    }
    let (width, height) = decoder.dimensions();
    Ok(Some(AnimationInfo {
        width,
        height,
        frame_count: decoder.num_frames(),
        duration_us: Some(decoder.loop_duration().saturating_mul(1_000)),
    }))
}

fn probe_error(error: impl std::fmt::Display) -> MediaProducerError {
    MediaProducerError::Probe(error.to_string())
}

/// An animated image, decoded a frame at a time from its start.
pub(super) struct AnimationSource {
    input: MediaInput,
    format: AnimationFormat,
    info: AnimationInfo,
    frames: Frames<'static>,
}

impl AnimationSource {
    /// `None` when the image is a still of an animated format.
    pub(super) fn open(
        input: MediaInput,
        format: AnimationFormat,
    ) -> Result<Option<Self>, MediaProducerError> {
        let Some(info) = probe(format, input.reader()?)? else {
            return Ok(None);
        };
        if info.width == 0 || info.height == 0 {
            return Err(MediaProducerError::EmptyFrame {
                width: info.width,
                height: info.height,
            });
        }
        if info.width > MAX_ANIMATION_DIMENSION || info.height > MAX_ANIMATION_DIMENSION {
            return Err(MediaProducerError::FrameTooLarge {
                width: info.width,
                height: info.height,
                max: MAX_ANIMATION_DIMENSION,
            });
        }
        let frames = open_frames(&input, format)?;
        Ok(Some(Self {
            input,
            format,
            info,
            frames,
        }))
    }
}

fn open_frames(
    input: &MediaInput,
    format: AnimationFormat,
) -> Result<Frames<'static>, MediaProducerError> {
    let reader = input.reader()?;
    // The size checked at open is the image's. Each frame names a size of
    // its own, and the decoder allocates that before it draws, so the bound
    // on it has to be the decoder's.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_ANIMATION_DIMENSION);
    limits.max_image_height = Some(MAX_ANIMATION_DIMENSION);
    limits.max_alloc = Some(MAX_DECODER_ALLOCATION_BYTES);
    Ok(match format {
        AnimationFormat::Gif => {
            let mut decoder = GifDecoder::new(reader)?;
            decoder.set_limits(limits)?;
            decoder.into_frames()
        }
        AnimationFormat::Apng => {
            let mut decoder = PngDecoder::new(reader)?;
            decoder.set_limits(limits)?;
            decoder.apng()?.into_frames()
        }
        AnimationFormat::WebP => {
            let mut decoder = WebPDecoder::new(reader)?;
            decoder.set_limits(limits)?;
            decoder.into_frames()
        }
    })
}

impl FrameSource for AnimationSource {
    fn delay_unit(&self) -> Duration {
        match self.format {
            AnimationFormat::WebP => Duration::from_millis(1),
            AnimationFormat::Gif => Duration::from_millis(10),
            AnimationFormat::Apng => Duration::ZERO,
        }
    }

    fn run_size(&self) -> Option<RunSize> {
        Some(self.info.run_size())
    }

    fn next_frame(&mut self) -> Result<Option<DecodedMediaFrame>, MediaProducerError> {
        let Some(frame) = self.frames.next().transpose()? else {
            return Ok(None);
        };
        let duration_us = delay_us(frame.delay());
        Ok(Some(DecodedMediaFrame {
            canvas: canvas_from_rgba_image(frame.into_buffer())?,
            duration_us,
        }))
    }

    fn rewind(&mut self) -> Result<(), MediaProducerError> {
        self.frames = open_frames(&self.input, self.format)?;
        Ok(())
    }
}

/// Decode a still image to its one frame.
pub(super) fn decode_still(input: &MediaInput) -> Result<DecodedMediaFrame, MediaProducerError> {
    let image = ImageReader::new(input.reader()?)
        .with_guessed_format()
        .map_err(|source| read_error(input.path(), source))?
        .decode()?
        .into_rgba8();
    Ok(DecodedMediaFrame {
        canvas: canvas_from_rgba_image(image)?,
        duration_us: DEFAULT_FRAME_DURATION_US,
    })
}

/// Decode every PNG of a directory, in the order of their names.
pub(super) fn decode_png_sequence_dir(
    path: &Path,
    frame_duration_us: u64,
) -> Result<Vec<DecodedMediaFrame>, MediaProducerError> {
    let mut paths = std::fs::read_dir(path)
        .map_err(|source| read_error(path, source))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
        })
        .collect::<Vec<_>>();
    paths.sort();
    decode_png_sequence(&paths, frame_duration_us)
}

pub(super) fn decode_png_sequence(
    paths: &[PathBuf],
    frame_duration_us: u64,
) -> Result<Vec<DecodedMediaFrame>, MediaProducerError> {
    if paths.is_empty() {
        return Err(MediaProducerError::EmptySequence);
    }
    paths
        .iter()
        .map(|path| {
            let mut frame = decode_still(&MediaInput::Path(path.clone()))?;
            frame.duration_us = frame_duration_us.max(1);
            Ok(frame)
        })
        .collect()
}

fn canvas_from_rgba_image(image: image::RgbaImage) -> Result<Canvas, MediaProducerError> {
    let (width, height) = image.dimensions();
    Canvas::try_from_vec(image.into_raw(), width, height)
        .map_err(|_| MediaProducerError::EmptyFrame { width, height })
}

fn delay_us(delay: image::Delay) -> u64 {
    let (numerator, denominator) = delay.numer_denom_ms();
    if denominator == 0 || numerator == 0 {
        return DEFAULT_FRAME_DURATION_US;
    }
    u64::from(numerator)
        .saturating_mul(1_000)
        .saturating_div(u64::from(denominator))
        .max(1)
}
