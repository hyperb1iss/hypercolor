use crate::layout_geometry::ResizeHandle;
use hypercolor_types::spatial::{Output, ZoneShape};

/// Shared geometry for reactive rendering and in-flight interaction restyling.
pub(super) fn zone_position_style(zone: &Output) -> String {
    let x_pct = zone.position.x * 100.0;
    let y_pct = zone.position.y * 100.0;
    let w_pct = zone.size.x * 100.0;
    let h_pct = zone.size.y * 100.0;
    let rotation = zone.rotation.to_degrees();
    let scale = zone.scale;
    if crate::layout_geometry::is_circular_zone(zone.shape.as_ref(), &zone.topology) {
        format!(
            "left: {x_pct:.2}%; top: {y_pct:.2}%; width: {w_pct:.2}%; aspect-ratio: 1; \
             transform: translate(-50%, -50%) rotate({rotation:.1}deg) scale({scale:.3})"
        )
    } else {
        format!(
            "left: {x_pct:.2}%; top: {y_pct:.2}%; width: {w_pct:.2}%; height: {h_pct:.2}%; \
             transform: translate(-50%, -50%) rotate({rotation:.1}deg) scale({scale:.3})"
        )
    }
}

/// How a box is drawn over the light. White on the live picture, so an
/// outline never argues with the color under it; the accent is kept for
/// what a layer points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BoxLook {
    Rest,
    /// A click on the box under the pointer would take this one too.
    Alongside,
    /// The pointer, or the page around the canvas, is on this box.
    Pointed,
    Selected,
    /// A layer names this box, or a pick holds it.
    Accented,
}

impl BoxLook {
    /// The outline, its dark hairline that keeps it legible on a bright
    /// picture, and the fill.
    pub(super) fn frame_style(self) -> &'static str {
        match self {
            Self::Rest => {
                "border: 1px solid rgba(255,255,255,0.32); background: transparent; \
                 box-shadow: 0 0 0 1px rgba(0,0,0,0.22)"
            }
            Self::Alongside => {
                "border: 1.5px solid rgba(255,255,255,0.7); background: transparent; \
                 box-shadow: 0 0 0 1px rgba(0,0,0,0.4)"
            }
            Self::Pointed => {
                "border: 1.5px solid #fff; background: rgba(255,255,255,0.1); \
                 box-shadow: 0 0 0 1px rgba(0,0,0,0.55)"
            }
            Self::Selected => {
                "border: 2px solid #fff; background: rgba(255,255,255,0.06); \
                 box-shadow: 0 0 0 1px rgba(0,0,0,0.6)"
            }
            Self::Accented => {
                "border: 2px solid var(--color-accent); \
                 background: color-mix(in oklch, var(--color-accent) 16%, transparent); \
                 box-shadow: 0 0 0 1px rgba(0,0,0,0.6)"
            }
        }
    }

    /// The outline's color, for a panel drawn as a polygon.
    pub(super) fn line(self) -> &'static str {
        match self {
            Self::Rest => "rgba(255,255,255,0.28)",
            Self::Alongside => "rgba(255,255,255,0.7)",
            Self::Pointed | Self::Selected => "#fff",
            Self::Accented => "var(--color-accent)",
        }
    }

    pub(super) fn line_width(self) -> &'static str {
        match self {
            Self::Rest => "1",
            Self::Alongside | Self::Pointed => "1.5",
            Self::Selected | Self::Accented => "2",
        }
    }

    /// The fill inside a polygon. Never fully absent, so the panel's face
    /// takes the pointer as a box does.
    pub(super) fn fill(self) -> &'static str {
        match self {
            Self::Rest | Self::Alongside => "rgba(255,255,255,0.01)",
            Self::Pointed => "rgba(255,255,255,0.1)",
            Self::Selected => "rgba(255,255,255,0.06)",
            Self::Accented => "color-mix(in oklch, var(--color-accent) 16%, transparent)",
        }
    }
}

/// A box drawn smaller than this either way, in pixels, wears its resize
/// handles outside its corners.
const HANDLES_INSIDE_FROM: f32 = 36.0;

/// Half a resize handle's width, in pixels.
const HANDLE_RADIUS: f32 = 6.75;

