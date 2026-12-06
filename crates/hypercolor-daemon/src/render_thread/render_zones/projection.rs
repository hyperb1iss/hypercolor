use std::collections::{HashMap, TryReserveError};
use std::sync::Arc;

use hypercolor_core::spatial::{
    LayerFrame, LayerPlacement, is_led_sampled_zone, sample_canvas_position,
};
use hypercolor_types::canvas::Canvas;
use hypercolor_types::scene::{Zone, ZoneId};
use hypercolor_types::spatial::{
    EdgeBehavior, NormalizedPosition, Output, SamplingMode, SpatialLayout,
};

use super::super::producer_queue::ProducerFrame;
use super::super::sparkleflinger::CompositionLayer;
use super::scope_classes::{ZoneClassKey, ZoneScopeClasses, multi_class};
use super::zone_state::zone_contributes_to_scene_canvas;

pub(super) struct CachedZoneProjection {
    pub(super) scene_width: u32,
    pub(super) scene_height: u32,
    pub(super) layout: SpatialLayout,
    pub(super) zones: Vec<CachedOutputProjection>,
}

pub(super) struct CachedOutputProjection {
    zone: Output,
    stratum: ProjectionStratum,
    sampling_mode: SamplingMode,
    edge_behavior: EdgeBehavior,
    pub(super) bounds: Option<ProjectionBounds>,
    /// Where the output's box sits on the scene canvas, and the point of
    /// its zone's frame each pixel of it shows. Both rasters draw through
    /// it: the compositor takes the placement, and the CPU raster steps the
    /// same affine across its rows.
    window: Option<LayerPlacement>,
    affine: Option<ProjectionAffine>,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ProjectionRasterWork {
    pub(super) affine_setups: usize,
    pub(super) rows: u64,
    pub(super) pixels: u64,
}

#[cfg(test)]
impl CachedZoneProjection {
    pub(super) fn raster_work(&self) -> ProjectionRasterWork {
        self.zones.iter().fold(
            ProjectionRasterWork {
                affine_setups: 0,
                rows: 0,
                pixels: 0,
            },
            |work, zone| {
                let Some(bounds) = zone.bounds else {
                    return work;
                };
                ProjectionRasterWork {
                    affine_setups: work.affine_setups + usize::from(zone.affine.is_some()),
                    rows: work.rows + u64::from(bounds.y1 - bounds.y0),
                    pixels: work.pixels
                        + u64::from(bounds.x1 - bounds.x0) * u64::from(bounds.y1 - bounds.y0),
                }
            },
        )
    }
}

/// The two strata of the scene canvas, in composition order.
///
/// LED outputs land first, in zone order; where they overlap, the later zone
/// wins, a harmless detail of a preview image. Display outputs land after
/// every LED output, again in zone order. A display's box in the scene canvas
/// is that display's backdrop on real hardware, so it shows the zone that
/// places the display, whatever LED outputs from later zones overlap it
/// (Spec 86 §5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProjectionStratum {
    Led,
    DisplayBackdrop,
}

impl ProjectionStratum {
    const COMPOSITION_ORDER: [Self; 2] = [Self::Led, Self::DisplayBackdrop];

    /// Display outputs are exactly the outputs the LED sampler skips.
    fn of(output: &Output) -> Self {
        if is_led_sampled_zone(output) {
            Self::Led
        } else {
            Self::DisplayBackdrop
        }
    }
}

