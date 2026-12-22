//! Media Foundation's Source Reader, found at run time.
//!
//! Windows N editions and Windows Server have no Media Foundation until the
//! Media Feature Pack is installed, so nothing here imports it: `mfplat.dll`
//! and `mfreadwrite.dll` are loaded on first use and each free function is
//! looked up by name. COM methods go through vtables and import nothing.

use std::ffi::{CStr, c_void};
use std::mem::ManuallyDrop;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::OnceLock;

use windows::Win32::Foundation::{E_POINTER, HMODULE, RPC_E_CHANGED_MODE};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer2, IMFAttributes, IMFByteStream, IMFMediaBuffer, IMFMediaType, IMFSample,
    IMFSourceReader, MF_ACCESSMODE_READ, MF_BYTESTREAM_CONTENT_TYPE, MF_E_INVALID_FORMAT,
    MF_E_INVALIDMEDIATYPE, MF_E_INVALIDSTREAMNUMBER, MF_E_INVALIDTYPE, MF_E_NO_MORE_TYPES,
    MF_E_TOPO_CODEC_NOT_FOUND, MF_E_TOPO_UNSUPPORTED, MF_E_UNSUPPORTED_BYTESTREAM_TYPE,
    MF_E_UNSUPPORTED_FORMAT, MF_FILE_ACCESSMODE, MF_FILE_FLAGS, MF_FILE_OPENMODE,
    MF_FILEFLAGS_NONE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_GEOMETRIC_APERTURE, MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE,
    MF_MT_VIDEO_ROTATION, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_PD_DURATION,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_CURRENT_TYPE_INDEX,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READER_MEDIASOURCE, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR,
    MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED, MF_VERSION, MF2DBuffer_LockFlags_Read,
    MFMediaType_Video, MFSTARTUP_LITE, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_RGB32, MFVideoFormat_VP80, MFVideoFormat_VP90,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PropVariantClear,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Variant::{VT_I8, VT_UI8};
use windows::core::{GUID, HRESULT, Interface, PCSTR, PCWSTR, w};

use crate::timing::FrameDurations;
use crate::{Container, QuarterTurns, VideoError, VideoFrame, VideoRequest};

const VIDEO_STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0.cast_unsigned();
const ALL_STREAMS: u32 = MF_SOURCE_READER_ALL_STREAMS.0.cast_unsigned();
const MEDIA_SOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0.cast_unsigned();
const CURRENT_TYPE: u32 = MF_SOURCE_READER_CURRENT_TYPE_INDEX.0.cast_unsigned();

const END_OF_STREAM: u32 = MF_SOURCE_READERF_ENDOFSTREAM.0.cast_unsigned();
const READ_ERROR: u32 = MF_SOURCE_READERF_ERROR.0.cast_unsigned();
const TYPE_CHANGED: u32 = (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0
    | MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED.0)
    .cast_unsigned();

/// Media Foundation times are in 100 ns units.
const TICKS_PER_US: u64 = 10;
const FALLBACK_FRAME_US: u64 = 33_333;
/// Reads that may come back without a picture (stream ticks, gaps, format
/// changes) before the decoder counts as stuck.
const EMPTY_READS: u32 = 256;

/// Failures that mean this machine has no way to play the bytes, rather
/// than that the bytes are broken.
const UNPLAYABLE: [HRESULT; 8] = [
    MF_E_UNSUPPORTED_BYTESTREAM_TYPE,
    MF_E_UNSUPPORTED_FORMAT,
    MF_E_INVALIDMEDIATYPE,
    MF_E_INVALIDTYPE,
    MF_E_INVALID_FORMAT,
    MF_E_TOPO_CODEC_NOT_FOUND,
    MF_E_TOPO_UNSUPPORTED,
    MF_E_NO_MORE_TYPES,
];

