use std::path::{Path, PathBuf};
use std::sync::Arc;

use image::ImageError;
use thiserror::Error;

use super::player::{Opened, Player};
#[cfg(feature = "media-video")]
use super::source::read_error;
use super::source::{
    AnimationFormat, AnimationSource, DEFAULT_FRAME_DURATION_US, MediaInput, decode_png_sequence,
    decode_png_sequence_dir, decode_still,
};
#[cfg(feature = "media-video")]
use super::video::{LiveStreamProducer, VideoSource};
use crate::asset::library::StreamUrlPolicy;
#[cfg(feature = "media-video")]
use crate::asset::library::stream_url_from_bytes_with_policy;
use crate::spatial::sample_viewport;
use hypercolor_types::canvas::Canvas;
use hypercolor_types::layer::MediaPlayback;
use hypercolor_types::viewport::{FitMode, ViewportRect};

#[cfg(feature = "media-video")]
const STREAM_URL_MIME: &str = "application/vnd.hypercolor.stream-url";
const STATIC_MEDIA_ESTIMATED_COST_US: u64 = 0;
const ANIMATED_MEDIA_ESTIMATED_COST_US: u64 = 400;
#[cfg(feature = "media-lottie")]
const LOTTIE_MEDIA_ESTIMATED_COST_US: u64 = 8_000;
#[cfg(feature = "media-video")]
const VIDEO_MEDIA_ESTIMATED_COST_US: u64 = 20_000;
#[cfg(feature = "media-video")]
const STREAM_MEDIA_ESTIMATED_COST_US: u64 = 25_000;

#[derive(Debug, Clone, Error)]
pub enum MediaProducerError {
    #[error("failed to decode media: {0}")]
    Decode(#[source] Arc<ImageError>),
    #[error("failed to read media file {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: Arc<std::io::Error>,
    },
    #[error("failed to read media: {0}")]
    Probe(String),
    #[error("media has no frames")]
    EmptySequence,
    #[error("unsupported media type: {0}")]
    UnsupportedMime(String),
    #[error("video playback is not part of this build")]
    VideoUnavailable,
    #[error("media frame is {width}x{height}, past the {max} pixel limit")]
    FrameTooLarge { width: u32, height: u32, max: u32 },
    #[error("media frame is {width}x{height}, which holds no pixels")]
    EmptyFrame { width: u32, height: u32 },
    #[error("failed to start the media decoder: {0}")]
    Worker(String),
    #[cfg(feature = "media-lottie")]
    #[error("failed to decode Lottie animation")]
    LottieDecode,
    #[cfg(feature = "media-lottie")]
    #[error("Lottie animation data contains an embedded NUL byte")]
    LottieContainsNul,
    #[cfg(feature = "media-lottie")]
    #[error("Lottie animation has invalid dimensions {width}x{height}")]
    InvalidLottieSize { width: usize, height: usize },
    #[cfg(feature = "media-lottie")]
    #[error("Lottie animation has too many frames: {frame_count} (max {max})")]
    LottieFrameCountExceeded { frame_count: usize, max: usize },
    #[cfg(feature = "media-lottie")]
    #[error("Lottie animation decoded size {decoded_bytes} bytes exceeds max {max_bytes} bytes")]
    LottieDecodedBudgetExceeded {
        decoded_bytes: usize,
        max_bytes: usize,
    },
    #[cfg(feature = "media-video")]
    #[error("failed to decode video: {0}")]
    VideoDecode(String),
    #[cfg(feature = "media-video")]
    #[error("invalid stream URL asset")]
    InvalidStreamUrl,
}

impl From<ImageError> for MediaProducerError {
    fn from(error: ImageError) -> Self {
        Self::Decode(Arc::new(error))
    }
}

/// The frames of one media asset.
///
/// A producer decodes on a worker of its own, so making one never waits on
/// a decode: [`Self::open`] answers at once and the producer is loading
/// until its first frame is in. A run short enough to hold in memory is
/// decoded whole and read by position. A longer one is streamed from a
/// window of frames around one playhead that every layer drawing the asset
/// shares.
#[derive(Debug, Clone)]
pub struct MediaProducer {
    backend: Arc<Backend>,
    estimated_cost_us: u64,
}

#[derive(Debug)]
enum Backend {
    Player(Player),
    #[cfg(feature = "media-video")]
    LiveStream(LiveStreamProducer),
}