/// How far in from the box's edges a resize handle starts, in pixels before
/// the box's own scale, which grows its handles too: across, then down. `side` names its corner in the box's own frame, -1 or
/// 1 each way, and `canvas` is the canvas in pixels.
///
/// A handle straddles the corner of a box with room for it and sits outside
/// a small one. The canvas clips what leaves it, so a handle that would end
/// up past the canvas edge comes back inside the box on that axis.
pub(super) fn handle_insets(
    zone: &ZoneRenderData,
    side: (f32, f32),
    canvas: (f32, f32),
) -> (i32, i32) {
    let half = (zone.half.0 * canvas.1, zone.half.1 * canvas.1);
    let center = (zone.center.0 * canvas.1, zone.center.1 * canvas.1);
    let out = if half.0.min(half.1) * 2.0 < HANDLES_INSIDE_FROM {
        -14
    } else {
        -7
    };
    let (sin, cos) = zone.rotation_deg.to_radians().sin_cos();
    let on_canvas = |(across, down): (i32, i32)| {
        #[allow(clippy::cast_precision_loss, reason = "a few pixels")]
        let local = (
            side.0 * (half.0 - zone.scale * (across as f32 + HANDLE_RADIUS)),
            side.1 * (half.1 - zone.scale * (down as f32 + HANDLE_RADIUS)),
        );
        let x = center.0 + local.0 * cos - local.1 * sin;
        let y = center.1 + local.0 * sin + local.1 * cos;
        // A straddling handle's middle sits a hair outside its corner.
        (-1.0..=canvas.0 + 1.0).contains(&x) && (-1.0..=canvas.1 + 1.0).contains(&y)
    };
    [(out, out), (0, out), (out, 0)]
        .into_iter()
        .find(|insets| on_canvas(*insets))
        .unwrap_or((0, 0))
}

/// Per-zone render data extracted from layout signal.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ZoneRenderData {
    pub(super) position_style: String,
    /// Counter-rotation that keeps the identity readout upright.
    pub(super) label_style: String,
    /// Center of the drawn box and the reach of its bounds each way, in
    /// units of the canvas height.
    pub(super) center: (f32, f32),
    pub(super) reach: (f32, f32),
    /// Half the drawn width and height in the box's own frame, same units.
    pub(super) half: (f32, f32),
    /// The output's own scale, already in `half` and `reach`.
    pub(super) scale: f32,
    pub(super) rotation_deg: f32,
    pub(super) device_id: String,
    pub(super) name: String,
    /// What the caption says when it names this box alone.
    pub(super) caption: String,
    /// The line under the name: LED count, or resolution for a display.
    pub(super) detail: String,
    pub(super) shape: Option<ZoneShape>,
    pub(super) polygon_points: Option<String>,
}

/// A box rotated past a quarter turn either way would show its name
/// upside down. The readout is not part of the device, so it turns back
/// to the nearest upright orientation (0 or 180 degrees off the box),
/// keeping its footprint inside the box while staying legible.
pub(super) fn upright_label_style(rotation_deg: f32) -> String {
    let normalized = rotation_deg.rem_euclid(360.0);
    if (90.0..270.0).contains(&normalized) {
        "transform: rotate(180deg)".to_owned()
    } else {
        String::new()
    }
}

pub(super) fn zone_shape_style(shape: &Option<ZoneShape>) -> String {
    match shape {
        Some(ZoneShape::Ring) | Some(ZoneShape::Arc { .. }) => "border-radius: 999px".to_owned(),
        _ => String::new(),
    }
}

pub(super) fn is_ring(shape: &Option<ZoneShape>) -> bool {
    matches!(shape, Some(ZoneShape::Ring))
}

/// Compute the CSS cursor for a resize handle, accounting for zone rotation.
///
/// Each handle has a base angle (NW=315°, NE=45°, SE=135°, SW=225°). We add
/// the zone rotation, then snap to the nearest 45° cursor direction.
pub(super) fn rotated_cursor(handle: ResizeHandle, rotation_deg: f32) -> &'static str {
    let base = match handle {
        ResizeHandle::NorthWest => 315.0,
        ResizeHandle::NorthEast => 45.0,
        ResizeHandle::SouthEast => 135.0,
        ResizeHandle::SouthWest => 225.0,
    };
    let effective = (base + rotation_deg).rem_euclid(360.0);
    let sector = ((effective + 22.5) / 45.0) as u32 % 8;
    match sector {
        0 => "n-resize",
        1 => "ne-resize",
        2 => "e-resize",
        3 => "se-resize",
        4 => "s-resize",
        5 => "sw-resize",
        6 => "w-resize",
        7 => "nw-resize",
        _ => "nw-resize",
    }
}