const CODECS: [(GUID, &str); 5] = [
    (MFVideoFormat_H264, "H.264 video"),
    (MFVideoFormat_HEVC, "HEVC video"),
    (MFVideoFormat_VP90, "VP9 video"),
    (MFVideoFormat_VP80, "VP8 video"),
    (MFVideoFormat_AV1, "AV1 video"),
];

pub(crate) struct Decoder {
    reader: IMFSourceReader,
    format: Format,
    max_width: u32,
    max_height: u32,
    duration_us: Option<u64>,
    previous_timestamp: Option<i64>,
    durations: FrameDurations,
    ended: bool,
    // Fields drop in order: the reader goes before Media Foundation shuts
    // down, and both before the thread leaves COM.
    _media_foundation: Started,
    _com: ComThread,
}

impl Decoder {
    pub(crate) fn open(path: &Path, request: &VideoRequest) -> Result<Self, VideoError> {
        let media_foundation = MediaFoundation::get()?;
        let com = ComThread::join()?;
        let started = Started::new(media_foundation)?;
        let reader = media_foundation.source_reader(path, request.container)?;
        media_foundation.select_rgb_video(&reader, request.container)?;
        let format = Format::read(&reader)?;
        let duration_us = presentation_duration_us(&reader);
        Ok(Self {
            reader,
            format,
            max_width: request.max_width,
            max_height: request.max_height,
            duration_us,
            previous_timestamp: None,
            durations: FrameDurations::default(),
            ended: false,
            _media_foundation: started,
            _com: com,
        })
    }

    pub(crate) fn open_stream(_url: &str, _request: &VideoRequest) -> Result<Self, VideoError> {
        Err(VideoError::Unsupported("live streams on Windows".into()))
    }

    pub(crate) fn duration_us(&self) -> Option<u64> {
        self.duration_us
    }

    pub(crate) fn next_frame(&mut self) -> Result<Option<VideoFrame>, VideoError> {
        if self.ended {
            return Ok(None);
        }
        for _ in 0..EMPTY_READS {
            let mut flags = 0_u32;
            let mut timestamp = 0_i64;
            let mut sample: Option<IMFSample> = None;
            // SAFETY: the reader is live and synchronous, and each
            // out-pointer names a local that outlives the call.
            unsafe {
                self.reader.ReadSample(
                    VIDEO_STREAM,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut timestamp),
                    Some(&mut sample),
                )
            }
            .map_err(|error| decode("read a frame", &error))?;

            if flags & READ_ERROR != 0 {
                return Err(VideoError::Decode(
                    "the decoder stopped with an error".into(),
                ));
            }
            if flags & TYPE_CHANGED != 0 {
                self.format = Format::read(&self.reader)?;
            }
            if flags & END_OF_STREAM != 0 {
                self.ended = true;
            }
            if let Some(sample) = sample {
                return self.frame(&sample, timestamp).map(Some);
            }
            if self.ended {
                return Ok(None);
            }
        }
        Err(VideoError::Decode(
            "the decoder stopped producing frames".into(),
        ))
    }

    pub(crate) fn rewind(&mut self) -> Result<(), VideoError> {
        let start = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_I8,
                    ..PROPVARIANT_0_0::default()
                }),
            },
        };
        // SAFETY: the reader is live, the null GUID asks for 100 ns units,
        // and `start` is a zeroed VT_I8 variant that owns nothing.
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &start) }
            .map_err(|error| decode("rewind", &error))?;
        self.ended = false;
        self.previous_timestamp = None;
        self.durations = FrameDurations::default();
        Ok(())
    }

    fn frame(&mut self, sample: &IMFSample, timestamp: i64) -> Result<VideoFrame, VideoError> {
        let duration_us = self.frame_duration_us(sample, timestamp);
        // SAFETY: the sample is live. A one-buffer sample hands back that
        // buffer without copying.
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }
            .map_err(|error| decode("reach a frame's pixels", &error))?;
        let frame = Locked::lock(&buffer, &self.format)?
            .frame(self.format.picture, duration_us)
            .ok_or_else(|| VideoError::Decode("a frame did not fit its buffer".into()))?;
        Ok(frame
            .turned(self.format.turns)
            .fitted_within(self.max_width, self.max_height))
    }

    fn frame_duration_us(&mut self, sample: &IMFSample, timestamp: i64) -> u64 {
        // SAFETY: the sample is live.
        let own = unsafe { sample.GetSampleDuration() }.ok();
        let gap = self
            .previous_timestamp
            .map(|previous| timestamp.saturating_sub(previous));
        self.previous_timestamp = Some(timestamp);
        own.filter(|&ticks| ticks > 0)
            .or(gap.filter(|&ticks| ticks > 0))
            .and_then(|ticks| u64::try_from(ticks).ok())
            .map(|ticks| self.durations.next_us(ticks, TICKS_PER_US * 1_000_000))
            .or_else(|| {
                self.format.frame_rate.map(|(frames, seconds)| {
                    self.durations
                        .next_us(u64::from(seconds), u64::from(frames))
                })
            })
            .unwrap_or(FALLBACK_FRAME_US)
    }
}