/// A window's affine from scene pixels to the output's own unit square,
/// laid out for stepping along a row: the value at the first pixel's
/// centre, and what one pixel across or down adds.
#[derive(Debug, Clone, Copy)]
struct ProjectionAffine {
    origin: [f32; 2],
    x_step: [f32; 2],
    y_step: [f32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ProjectionBounds {
    pub(super) x0: u32,
    pub(super) y0: u32,
    pub(super) x1: u32,
    pub(super) y1: u32,
}

/// Compose the scene canvas on the CPU from the zones' target canvases.
/// Each output's box shows the canvas of its own scope class, so a box
/// shows what its LEDs show.
pub(super) fn compose_authoritative_scene_canvas(
    scene_canvas: &mut Canvas,
    zones: &[Zone],
    target_canvases: &HashMap<ZoneClassKey, Canvas>,
    scope_classes: &HashMap<ZoneId, Arc<ZoneScopeClasses>>,
    scene_width: u32,
    scene_height: u32,
    scene_projection_cache: &HashMap<ZoneId, CachedZoneProjection>,
) {
    scene_canvas.clear();
    let lone_scene_zone = zones
        .iter()
        .filter(|zone| zone_contributes_to_scene_canvas(zone))
        .count()
        == 1;

    for stratum in ProjectionStratum::COMPOSITION_ORDER {
        for zone in zones
            .iter()
            .filter(|zone| zone_contributes_to_scene_canvas(zone))
        {
            if let Some(classes) = multi_class(scope_classes, zone.id) {
                // A lone zone at the scene's extent is the scene's own
                // picture: its base class shows where no output sits, and
                // lies under every box.
                let ground = target_canvases
                    .get(&ZoneClassKey::base(zone.id))
                    .filter(|base| {
                        lone_scene_zone
                            && base.width() == scene_canvas.width()
                            && base.height() == scene_canvas.height()
                    });
                if stratum == ProjectionStratum::Led
                    && let Some(base) = ground
                {
                    scene_canvas
                        .as_rgba_bytes_mut()
                        .copy_from_slice(base.as_rgba_bytes());
                }
                compose_class_projections(
                    scene_canvas,
                    zone,
                    classes,
                    target_canvases,
                    ClassProjection {
                        projection: scene_projection_cache.get(&zone.id),
                        stratum,
                        base_is_ground: ground.is_some(),
                        scene_size: (scene_width, scene_height),
                    },
                );
                continue;
            }
            let Some(source) = target_canvases.get(&ZoneClassKey::base(zone.id)) else {
                continue;
            };

            let Some(projection) = scene_projection_cache.get(&zone.id) else {
                for output in zone
                    .layout
                    .zones
                    .iter()
                    .filter(|output| ProjectionStratum::of(output) == stratum)
                {
                    blit_zone_projection(
                        scene_canvas,
                        source,
                        output,
                        &zone.layout,
                        scene_width,
                        scene_height,
                    );
                }
                continue;
            };

            // The identity copy stands in for rasterizing the zone's only
            // output, so it runs in that output's stratum.
            if projection
                .zones
                .first()
                .is_some_and(|output| output.stratum == stratum)
                && copy_full_scene_identity_projection(scene_canvas, source, projection)
            {
                continue;
            }

            for zone_projection in projection
                .zones
                .iter()
                .filter(|output| output.stratum == stratum)
            {
                rasterize_zone_projection(scene_canvas, source, zone_projection);
            }
        }
    }
}

/// Which boxes of a zone with several scope classes one stratum draws.
struct ClassProjection<'a> {
    projection: Option<&'a CachedZoneProjection>,
    stratum: ProjectionStratum,
    /// The zone's base class already covers the scene canvas, so no
    /// base-class box is drawn, LED output or screen: it could only cover a
    /// scoped box with the base.
    base_is_ground: bool,
    scene_size: (u32, u32),
}

/// Rasterize one stratum of a zone with several scope classes, each
/// output from its own class's canvas: base-class boxes first, then scoped
/// ones, so an unscoped output never covers a scoped layer in the picture.
fn compose_class_projections(
    scene_canvas: &mut Canvas,
    zone: &Zone,
    classes: &ZoneScopeClasses,
    target_canvases: &HashMap<ZoneClassKey, Canvas>,
    pass: ClassProjection<'_>,
) {
    let (scene_width, scene_height) = pass.scene_size;
    for base_boxes in [true, false] {
        if base_boxes && pass.base_is_ground {
            continue;
        }
        for (index, output) in zone.layout.zones.iter().enumerate() {
            let class = classes.class_of_output(index);
            if class.is_base() != base_boxes || ProjectionStratum::of(output) != pass.stratum {
                continue;
            }
            let Some(source) = target_canvases.get(&ZoneClassKey::new(zone.id, class)) else {
                continue;
            };
            match pass
                .projection
                .and_then(|projection| projection.zones.get(index))
            {
                Some(output_projection) => {
                    rasterize_zone_projection(scene_canvas, source, output_projection);
                }
                None => blit_zone_projection(
                    scene_canvas,
                    source,
                    output,
                    &zone.layout,
                    scene_width,
                    scene_height,
                ),
            }
        }
    }
}

/// Whether every scene zone can be projected into the scene canvas on the
/// GPU.
///
/// The projected scene feeds previews, captures, and display backdrops only;
/// LED output samples each zone's own texture (Spec 86 §5.1). So projection
/// needs no particular sampling mode: the target-space fetch rounds to the
/// nearest texel, which is exact for zones at the scene extent and a nearest
/// resample otherwise. Nor does any zone's shape veto it. An output without
/// an affine placement (no extent, or a non-finite one) places nothing, and
/// a zone without outputs, such as one Studio has just created, places
/// nothing at all, exactly as the CPU reconstruction rasterizes them.
pub(super) fn zones_support_projection_composition(
    zones: &[Zone],
    scene_projection_cache: &HashMap<ZoneId, CachedZoneProjection>,
) -> bool {
    let mut scene_zone_count = 0_usize;
    for zone in zones
        .iter()
        .filter(|zone| zone_contributes_to_scene_canvas(zone))
    {
        scene_zone_count = scene_zone_count.saturating_add(1);
        if !scene_projection_cache.contains_key(&zone.id) {
            return false;
        }
    }
    scene_zone_count > 0
}

/// Add a zone's projection layers to the scene composition, one per placed
/// output, in scene composition order. Outputs without an affine placement
/// add no layer, the way the CPU raster skips them.
///
/// `output_frame` gives the frame the output at an index of the zone's
/// layout shows: its scope class's frame. An output with none adds no layer.
/// Within each stratum the outputs `under` accepts land first, then the
/// rest, each run in zone order: a zone with several scope classes puts its
/// base-class boxes under its scoped ones.
///
/// `display_layer_start` is the index where display-output layers begin. An
/// LED output's layer is inserted there and the boundary advances, so LED
/// layers stay in zone order beneath every display backdrop; a display
/// output's layer is pushed onto the end, in zone order. The capacity check
/// covers every layer before any lands, and insertion shifts layers within
/// that capacity, so a frame never allocates here.
#[expect(
    clippy::too_many_arguments,
    reason = "a zone's projection lands in the pass's shared layer list"
)]
pub(super) fn append_projection_composition_layers_for_zone<'frame>(
    layers: &mut Vec<CompositionLayer>,
    display_layer_start: &mut usize,
    output_frame: impl Fn(usize) -> Option<&'frame ProducerFrame>,
    under: impl Fn(usize) -> bool,
    zone: &Zone,
    projection: &CachedZoneProjection,
    scene_width: u32,
    scene_height: u32,
) -> bool {
    if projection.scene_width != scene_width
        || projection.scene_height != scene_height
        || projection.layout != zone.layout
    {
        return false;
    }
    if layers.capacity().saturating_sub(layers.len()) < projection.zones.len() {
        return false;
    }
    debug_assert!(
        *display_layer_start <= layers.len(),
        "display layers must start within the projected scene layers"
    );
    let mut led_insert_at = (*display_layer_start).min(layers.len());
    for lands_under in [true, false] {
        for (index, output, window) in projection
            .zones
            .iter()
            .enumerate()
            .filter(|(index, _)| under(*index) == lands_under)
            .filter_map(|(index, output)| Some((index, output, output.window?)))
        {
            let Some(frame) = output_frame(index) else {
                continue;
            };
            let layer = CompositionLayer::replace(frame.clone()).with_placement(window);
            match output.stratum {
                ProjectionStratum::Led => {
                    layers.insert(led_insert_at, layer);
                    led_insert_at += 1;
                }
                ProjectionStratum::DisplayBackdrop => layers.push(layer),
            }
        }
    }
    *display_layer_start = led_insert_at;
    true
}