impl MediaProducer {
    /// Start decoding the asset at `path` and answer without waiting for it.
    ///
    /// A source that cannot be decoded still yields a producer: it has no
    /// frame and [`Self::error`] says why.
    #[must_use]
    pub fn open(path: &Path, mime_type: &str, stream_url_policy: &StreamUrlPolicy) -> Self {
        #[cfg(feature = "media-video")]
        if mime_type == STREAM_URL_MIME {
            return std::fs::read(path)
                .map_err(|source| read_error(path, source))
                .and_then(|bytes| Self::from_stream_url_bytes(&bytes, stream_url_policy))
                .unwrap_or_else(|error| Self::failed(error, STREAM_MEDIA_ESTIMATED_COST_US));
        }
        let _ = stream_url_policy;
        Self::decoding(MediaInput::Path(path.to_path_buf()), mime_type)
    }

    /// Decode the asset at `path`, waiting for its first frame.
    ///
    /// # Errors
    ///
    /// Why the asset cannot be read or decoded.
    pub fn from_path(path: &Path, mime_type: &str) -> Result<Self, MediaProducerError> {
        Self::from_path_with_stream_policy(path, mime_type, &StreamUrlPolicy::default())
    }

    /// [`Self::from_path`] with the policy a stream URL asset is held to.
    ///
    /// # Errors
    ///
    /// Why the asset cannot be read or decoded.
    pub fn from_path_with_stream_policy(
        path: &Path,
        mime_type: &str,
        stream_url_policy: &StreamUrlPolicy,
    ) -> Result<Self, MediaProducerError> {
        Self::open(path, mime_type, stream_url_policy).loaded()
    }

    /// Decode an asset held in memory, waiting for its first frame.
    ///
    /// # Errors
    ///
    /// Why the bytes cannot be decoded.
    pub fn from_bytes(bytes: &[u8], mime_type: &str) -> Result<Self, MediaProducerError> {
        Self::from_bytes_with_stream_policy(bytes, mime_type, &StreamUrlPolicy::default())
    }

    /// [`Self::from_bytes`] with the policy a stream URL asset is held to.
    ///
    /// # Errors
    ///
    /// Why the bytes cannot be decoded.
    pub fn from_bytes_with_stream_policy(
        bytes: &[u8],
        mime_type: &str,
        stream_url_policy: &StreamUrlPolicy,
    ) -> Result<Self, MediaProducerError> {
        #[cfg(feature = "media-video")]
        if mime_type == STREAM_URL_MIME {
            return Self::from_stream_url_bytes(bytes, stream_url_policy);
        }
        let _ = stream_url_policy;
        Self::decoding(MediaInput::Bytes(Arc::from(bytes)), mime_type).loaded()
    }

    /// Decode every PNG of a directory as one run, in the order of their
    /// names.
    ///
    /// # Errors
    ///
    /// Why the directory or one of its images cannot be read or decoded.
    pub fn from_png_sequence_dir(
        path: &Path,
        frame_duration_us: u64,
    ) -> Result<Self, MediaProducerError> {
        let path = path.to_path_buf();
        Self::playing(ANIMATED_MEDIA_ESTIMATED_COST_US, move || {
            decode_png_sequence_dir(&path, frame_duration_us).map(Opened::Frames)
        })
        .loaded()
    }

    /// Decode `paths` as one run of PNG frames.
    ///
    /// # Errors
    ///
    /// Why one of the images cannot be read or decoded.
    pub fn from_png_sequence_paths(
        paths: &[PathBuf],
        frame_duration_us: u64,
    ) -> Result<Self, MediaProducerError> {
        let paths = paths.to_vec();
        Self::playing(ANIMATED_MEDIA_ESTIMATED_COST_US, move || {
            decode_png_sequence(&paths, frame_duration_us).map(Opened::Frames)
        })
        .loaded()
    }

    /// Frames in one run. A streamed run counts what it has decoded until
    /// it has been through once.
    #[must_use]
    pub fn frame_count(&self) -> usize {
        match self.backend.as_ref() {
            Backend::Player(player) => player.frame_count(),
            #[cfg(feature = "media-video")]
            Backend::LiveStream(live_stream) => live_stream.frame_count(),
        }
    }