/// The part of each decoded buffer that is picture, and how to show it.
struct Format {
    frame_height: u32,
    /// Bytes from one row to the next in a contiguous buffer, negative when
    /// the rows are stored bottom-up.
    stride: isize,
    picture: Picture,
    turns: QuarterTurns,
    frame_rate: Option<(u32, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Picture {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

impl Format {
    fn read(reader: &IMFSourceReader) -> Result<Self, VideoError> {
        // SAFETY: the reader is live and its first video stream is selected.
        let current = unsafe { reader.GetCurrentMediaType(VIDEO_STREAM) }
            .map_err(|error| decode("read the decoded format", &error))?;
        // SAFETY: as above.
        let native = unsafe { reader.GetNativeMediaType(VIDEO_STREAM, CURRENT_TYPE) }.ok();

        let (width, height) = pair(&current, &MF_MT_FRAME_SIZE)
            .filter(|&(width, height)| width > 0 && height > 0)
            .ok_or_else(|| VideoError::Decode("the decoder gave no frame size".into()))?;
        let row_bytes = isize::try_from(width)
            .ok()
            .and_then(|width| width.checked_mul(4))
            .ok_or_else(|| VideoError::Decode("the decoded frame is too wide".into()))?;
        // A type that names no stride takes its format's default, and for
        // RGB that is bottom-up rows with no padding, which is what
        // MFGetStrideForBitmapInfoHeader answers for RGB32.
        let stride = uint32(&current, &MF_MT_DEFAULT_STRIDE)
            .map(|stride| stride.cast_signed() as isize)
            .filter(|&stride| stride != 0)
            .unwrap_or(-row_bytes);

        let native_picture = native.as_ref().and_then(stored_picture);
        let picture = aperture(&current, &MF_MT_MINIMUM_DISPLAY_APERTURE, (width, height))
            .or_else(|| aperture(&current, &MF_MT_GEOMETRIC_APERTURE, (width, height)))
            .or_else(|| native_picture.and_then(|native| padded(native, (width, height))))
            .unwrap_or(Picture {
                left: 0,
                top: 0,
                width,
                height,
            });

        let frame_rate = pair(&current, &MF_MT_FRAME_RATE)
            .or_else(|| {
                native
                    .as_ref()
                    .and_then(|native| pair(native, &MF_MT_FRAME_RATE))
            })
            // Ignore invalid rates and nominal intervals that round to zero microseconds.
            .filter(|&(frames, seconds)| {
                frames > 0 && u64::from(frames) <= 2_000_000 * u64::from(seconds)
            });

        Ok(Self {
            frame_height: height,
            stride,
            picture,
            turns: turns_left(&current, native.as_ref(), picture, native_picture),
            frame_rate,
        })
    }
}

/// The clockwise turn the decoded frames still need.
///
/// `MF_MT_VIDEO_ROTATION` is how far the stored picture was turned
/// counter-clockwise, so it is undone by turning as far clockwise. The
/// advanced video processing turns frames upright itself and leaves the
/// attribute off its output; the basic processing keeps frames as stored
/// and carries the attribute through. A quarter turn the processor made
/// shows as swapped sides.
fn turns_left(
    current: &IMFMediaType,
    native: Option<&IMFMediaType>,
    picture: Picture,
    native_picture: Option<Picture>,
) -> QuarterTurns {
    let stored = native
        .and_then(|native| uint32(native, &MF_MT_VIDEO_ROTATION))
        .unwrap_or(0)
        % 360;
    let quarter = stored % 180 == 90;
    let swapped = native_picture.is_some_and(|native| sides_swapped(picture, native));
    let degrees = if quarter && swapped {
        0
    } else if let Some(left) = uint32(current, &MF_MT_VIDEO_ROTATION) {
        left % 360
    } else if quarter && picture.width != picture.height {
        stored
    } else {
        0
    };
    QuarterTurns::from_clockwise_degrees(i32::try_from(degrees).unwrap_or(0))
}

/// Whether `picture` is closer to `native` turned a quarter than as is.
fn sides_swapped(picture: Picture, native: Picture) -> bool {
    let kept = picture.width.abs_diff(native.width) + picture.height.abs_diff(native.height);
    let turned = picture.width.abs_diff(native.height) + picture.height.abs_diff(native.width);
    turned < kept
}

/// The picture the source describes, before any decoder padding.
fn stored_picture(native: &IMFMediaType) -> Option<Picture> {
    let size = pair(native, &MF_MT_FRAME_SIZE)?;
    aperture(native, &MF_MT_MINIMUM_DISPLAY_APERTURE, size).or(Some(Picture {
        left: 0,
        top: 0,
        width: size.0,
        height: size.1,
    }))
}

/// Some decoders (VP9 among them) pad the frame and name no aperture while
/// the source still knows the true size. Only a slightly smaller picture
/// anchored top left is taken; a turned one is not.
fn padded(native: Picture, (width, height): (u32, u32)) -> Option<Picture> {
    let fits = native.left == 0
        && native.top == 0
        && native.width <= width
        && native.height <= height
        && width - native.width < 16
        && height - native.height < 16;
    fits.then_some(native)
}

/// An `MFVideoArea` attribute, when it lies inside a `width` x `height` frame.
fn aperture(media_type: &IMFMediaType, key: &GUID, (width, height): (u32, u32)) -> Option<Picture> {
    // MFVideoArea: OffsetX and OffsetY as { u16 fract, i16 value }, then a
    // SIZE of two i32.
    let mut area = [0_u8; 16];
    let mut length = 0_u32;
    // SAFETY: the type is live, `area` is writable for its whole length,
    // and `length` is a valid out-pointer.
    unsafe { media_type.GetBlob(key, &mut area, Some(&mut length)) }.ok()?;
    if usize::try_from(length).ok()? != area.len() {
        return None;
    }
    let left = i16::from_ne_bytes([area[2], area[3]]);
    let top = i16::from_ne_bytes([area[6], area[7]]);
    let area_width = i32::from_ne_bytes([area[8], area[9], area[10], area[11]]);
    let area_height = i32::from_ne_bytes([area[12], area[13], area[14], area[15]]);
    let picture = Picture {
        left: u32::try_from(left).ok()?,
        top: u32::try_from(top).ok()?,
        width: u32::try_from(area_width).ok()?,
        height: u32::try_from(area_height).ok()?,
    };
    let inside = picture.width > 0
        && picture.height > 0
        && picture.left.checked_add(picture.width)? <= width
        && picture.top.checked_add(picture.height)? <= height;
    inside.then_some(picture)
}

fn uint32(media_type: &IMFMediaType, key: &GUID) -> Option<u32> {
    // SAFETY: the type is live and `key` is a valid GUID.
    unsafe { media_type.GetUINT32(key) }.ok()
}

/// Two `u32` packed high then low into one `UINT64`, as `MFGetAttributeSize`
/// and `MFGetAttributeRatio` read them.
fn pair(media_type: &IMFMediaType, key: &GUID) -> Option<(u32, u32)> {
    // SAFETY: the type is live and `key` is a valid GUID.
    let packed = unsafe { media_type.GetUINT64(key) }.ok()?;
    Some((
        u32::try_from(packed >> 32).ok()?,
        u32::try_from(packed & u64::from(u32::MAX)).ok()?,
    ))
}

fn presentation_duration_us(reader: &IMFSourceReader) -> Option<u64> {
    // SAFETY: the reader is live and the key is a valid GUID.
    let mut value =
        unsafe { reader.GetPresentationAttribute(MEDIA_SOURCE, &MF_PD_DURATION) }.ok()?;
    // SAFETY: the reader filled the variant, and its tag says which member
    // is live.
    let ticks = unsafe {
        let tagged = &value.Anonymous.Anonymous;
        if tagged.vt == VT_UI8 {
            Some(tagged.Anonymous.uhVal)
        } else {
            None
        }
    };
    // SAFETY: the variant is owned here and cleared once.
    let _ = unsafe { PropVariantClear(&mut value) };
    ticks
        .map(|ticks| ticks / TICKS_PER_US)
        .filter(|&duration| duration > 0)
}

/// A media buffer locked for reading, unlocked on drop.
struct Locked<'a> {
    buffer: Lock<'a>,
    start: *const u8,
    length: usize,
    /// Where the top row starts, counted from `start`.
    top_row: usize,
    /// Bytes from one row down to the next, negative for bottom-up rows.
    pitch: isize,
}

enum Lock<'a> {
    Planar(IMF2DBuffer2),
    Contiguous(&'a IMFMediaBuffer),
}

impl<'a> Locked<'a> {
    /// The 2D lock gives the true pitch and the bounds of the memory behind
    /// it. A buffer without one is read as contiguous rows at the stride the
    /// media type gives.
    fn lock(buffer: &'a IMFMediaBuffer, format: &Format) -> Result<Self, VideoError> {
        if let Ok(planar) = buffer.cast::<IMF2DBuffer2>() {
            let mut scanline0 = null_mut();
            let mut pitch = 0_i32;
            let mut start = null_mut();
            let mut length = 0_u32;
            // SAFETY: the buffer is live and each out-pointer names a local
            // that outlives the call.
            unsafe {
                planar.Lock2DSize(
                    MF2DBuffer_LockFlags_Read,
                    &mut scanline0,
                    &mut pitch,
                    &mut start,
                    &mut length,
                )
            }
            .map_err(|error| decode("lock a frame", &error))?;
            let mut locked = Self {
                buffer: Lock::Planar(planar),
                start: start.cast_const(),
                length: length as usize,
                top_row: 0,
                pitch: pitch as isize,
            };
            locked.top_row = scanline0.addr().checked_sub(start.addr()).ok_or_else(|| {
                VideoError::Decode("a frame's rows lie outside its buffer".into())
            })?;
            return Ok(locked);
        }

        let mut data = null_mut();
        let mut length = 0_u32;
        // SAFETY: the buffer is live and both out-pointers name locals that
        // outlive the call.
        unsafe { buffer.Lock(&mut data, None, Some(&mut length)) }
            .map_err(|error| decode("lock a frame", &error))?;
        let mut locked = Self {
            buffer: Lock::Contiguous(buffer),
            start: data.cast_const(),
            length: length as usize,
            top_row: 0,
            pitch: format.stride,
        };
        if format.stride < 0 {
            // Bottom-up: the top row is the last one in memory.
            let rows_above = (format.frame_height as usize).saturating_sub(1);
            locked.top_row = format
                .stride
                .unsigned_abs()
                .checked_mul(rows_above)
                .ok_or_else(|| VideoError::Decode("a frame's stride overflows".into()))?;
        }
        Ok(locked)
    }

    /// The `picture` rectangle as a top-row-first frame, or `None` when any
    /// row of it falls outside the locked memory.
    fn frame(&self, picture: Picture, duration_us: u64) -> Option<VideoFrame> {
        let rows = (0..picture.height)
            .map(|row| self.row(picture, row))
            .collect::<Option<Vec<_>>>()?;
        VideoFrame::from_bgra_rows(picture.width, picture.height, rows, duration_us)
    }

    /// The pixels of one row of `picture`, counted from its top. Padding is
    /// never borrowed: Media Foundation does not promise it can be read.
    fn row(&self, picture: Picture, row: u32) -> Option<&[u8]> {
        if self.start.is_null() || self.pitch == 0 {
            return None;
        }
        let row_bytes = usize::try_from(picture.width).ok()?.checked_mul(4)?;
        let down = isize::try_from(picture.top.checked_add(row)?).ok()?;
        let at = isize::try_from(self.top_row)
            .ok()?
            .checked_add(self.pitch.checked_mul(down)?)?
            .checked_add(isize::try_from(picture.left).ok()?.checked_mul(4)?)?;
        let at = usize::try_from(at).ok()?;
        if at.checked_add(row_bytes)? > self.length {
            return None;
        }
        // SAFETY: Lock and Lock2DSize hand out `length` bytes from `start`,
        // valid until the unlock in `drop`, which cannot run while this
        // borrow of `self` lives. The check above keeps the row inside
        // them, and a row's pixels, unlike its padding, are written by the
        // decoder.
        Some(unsafe { std::slice::from_raw_parts(self.start.add(at), row_bytes) })
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: `lock` locked the buffer through this same interface, and
        // this is the one matching unlock.
        let _ = unsafe {
            match &self.buffer {
                Lock::Planar(planar) => planar.Unlock2D(),
                Lock::Contiguous(buffer) => buffer.Unlock(),
            }
        };
    }
}

type Export = unsafe extern "system" fn() -> isize;
type StartupFn = unsafe extern "system" fn(u32, u32) -> HRESULT;
type ShutdownFn = unsafe extern "system" fn() -> HRESULT;
type CreateFileFn = unsafe extern "system" fn(
    MF_FILE_ACCESSMODE,
    MF_FILE_OPENMODE,
    MF_FILE_FLAGS,
    PCWSTR,
    *mut Option<IMFByteStream>,
) -> HRESULT;
type CreateAttributesFn = unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT;
type CreateMediaTypeFn = unsafe extern "system" fn(*mut Option<IMFMediaType>) -> HRESULT;
type CreateSourceReaderFn =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Option<IMFSourceReader>) -> HRESULT;

/// The Media Foundation free functions, resolved from DLLs that stay loaded
/// for the life of the process so the pointers never dangle.
struct MediaFoundation {
    startup: StartupFn,
    shutdown: ShutdownFn,
    create_file: CreateFileFn,
    create_attributes: CreateAttributesFn,
    create_media_type: CreateMediaTypeFn,
    create_source_reader: CreateSourceReaderFn,
}

static MEDIA_FOUNDATION: OnceLock<Option<MediaFoundation>> = OnceLock::new();

impl MediaFoundation {
    fn get() -> Result<&'static Self, VideoError> {
        MEDIA_FOUNDATION
            .get_or_init(Self::load)
            .as_ref()
            .ok_or_else(|| VideoError::DecoderMissing("the Windows Media Feature Pack".into()))
    }