#[cfg(test)]
pub(super) fn projection_composition_layers_for_zone(
    frame: &ProducerFrame,
    zone: &Zone,
    projection: &CachedZoneProjection,
    scene_width: u32,
    scene_height: u32,
) -> Option<Vec<CompositionLayer>> {
    let mut layers = Vec::new();
    layers.try_reserve_exact(projection.zones.len()).ok()?;
    let mut display_layer_start = 0;
    append_projection_composition_layers_for_zone(
        &mut layers,
        &mut display_layer_start,
        |_| Some(frame),
        |_| true,
        zone,
        projection,
        scene_width,
        scene_height,
    )
    .then_some(layers)
}

pub(super) fn copy_full_scene_identity_projection(
    scene_canvas: &mut Canvas,
    source: &Canvas,
    projection: &CachedZoneProjection,
) -> bool {
    if scene_canvas.width() != source.width()
        || scene_canvas.height() != source.height()
        || !full_scene_identity_projection(source, projection)
    {
        return false;
    }

    scene_canvas
        .as_rgba_bytes_mut()
        .copy_from_slice(source.as_rgba_bytes());
    true
}

fn full_scene_identity_projection(source: &Canvas, projection: &CachedZoneProjection) -> bool {
    if projection.scene_width != source.width()
        || projection.scene_height != source.height()
        || projection.layout.canvas_width != source.width()
        || projection.layout.canvas_height != source.height()
    {
        return false;
    }

    full_scene_identity_projection_shape(projection)
}

