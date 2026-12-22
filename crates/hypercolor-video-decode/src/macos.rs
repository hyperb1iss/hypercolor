//! AVFoundation decoding: an asset reader hands out BGRA frames from the
//! file's first video track, and a rewind starts a fresh reader.

use std::path::Path;
use std::slice;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_av_foundation::{
    AVAsset, AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput,
    AVAssetReferenceRestrictions, AVAssetTrack, AVMediaTypeVideo, AVURLAsset,
    AVURLAssetOverrideMIMETypeKey, AVURLAssetReferenceRestrictionsKey,
};
use objc2_core_foundation::{CFGetTypeID, CFString, CFType, CGAffineTransform, CGSize};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetTypeID,
    CVPixelBufferGetWidth, CVPixelBufferIsPlanar, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA,
    kCVReturnSuccess,
};
use objc2_foundation::{NSDictionary, NSError, NSNumber, NSString, NSURL};

use crate::timing::FrameDurations;
use crate::{Container, QuarterTurns, VideoError, VideoFrame, VideoRequest, fit_within};

/// How long a frame lasts when neither its sample nor the track says.
const FALLBACK_FRAME_US: u64 = 33_333;

type OutputSettings = NSDictionary<NSString, AnyObject>;

pub(crate) struct Decoder {
    asset: Retained<AVURLAsset>,
    track: Retained<AVAssetTrack>,
    settings: Retained<OutputSettings>,
    run: Run,
    turns: QuarterTurns,
    max_width: u32,
    max_height: u32,
    duration_us: Option<u64>,
    nominal_frame_us: u64,
}

