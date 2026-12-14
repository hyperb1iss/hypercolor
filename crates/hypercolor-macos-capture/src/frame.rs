use std::fmt;
use std::sync::Arc;

#[cfg(target_os = "macos")]
use objc2_core_foundation::CFRetained;
#[cfg(all(target_os = "macos", feature = "capture-fixtures"))]
use objc2_core_foundation::{CFDictionary, CFString};
#[cfg(target_os = "macos")]
use objc2_core_video::{CVPixelBuffer, CVPixelBufferGetIOSurface};
#[cfg(all(target_os = "macos", feature = "capture-fixtures"))]
use objc2_core_video::{
    CVPixelBufferCreate, CVPixelBufferGetBaseAddress, CVPixelBufferGetBaseAddressOfPlane,
    CVPixelBufferGetBytesPerRow, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeightOfPlane,
    CVPixelBufferGetPlaneCount, CVPixelBufferGetWidthOfPlane, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferIOSurfacePropertiesKey,
    kCVReturnSuccess,
};
use thiserror::Error;

use crate::geometry::{
    MacosCaptureGeometry, MacosGeometryError, MacosPixelExtent, MacosPixelRect, MacosPointRect,
    MacosScale,
};
use crate::{MacosCaptureDynamicRange, MacosDeliveredFrameMetadata, MacosStreamDeliveryRejection};

pub const MACOS_STREAM_QUEUE_DEPTH: usize = 8;