    fn load() -> Option<Self> {
        let mfplat = system_library(w!("mfplat.dll"))?;
        let mfreadwrite = system_library(w!("mfreadwrite.dll"))?;
        // SAFETY: each pointer is the named export of the module it came
        // from, and each target type is that export's documented signature.
        // The modules are never freed.
        unsafe {
            Some(Self {
                startup: std::mem::transmute::<Export, StartupFn>(export(mfplat, c"MFStartup")?),
                shutdown: std::mem::transmute::<Export, ShutdownFn>(export(mfplat, c"MFShutdown")?),
                create_file: std::mem::transmute::<Export, CreateFileFn>(export(
                    mfplat,
                    c"MFCreateFile",
                )?),
                create_attributes: std::mem::transmute::<Export, CreateAttributesFn>(export(
                    mfplat,
                    c"MFCreateAttributes",
                )?),
                create_media_type: std::mem::transmute::<Export, CreateMediaTypeFn>(export(
                    mfplat,
                    c"MFCreateMediaType",
                )?),
                create_source_reader: std::mem::transmute::<Export, CreateSourceReaderFn>(export(
                    mfreadwrite,
                    c"MFCreateSourceReaderFromByteStream",
                )?),
            })
        }
    }

    /// A Source Reader over the file at `path`, told what container it
    /// holds: asset files are named by hash and have no extension to go by.
    fn source_reader(
        &self,
        path: &Path,
        container: Container,
    ) -> Result<IMFSourceReader, VideoError> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut stream = None;
        // SAFETY: `wide` is NUL-terminated and outlives the call, and
        // `stream` receives at most one interface reference.
        let stream = unsafe {
            (self.create_file)(
                MF_ACCESSMODE_READ,
                MF_OPENMODE_FAIL_IF_NOT_EXIST,
                MF_FILEFLAGS_NONE,
                PCWSTR(wide.as_ptr()),
                &mut stream,
            )
        }
        .ok()
        .and_then(|()| produced(stream))
        .map_err(|error| decode(&format!("open {}", path.display()), &error))?;