impl Decoder {
    pub(crate) fn open(path: &Path, request: &VideoRequest) -> Result<Self, VideoError> {
        let mime_type = match request.container {
            Container::Mp4 => "video/mp4",
            Container::WebM => return Err(VideoError::Unsupported("WebM video on macOS".into())),
        };
        match std::fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(decode(format!("{} is not a file", path.display()))),
            Err(error) => return Err(decode(format!("cannot read {}: {error}", path.display()))),
        }
        autoreleasepool(|_| Self::open_asset(path, mime_type, request))
    }

    pub(crate) fn open_stream(_url: &str, _request: &VideoRequest) -> Result<Self, VideoError> {
        Err(VideoError::Unsupported("live streams on macOS".into()))
    }

    pub(crate) fn duration_us(&self) -> Option<u64> {
        self.duration_us
    }

    pub(crate) fn next_frame(&mut self) -> Result<Option<VideoFrame>, VideoError> {
        autoreleasepool(|_| {
            loop {
                let Some(sample) = self.run.next_sample()? else {
                    return Ok(None);
                };
                if let Some(frame) = self.frame_from(&sample)? {
                    return Ok(Some(frame));
                }
            }
        })
    }

    pub(crate) fn rewind(&mut self) -> Result<(), VideoError> {
        autoreleasepool(|_| {
            self.run.cancel();
            match Run::start(&self.asset, &self.track, &self.settings) {
                Ok(run) => {
                    self.run = run;
                    Ok(())
                }
                Err(error) => {
                    self.run.state = RunState::Failed("the decoder could not start over".into());
                    Err(error)
                }
            }
        })
    }

    fn open_asset(
        path: &Path,
        mime_type: &str,
        request: &VideoRequest,
    ) -> Result<Self, VideoError> {
        let url = NSURL::from_file_path(path)
            .ok_or_else(|| decode(format!("{} is not a usable file path", path.display())))?;
        // SAFETY: Process-lifetime NSString constants. The MIME override is
        // exported since macOS 14 and so present at the 15.2 deployment
        // floor; the reference restrictions are far older.
        let (mime_key, references_key) = unsafe {
            (
                AVURLAssetOverrideMIMETypeKey,
                AVURLAssetReferenceRestrictionsKey,
            )
        };
        let mime_type = NSString::from_str(mime_type);
        // A movie may name media kept in another file. An upload must not
        // be able to play something else on this machine, so only what is
        // inside the file itself is read.
        let own_media_only = NSNumber::new_usize(AVAssetReferenceRestrictions::ForbidAll.0);
        let options = NSDictionary::<NSString, AnyObject>::from_slices(
            &[mime_key, references_key],
            &[
                AsRef::<AnyObject>::as_ref(&*mime_type),
                AsRef::<AnyObject>::as_ref(&*own_media_only),
            ],
        );
        // SAFETY: The URL is a live file URL, and the options map each
        // NSString key to the value it takes: an NSString MIME type and an
        // NSNumber holding AVAssetReferenceRestrictions.
        let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&url, Some(&options)) };
        let track = first_video_track(&asset)?
            .ok_or_else(|| decode(format!("{} holds no video track", path.display())))?;

        // SAFETY: The asset and its track are live. These synchronous
        // accessors block this worker thread until each value loads.
        let (decodable, readable) = unsafe { (track.isDecodable(), asset.isReadable()) };
        if !decodable {
            return Err(VideoError::Unsupported("the codec this video uses".into()));
        }
        if !readable {
            return Err(decode(format!(
                "{} cannot be read as video",
                path.display()
            )));
        }
        // SAFETY: As above: live objects, synchronous accessors.
        let (natural_size, transform, frame_rate, asset_duration, track_range) = unsafe {
            (
                track.naturalSize(),
                track.preferredTransform(),
                track.nominalFrameRate(),
                asset.duration(),
                track.timeRange(),
            )
        };

        let turns = quarter_turns(transform);
        let settings = output_settings(scaled_size(natural_size, turns, request))?;
        let run = Run::start(&asset, &track, &settings)?;
        Ok(Self {
            asset,
            track,
            settings,
            run,
            turns,
            max_width: request.max_width,
            max_height: request.max_height,
            duration_us: positive(time_us(asset_duration))
                .or_else(|| positive(time_us(track_range.duration))),
            nominal_frame_us: nominal_frame_us(frame_rate),
        })
    }

    fn frame_from(&mut self, sample: &CMSampleBuffer) -> Result<Option<VideoFrame>, VideoError> {
        // SAFETY: The sample buffer is retained for the length of this call.
        let (image, duration, presented) = unsafe {
            (
                sample.image_buffer(),
                sample.duration(),
                sample.presentation_time_stamp(),
            )
        };
        // A sample without a picture is a marker.
        let Some(image) = image else {
            return Ok(None);
        };
        let presented_us = time_us(presented);
        let gap_us = presented_us
            .zip(self.run.last_presented_us)
            .and_then(|(now, before)| now.checked_sub(before));
        let duration_us = time_parts(duration)
            .and_then(|(value, scale)| {
                positive(Some(value)).map(|ticks| self.run.durations.next_us(ticks, scale))
            })
            .or_else(|| positive(gap_us))
            .unwrap_or(self.nominal_frame_us);
        self.run.last_presented_us = presented_us.or(self.run.last_presented_us);

        let frame = copy_bgra(&image, duration_us)?;
        Ok(Some(
            frame
                .turned(self.turns)
                .fitted_within(self.max_width, self.max_height),
        ))
    }
}

/// One pass through the track. An asset reader cannot restart, so each
/// rewind starts a new run.
struct Run {
    reader: Retained<AVAssetReader>,
    output: Retained<AVAssetReaderTrackOutput>,
    state: RunState,
    last_presented_us: Option<i64>,
    durations: FrameDurations,
}

enum RunState {
    Reading,
    Finished,
    Failed(String),
}