    #[must_use]
    pub fn has_renderable_frame(&self) -> bool {
        match self.backend.as_ref() {
            Backend::Player(player) => player.has_frame(),
            #[cfg(feature = "media-video")]
            Backend::LiveStream(live_stream) => live_stream.has_frame(),
        }
    }

    /// Whether the producer has neither a frame yet nor a reason it never
    /// will.
    #[must_use]
    pub fn is_loading(&self) -> bool {
        !self.has_renderable_frame() && self.error().is_none()
    }

    /// Whether a background worker decodes a live stream for this
    /// producer, which keeps running until the producer is dropped.
    #[must_use]
    pub fn is_live_stream(&self) -> bool {
        match self.backend.as_ref() {
            Backend::Player(_) => false,
            #[cfg(feature = "media-video")]
            Backend::LiveStream(_) => true,
        }
    }

    /// Whether the run is too long to hold and plays from a window of
    /// decoded frames.
    #[must_use]
    pub fn is_streaming(&self) -> bool {
        match self.backend.as_ref() {
            Backend::Player(player) => player.is_streaming(),
            #[cfg(feature = "media-video")]
            Backend::LiveStream(_) => false,
        }
    }

    /// Why the producer is not decoding. One that failed while it was
    /// playing keeps the frame it stopped on.
    #[must_use]
    pub fn error(&self) -> Option<String> {
        match self.backend.as_ref() {
            Backend::Player(player) => player.error(),
            #[cfg(feature = "media-video")]
            Backend::LiveStream(live_stream) => live_stream.last_error(),
        }
    }

    /// Length of one run, or zero while a streamed run has yet to finish
    /// its first.
    #[must_use]
    pub fn total_duration_us(&self) -> u64 {
        match self.backend.as_ref() {
            Backend::Player(player) => player.total_duration_us(),
            #[cfg(feature = "media-video")]
            Backend::LiveStream(_) => DEFAULT_FRAME_DURATION_US,
        }
    }

    #[must_use]
    pub const fn estimated_cost_us(&self) -> u64 {
        self.estimated_cost_us
    }

    /// The frame for this moment of `playback` at the asset's own size, once
    /// there is one.
    #[must_use]
    pub fn frame(&self, playback: &MediaPlayback, elapsed_ms: u64) -> Option<Canvas> {
        self.frame_for(0, playback, elapsed_ms)
    }

    /// [`Self::frame`] for one of several layers that draw this producer.
    ///
    /// A run held whole is read by position, so each layer plays it its own
    /// way. A streamed run has one playhead: the first `consumer` to draw it
    /// steers it with its `playback` and moves it with its `elapsed_ms`, the
    /// others are shown the same frame, and one of them takes over when the
    /// first stops drawing. Consumers of one producer share a clock.
    #[must_use]
    pub fn frame_for(
        &self,
        consumer: u64,
        playback: &MediaPlayback,
        elapsed_ms: u64,
    ) -> Option<Canvas> {
        match self.backend.as_ref() {
            Backend::Player(player) => player.frame(consumer, playback, elapsed_ms),
            #[cfg(feature = "media-video")]
            Backend::LiveStream(live_stream) => live_stream.latest_frame(),
        }
    }

    /// [`Self::frame`], or one black pixel while there is none.
    #[must_use]
    pub fn intrinsic_frame(&self, playback: &MediaPlayback, elapsed_ms: u64) -> Canvas {
        self.frame(playback, elapsed_ms)
            .unwrap_or_else(|| Canvas::new(1, 1))
    }

    #[must_use]
    pub fn render_frame(
        &self,
        playback: &MediaPlayback,
        elapsed_ms: u64,
        width: u32,
        height: u32,
    ) -> Canvas {
        self.render_frame_with_fit(playback, elapsed_ms, width, height, FitMode::Stretch)
    }

    #[must_use]
    pub fn render_frame_with_fit(
        &self,
        playback: &MediaPlayback,
        elapsed_ms: u64,
        width: u32,
        height: u32,
        fit_mode: FitMode,
    ) -> Canvas {
        let source = self.intrinsic_frame(playback, elapsed_ms);
        if source.width() == width && source.height() == height {
            return source;
        }

        let mut target = Canvas::new(width, height);
        sample_viewport(&mut target, &source, ViewportRect::full(), fit_mode, 1.0);
        target
    }