        let hint: IMFAttributes = stream
            .cast()
            .map_err(|error| decode("label the file's container", &error))?;
        // SAFETY: the attribute store is live and the value is a static
        // NUL-terminated string.
        unsafe { hint.SetString(&MF_BYTESTREAM_CONTENT_TYPE, content_type(container)) }
            .map_err(|error| decode("label the file's container", &error))?;

        let mut attributes = None;
        // SAFETY: `attributes` receives at most one interface reference.
        unsafe { (self.create_attributes)(&mut attributes, 1) }
            .ok()
            .and_then(|()| produced(attributes))
            .and_then(|attributes| {
                // SAFETY: the attribute store is live and the key is a valid
                // GUID.
                unsafe {
                    attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)
                }
                .map(|()| attributes)
            })
            .and_then(|attributes| {
                let mut reader = None;
                // SAFETY: both interfaces are live for the call, which takes
                // its own references to whatever it keeps, and `reader`
                // receives at most one interface reference.
                unsafe {
                    (self.create_source_reader)(stream.as_raw(), attributes.as_raw(), &mut reader)
                }
                .ok()
                .and_then(|()| produced(reader))
            })
            .map_err(|error| refusal(&error, || container_video(container), "read the file"))
    }

    /// Select the first video stream alone and ask for it as RGB32.
    fn select_rgb_video(
        &self,
        reader: &IMFSourceReader,
        container: Container,
    ) -> Result<(), VideoError> {
        // SAFETY: the reader is live.
        unsafe { reader.SetStreamSelection(ALL_STREAMS, false) }
            .map_err(|error| decode("select the video stream", &error))?;
        // SAFETY: the reader is live.
        unsafe { reader.SetStreamSelection(VIDEO_STREAM, true) }.map_err(|error| {
            if error.code() == MF_E_INVALIDSTREAMNUMBER {
                VideoError::Decode("the file holds no video stream".into())
            } else {
                decode("select the video stream", &error)
            }
        })?;

        let mut wanted = None;
        // SAFETY: `wanted` receives at most one interface reference.
        unsafe { (self.create_media_type)(&mut wanted) }
            .ok()
            .and_then(|()| produced(wanted))
            .and_then(|wanted| {
                // SAFETY: the media type is live and every key and value is
                // a valid GUID.
                unsafe {
                    wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                    wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                    reader.SetCurrentMediaType(VIDEO_STREAM, None, &wanted)
                }
            })
            .map_err(|error| {
                refusal(
                    &error,
                    || codec_video(reader, container),
                    "convert the video to RGB",
                )
            })
    }
}

