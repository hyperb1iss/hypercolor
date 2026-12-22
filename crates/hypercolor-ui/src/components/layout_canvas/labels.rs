//! What the boxes on the canvas are called, and where the name sits.
//!
//! The canvas is a picture of the light first, so names stay out of it. A
//! layout most of whose boxes can hold their names shows them; a dense one,
//! where the few that fit would label some lights and not others, shows
//! none. Whatever the pointer, the device pane, a layer, or the selection
//! is on is named by a single caption beside it.
//!
//! The caption reads level whatever way the boxes are turned: it sits over
//! their bounds on screen, under them when the canvas clips above, and
//! slides sideways to stay inside the canvas.

use std::collections::HashSet;

/// Estimated advance of one character of a box name, in pixels.
const NAME_CHAR_WIDTH: f32 = 6.4;
/// One line of a box name, in pixels.
const NAME_LINE_HEIGHT: f32 = 14.0;
/// The detail line under the name (LED count or resolution), in pixels.
const DETAIL_HEIGHT: f32 = 15.0;
/// Inset between a box edge and its label, in pixels.
const LABEL_INSET: f32 = 4.0;
/// A name wraps onto at most this many lines.
const MAX_NAME_LINES: f32 = 2.0;
/// Estimated advance of one character of a caption, in pixels.
const CAPTION_CHAR_WIDTH: f32 = 5.7;
/// A caption's side padding, both sides together, in pixels.
const CAPTION_PADDING: f32 = 18.0;
/// A caption's height, in pixels.
const CAPTION_HEIGHT: f32 = 21.0;
/// Gap between the bounds a caption names and the caption, in pixels.
const CAPTION_GAP: f32 = 5.0;
/// Margin a caption keeps from the canvas edge, in pixels.
const CAPTION_MARGIN: f32 = 4.0;

/// One drawn box, in viewport pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct LabelBox {
    pub id: String,
    pub center: (f32, f32),
    /// Drawn width and height in the box's own frame, scale included.
    pub size: (f32, f32),
    pub rotation: f32,
    /// Characters in the box's name.
    pub name_chars: usize,
    /// Paint order; higher paints on top.
    pub z: usize,
}

/// The center of a caption of `chars` characters for bounds centered at
/// `center` that reach `reach` each way, on a `viewport` of that many
/// pixels.
///
/// The caption sits centered above the bounds. When the canvas clips it
/// there, it sits below; when neither side has room, it stays inside the
/// canvas edge nearest to above. Sideways it slides only as far as it
/// must to keep its whole width on the canvas.
#[must_use]
pub fn caption_center(
    center: (f32, f32),
    reach: (f32, f32),
    chars: usize,
    viewport: (f32, f32),
) -> (f32, f32) {
    #[allow(clippy::cast_precision_loss, reason = "names are short")]
    let half_width = (chars as f32 * CAPTION_CHAR_WIDTH + CAPTION_PADDING) * 0.5;
    let half_height = CAPTION_HEIGHT * 0.5;
    let rise = reach.1 + CAPTION_GAP + half_height;
    let top = CAPTION_MARGIN + half_height;
    let bottom = viewport.1 - CAPTION_MARGIN - half_height;
    let above = center.1 - rise;
    let below = center.1 + rise;
    let y = if above >= top || below > bottom {
        // `max` last: a canvas shorter than a caption keeps the top edge.
        above.min(bottom).max(top)
    } else {
        below
    };
    let left = CAPTION_MARGIN + half_width;
    let right = viewport.0 - CAPTION_MARGIN - half_width;
    let x = if left <= right {
        center.0.clamp(left, right)
    } else {
        viewport.0 * 0.5
    };
    (x, y)
}

/// The bounds that hold every one of `boxes`, each given as a center and
/// its reach each way: the center and reach of their union. `None` when
/// there are no boxes.
#[must_use]
pub fn union_bounds(
    boxes: impl IntoIterator<Item = ((f32, f32), (f32, f32))>,
) -> Option<((f32, f32), (f32, f32))> {
    boxes
        .into_iter()
        .map(|(center, reach)| {
            (
                center.0 - reach.0,
                center.1 - reach.1,
                center.0 + reach.0,
                center.1 + reach.1,
            )
        })
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
        .map(|(min_x, min_y, max_x, max_y)| {
            (
                ((min_x + max_x) * 0.5, (min_y + max_y) * 0.5),
                ((max_x - min_x) * 0.5, (max_y - min_y) * 0.5),
            )
        })
}