#[cfg(test)]
mod tests {
    use super::{ZoneRenderData, handle_insets, upright_label_style};

    const CANVAS: (f32, f32) = (800.0, 600.0);
    const TOP_LEFT: (f32, f32) = (-1.0, -1.0);
    const BOTTOM_RIGHT: (f32, f32) = (1.0, 1.0);

    /// A box by its center and half size, in canvas heights.
    fn drawn(center: (f32, f32), half: (f32, f32), rotation_deg: f32) -> ZoneRenderData {
        ZoneRenderData {
            position_style: String::new(),
            label_style: String::new(),
            center,
            reach: half,
            half,
            scale: 1.0,
            rotation_deg,
            device_id: String::new(),
            name: String::new(),
            caption: String::new(),
            detail: String::new(),
            shape: None,
            polygon_points: None,
        }
    }

    #[test]
    fn a_small_box_wears_its_handles_outside_so_it_can_still_be_dragged() {
        let roomy = drawn((0.5, 0.5), (0.1, 0.1), 0.0);
        assert_eq!(handle_insets(&roomy, TOP_LEFT, CANVAS), (-7, -7));
        let strip = drawn((0.5, 0.5), (0.2, 0.01), 0.0);
        assert_eq!(handle_insets(&strip, TOP_LEFT, CANVAS), (-14, -14));
    }

    #[test]
    fn a_strip_across_the_whole_canvas_keeps_its_handles_on_it() {
        let across = drawn((800.0 / 1200.0, 0.5), (800.0 / 1200.0, 0.01), 0.0);
        assert_eq!(handle_insets(&across, TOP_LEFT, CANVAS), (0, -14));
        assert_eq!(handle_insets(&across, BOTTOM_RIGHT, CANVAS), (0, -14));
        // The same strip stood on end at the left edge.
        let upright = drawn((0.01, 0.5), (0.5, 0.01), 90.0);
        assert_eq!(handle_insets(&upright, TOP_LEFT, CANVAS), (0, -14));
    }

    #[test]
    fn a_small_box_in_a_corner_keeps_only_its_free_sides_outside() {
        let corner = drawn((0.02, 0.02), (0.02, 0.02), 0.0);
        assert_eq!(handle_insets(&corner, TOP_LEFT, CANVAS), (0, 0));
        assert_eq!(handle_insets(&corner, BOTTOM_RIGHT, CANVAS), (-14, -14));
        assert_eq!(handle_insets(&corner, (1.0, -1.0), CANVAS), (-14, 0));
    }

    /// The box's own scale grows its handles with it, so one that sticks out
    /// goes three times as far over the canvas edge.
    #[test]
    fn a_scaled_box_brings_its_grown_handles_back_onto_the_canvas() {
        let mut strip = drawn((0.2, 0.5), (0.18, 0.02), 0.0);
        assert_eq!(handle_insets(&strip, TOP_LEFT, CANVAS), (-14, -14));
        strip.scale = 3.0;
        assert_eq!(handle_insets(&strip, TOP_LEFT, CANVAS), (0, -14));
    }

    #[test]
    fn upright_boxes_leave_the_label_alone() {
        assert_eq!(upright_label_style(0.0), "");
        assert_eq!(upright_label_style(45.0), "");
        assert_eq!(upright_label_style(-60.0), "");
    }

    #[test]
    fn inverted_boxes_turn_the_label_back() {
        assert_eq!(upright_label_style(180.0), "transform: rotate(180deg)");
        assert_eq!(upright_label_style(-180.0), "transform: rotate(180deg)");
        assert_eq!(upright_label_style(120.0), "transform: rotate(180deg)");
        assert_eq!(upright_label_style(269.0), "transform: rotate(180deg)");
    }
}