impl Run {
    fn start(
        asset: &AVAsset,
        track: &AVAssetTrack,
        settings: &OutputSettings,
    ) -> Result<Self, VideoError> {
        // SAFETY: The track belongs to the asset, and the settings ask for
        // uncompressed, optionally resized BGRA, which a video track output
        // accepts.
        let output = unsafe {
            AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
                track,
                Some(settings),
            )
        };
        // SAFETY: The output belongs to no reader yet, so its copy policy may
        // still change.
        unsafe { output.setAlwaysCopiesSampleData(false) };
        // SAFETY: The asset is live.
        let reader = unsafe { AVAssetReader::assetReaderWithAsset_error(asset) }
            .map_err(|error| decode(describe(&error)))?;
        // SAFETY: The reader has not started and the output is new, and
        // canAddOutput clears it before addOutput, which would otherwise
        // throw.
        unsafe {
            if !reader.canAddOutput(&output) {
                return Err(decode("AVFoundation refused a reader for this track"));
            }
            reader.addOutput(&output);
        }
        // SAFETY: The reader holds its one output and has not started, so
        // startReading does not throw.
        if !unsafe { reader.startReading() } {
            return Err(decode(reader_failure(
                &reader,
                "the decoder could not start",
            )));
        }
        Ok(Self {
            reader,
            output,
            state: RunState::Reading,
            last_presented_us: None,
            durations: FrameDurations::default(),
        })
    }

    fn next_sample(&mut self) -> Result<Option<Retained<CMSampleBuffer>>, VideoError> {
        if matches!(self.state, RunState::Reading) {
            // SAFETY: The output's reader has started, and this thread is
            // the only one that touches either.
            if let Some(sample) = unsafe { self.output.copyNextSampleBuffer() } {
                return Ok(Some(sample));
            }
            self.state = self.end_state();
        }
        match &self.state {
            RunState::Failed(message) => Err(decode(message.clone())),
            RunState::Reading | RunState::Finished => Ok(None),
        }
    }

    /// Why the output ran dry.
    fn end_state(&self) -> RunState {
        // SAFETY: The reader is live.
        match unsafe { self.reader.status() } {
            AVAssetReaderStatus::Failed => {
                RunState::Failed(reader_failure(&self.reader, "the decoder failed"))
            }
            // With a single output, running dry while still reading is the
            // end of the track.
            AVAssetReaderStatus::Completed | AVAssetReaderStatus::Reading => RunState::Finished,
            status => RunState::Failed(format!(
                "the decoder stopped early (reader status {})",
                status.0
            )),
        }
    }

    fn cancel(&self) {
        // SAFETY: The reader is live, and no copy is in flight because this
        // thread is the only one that reads from it.
        unsafe {
            if self.reader.status() == AVAssetReaderStatus::Reading {
                self.reader.cancelReading();
            }
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        autoreleasepool(|_| self.cancel());
    }
}

#[expect(
    deprecated,
    reason = "the decoder owns a worker thread that may block until the track list loads"
)]
fn first_video_track(asset: &AVAsset) -> Result<Option<Retained<AVAssetTrack>>, VideoError> {
    // SAFETY: A process-lifetime NSString constant.
    let video = unsafe { AVMediaTypeVideo }
        .ok_or_else(|| decode("AVFoundation names no video media type"))?;
    // SAFETY: The asset is live. The call blocks until its tracks load.
    let tracks = unsafe { asset.tracksWithMediaType(video) };
    Ok(tracks.firstObject())
}

/// Ask for BGRA, and for `size` when the stored picture must shrink.
fn output_settings(size: Option<(u32, u32)>) -> Result<Retained<OutputSettings>, VideoError> {
    // SAFETY: Process-lifetime immutable CFString constants from Core Video.
    let (format_key, width_key, height_key) = unsafe {
        (
            kCVPixelBufferPixelFormatTypeKey,
            kCVPixelBufferWidthKey,
            kCVPixelBufferHeightKey,
        )
    };
    let mut keys = vec![ns_key(format_key)?];
    let mut values = vec![NSNumber::new_u32(kCVPixelFormatType_32BGRA)];
    if let Some((width, height)) = size {
        keys.extend([ns_key(width_key)?, ns_key(height_key)?]);
        values.extend([NSNumber::new_u32(width), NSNumber::new_u32(height)]);
    }
    let values: Vec<&AnyObject> = values
        .iter()
        .map(|value| AsRef::<AnyObject>::as_ref(&**value))
        .collect();
    Ok(OutputSettings::from_slices(&keys, &values))
}