fn system_library(name: PCWSTR) -> Option<HMODULE> {
    // SAFETY: `name` is a static NUL-terminated string and no file handle
    // is passed. Loading only from System32 keeps a planted DLL out.
    unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()
}

fn export(module: HMODULE, name: &CStr) -> Option<Export> {
    // SAFETY: the module is loaded and never freed, and `name` is
    // NUL-terminated.
    unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) }
}

/// Media Foundation balanced with `MFShutdown` on drop.
struct Started(&'static MediaFoundation);

impl Started {
    fn new(media_foundation: &'static MediaFoundation) -> Result<Self, VideoError> {
        // SAFETY: MFStartup takes plain values. Sockets are not needed to
        // read files.
        unsafe { (media_foundation.startup)(MF_VERSION, MFSTARTUP_LITE) }
            .ok()
            .map_err(|error| decode("start Media Foundation", &error))?;
        Ok(Self(media_foundation))
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        // SAFETY: this balances the successful MFStartup in `new`.
        let _ = unsafe { (self.0.shutdown)() };
    }
}

/// COM for the current thread, released when dropped.
struct ComThread {
    release: bool,
}

impl ComThread {
    fn join() -> Result<Self, VideoError> {
        // SAFETY: the call takes a reserved null and plain flags.
        let joined = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if joined == RPC_E_CHANGED_MODE {
            // The thread already lives in another apartment, which outlives
            // this decoder and serves Media Foundation as well.
            return Ok(Self { release: false });
        }
        joined
            .ok()
            .map_err(|error| decode("join a COM apartment", &error))?;
        Ok(Self { release: true })
    }
}

impl Drop for ComThread {
    fn drop(&mut self) {
        if self.release {
            // SAFETY: this balances the successful CoInitializeEx of `join`.
            // The decoder is not Send, so it drops on the thread that joined.
            unsafe { CoUninitialize() };
        }
    }
}

fn produced<T>(value: Option<T>) -> windows::core::Result<T> {
    value.ok_or_else(|| E_POINTER.into())
}

fn decode(what: &str, error: &windows::core::Error) -> VideoError {
    VideoError::Decode(format!("{what}: {error}"))
}

/// `Unsupported` when the machine cannot play this, `Decode` otherwise.
fn refusal(
    error: &windows::core::Error,
    unplayable: impl FnOnce() -> String,
    what: &str,
) -> VideoError {
    if UNPLAYABLE.contains(&error.code()) {
        VideoError::Unsupported(unplayable())
    } else {
        decode(what, error)
    }
}

fn content_type(container: Container) -> PCWSTR {
    match container {
        Container::Mp4 => w!("video/mp4"),
        Container::WebM => w!("video/webm"),
    }
}

fn container_video(container: Container) -> String {
    match container {
        Container::Mp4 => "MPEG-4 video",
        Container::WebM => "WebM video",
    }
    .to_owned()
}

/// The codec the stream holds, named for an error, else its container.
fn codec_video(reader: &IMFSourceReader, container: Container) -> String {
    // SAFETY: the reader is live and its first video stream is selected.
    let subtype = unsafe { reader.GetNativeMediaType(VIDEO_STREAM, CURRENT_TYPE) }
        // SAFETY: the media type is live and the key is a valid GUID.
        .and_then(|native| unsafe { native.GetGUID(&MF_MT_SUBTYPE) });
    subtype
        .ok()
        .and_then(|subtype| CODECS.iter().find(|(codec, _)| *codec == subtype))
        .map_or_else(
            || container_video(container),
            |(_, name)| (*name).to_owned(),
        )
}