fn full_scene_identity_projection_shape(projection: &CachedZoneProjection) -> bool {
    if projection.layout.canvas_width != projection.scene_width
        || projection.layout.canvas_height != projection.scene_height
    {
        return false;
    }

    let [zone_projection] = projection.zones.as_slice() else {
        return false;
    };
    if zone_projection.sampling_mode != SamplingMode::Nearest {
        return false;
    }
    if !zone_is_full_scene_identity(&zone_projection.zone) {
        return false;
    }
    matches!(
        zone_projection.bounds,
        Some(ProjectionBounds {
            x0: 0,
            y0: 0,
            x1,
            y1,
        }) if x1 == projection.scene_width && y1 == projection.scene_height
    )
}

fn zone_is_full_scene_identity(zone: &Output) -> bool {
    zone.position == NormalizedPosition::new(0.5, 0.5)
        && zone.size == NormalizedPosition::new(1.0, 1.0)
        && (zone.scale - 1.0).abs() <= f32::EPSILON
        && zone.rotation.abs() <= f32::EPSILON
}

pub(super) fn build_zone_projection(
    zone: &Zone,
    scene_width: u32,
    scene_height: u32,
) -> Result<CachedZoneProjection, TryReserveError> {
    let mut zones = Vec::new();
    zones.try_reserve_exact(zone.layout.zones.len())?;
    zones.extend(
        zone.layout
            .zones
            .iter()
            .map(|output| build_output_projection(output, &zone.layout, scene_width, scene_height)),
    );
    Ok(CachedZoneProjection {
        scene_width,
        scene_height,
        layout: zone.layout.clone(),
        zones,
    })
}

fn build_output_projection(
    zone: &Output,
    layout: &SpatialLayout,
    target_width: u32,
    target_height: u32,
) -> CachedOutputProjection {
    let sampling_mode = zone
        .sampling_mode
        .clone()
        .unwrap_or_else(|| layout.default_sampling_mode.clone());
    let edge_behavior = zone.edge_behavior.unwrap_or(layout.default_edge_behavior);
    let window = LayerFrame::of_output(zone).and_then(|frame| {
        LayerPlacement::window(
            &frame,
            (layout.canvas_width, layout.canvas_height),
            (target_width, target_height),
        )
    });
    let affine = window.as_ref().map(ProjectionAffine::of);
    CachedOutputProjection {
        zone: zone.clone(),
        stratum: ProjectionStratum::of(zone),
        sampling_mode,
        edge_behavior,
        bounds: affine.and_then(|_| zone_projection_bounds(zone, target_width, target_height)),
        window,
        affine,
    }
}

pub(super) fn blit_zone_projection(
    target: &mut Canvas,
    source: &Canvas,
    zone: &Output,
    layout: &SpatialLayout,
    target_width: u32,
    target_height: u32,
) {
    let projection = build_output_projection(zone, layout, target_width, target_height);
    rasterize_zone_projection(target, source, &projection);
}

#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    reason = "scene raster coordinates are represented as normalized f32 values"
)]
fn rasterize_zone_projection(
    target: &mut Canvas,
    source: &Canvas,
    projection: &CachedOutputProjection,
) {
    let Some(bounds) = projection.bounds else {
        return;
    };
    let Some(affine) = projection.affine else {
        return;
    };

    let source_x_step = 1.0 / target.width() as f32;
    let mut source_y = (bounds.y0 as f32 + 0.5) / target.height() as f32;

    for y in bounds.y0..bounds.y1 {
        let mut local = affine.local_position(bounds.x0, y);
        let mut source_x = (bounds.x0 as f32 + 0.5) / target.width() as f32;
        for x in bounds.x0..bounds.x1 {
            if (0.0..=1.0).contains(&local.x) && (0.0..=1.0).contains(&local.y) {
                target.set_pixel(
                    x,
                    y,
                    sample_canvas_position(
                        source,
                        NormalizedPosition::new(source_x, source_y),
                        &projection.sampling_mode,
                        projection.edge_behavior,
                    ),
                );
            }
            local.x += affine.x_step[0];
            local.y += affine.x_step[1];
            source_x += source_x_step;
        }
        source_y += 1.0 / target.height() as f32;
    }
}