const BGRA8: u32 = 0x4247_5241;
const ARGB2101010: u32 = u32::from_be_bytes(*b"l10r");
const RGBA16_FLOAT: u32 = 0x5247_6841;
const YUV420_VIDEO_RANGE: u32 = 0x3432_3076;
const YUV420_FULL_RANGE: u32 = 0x3432_3066;
const YUV44410_VIDEO_RANGE: u32 = 0x7834_3434;
const YUV44410_FULL_RANGE: u32 = 0x7866_3434;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacosProtectedSourceState {
    Disabled,
    NeedsUserAction,
    PermissionDenied,
    NeedsProcessRestart,
    NeedsSelection,
    ReadyIdle,
    Starting,
    Live,
    Interrupted,
    Revoked,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacosFrameStatus {
    Complete,
    Idle,
    Blank,
    Suspended,
    Started,
    Stopped,
}

impl TryFrom<i64> for MacosFrameStatus {
    type Error = MacosCaptureError;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Complete),
            1 => Ok(Self::Idle),
            2 => Ok(Self::Blank),
            3 => Ok(Self::Suspended),
            4 => Ok(Self::Started),
            5 => Ok(Self::Stopped),
            _ => Err(MacosCaptureError::UnknownFrameStatus(value)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacosCapturePixelFormat {
    Bgra8,
    Argb2101010,
    Rgba16Float,
    Yuv420VideoRange,
    Yuv420FullRange,
    Yuv44410BiPlanar,
}

impl MacosCapturePixelFormat {
    pub fn from_fourcc(fourcc: u32) -> Result<Self, MacosCaptureError> {
        match fourcc {
            BGRA8 => Ok(Self::Bgra8),
            ARGB2101010 => Ok(Self::Argb2101010),
            RGBA16_FLOAT => Ok(Self::Rgba16Float),
            YUV420_VIDEO_RANGE => Ok(Self::Yuv420VideoRange),
            YUV420_FULL_RANGE => Ok(Self::Yuv420FullRange),
            YUV44410_VIDEO_RANGE | YUV44410_FULL_RANGE => Ok(Self::Yuv44410BiPlanar),
            _ => Err(MacosCaptureError::UnsupportedPixelFormat(fourcc)),
        }
    }

    pub fn fourcc(self, range: MacosColorRange) -> Result<u32, MacosCaptureError> {
        match (self, range) {
            (Self::Bgra8, MacosColorRange::Full) => Ok(BGRA8),
            (Self::Argb2101010, MacosColorRange::Full) => Ok(ARGB2101010),
            (Self::Rgba16Float, MacosColorRange::Full) => Ok(RGBA16_FLOAT),
            (Self::Yuv420VideoRange, MacosColorRange::Video) => Ok(YUV420_VIDEO_RANGE),
            (Self::Yuv420FullRange, MacosColorRange::Full) => Ok(YUV420_FULL_RANGE),
            (Self::Yuv44410BiPlanar, MacosColorRange::Video) => Ok(YUV44410_VIDEO_RANGE),
            (Self::Yuv44410BiPlanar, MacosColorRange::Full) => Ok(YUV44410_FULL_RANGE),
            _ => Err(MacosCaptureError::ColorMetadataMismatch),
        }
    }

    pub(crate) fn plane_layout(self, storage: MacosPixelExtent) -> Vec<(MacosPixelExtent, u64)> {
        match self {
            Self::Bgra8 | Self::Argb2101010 => vec![(storage, 4)],
            Self::Rgba16Float => vec![(storage, 8)],
            Self::Yuv420VideoRange | Self::Yuv420FullRange => {
                let chroma = MacosPixelExtent {
                    width: storage.width.div_ceil(2),
                    height: storage.height.div_ceil(2),
                };
                vec![(storage, 1), (chroma, 2)]
            }
            Self::Yuv44410BiPlanar => vec![(storage, 2), (storage, 4)],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacosColorPrimaries {
    Srgb,
    DisplayP3,
    Rec2020,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacosTransferFunction {
    Srgb,
    Rec709,
    Rec2020,
    Linear,
    Pq,
    Hlg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacosYuvMatrix {
    Bt601,
    Bt709,
    Bt2020,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacosColorRange {
    Full,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacosChromaLocation {
    Left,
    Center,
    TopLeft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MacosCaptureColorimetry {
    pub primaries: MacosColorPrimaries,
    pub transfer: MacosTransferFunction,
    pub matrix: Option<MacosYuvMatrix>,
    pub range: MacosColorRange,
    pub chroma_location: Option<MacosChromaLocation>,
}

impl MacosCaptureColorimetry {
    pub fn validate_for(self, format: MacosCapturePixelFormat) -> Result<(), MacosCaptureError> {
        let rgb = matches!(
            format,
            MacosCapturePixelFormat::Bgra8
                | MacosCapturePixelFormat::Argb2101010
                | MacosCapturePixelFormat::Rgba16Float
        );
        if rgb {
            if self.matrix.is_some()
                || self.chroma_location.is_some()
                || self.range != MacosColorRange::Full
            {
                return Err(MacosCaptureError::ColorMetadataMismatch);
            }
            return Ok(());
        }
        if self.matrix.is_none() || self.chroma_location.is_none() {
            return Err(MacosCaptureError::MissingYuvColorMetadata);
        }
        match format {
            MacosCapturePixelFormat::Yuv420VideoRange if self.range != MacosColorRange::Video => {
                Err(MacosCaptureError::ColorMetadataMismatch)
            }
            MacosCapturePixelFormat::Yuv420FullRange if self.range != MacosColorRange::Full => {
                Err(MacosCaptureError::ColorMetadataMismatch)
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacosRawCapturePlane {
    pub index: u32,
    pub extent: MacosPixelExtent,
    pub bytes_per_row: usize,
    pub length_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacosCapturePlane {
    pub index: u32,
    pub extent: MacosPixelExtent,
    pub bytes_per_row: usize,
    pub length_bytes: u64,
}

#[derive(Clone)]
pub struct MacosCaptureSurface {
    pub iosurface_id: u32,
    pub allocation_bytes: u64,
    #[cfg(any(target_os = "macos", feature = "capture-fixtures"))]
    owner: Arc<MacosRetainedPixelBuffer>,
    delivery_metadata: Option<MacosDeliveredFrameMetadata>,
    #[cfg(any(target_os = "macos", feature = "capture-fixtures"))]
    admission_lifetime: Option<Arc<dyn Send + Sync>>,
}

/// Borrowed native handles for handing a retained capture surface to audited
/// macOS interop code without exposing Objective-C framework types.
#[cfg(target_os = "macos")]
pub struct MacosNativeSurfaceLease<'a> {
    iosurface: std::ptr::NonNull<std::ffi::c_void>,
    pixel_buffer: std::ptr::NonNull<std::ffi::c_void>,
    _owner: std::marker::PhantomData<&'a MacosCaptureSurface>,
}

#[cfg(target_os = "macos")]
impl MacosNativeSurfaceLease<'_> {
    /// Returns the borrowed native IOSurface pointer.
    ///
    /// The pointer is valid only during the closure passed to
    /// [`MacosCaptureSurface::with_native_surface`]. Dereferencing or retaining
    /// it requires the platform framework's ownership contract.
    #[must_use]
    pub const fn iosurface_ptr(&self) -> std::ptr::NonNull<std::ffi::c_void> {
        self.iosurface
    }

    /// Returns the borrowed native Core Video pixel-buffer pointer.
    ///
    /// The pointer is valid only during the closure passed to
    /// [`MacosCaptureSurface::with_native_surface`]. Dereferencing or retaining
    /// it requires the platform framework's ownership contract.
    #[must_use]
    pub const fn pixel_buffer_ptr(&self) -> std::ptr::NonNull<std::ffi::c_void> {
        self.pixel_buffer
    }
}

impl MacosCaptureSurface {
    /// Creates an IOSurface-backed native-format fixture and exact plane descriptors.
    ///
    /// Source planes are tightly packed according to the format's canonical plane
    /// geometry. Core Video may choose wider native row strides; padding remains
    /// zeroed and is described by the returned plane metadata.
    #[cfg(all(target_os = "macos", feature = "capture-fixtures"))]
    pub fn new_native_fixture(
        extent: MacosPixelExtent,
        format: MacosCapturePixelFormat,
        color: MacosCaptureColorimetry,
        planes: &[&[u8]],
    ) -> Result<(Self, Vec<MacosCapturePlane>), MacosCaptureError> {
        color.validate_for(format)?;
        let expected = format.plane_layout(extent);
        if planes.len() != expected.len() {
            return Err(MacosCaptureError::FixturePlaneCount {
                expected: expected.len(),
                actual: planes.len(),
            });
        }
        for (index, (source, (plane_extent, bytes_per_pixel))) in
            planes.iter().zip(&expected).enumerate()
        {
            let expected_len = usize::try_from(plane_extent.width)
                .ok()
                .and_then(|width| width.checked_mul(usize::try_from(*bytes_per_pixel).ok()?))
                .and_then(|row| row.checked_mul(usize::try_from(plane_extent.height).ok()?))
                .ok_or(MacosCaptureError::ArithmeticOverflow)?;
            if source.len() != expected_len {
                return Err(MacosCaptureError::FixturePlaneLength {
                    plane: u32::try_from(index)
                        .map_err(|_| MacosCaptureError::ArithmeticOverflow)?,
                    expected: expected_len,
                    actual: source.len(),
                });
            }
        }

        let empty = CFDictionary::<CFString, CFString>::from_slices(&[], &[]);
        // SAFETY: this is a framework-provided constant CFString reference.
        let iosurface_key = unsafe { kCVPixelBufferIOSurfacePropertiesKey };
        let attributes = CFDictionary::<CFString, CFDictionary>::from_slices(
            &[iosurface_key],
            &[empty.as_opaque()],
        );
        let mut raw_pixel_buffer = std::ptr::null_mut();
        // SAFETY: the output pointer is valid, the attribute dictionary owns
        // valid Core Foundation types, and the dimensions were validated.
        let code = unsafe {
            CVPixelBufferCreate(
                None,
                extent.width as usize,
                extent.height as usize,
                format.fourcc(color.range)?,
                Some(attributes.as_opaque()),
                std::ptr::NonNull::from(&mut raw_pixel_buffer),
            )
        };
        if code != kCVReturnSuccess {
            return Err(MacosCaptureError::PixelBufferFixtureCreateFailed(code));
        }
        let raw_pixel_buffer = std::ptr::NonNull::new(raw_pixel_buffer)
            .ok_or(MacosCaptureError::PixelBufferFixtureCreateFailed(code))?;
        // SAFETY: a successful create call returned ownership at +1.
        let pixel_buffer = unsafe { CFRetained::from_raw(raw_pixel_buffer) };
        let native_plane_count = CVPixelBufferGetPlaneCount(&pixel_buffer);
        let expected_native_plane_count = if expected.len() == 1 {
            0
        } else {
            expected.len()
        };
        if native_plane_count != expected_native_plane_count {
            return Err(MacosCaptureError::FixturePlaneCount {
                expected: expected_native_plane_count,
                actual: native_plane_count,
            });
        }

        let lock = PixelBufferWriteLock::acquire(&pixel_buffer)?;
        let mut descriptors = Vec::new();
        descriptors
            .try_reserve_exact(expected.len())
            .map_err(|_| MacosCaptureError::ArithmeticOverflow)?;
        for (index, (source, (plane_extent, bytes_per_pixel))) in
            planes.iter().zip(expected).enumerate()
        {
            let (base_address, bytes_per_row, native_extent) = if native_plane_count == 0 {
                (
                    CVPixelBufferGetBaseAddress(&pixel_buffer).cast::<u8>(),
                    CVPixelBufferGetBytesPerRow(&pixel_buffer),
                    extent,
                )
            } else {
                (
                    CVPixelBufferGetBaseAddressOfPlane(&pixel_buffer, index).cast::<u8>(),
                    CVPixelBufferGetBytesPerRowOfPlane(&pixel_buffer, index),
                    MacosPixelExtent {
                        width: u32::try_from(CVPixelBufferGetWidthOfPlane(&pixel_buffer, index))
                            .map_err(|_| MacosCaptureError::ArithmeticOverflow)?,
                        height: u32::try_from(CVPixelBufferGetHeightOfPlane(&pixel_buffer, index))
                            .map_err(|_| MacosCaptureError::ArithmeticOverflow)?,
                    },
                )
            };
            if base_address.is_null() || native_extent != plane_extent {
                return Err(MacosCaptureError::InvalidPlaneExtent {
                    plane: u32::try_from(index)
                        .map_err(|_| MacosCaptureError::ArithmeticOverflow)?,
                    expected: plane_extent,
                    actual: native_extent,
                });
            }
            let packed_row_bytes = usize::try_from(plane_extent.width)
                .ok()
                .and_then(|width| width.checked_mul(usize::try_from(bytes_per_pixel).ok()?))
                .ok_or(MacosCaptureError::ArithmeticOverflow)?;
            if bytes_per_row < packed_row_bytes {
                return Err(MacosCaptureError::StrideTooSmall {
                    plane: u32::try_from(index)
                        .map_err(|_| MacosCaptureError::ArithmeticOverflow)?,
                    minimum: u64::try_from(packed_row_bytes)
                        .map_err(|_| MacosCaptureError::ArithmeticOverflow)?,
                    actual: u64::try_from(bytes_per_row)
                        .map_err(|_| MacosCaptureError::ArithmeticOverflow)?,
                });
            }
            for (row_index, source_row) in source.chunks_exact(packed_row_bytes).enumerate() {
                // SAFETY: the pixel buffer is write-locked, the validated native
                // stride contains each packed row, and source rows are exact.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        source_row.as_ptr(),
                        base_address.add(row_index * bytes_per_row),
                        packed_row_bytes,
                    );
                }
            }
            let length_bytes = u64::try_from(bytes_per_row)
                .ok()
                .and_then(|stride| stride.checked_mul(u64::from(plane_extent.height)))
                .ok_or(MacosCaptureError::ArithmeticOverflow)?;
            descriptors.push(MacosCapturePlane {
                index: u32::try_from(index).map_err(|_| MacosCaptureError::ArithmeticOverflow)?,
                extent: plane_extent,
                bytes_per_row,
                length_bytes,
            });
        }
        lock.unlock()?;
        let surface = Self::from_pixel_buffer_with_delivery_metadata(pixel_buffer, None, None)?;
        Ok((surface, descriptors))
    }

    /// Creates an IOSurface-backed packed BGRA fixture and its exact plane.
    #[cfg(all(target_os = "macos", feature = "capture-fixtures"))]
    pub fn new_native_bgra_fixture(
        extent: MacosPixelExtent,
        pixels: &[u8],
    ) -> Result<(Self, MacosCapturePlane), MacosCaptureError> {
        let (surface, mut planes) = Self::new_native_fixture(
            extent,
            MacosCapturePixelFormat::Bgra8,
            MacosCaptureColorimetry {
                primaries: MacosColorPrimaries::Srgb,
                transfer: MacosTransferFunction::Srgb,
                matrix: None,
                range: MacosColorRange::Full,
                chroma_location: None,
            },
            &[pixels],
        )?;
        let plane = planes
            .pop()
            .expect("validated packed BGRA fixture contains one plane");
        Ok((surface, plane))
    }

    #[cfg(feature = "capture-fixtures")]
    pub fn new_fixture(
        iosurface_id: u32,
        allocation_bytes: u64,
        fixture_id: u64,
    ) -> Result<Self, MacosCaptureError> {
        if iosurface_id == 0 || allocation_bytes == 0 {
            return Err(MacosCaptureError::InvalidSurface);
        }
        Ok(Self {
            iosurface_id,
            allocation_bytes,
            owner: Arc::new(MacosRetainedPixelBuffer::Fixture {
                fixture_id,
                planes: None,
            }),
            delivery_metadata: None,
            admission_lifetime: None,
        })
    }

    #[cfg(feature = "capture-fixtures")]
    pub fn new_cpu_fixture(
        iosurface_id: u32,
        allocation_bytes: u64,
        fixture_id: u64,
        planes: Vec<Arc<[u8]>>,
    ) -> Result<Self, MacosCaptureError> {
        if iosurface_id == 0 || allocation_bytes == 0 || planes.is_empty() {
            return Err(MacosCaptureError::InvalidSurface);
        }
        let used_bytes = planes.iter().try_fold(0_u64, |total, plane| {
            total.checked_add(u64::try_from(plane.len()).ok()?)
        });
        if used_bytes.is_none_or(|used_bytes| used_bytes > allocation_bytes) {
            return Err(MacosCaptureError::InvalidSurface);
        }
        Ok(Self {
            iosurface_id,
            allocation_bytes,
            owner: Arc::new(MacosRetainedPixelBuffer::Fixture {
                fixture_id,
                planes: Some(planes.into()),
            }),
            delivery_metadata: None,
            admission_lifetime: None,
        })
    }

    #[cfg(feature = "capture-fixtures")]
    pub fn with_delivery_metadata(
        mut self,
        delivery_metadata: MacosDeliveredFrameMetadata,
    ) -> Result<Self, MacosStreamDeliveryRejection> {
        let validated = MacosDeliveredFrameMetadata::new(
            delivery_metadata.pixel_format,
            delivery_metadata.color,
            delivery_metadata.source_reference_white_nits,
            delivery_metadata.content_headroom,
        )?;
        if validated.dynamic_range != delivery_metadata.dynamic_range {
            return Err(
                MacosStreamDeliveryRejection::MissingOrInvalidDeliveryMetadata("dynamic_range"),
            );
        }
        self.delivery_metadata = Some(validated);
        Ok(self)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn from_pixel_buffer_with_delivery_metadata(
        pixel_buffer: CFRetained<CVPixelBuffer>,
        admission_lifetime: Option<Arc<dyn Send + Sync>>,
        delivery_metadata: Option<MacosDeliveredFrameMetadata>,
    ) -> Result<Self, MacosCaptureError> {
        let iosurface = CVPixelBufferGetIOSurface(Some(&pixel_buffer))
            .ok_or(MacosCaptureError::MissingIoSurface)?;
        let allocation_bytes = u64::try_from(iosurface.alloc_size())
            .map_err(|_| MacosCaptureError::ArithmeticOverflow)?;
        let iosurface_id = iosurface.id();
        if iosurface_id == 0 || allocation_bytes == 0 {
            return Err(MacosCaptureError::InvalidSurface);
        }
        Ok(Self {
            iosurface_id,
            allocation_bytes,
            owner: Arc::new(MacosRetainedPixelBuffer::Native { pixel_buffer }),
            delivery_metadata,
            admission_lifetime,
        })
    }

    #[must_use]
    pub const fn delivery_metadata(&self) -> Option<MacosDeliveredFrameMetadata> {
        self.delivery_metadata
    }

    /// Retain the allocation charge for an IOSurface wrapper without holding
    /// the producer's pixel buffer. In-flight work must retain the frame too.
    #[cfg(any(target_os = "macos", feature = "capture-fixtures"))]
    #[must_use]
    pub fn admission_lifetime(&self) -> Option<Arc<dyn Send + Sync>> {
        self.admission_lifetime.clone()
    }

    pub fn retained_owner_count(&self) -> usize {
        #[cfg(any(target_os = "macos", feature = "capture-fixtures"))]
        {
            Arc::strong_count(&self.owner)
        }
        #[cfg(not(any(target_os = "macos", feature = "capture-fixtures")))]
        {
            0
        }
    }

    /// Hands borrowed native surface handles to audited macOS interop code.
    ///
    /// The retained pixel buffer owned by this surface remains alive for the
    /// entire operation. Fixture surfaces do not have native handles.
    #[cfg(target_os = "macos")]
    pub fn with_native_surface<R>(
        &self,
        operation: impl FnOnce(MacosNativeSurfaceLease<'_>) -> R,
    ) -> Result<R, MacosCaptureError> {
        match &*self.owner {
            MacosRetainedPixelBuffer::Native { pixel_buffer } => {
                let iosurface = CVPixelBufferGetIOSurface(Some(pixel_buffer))
                    .ok_or(MacosCaptureError::MissingIoSurface)?;
                Ok(operation(MacosNativeSurfaceLease {
                    iosurface: std::ptr::NonNull::from(&*iosurface).cast(),
                    pixel_buffer: std::ptr::NonNull::from(&**pixel_buffer).cast(),
                    _owner: std::marker::PhantomData,
                }))
            }
            #[cfg(feature = "capture-fixtures")]
            MacosRetainedPixelBuffer::Fixture { .. } => {
                Err(MacosCaptureError::NativeSurfaceUnavailable)
            }
        }
    }

    #[cfg(feature = "capture-fixtures")]
    pub fn fixture_id(&self) -> Option<u64> {
        match &*self.owner {
            MacosRetainedPixelBuffer::Fixture { fixture_id, .. } => Some(*fixture_id),
            #[cfg(target_os = "macos")]
            MacosRetainedPixelBuffer::Native { .. } => None,
        }
    }

    #[cfg(feature = "capture-fixtures")]
    pub(crate) fn with_plane_bytes<R>(
        &self,
        lengths: &[u64],
        operation: impl FnOnce(&[&[u8]]) -> R,
    ) -> Result<R, MacosCaptureError> {
        #[cfg(any(target_os = "macos", feature = "capture-fixtures"))]
        match &*self.owner {
            #[cfg(target_os = "macos")]
            MacosRetainedPixelBuffer::Native { pixel_buffer } => {
                with_native_plane_bytes(pixel_buffer, lengths, operation)
            }
            #[cfg(feature = "capture-fixtures")]
            MacosRetainedPixelBuffer::Fixture { planes, .. } => {
                let planes = planes
                    .as_ref()
                    .ok_or(MacosCaptureError::CpuMappingUnavailable)?;
                if planes.len() != lengths.len()
                    || planes
                        .iter()
                        .zip(lengths)
                        .any(|(plane, length)| u64::try_from(plane.len()).ok() != Some(*length))
                {
                    return Err(MacosCaptureError::CpuPlaneLayoutMismatch);
                }
                let borrowed = planes.iter().map(AsRef::as_ref).collect::<Vec<_>>();
                Ok(operation(&borrowed))
            }
        }
        #[cfg(not(any(target_os = "macos", feature = "capture-fixtures")))]
        {
            let _ = (lengths, operation);
            Err(MacosCaptureError::CpuMappingUnavailable)
        }
    }
}

impl fmt::Debug for MacosCaptureSurface {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MacosCaptureSurface")
            .field("iosurface_id", &self.iosurface_id)
            .field("allocation_bytes", &self.allocation_bytes)
            .finish_non_exhaustive()
    }
}

#[cfg(any(target_os = "macos", feature = "capture-fixtures"))]
enum MacosRetainedPixelBuffer {
    #[cfg(target_os = "macos")]
    Native {
        pixel_buffer: CFRetained<CVPixelBuffer>,
    },
    #[cfg(feature = "capture-fixtures")]
    Fixture {
        fixture_id: u64,
        planes: Option<Arc<[Arc<[u8]>]>>,
    },
}

#[cfg(any(target_os = "macos", feature = "capture-fixtures"))]
impl fmt::Debug for MacosRetainedPixelBuffer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(target_os = "macos")]
            Self::Native { .. } => formatter.write_str("MacosRetainedPixelBuffer::Native"),
            #[cfg(feature = "capture-fixtures")]
            Self::Fixture { fixture_id, .. } => formatter
                .debug_struct("MacosRetainedPixelBuffer::Fixture")
                .field("fixture_id", fixture_id)
                .finish(),
        }
    }
}

#[cfg(target_os = "macos")]
// SAFETY: Core Video pixel buffers are reference-counted, immutable while
// published, and coordinate CPU access through CVPixelBufferLockBaseAddress.
unsafe impl Send for MacosRetainedPixelBuffer {}

#[cfg(target_os = "macos")]
// SAFETY: Concurrent owners only retain or inspect metadata; mutable byte
// access is serialized by Core Video's lock contract.
unsafe impl Sync for MacosRetainedPixelBuffer {}

#[cfg(all(target_os = "macos", feature = "capture-fixtures"))]
struct PixelBufferReadLock<'a> {
    pixel_buffer: &'a CVPixelBuffer,
    locked: bool,
}

#[cfg(all(target_os = "macos", feature = "capture-fixtures"))]
struct PixelBufferWriteLock<'a> {
    pixel_buffer: &'a CVPixelBuffer,
    locked: bool,
}

#[cfg(all(target_os = "macos", feature = "capture-fixtures"))]
impl<'a> PixelBufferWriteLock<'a> {
    fn acquire(pixel_buffer: &'a CVPixelBuffer) -> Result<Self, MacosCaptureError> {
        // SAFETY: the retained fixture pixel buffer remains live through this
        // guard, and the empty flags are used symmetrically on unlock.
        let code =
            unsafe { CVPixelBufferLockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::empty()) };
        if code != kCVReturnSuccess {
            return Err(MacosCaptureError::PixelBufferLockFailed(code));
        }
        Ok(Self {
            pixel_buffer,
            locked: true,
        })
    }

    fn unlock(mut self) -> Result<(), MacosCaptureError> {
        // SAFETY: this guard owns the successful matching write lock and marks
        // it released before Drop can run.
        let code = unsafe {
            CVPixelBufferUnlockBaseAddress(self.pixel_buffer, CVPixelBufferLockFlags::empty())
        };
        self.locked = false;
        if code == kCVReturnSuccess {
            Ok(())
        } else {
            Err(MacosCaptureError::PixelBufferUnlockFailed(code))
        }
    }
}

#[cfg(all(target_os = "macos", feature = "capture-fixtures"))]
impl Drop for PixelBufferWriteLock<'_> {
    fn drop(&mut self) {
        if self.locked {
            // SAFETY: Drop runs only while the successful write lock is still
            // owned, including unwinding from fixture population.
            let _ = unsafe {
                CVPixelBufferUnlockBaseAddress(self.pixel_buffer, CVPixelBufferLockFlags::empty())
            };
        }
    }
}

#[cfg(all(target_os = "macos", feature = "capture-fixtures"))]
impl<'a> PixelBufferReadLock<'a> {
    fn acquire(pixel_buffer: &'a CVPixelBuffer) -> Result<Self, MacosCaptureError> {
        // SAFETY: The retained pixel buffer remains live through this guard,
        // and read-only is used symmetrically for lock and unlock.
        let code =
            unsafe { CVPixelBufferLockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly) };
        if code != kCVReturnSuccess {
            return Err(MacosCaptureError::PixelBufferLockFailed(code));
        }
        Ok(Self {
            pixel_buffer,
            locked: true,
        })
    }

    fn unlock(mut self) -> Result<(), MacosCaptureError> {
        // SAFETY: This guard owns the successful matching read-only lock and
        // marks it released before Drop can run.
        let code = unsafe {
            CVPixelBufferUnlockBaseAddress(self.pixel_buffer, CVPixelBufferLockFlags::ReadOnly)
        };
        self.locked = false;
        if code == kCVReturnSuccess {
            Ok(())
        } else {
            Err(MacosCaptureError::PixelBufferUnlockFailed(code))
        }
    }
}

#[cfg(all(target_os = "macos", feature = "capture-fixtures"))]
impl Drop for PixelBufferReadLock<'_> {
    fn drop(&mut self) {
        if self.locked {
            // SAFETY: Drop runs only while the successful read-only lock is
            // still owned, including unwinding from the mapping closure.
            let _ = unsafe {
                CVPixelBufferUnlockBaseAddress(self.pixel_buffer, CVPixelBufferLockFlags::ReadOnly)
            };
        }
    }
}

#[cfg(all(target_os = "macos", feature = "capture-fixtures"))]
fn with_native_plane_bytes<R>(
    pixel_buffer: &CVPixelBuffer,
    lengths: &[u64],
    operation: impl FnOnce(&[&[u8]]) -> R,
) -> Result<R, MacosCaptureError> {
    let lock = PixelBufferReadLock::acquire(pixel_buffer)?;
    let plane_count = CVPixelBufferGetPlaneCount(pixel_buffer);
    let actual_count = if plane_count == 0 { 1 } else { plane_count };
    if actual_count != lengths.len() {
        return Err(MacosCaptureError::CpuPlaneLayoutMismatch);
    }
    let mut planes = Vec::with_capacity(actual_count);
    for (index, length) in lengths.iter().copied().enumerate() {
        let address = if plane_count == 0 {
            CVPixelBufferGetBaseAddress(pixel_buffer)
        } else {
            CVPixelBufferGetBaseAddressOfPlane(pixel_buffer, index)
        };
        let length = usize::try_from(length).map_err(|_| MacosCaptureError::ArithmeticOverflow)?;
        if address.is_null() {
            return Err(MacosCaptureError::MissingCpuPlaneAddress(index));
        }
        // SAFETY: The read lock keeps every non-null plane address valid for
        // its validated Core Video plane length until operation returns.
        planes.push(unsafe { std::slice::from_raw_parts(address.cast::<u8>(), length) });
    }
    let result = operation(&planes);
    lock.unlock()?;
    Ok(result)
}

#[derive(Debug, Clone)]
pub struct MacosCaptureFrame {
    pub epoch: u64,
    pub sequence: u64,
    pub display_time: u64,
    pub storage_extent: MacosPixelExtent,
    pub planes: Arc<[MacosCapturePlane]>,
    pub pixel_format: MacosCapturePixelFormat,
    pub color: MacosCaptureColorimetry,
    pub geometry: MacosCaptureGeometry,
    pub damage: Arc<[MacosPixelRect]>,
    pub cursor_composed: bool,
    pub surface: MacosCaptureSurface,
}

impl MacosCaptureFrame {
    #[must_use]
    pub const fn delivered_metadata(&self) -> Option<MacosDeliveredFrameMetadata> {
        self.surface.delivery_metadata()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum MacosAttachment<T> {
    Missing,
    Malformed,
    Value(T),
}

#[derive(Debug, Clone, PartialEq)]
pub struct MacosRawFrameAttachments {
    pub status: MacosAttachment<i64>,
    pub display_time: MacosAttachment<u64>,
    pub display_scale_factor: MacosAttachment<f64>,
    pub content_scale: MacosAttachment<f64>,
    pub content_rect: MacosAttachment<MacosPointRect>,
    pub dirty_rects: MacosAttachment<Vec<MacosPixelRect>>,
    pub screen_rect: MacosAttachment<MacosPointRect>,
    pub bounding_rect: MacosAttachment<MacosPointRect>,
}

#[derive(Debug, Clone)]
pub struct MacosRawCompleteFrame {
    pub storage_extent: MacosPixelExtent,
    pub planes: Vec<MacosRawCapturePlane>,
    pub pixel_format_fourcc: u32,
    pub color: MacosCaptureColorimetry,
    pub cursor_composed: bool,
    pub surface: MacosCaptureSurface,
}

#[derive(Debug, Clone)]
pub struct MacosRawCaptureSample {
    pub frame: Option<MacosRawCompleteFrame>,
    pub attachments: MacosRawFrameAttachments,
}

#[derive(Debug, Clone)]
pub enum MacosFrameEvent {
    Frame(Box<MacosCaptureFrame>),
    Lifecycle(MacosFrameStatus),
    RecoverableError(Box<MacosCaptureError>),
}

#[derive(Debug, Clone)]
pub struct MacosFrameDecoder {
    epoch: u64,
    next_sequence: u64,
}

impl MacosFrameDecoder {
    pub fn new(epoch: u64) -> Self {
        Self {
            epoch,
            next_sequence: 0,
        }
    }

    pub fn next_sequence(&self) -> u64 {
        self.next_sequence
    }

    pub fn decode(
        &mut self,
        sample: MacosRawCaptureSample,
    ) -> Result<MacosFrameEvent, MacosCaptureError> {
        let status =
            MacosFrameStatus::try_from(required(sample.attachments.status.clone(), "status")?)?;
        if status != MacosFrameStatus::Complete {
            return Ok(MacosFrameEvent::Lifecycle(status));
        }

        let MacosRawCompleteFrame {
            storage_extent,
            planes: raw_planes,
            pixel_format_fourcc,
            color,
            cursor_composed,
            surface,
        } = sample.frame.ok_or(MacosCaptureError::MissingFramePayload)?;
        let pixel_format = MacosCapturePixelFormat::from_fourcc(pixel_format_fourcc)?;
        color.validate_for(pixel_format)?;
        if pixel_format.fourcc(color.range)? != pixel_format_fourcc {
            return Err(MacosCaptureError::ColorMetadataMismatch);
        }
        let planes = validate_planes(
            storage_extent,
            pixel_format,
            raw_planes,
            surface.allocation_bytes,
        )?;
        let geometry = validate_geometry(storage_extent, &sample.attachments)?;
        let damage = validate_damage(storage_extent, &geometry, sample.attachments.dirty_rects)?;
        let display_time = required(sample.attachments.display_time, "display_time")?;
        let sequence = self.next_sequence;
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(MacosCaptureError::SequenceExhausted)?;

        Ok(MacosFrameEvent::Frame(Box::new(MacosCaptureFrame {
            epoch: self.epoch,
            sequence,
            display_time,
            storage_extent,
            planes: planes.into(),
            pixel_format,
            color,
            geometry,
            damage: damage.into(),
            cursor_composed,
            surface,
        })))
    }
}

fn validate_planes(
    storage: MacosPixelExtent,
    format: MacosCapturePixelFormat,
    raw_planes: Vec<MacosRawCapturePlane>,
    allocation_bytes: u64,
) -> Result<Vec<MacosCapturePlane>, MacosCaptureError> {
    let expected = format.plane_layout(storage);
    if raw_planes.len() != expected.len() {
        return Err(MacosCaptureError::PlaneCount {
            expected: expected.len(),
            actual: raw_planes.len(),
        });
    }
    let mut total_length = 0_u64;
    let mut planes = Vec::with_capacity(raw_planes.len());
    for (position, (plane, (expected_extent, bytes_per_pixel))) in
        raw_planes.into_iter().zip(expected).enumerate()
    {
        if usize::try_from(plane.index).ok() != Some(position) {
            return Err(MacosCaptureError::InvalidPlaneIndex {
                expected: position,
                actual: plane.index,
            });
        }
        if plane.extent != expected_extent {
            return Err(MacosCaptureError::InvalidPlaneExtent {
                plane: plane.index,
                expected: expected_extent,
                actual: plane.extent,
            });
        }
        let minimum_stride = u64::from(expected_extent.width)
            .checked_mul(bytes_per_pixel)
            .ok_or(MacosCaptureError::ArithmeticOverflow)?;
        let stride = u64::try_from(plane.bytes_per_row)
            .map_err(|_| MacosCaptureError::ArithmeticOverflow)?;
        if stride < minimum_stride {
            return Err(MacosCaptureError::StrideTooSmall {
                plane: plane.index,
                minimum: minimum_stride,
                actual: stride,
            });
        }
        let minimum_length = stride
            .checked_mul(u64::from(expected_extent.height))
            .ok_or(MacosCaptureError::ArithmeticOverflow)?;
        if plane.length_bytes < minimum_length {
            return Err(MacosCaptureError::PlaneLengthTooSmall {
                plane: plane.index,
                minimum: minimum_length,
                actual: plane.length_bytes,
            });
        }
        total_length = total_length
            .checked_add(plane.length_bytes)
            .ok_or(MacosCaptureError::ArithmeticOverflow)?;
        planes.push(MacosCapturePlane {
            index: plane.index,
            extent: plane.extent,
            bytes_per_row: plane.bytes_per_row,
            length_bytes: plane.length_bytes,
        });
    }
    if total_length > allocation_bytes {
        return Err(MacosCaptureError::AllocationTooSmall {
            required: total_length,
            actual: allocation_bytes,
        });
    }
    Ok(planes)
}

#[cfg(target_os = "macos")]
pub(crate) fn validate_capture_planes(
    storage: MacosPixelExtent,
    format: MacosCapturePixelFormat,
    raw_planes: Vec<MacosRawCapturePlane>,
    allocation_bytes: u64,
) -> Result<Vec<MacosCapturePlane>, MacosCaptureError> {
    validate_planes(storage, format, raw_planes, allocation_bytes)
}

fn validate_geometry(
    storage: MacosPixelExtent,
    attachments: &MacosRawFrameAttachments,
) -> Result<MacosCaptureGeometry, MacosCaptureError> {
    let display_scale_factor = MacosScale::display(required(
        attachments.display_scale_factor.clone(),
        "scale_factor",
    )?)?;
    let content_scale = MacosScale::new(required(
        attachments.content_scale.clone(),
        "content_scale",
    )?)?;
    let content_rect_points = required(attachments.content_rect.clone(), "content_rect")?;
    let content_rect_pixels = content_rect_points.to_pixel_rect(display_scale_factor)?;
    if !content_rect_pixels.fits_within(storage) {
        return Err(MacosCaptureError::GeometryOutsideStorage("content_rect"));
    }
    let screen_rect_points = optional(attachments.screen_rect.clone(), "screen_rect")?;
    let bounding_rect_points = optional(attachments.bounding_rect.clone(), "bounding_rect")?;
    let bounding_rect_pixels = bounding_rect_points
        .map(|rect| rect.to_pixel_rect(display_scale_factor))
        .transpose()?;
    if bounding_rect_pixels.is_some_and(|rect| !rect.fits_within(storage)) {
        return Err(MacosCaptureError::GeometryOutsideStorage("bounding_rect"));
    }
    Ok(MacosCaptureGeometry {
        display_scale_factor,
        content_scale,
        content_rect_points,
        content_rect_pixels,
        screen_rect_points,
        bounding_rect_points,
        bounding_rect_pixels,
    })
}

fn validate_damage(
    storage: MacosPixelExtent,
    geometry: &MacosCaptureGeometry,
    dirty_rects: MacosAttachment<Vec<MacosPixelRect>>,
) -> Result<Vec<MacosPixelRect>, MacosCaptureError> {
    match dirty_rects {
        // Dirty rects are a damage hint, not frame data. When the
        // attachment is absent or undecodable (macOS 26 reshaped the
        // encoding once already), the conservative answer is that the
        // whole content changed; dropping the frame turns a lost
        // optimization into a dead capture pipeline.
        MacosAttachment::Missing | MacosAttachment::Malformed => {
            Ok(vec![geometry.content_rect_pixels])
        }
        MacosAttachment::Value(rects) => rects
            .into_iter()
            .map(|rect| rect.clip_to(storage).map_err(MacosCaptureError::from))
            .collect(),
    }
}

fn required<T>(attachment: MacosAttachment<T>, name: &'static str) -> Result<T, MacosCaptureError> {
    match attachment {
        MacosAttachment::Missing => Err(MacosCaptureError::MissingAttachment(name)),
        MacosAttachment::Malformed => Err(MacosCaptureError::MalformedAttachment(name)),
        MacosAttachment::Value(value) => Ok(value),
    }
}

fn optional<T>(
    attachment: MacosAttachment<T>,
    name: &'static str,
) -> Result<Option<T>, MacosCaptureError> {
    match attachment {
        MacosAttachment::Missing => Ok(None),
        MacosAttachment::Malformed => Err(MacosCaptureError::MalformedAttachment(name)),
        MacosAttachment::Value(value) => Ok(Some(value)),
    }
}

#[derive(Debug, Clone, PartialEq, Error)]
pub enum MacosCaptureError {
    #[error("Core Media sample buffer is invalid")]
    InvalidSampleBuffer,
    #[error("Core Media sample data is not ready")]
    SampleDataNotReady,
    #[error("unexpected ScreenCaptureKit output type {0}")]
    UnexpectedStreamOutputType(isize),
    #[error("capture cadence {0} cannot be represented by Core Media")]
    InvalidCadence(u32),
    #[error("ScreenCaptureKit UI must be controlled from the main thread")]
    NotMainThread,
    #[error("screen-capture authorization requires explicit user action")]
    ScreenCapturePermissionRequired,
    #[error("invalid macOS capture source selector: {0}")]
    InvalidSourceSelector(String),
    #[error("{operation} failed with native error {code}: {message}")]
    NativeOperation {
        operation: &'static str,
        code: isize,
        message: String,
    },
    #[error("sample buffer has no ScreenCaptureKit attachment dictionary")]
    MissingFrameAttachments,
    #[error("missing ScreenCaptureKit attachment: {0}")]
    MissingAttachment(&'static str),
    #[error("malformed ScreenCaptureKit attachment: {0}")]
    MalformedAttachment(&'static str),
    #[error("unknown ScreenCaptureKit frame status {0}")]
    UnknownFrameStatus(i64),
    #[error("unsupported Core Video pixel format {0:#010x}")]
    UnsupportedPixelFormat(u32),
    #[error("unsupported ScreenCaptureKit configured dynamic range {0}")]
    UnsupportedConfiguredDynamicRange(isize),
    #[error("complete frame has no image payload")]
    MissingFramePayload,
    #[error("pixel plane count mismatch: expected {expected}, got {actual}")]
    PlaneCount { expected: usize, actual: usize },
    #[error("pixel plane index mismatch: expected {expected}, got {actual}")]
    InvalidPlaneIndex { expected: usize, actual: u32 },
    #[error("pixel plane {plane} extent mismatch: expected {expected:?}, got {actual:?}")]
    InvalidPlaneExtent {
        plane: u32,
        expected: MacosPixelExtent,
        actual: MacosPixelExtent,
    },
    #[error("pixel plane {plane} stride is {actual}, minimum is {minimum}")]
    StrideTooSmall {
        plane: u32,
        minimum: u64,
        actual: u64,
    },
    #[error("pixel plane {plane} length is {actual}, minimum is {minimum}")]
    PlaneLengthTooSmall {
        plane: u32,
        minimum: u64,
        actual: u64,
    },
    #[error("pixel plane arithmetic overflowed")]
    ArithmeticOverflow,
    #[error("IOSurface allocation is {actual} bytes, minimum is {required}")]
    AllocationTooSmall { required: u64, actual: u64 },
    #[error("pixel format and color metadata disagree")]
    ColorMetadataMismatch,
    #[error(transparent)]
    StreamDeliveryRejected(#[from] MacosStreamDeliveryRejection),
    #[error("capture frame delivery metadata was rejected: {0}")]
    FrameDeliveryDropped(MacosStreamDeliveryRejection),
    #[error("macOS capture capability probe failed: {0}")]
    CapabilityProbeFailed(&'static str),
    #[error("malformed HDR luminance attachment: {0}")]
    MalformedLuminanceAttachment(&'static str),
    #[error("YUV frames require matrix and chroma-location metadata")]
    MissingYuvColorMetadata,
    #[error("missing Core Video color attachment: {0}")]
    MissingColorAttachment(&'static str),
    #[error("unsupported Core Video color attachment: {0}")]
    UnsupportedColorAttachment(&'static str),
    #[error("{0} exceeds pixel storage")]
    GeometryOutsideStorage(&'static str),
    #[error("IOSurface identity and allocation must be nonzero")]
    InvalidSurface,
    #[error("complete frame has no IOSurface-backed pixel buffer")]
    MissingIoSurface,
    #[error("capture surface has no native pixel buffer")]
    NativeSurfaceUnavailable,
    #[error("native fixture expects {expected} planes, got {actual}")]
    FixturePlaneCount { expected: usize, actual: usize },
    #[error("native fixture plane {plane} expects {expected} bytes, got {actual}")]
    FixturePlaneLength {
        plane: u32,
        expected: usize,
        actual: usize,
    },
    #[error("Core Video fixture pixel-buffer creation failed with code {0}")]
    PixelBufferFixtureCreateFailed(i32),
    #[error("ScreenCaptureKit filter retention failed")]
    RetainNativeFilterFailed,
    #[error("Tahoe platform capability is missing: {0}")]
    TahoePlatformDefect(&'static str),
    #[error("Tahoe screenshot capability is pending the first complete frame")]
    ScreenshotCapabilityPending,
    #[error("the selected capture source changed during the screenshot transaction")]
    ScreenshotSelectionChanged,
    #[error("Tahoe screenshot output omitted the requested {0:?} image")]
    MissingScreenshotImage(MacosCaptureDynamicRange),
    #[error("Tahoe screenshot metadata is outside the supported range: {0}")]
    ScreenshotMetadataOutOfRange(&'static str),
    #[error("Tahoe screenshot output has no named color space")]
    MissingScreenshotColorSpace,
    #[error("Tahoe screenshot needs {requested_bytes} bytes; the limit is {maximum_bytes}")]
    ScreenshotReferenceTooLarge {
        requested_bytes: u64,
        maximum_bytes: u64,
    },
    #[error("Core Graphics could not create the screenshot reference context")]
    ScreenshotReferenceContextFailed,
    #[error("Core Graphics could not create screenshot tone-mapping options")]
    ScreenshotToneMappingOptionsFailed,
    #[error("Core Foundation could not represent the screenshot output path")]
    ScreenshotOutputUrlFailed,
    #[error("ImageIO could not create the screenshot PNG encoder")]
    ScreenshotEncoderCreateFailed,
    #[error("ImageIO could not finalize the screenshot PNG")]
    ScreenshotEncodeFailed,
    #[error("failed to start the macOS capture worker: {0}")]
    CaptureWorkerStartFailed(String),
    #[error("the macOS capture worker panicked")]
    CaptureWorkerPanicked,
    #[error("ScreenCaptureKit dropped its stop completion")]
    StreamStopCompletionLost,
    #[error("display {0} has no canonical Core Graphics UUID")]
    DisplayUuidUnavailable(u32),
    #[error("configured display source is unavailable: {0}")]
    DisplaySourceUnavailable(String),
    #[error("ScreenCaptureKit returned no shareable-content result")]
    MissingShareableContent,
    #[error("capture surface has no CPU-mappable fixture or pixel buffer")]
    CpuMappingUnavailable,
    #[error("mapped CPU planes do not match the validated frame layout")]
    CpuPlaneLayoutMismatch,
    #[error("Core Video pixel-buffer lock failed with code {0}")]
    PixelBufferLockFailed(i32),
    #[error("Core Video pixel-buffer unlock failed with code {0}")]
    PixelBufferUnlockFailed(i32),
    #[error("Core Video returned no base address for plane {0}")]
    MissingCpuPlaneAddress(usize),
    #[error("exact BGRA copy requires BGRA8 input, got {0:?}")]
    UnsupportedCpuPixelFormat(MacosCapturePixelFormat),
    #[error("CPU pixel ({x}, {y}) is outside storage extent {extent:?}")]
    CpuPixelOutsideStorage {
        x: u32,
        y: u32,
        extent: MacosPixelExtent,
    },
    #[error("CPU destination stride {actual} is smaller than {minimum}")]
    InvalidCpuDestinationStride { minimum: usize, actual: usize },
    #[error("CPU destination has {actual} bytes, but {required} are required")]
    CpuDestinationTooSmall { required: usize, actual: usize },
    #[error("complete-frame sequence exhausted")]
    SequenceExhausted,
    #[error(
        "macOS screen resources need {requested_bytes} bytes; shared capacity has {available_bytes} bytes available"
    )]
    ScreenResourceExhausted {
        requested_bytes: u64,
        available_bytes: u64,
    },
    #[error(transparent)]
    Geometry(#[from] MacosGeometryError),
}

#[cfg(all(test, feature = "capture-fixtures"))]
#[test]
fn cached_admission_does_not_retain_the_sample() {
    let mut surface = MacosCaptureSurface::new_fixture(7, 64, 1).expect("valid fixture");
    let buffer = Arc::downgrade(&surface.owner);
    let charge = Arc::new(());
    let retained = Arc::downgrade(&charge);
    surface.admission_lifetime = Some(charge);
    let cached = surface.admission_lifetime();
    drop(surface);
    assert!(buffer.upgrade().is_none());
    assert!(retained.upgrade().is_some());
    drop(cached);
    assert!(retained.upgrade().is_none());
}
