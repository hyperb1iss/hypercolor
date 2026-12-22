#![deny(missing_docs)]
#![deny(unsafe_op_in_unsafe_fn)]
#![cfg_attr(
    not(any(target_os = "windows", target_os = "macos")),
    forbid(unsafe_code)
)]

//! Video decoded by what each platform already ships: Media Foundation on
//! Windows, AVFoundation on macOS, and an `ffmpeg` process everywhere else.
//!
//! Nothing here is linked against a decoder the machine might not have. A
//! missing decoder is an error from [`VideoDecoder::open`], never a daemon
//! that fails to start.

use std::marker::PhantomData;
use std::path::Path;

mod frame;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod process;
mod timing;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
use process as platform;
#[cfg(target_os = "windows")]
use windows as platform;

pub use frame::{QuarterTurns, fit_within};

/// One decoded picture and how long it stays on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFrame {
    /// Columns of pixels.
    pub width: u32,
    /// Rows of pixels.
    pub height: u32,
    /// Tightly packed RGBA, top row first: `width * height * 4` bytes.
    pub rgba: Vec<u8>,
    /// How long the frame stays on screen, in microseconds. Never zero.
    pub duration_us: u64,
}

/// The file formats a decoder is asked to open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    /// MPEG-4 Part 14.
    Mp4,
    /// WebM.
    WebM,
}

/// What to decode and how large its frames may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoRequest {
    /// The container the bytes hold. The decoder is told, never left to
    /// guess from a file name.
    pub container: Container,
    /// Frames wider than this are scaled down, keeping their shape.
    pub max_width: u32,
    /// Frames taller than this are scaled down, keeping their shape.
    pub max_height: u32,
}

/// Why a video could not be opened or decoded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VideoError {
    /// The decoder this platform uses is not installed.
    #[error("video playback needs {0}")]
    DecoderMissing(String),
    /// The platform's decoder cannot play this.
    #[error("this system cannot play {0}")]
    Unsupported(String),
    /// The decoder started and then failed.
    #[error("failed to decode video: {0}")]
    Decode(String),
}

/// A video decoded one frame at a time, in presentation order.
///
/// A decoder belongs to the thread that opened it.
pub struct VideoDecoder {
    inner: platform::Decoder,
    _same_thread: PhantomData<*const ()>,
}

impl VideoDecoder {
    /// Open the video file at `path`.
    ///
    /// # Errors
    ///
    /// The decoder is missing, cannot play this container or codec, or
    /// could not read the file.
    pub fn open(path: &Path, request: &VideoRequest) -> Result<Self, VideoError> {
        platform::Decoder::open(path, request).map(Self::new)
    }

    /// Open the live stream at `url`. A live stream has no duration and
    /// cannot rewind.
    ///
    /// # Errors
    ///
    /// The decoder is missing, the platform cannot play live streams, or
    /// the stream could not be reached.
    pub fn open_stream(url: &str, request: &VideoRequest) -> Result<Self, VideoError> {
        platform::Decoder::open_stream(url, request).map(Self::new)
    }

    fn new(inner: platform::Decoder) -> Self {
        Self {
            inner,
            _same_thread: PhantomData,
        }
    }

    /// A handle that ends this decoder's wait from another thread.
    pub fn stop_handle(&self) -> StopHandle {
        StopHandle {
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            inner: self.inner.stop_handle(),
        }
    }

    /// One run through the file in microseconds, when the container says.
    pub fn duration_us(&self) -> Option<u64> {
        self.inner.duration_us()
    }

    /// The next frame, or `None` past the last one.
    ///
    /// # Errors
    ///
    /// The decoder failed part way through.
    pub fn next_frame(&mut self) -> Result<Option<VideoFrame>, VideoError> {
        self.inner.next_frame()
    }

    /// Start over from the first frame.
    ///
    /// # Errors
    ///
    /// The decoder could not be restarted.
    pub fn rewind(&mut self) -> Result<(), VideoError> {
        self.inner.rewind()
    }
}

/// Ends a decoder's wait from another thread.
///
/// A decoder reading a live stream waits for as long as the stream is
/// quiet. Stopping it makes that wait, and every read after it, fail at
/// once. Decoders that never wait on a network have nothing to stop.
#[derive(Debug, Clone, Default)]
pub struct StopHandle {
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    inner: process::StopHandle,
}

impl StopHandle {
    /// Stop the decoder this handle came from.
    pub fn stop(&self) {
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        self.inner.stop();
    }
}

impl std::fmt::Debug for VideoDecoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VideoDecoder")
            .finish_non_exhaustive()
    }
}
