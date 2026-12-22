//! Pixel work every backend shares.

use crate::VideoFrame;

/// The size `width` x `height` takes inside a `max_width` x `max_height`
/// box: unchanged when it already fits, otherwise the largest size of the
/// same shape that does. Neither side falls below one pixel.
pub fn fit_within(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    if width == 0 || height == 0 || (width <= max_width && height <= max_height) {
        return (width, height);
    }
    let (wide, tall) = (u64::from(width), u64::from(height));
    let (max_wide, max_tall) = (u64::from(max_width.max(1)), u64::from(max_height.max(1)));
    // The width limit binds when the picture is wider than the box.
    let (fit_wide, fit_tall) = if wide * max_tall >= tall * max_wide {
        (max_wide, (tall * max_wide + wide / 2) / wide)
    } else {
        ((wide * max_tall + tall / 2) / tall, max_tall)
    };
    (clamp_side(fit_wide), clamp_side(fit_tall))
}

fn clamp_side(side: u64) -> u32 {
    u32::try_from(side.max(1)).unwrap_or(u32::MAX)
}

/// How far a picture is turned clockwise for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuarterTurns {
    /// Shown as stored.
    Zero,
    /// Turned 90 degrees clockwise.
    One,
    /// Turned 180 degrees.
    Two,
    /// Turned 270 degrees clockwise.
    Three,
}

impl QuarterTurns {
    /// The turn nearest `degrees` clockwise. Any multiple of 360 is no turn.
    pub fn from_clockwise_degrees(degrees: i32) -> Self {
        match (degrees.rem_euclid(360) + 45) / 90 % 4 {
            1 => Self::One,
            2 => Self::Two,
            3 => Self::Three,
            _ => Self::Zero,
        }
    }
}

impl VideoFrame {
    /// A frame from packed RGBA rows.
    ///
    /// `None` when `rgba` is not exactly `width * height * 4` bytes or
    /// either side is zero.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>, duration_us: u64) -> Option<Self> {
        let expected = pixel_bytes(width, height)?;
        (expected != 0 && rgba.len() == expected).then_some(Self {
            width,
            height,
            rgba,
            duration_us: duration_us.max(1),
        })
    }

    /// A frame from its BGRA rows, top row first, as Media Foundation and
    /// Core Video hand them out. Alpha is set opaque: neither decoder
    /// promises a meaningful value there.
    ///
    /// Rows come one at a time because native buffers pad them, and the
    /// padding may be neither readable nor initialized: a backend borrows
    /// each row's pixels and nothing between them.
    ///
    /// `None` unless there are `height` rows of exactly `width` pixels.
    pub fn from_bgra_rows<'a>(
        width: u32,
        height: u32,
        rows: impl IntoIterator<Item = &'a [u8]>,
        duration_us: u64,
    ) -> Option<Self> {
        let row_bytes = usize::try_from(width).ok()?.checked_mul(4)?;
        let bytes = row_bytes.checked_mul(usize::try_from(height).ok()?)?;
        let mut rgba = Vec::with_capacity(bytes);
        for row in rows {
            if row.len() != row_bytes || rgba.len() == bytes {
                return None;
            }
            for [blue, green, red, _] in row.as_chunks::<4>().0 {
                rgba.extend_from_slice(&[*red, *green, *blue, u8::MAX]);
            }
        }
        Self::from_rgba(width, height, rgba, duration_us)
    }

    /// This frame scaled down to fit a `max_width` x `max_height` box,
    /// keeping its shape. A frame that already fits is returned as is.
    #[must_use]
    pub fn fitted_within(self, max_width: u32, max_height: u32) -> Self {
        let (width, height) = fit_within(self.width, self.height, max_width, max_height);
        if (width, height) == (self.width, self.height) {
            return self;
        }
        let rgba = shrink(&self.rgba, self.width, self.height, width, height);
        Self {
            width,
            height,
            rgba,
            duration_us: self.duration_us,
        }
    }

    /// This frame turned clockwise for display.
    #[must_use]
    pub fn turned(self, turns: QuarterTurns) -> Self {
        let (wide, tall) = (self.width as usize, self.height as usize);
        let (width, height) = match turns {
            QuarterTurns::Zero => return self,
            QuarterTurns::Two => (self.width, self.height),
            QuarterTurns::One | QuarterTurns::Three => (self.height, self.width),
        };
        let mut rgba = Vec::with_capacity(self.rgba.len());
        for y in 0..height as usize {
            for x in 0..width as usize {
                // Where the output pixel sat before the turn.
                let (from_x, from_y) = match turns {
                    QuarterTurns::One => (y, tall - 1 - x),
                    QuarterTurns::Two => (wide - 1 - x, tall - 1 - y),
                    QuarterTurns::Zero | QuarterTurns::Three => (wide - 1 - y, x),
                };
                let at = (from_y * wide + from_x) * 4;
                rgba.extend_from_slice(&self.rgba[at..at + 4]);
            }
        }
        Self {
            width,
            height,
            rgba,
            duration_us: self.duration_us,
        }
    }
}

fn pixel_bytes(width: u32, height: u32) -> Option<usize> {
    usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(4)
}

/// Average the source pixels each output pixel covers.
fn shrink(source: &[u8], from_wide: u32, from_tall: u32, wide: u32, tall: u32) -> Vec<u8> {
    let (from_wide, from_tall) = (from_wide as usize, from_tall as usize);
    let (wide, tall) = (wide as usize, tall as usize);
    let mut rgba = Vec::with_capacity(wide * tall * 4);
    for y in 0..tall {
        let top = y * from_tall / tall;
        let bottom = ((y + 1) * from_tall / tall).max(top + 1).min(from_tall);
        for x in 0..wide {
            let left = x * from_wide / wide;
            let right = ((x + 1) * from_wide / wide).max(left + 1).min(from_wide);
            let mut sum = [0_u64; 4];
            for row in top..bottom {
                let start = (row * from_wide + left) * 4;
                let end = (row * from_wide + right) * 4;
                for pixel in source[start..end].as_chunks::<4>().0 {
                    for (total, channel) in sum.iter_mut().zip(pixel) {
                        *total += u64::from(*channel);
                    }
                }
            }
            let covered = ((bottom - top) * (right - left)) as u64;
            rgba.extend(
                sum.iter()
                    .map(|total| ((total + covered / 2) / covered) as u8),
            );
        }
    }
    rgba
}