/// The caption over a group of `outputs` boxes: the device's name when one
/// device owns them all, then how many.
#[must_use]
pub fn group_caption(device: Option<&str>, outputs: usize) -> String {
    match device {
        Some(device) => format!("{device} · {outputs} outputs"),
        None => format!("{outputs} outputs"),
    }
}

/// The caption over one box: the device it belongs to, its own name, and
/// its detail line. A name that already leads with the device's, or is the
/// device's, is not said twice.
#[must_use]
pub fn output_caption(device: Option<&str>, name: &str, detail: &str) -> String {
    format!("{} · {detail}", pile_label(device, name))
}

/// "3 devices, 12 outputs": what a zone's canvas holds.
#[must_use]
pub fn canvas_summary(devices: usize, outputs: usize) -> String {
    let count = |count: usize, noun: &str| {
        if count == 1 {
            format!("1 {noun}")
        } else {
            format!("{count} {noun}s")
        }
    };
    if devices == outputs {
        return count(devices, "device");
    }
    format!("{}, {}", count(devices, "device"), count(outputs, "output"))
}

/// An output's entry in the list of a pile: its device and its own name,
/// each said once.
#[must_use]
pub fn pile_label(device: Option<&str>, name: &str) -> String {
    match named_device(device, name) {
        Some(device) => format!("{device} · {name}"),
        None => name.to_owned(),
    }
}

/// The device's name, unless `name` already leads with it.
fn named_device<'a>(device: Option<&'a str>, name: &str) -> Option<&'a str> {
    device
        .map(str::trim)
        .filter(|device| !device.is_empty() && !name.starts_with(device))
}

/// The line under a box's name: a display's resolution, since its pixels
/// are not LEDs, or the output's LED count.
#[must_use]
pub fn detail_line(led_count: u32, display_resolution: Option<(u32, u32)>) -> String {
    match display_resolution {
        Some((width, height)) => format!("{width} \u{d7} {height}"),
        None if led_count == 1 => "1 LED".to_owned(),
        None => format!("{led_count} LEDs"),
    }
}

/// The label a box of `width` by `height` pixels needs for a name of
/// `chars` characters, or `None` when the box cannot hold the name on two
/// lines above its detail line.
#[must_use]
pub fn label_extent(chars: usize, width: f32, height: f32) -> Option<(f32, f32)> {
    let inner_width = width - 2.0 * LABEL_INSET;
    let inner_height = height - 2.0 * LABEL_INSET;
    if inner_width <= 0.0 || inner_height <= 0.0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss, reason = "names are short")]
    let name_width = chars as f32 * NAME_CHAR_WIDTH;
    let lines = (name_width / inner_width).ceil().max(1.0);
    if lines > MAX_NAME_LINES {
        return None;
    }
    let label_height = lines * NAME_LINE_HEIGHT + DETAIL_HEIGHT;
    (label_height <= inner_height).then_some((
        name_width.min(inner_width) + 2.0 * LABEL_INSET,
        label_height + 2.0 * LABEL_INSET,
    ))
}

/// Axis-aligned bounds of a `size` rectangle centered at `center`, turned
/// by `rotation`: `(min_x, min_y, max_x, max_y)`.
fn rotated_bounds(center: (f32, f32), size: (f32, f32), rotation: f32) -> (f32, f32, f32, f32) {
    let (sin, cos) = rotation.sin_cos();
    let (half_width, half_height) = (size.0 * 0.5, size.1 * 0.5);
    let extent_x = (half_width * cos).abs() + (half_height * sin).abs();
    let extent_y = (half_width * sin).abs() + (half_height * cos).abs();
    (
        center.0 - extent_x,
        center.1 - extent_y,
        center.0 + extent_x,
        center.1 + extent_y,
    )
}

fn overlaps(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

/// The boxes that can show their names: the name fits inside, and no box
/// painted above it overlaps the name.
#[must_use]
pub fn clear_labels(boxes: &[LabelBox]) -> HashSet<String> {
    boxes
        .iter()
        .filter(|candidate| {
            let Some(extent) =
                label_extent(candidate.name_chars, candidate.size.0, candidate.size.1)
            else {
                return false;
            };
            let label = rotated_bounds(candidate.center, extent, candidate.rotation);
            !boxes.iter().any(|other| {
                other.z > candidate.z
                    && overlaps(
                        label,
                        rotated_bounds(other.center, other.size, other.rotation),
                    )
            })
        })
        .map(|named| named.id.clone())
        .collect()
}

/// Whether a layout of `boxes` boxes names itself at rest, when `clear` of
/// them can show their names: at least half do. Below that, the names that
/// happen to fit say less than they cover.
#[must_use]
pub fn names_at_rest(clear: usize, boxes: usize) -> bool {
    clear > 0 && clear * 2 >= boxes
}