impl ProjectionAffine {
    fn of(window: &LayerPlacement) -> Self {
        let [x_per_x, x_per_y, x_at_zero, y_per_x, y_per_y, y_at_zero] = window.zone_to_frame;
        Self {
            origin: [
                (x_per_x + x_per_y).mul_add(0.5, x_at_zero),
                (y_per_x + y_per_y).mul_add(0.5, y_at_zero),
            ],
            x_step: [x_per_x, y_per_x],
            y_step: [x_per_y, y_per_y],
        }
    }

    #[expect(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "bounded scene raster coordinates are represented as normalized f32 values"
    )]
    fn local_position(self, x: u32, y: u32) -> NormalizedPosition {
        NormalizedPosition::new(
            (x as f32).mul_add(
                self.x_step[0],
                (y as f32).mul_add(self.y_step[0], self.origin[0]),
            ),
            (x as f32).mul_add(
                self.x_step[1],
                (y as f32).mul_add(self.y_step[1], self.origin[1]),
            ),
        )
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "zone projection rasterizes bounded normalized geometry into scene pixels"
)]
fn zone_projection_bounds(
    zone: &Output,
    target_width: u32,
    target_height: u32,
) -> Option<ProjectionBounds> {
    let span_x = zone.size.x * zone.scale;
    let span_y = zone.size.y * zone.scale;
    if span_x <= 0.0 || span_y <= 0.0 || target_width == 0 || target_height == 0 {
        return None;
    }

    let half_x = span_x * 0.5;
    let half_y = span_y * 0.5;
    let (sin_t, cos_t) = zone.rotation.sin_cos();
    let corners = [
        (-half_x, -half_y),
        (half_x, -half_y),
        (half_x, half_y),
        (-half_x, half_y),
    ];
    let (mut start_x, mut end_x) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut start_y, mut end_y) = (f32::INFINITY, f32::NEG_INFINITY);
    for (corner_x, corner_y) in corners {
        let rotated_x = corner_x.mul_add(cos_t, -corner_y * sin_t);
        let rotated_y = corner_x.mul_add(sin_t, corner_y * cos_t);
        let scene_x = zone.position.x + rotated_x;
        let scene_y = zone.position.y + rotated_y;
        start_x = start_x.min(scene_x);
        end_x = end_x.max(scene_x);
        start_y = start_y.min(scene_y);
        end_y = end_y.max(scene_y);
    }

    start_x = start_x.clamp(0.0, 1.0);
    start_y = start_y.clamp(0.0, 1.0);
    end_x = end_x.clamp(0.0, 1.0);
    end_y = end_y.clamp(0.0, 1.0);
    if end_x <= start_x || end_y <= start_y {
        return None;
    }

    let x0 = ((start_x * target_width as f32).floor() as u32).min(target_width);
    let x1 = ((end_x * target_width as f32).ceil() as u32).min(target_width);
    let y0 = ((start_y * target_height as f32).floor() as u32).min(target_height);
    let y1 = ((end_y * target_height as f32).ceil() as u32).min(target_height);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }

    Some(ProjectionBounds { x0, y0, x1, y1 })
}

#[cfg(test)]
pub(super) fn zone_local_position_for_scene_pixel(
    x: u32,
    y: u32,
    target_width: u32,
    target_height: u32,
    zone: &Output,
) -> Option<NormalizedPosition> {
    let window = LayerFrame::of_output(zone).and_then(|frame| {
        let target = (target_width, target_height);
        LayerPlacement::window(&frame, target, target)
    })?;
    let local = ProjectionAffine::of(&window).local_position(x, y);
    if !(0.0..=1.0).contains(&local.x) || !(0.0..=1.0).contains(&local.y) {
        return None;
    }

    Some(local)
}