/// A Core Foundation string key as the Foundation string it bridges to.
fn ns_key(key: &CFString) -> Result<&NSString, VideoError> {
    AsRef::<AnyObject>::as_ref(key)
        .downcast_ref::<NSString>()
        .ok_or_else(|| decode("a Core Video key is not a string"))
}

/// The size to ask the reader for: the stored picture fitted into the
/// request's box, with the box's sides swapped when the track plays a
/// quarter turn round. `None` when the stored size already fits or is
/// unknown.
fn scaled_size(natural: CGSize, turns: QuarterTurns, request: &VideoRequest) -> Option<(u32, u32)> {
    let stored = (pixel_side(natural.width)?, pixel_side(natural.height)?);
    let (box_width, box_height) = match turns {
        QuarterTurns::One | QuarterTurns::Three => (request.max_height, request.max_width),
        QuarterTurns::Zero | QuarterTurns::Two => (request.max_width, request.max_height),
    };
    let fitted = fit_within(stored.0, stored.1, box_width, box_height);
    (fitted != stored).then_some(fitted)
}

fn pixel_side(points: f64) -> Option<u32> {
    let side = points.round();
    (1.0..=f64::from(u32::MAX))
        .contains(&side)
        .then_some(side as u32)
}

/// How far the track turns its frames clockwise for display.
///
/// The transform maps stored coordinates to display coordinates with y
/// pointing down, so the stored x axis lands at `atan2(b, a)`, and with y
/// down a positive angle runs clockwise. A phone held upright records
/// `(0, 1, -1, 0)`: a quarter turn clockwise.
fn quarter_turns(transform: CGAffineTransform) -> QuarterTurns {
    let degrees = transform.b.atan2(transform.a).to_degrees();
    if degrees.is_finite() {
        QuarterTurns::from_clockwise_degrees(degrees.round() as i32)
    } else {
        QuarterTurns::Zero
    }
}

fn nominal_frame_us(frames_per_second: f32) -> u64 {
    let micros = (1_000_000.0 / f64::from(frames_per_second)).round();
    if micros.is_finite() && micros >= 1.0 {
        micros as u64
    } else {
        FALLBACK_FRAME_US
    }
}

/// A finite Core Media time in microseconds.
fn time_us(time: CMTime) -> Option<i64> {
    let (value, timescale) = time_parts(time)?;
    i64::try_from(i128::from(value) * 1_000_000 / i128::from(timescale)).ok()
}

fn time_parts(time: CMTime) -> Option<(i64, u64)> {
    let CMTime {
        value,
        timescale,
        flags,
        ..
    } = time;
    if !flags.contains(CMTimeFlags::Valid)
        || flags.intersects(CMTimeFlags::ImpliedValueFlagsMask)
        || timescale <= 0
    {
        return None;
    }
    Some((value, u64::try_from(timescale).ok()?))
}

fn positive(micros: Option<i64>) -> Option<u64> {
    micros
        .and_then(|micros| u64::try_from(micros).ok())
        .filter(|micros| *micros > 0)
}

fn copy_bgra(image: &CVPixelBuffer, duration_us: u64) -> Result<VideoFrame, VideoError> {
    let image_type: &CFType = image;
    if CFGetTypeID(Some(image_type)) != CVPixelBufferGetTypeID() {
        return Err(decode(
            "the decoder handed out an image that is not a pixel buffer",
        ));
    }
    let format = CVPixelBufferGetPixelFormatType(image);
    if format != kCVPixelFormatType_32BGRA || CVPixelBufferIsPlanar(image) {
        return Err(decode(format!(
            "the decoder handed out {} pixels, not BGRA",
            fourcc(format)
        )));
    }
    ReadLock::new(image)?.frame(duration_us)
}