    #[cfg(feature = "media-video")]
    fn from_stream_url_bytes(
        bytes: &[u8],
        stream_url_policy: &StreamUrlPolicy,
    ) -> Result<Self, MediaProducerError> {
        let url = stream_url_from_bytes_with_policy(bytes, stream_url_policy)
            .ok_or(MediaProducerError::InvalidStreamUrl)?;
        Ok(Self {
            backend: Arc::new(Backend::LiveStream(LiveStreamProducer::spawn(url)?)),
            estimated_cost_us: STREAM_MEDIA_ESTIMATED_COST_US,
        })
    }

    fn decoding(input: MediaInput, mime_type: &str) -> Self {
        let mime_type = mime_type.to_owned();
        Self::playing(estimated_cost_us(&mime_type), move || {
            open_media(input, &mime_type)
        })
    }

    fn playing(
        estimated_cost_us: u64,
        open: impl FnOnce() -> Result<Opened, MediaProducerError> + Send + 'static,
    ) -> Self {
        Self {
            backend: Arc::new(Backend::Player(Player::spawn(open))),
            estimated_cost_us,
        }
    }

    #[cfg(feature = "media-video")]
    fn failed(error: MediaProducerError, estimated_cost_us: u64) -> Self {
        Self {
            backend: Arc::new(Backend::Player(Player::failed(error))),
            estimated_cost_us,
        }
    }

    fn loaded(self) -> Result<Self, MediaProducerError> {
        match self.backend.as_ref() {
            Backend::Player(player) => player.wait_loaded()?,
            #[cfg(feature = "media-video")]
            Backend::LiveStream(_) => {}
        }
        Ok(self)
    }
}

fn estimated_cost_us(mime_type: &str) -> u64 {
    match mime_type {
        "image/png" | "image/jpeg" => STATIC_MEDIA_ESTIMATED_COST_US,
        #[cfg(feature = "media-lottie")]
        "application/json" => LOTTIE_MEDIA_ESTIMATED_COST_US,
        #[cfg(feature = "media-video")]
        "video/mp4" | "video/webm" => VIDEO_MEDIA_ESTIMATED_COST_US,
        _ => ANIMATED_MEDIA_ESTIMATED_COST_US,
    }
}

/// Open `input` for decoding. Runs on the producer's worker.
fn open_media(input: MediaInput, mime_type: &str) -> Result<Opened, MediaProducerError> {
    if let MediaInput::Path(path) = &input
        && path.is_dir()
    {
        return decode_png_sequence_dir(path, DEFAULT_FRAME_DURATION_US).map(Opened::Frames);
    }

    match mime_type {
        "image/gif" => open_animation(input, AnimationFormat::Gif),
        "image/apng" => open_animation(input, AnimationFormat::Apng),
        "image/webp" => open_animation(input, AnimationFormat::WebP),
        "image/png" | "image/jpeg" => open_still(&input),
        #[cfg(not(feature = "media-lottie"))]
        "application/json" => Err(MediaProducerError::UnsupportedMime(
            "application/json (enable the media-lottie feature to decode Lottie assets)".to_owned(),
        )),
        #[cfg(feature = "media-lottie")]
        "application/json" => super::lottie::decode(&input.bytes()?).map(Opened::Frames),
        #[cfg(not(feature = "media-video"))]
        "video/mp4" | "video/webm" => Err(MediaProducerError::VideoUnavailable),
        #[cfg(feature = "media-video")]
        video_mime @ ("video/mp4" | "video/webm") => match &input {
            MediaInput::Path(path) => {
                VideoSource::open(path).map(|source| Opened::Source(Box::new(source)))
            }
            MediaInput::Bytes(_) => Err(MediaProducerError::UnsupportedMime(format!(
                "{video_mime} video decoding requires a file-backed asset"
            ))),
        },
        other => Err(MediaProducerError::UnsupportedMime(other.to_owned())),
    }
}

fn open_animation(
    input: MediaInput,
    format: AnimationFormat,
) -> Result<Opened, MediaProducerError> {
    match AnimationSource::open(input.clone(), format)? {
        Some(source) => Ok(Opened::Source(Box::new(source))),
        None => open_still(&input),
    }
}

fn open_still(input: &MediaInput) -> Result<Opened, MediaProducerError> {
    decode_still(input).map(|frame| Opened::Frames(vec![frame]))
}
