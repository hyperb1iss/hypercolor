//! sRGB transfer functions (IEC 61966-2-1) — scalar forms and the
//! precomputed lookup tables used by pixel hot paths.

use std::sync::LazyLock;

/// Convert one sRGB gamma-encoded channel to linear light.
///
/// For u8-indexed hot paths prefer [`lut::srgb_u8_to_linear`], which reads
/// from a precomputed table.
#[must_use]
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Convert one linear-light channel to sRGB gamma-encoded.
///
/// For byte-output hot paths prefer [`lut::linear_to_srgb_u8`], which reads
/// from a precomputed table.
#[must_use]
pub fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Precomputed transfer-function tables.
///
/// The byte→linear table has one entry per byte. The linear→byte table
/// uses 4096 bins (12-bit quantization) — empirically the smallest size at
/// which `srgb_u8_to_linear` → `linear_to_srgb_u8` round-trips every byte
/// exactly.
pub mod lut {
    use super::{LazyLock, linear_to_srgb, srgb_to_linear};

    const MAX_LINEAR_BIN: u16 = 4095;
    const LINEAR_TO_SRGB_U8_LUT_SIZE: usize = MAX_LINEAR_BIN as usize + 1;

    static SRGB_TO_LINEAR_LUT: LazyLock<[f32; 256]> = LazyLock::new(|| {
        let mut table = [0.0_f32; 256];
        for (index, entry) in table.iter_mut().enumerate() {
            *entry = srgb_to_linear(index as f32 / 255.0);
        }
        table
    });

    static LINEAR_TO_SRGB_U8_LUT: LazyLock<[u8; LINEAR_TO_SRGB_U8_LUT_SIZE]> =
        LazyLock::new(|| {
            let mut table = [0_u8; LINEAR_TO_SRGB_U8_LUT_SIZE];
            let max_index_f = (LINEAR_TO_SRGB_U8_LUT_SIZE - 1) as f32;
            for (index, entry) in table.iter_mut().enumerate() {
                let linear = index as f32 / max_index_f;
                *entry = (linear_to_srgb(linear) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
            table
        });

    /// A borrowed pair of sRGB tables for loops that convert many samples.
    #[derive(Clone, Copy)]
    pub struct SrgbTables {
        decoded: &'static [f32; 256],
        encoded: &'static [u8; LINEAR_TO_SRGB_U8_LUT_SIZE],
    }

    impl SrgbTables {
        /// Resolve both lazy tables once before entering a pixel loop.
        #[must_use]
        pub fn get() -> Self {
            Self {
                decoded: &SRGB_TO_LINEAR_LUT,
                encoded: &LINEAR_TO_SRGB_U8_LUT,
            }
        }

        /// Decode a stored sRGB byte to linear light.
        #[inline]
        #[must_use]
        pub fn decode(self, channel: u8) -> f32 {
            self.decoded[usize::from(channel)]
        }

        /// Encode a linear channel with the same clamping and rounding as
        /// [`linear_to_srgb_u8`].
        #[inline]
        #[must_use]
        pub fn encode(self, channel: f32) -> u8 {
            self.encoded[linear_bin(channel)]
        }
    }

    #[inline]
    fn linear_bin(channel: f32) -> usize {
        // Preserve the f32 product. Widen before adding half a bin so the
        // float immediately below 0.5 still rounds down. The saturating cast
        // maps negatives and NaN to zero, then the upper clamp handles HDR.
        let scaled = channel * f32::from(MAX_LINEAR_BIN);
        let nearest = (f64::from(scaled) + 0.5) as u16;
        usize::from(nearest.min(MAX_LINEAR_BIN))
    }

    /// Convert one stored sRGB byte to linear-light float via the
    /// 256-entry table. Constant-time in pixel hot paths.
    #[inline]
    #[must_use]
    pub fn srgb_u8_to_linear(c: u8) -> f32 {
        SRGB_TO_LINEAR_LUT[usize::from(c)]
    }

    /// Convert one linear-light float to an sRGB byte via the 4096-entry
    /// table. The input is clamped to `[0, 1]` and NaN maps to 0,
    /// matching the scalar round-clamp semantics.
    #[inline]
    #[must_use]
    pub fn linear_to_srgb_u8(c: f32) -> u8 {
        LINEAR_TO_SRGB_U8_LUT[linear_bin(c)]
    }
}