/// A pixel buffer's memory, locked for reading until this drops.
struct ReadLock<'a> {
    pixels: &'a CVPixelBuffer,
}

impl<'a> ReadLock<'a> {
    fn new(pixels: &'a CVPixelBuffer) -> Result<Self, VideoError> {
        // SAFETY: The pixel buffer outlives the lock, and Drop releases this
        // read-only lock with the same flags.
        let status =
            unsafe { CVPixelBufferLockBaseAddress(pixels, CVPixelBufferLockFlags::ReadOnly) };
        if status == kCVReturnSuccess {
            Ok(Self { pixels })
        } else {
            Err(decode(format!(
                "could not lock a decoded frame (CVReturn {status})"
            )))
        }
    }

    /// The locked packed BGRA buffer as a frame, padding dropped.
    fn frame(&self, duration_us: u64) -> Result<VideoFrame, VideoError> {
        let width = CVPixelBufferGetWidth(self.pixels);
        let height = CVPixelBufferGetHeight(self.pixels);
        let stride = CVPixelBufferGetBytesPerRow(self.pixels);
        let unreadable = || {
            decode(format!(
                "a decoded {width}x{height} frame has no readable rows"
            ))
        };
        let row_bytes = width.checked_mul(4).ok_or_else(unreadable)?;
        if height == 0 || stride < row_bytes {
            return Err(unreadable());
        }
        // Every row's offset is known to fit before any is taken.
        stride
            .checked_mul(height - 1)
            .and_then(|rows| rows.checked_add(row_bytes))
            .filter(|&length| isize::try_from(length).is_ok())
            .ok_or_else(unreadable)?;
        let base = CVPixelBufferGetBaseAddress(self.pixels);
        if base.is_null() {
            return Err(unreadable());
        }
        let (Ok(wide), Ok(tall)) = (u32::try_from(width), u32::try_from(height)) else {
            return Err(unreadable());
        };
        let base = base.cast::<u8>().cast_const();
        let rows = (0..height).map(|row| {
            // SAFETY: The buffer stays locked while `self` lives, which
            // outlasts this iterator. A packed buffer's rows start at its
            // base address `stride` bytes apart, and the check above
            // shows the last one ends without overflow. Only a row's pixels are
            // borrowed: its padding may never have been written.
            unsafe { slice::from_raw_parts(base.add(row * stride), row_bytes) }
        });
        VideoFrame::from_bgra_rows(wide, tall, rows, duration_us).ok_or_else(unreadable)
    }
}

impl Drop for ReadLock<'_> {
    fn drop(&mut self) {
        // SAFETY: Pairs with the successful read-only lock taken in `new`.
        unsafe { CVPixelBufferUnlockBaseAddress(self.pixels, CVPixelBufferLockFlags::ReadOnly) };
    }
}

fn fourcc(code: u32) -> String {
    code.to_be_bytes()
        .iter()
        .map(|&byte| {
            if byte.is_ascii_graphic() || byte == b' ' {
                char::from(byte)
            } else {
                '?'
            }
        })
        .collect()
}

fn describe(error: &NSError) -> String {
    format!(
        "{} ({} {})",
        error.localizedDescription(),
        error.domain(),
        error.code()
    )
}

fn reader_failure(reader: &AVAssetReader, fallback: &str) -> String {
    // SAFETY: The reader is live.
    unsafe { reader.error() }.map_or_else(|| fallback.to_owned(), |error| describe(&error))
}

fn decode(message: impl Into<String>) -> VideoError {
    VideoError::Decode(message.into())
}
