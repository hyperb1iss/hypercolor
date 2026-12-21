use hypercolor_color::PixelBlendMode;
use hypercolor_core::blend_math::{
    blend_opaque_normal_rgba_pixels_in_place, blend_rgba_pixels_in_place,
};
use hypercolor_core::spatial::{LayerPlacement, LayerPlacementKey};
use hypercolor_types::canvas::PublishedSurfaceStorageIdentity;
use hypercolor_types::canvas::{
    Canvas, PublishedSurface, RenderSurfacePool, SurfaceDescriptor, SurfaceResourceError,
};

use super::face_overlay::{blend_luma_reveal_rgba, blend_material_tint_rgba};
use super::transform::{process_layer_canvas, process_placed_layer_canvas};
use super::{
    ComposedFrameSet, CompositionLayer, CompositionMode, CompositionPlan, PreviewSurfaceRequest,
    publish_composed_frame, scaled_preview_surface_from_rgba,
};
use crate::performance::CompositorBackendKind;
use crate::render_thread::producer_queue::ProducerFrame;

#[derive(Debug, Default)]
pub(super) struct CpuSparkleFlinger {
    cached_composition: Option<CachedCpuComposition>,
    processed_layers: ProcessedLayers,
}

pub(crate) struct CpuCanvasPreparation {
    flinger: CpuSparkleFlinger,
    preview_surface_pool: RenderSurfacePool,
    composition_surface_pool: RenderSurfacePool,
}

impl CpuCanvasPreparation {
    pub(super) fn try_new(width: u32, height: u32) -> Result<Self, SurfaceResourceError> {
        let descriptor = SurfaceDescriptor::rgba8888(width, height);
        let preview_surface_pool = RenderSurfacePool::try_with_slot_count(descriptor, 2)?;
        let composition_surface_pool = RenderSurfacePool::try_with_slot_count(descriptor, 2)?;
        Ok(Self {
            flinger: CpuSparkleFlinger::new(),
            preview_surface_pool,
            composition_surface_pool,
        })
    }

    pub(super) fn apply(
        self,
        flinger: &mut CpuSparkleFlinger,
        preview_surface_pool: &mut RenderSurfacePool,
        composition_surface_pool: &mut RenderSurfacePool,
    ) {
        *flinger = self.flinger;
        *preview_surface_pool = self.preview_surface_pool;
        *composition_surface_pool = self.composition_surface_pool;
    }
}

#[derive(Debug, Clone)]
struct CachedCpuComposition {
    key: CachedCpuCompositionKey,
    surface: PublishedSurface,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedCpuCompositionKey {
    width: u32,
    height: u32,
    layers: Vec<CachedCpuCompositionLayer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CachedCpuCompositionLayer {
    storage: PublishedSurfaceStorageIdentity,
    mode: CompositionMode,
    opacity_bits: u32,
    opaque_hint: bool,
    transform: Option<CachedCpuCompositionTransform>,
    adjust: Option<CachedCpuCompositionAdjust>,
    placement: Option<LayerPlacementKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CachedCpuCompositionTransform {
    anchor_x_bits: u32,
    anchor_y_bits: u32,
    scale_x_bits: u32,
    scale_y_bits: u32,
    rotation_bits: u32,
    fit: hypercolor_types::viewport::FitMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CachedCpuCompositionAdjust {
    brightness: u32,
    saturation: u32,
    hue_shift: u32,
    tint: [u32; 4],
    tint_strength: u32,
    contrast: u32,
}

/// The most layers a CPU compositor keeps drawn at their target's size.
const PROCESSED_LAYER_CAPACITY: usize = 8;

/// Layers drawn through a transform, a placement, or an adjustment, kept
/// as they were drawn.
///
/// A still image, or a GIF between frame changes, hands the compositor the
/// same source on every frame. Drawing it onto its target is the costly
/// part of composing it, so a source whose pixels and drawing have not
/// changed is drawn once and blended from here after. A source changes
/// storage identity whenever its pixels change, so a new frame misses and
/// is drawn on the composition that first shows it. The least recently
/// used drawing goes first, so a source that changes every frame holds one
/// slot and not the rest.
#[derive(Debug, Default)]
struct ProcessedLayers {
    entries: Vec<ProcessedLayer>,
    uses: u64,
}

#[derive(Debug)]
struct ProcessedLayer {
    key: ProcessedLayerKey,
    canvas: Canvas,
    last_used: u64,
}

/// Everything a drawn layer's pixels follow from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProcessedLayerKey {
    source: PublishedSurfaceStorageIdentity,
    source_size: (u32, u32),
    target_size: (u32, u32),
    drawing: ProcessedDrawing,
    adjust: Option<CachedCpuCompositionAdjust>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessedDrawing {
    Transformed(Option<CachedCpuCompositionTransform>),
    Placed {
        placement: LayerPlacementKey,
        opaque_frame: bool,
    },
}

impl ProcessedLayerKey {
    /// The key of `layer` drawn onto a `target_size` canvas, when its
    /// source has a storage identity that names its pixels.
    fn of(
        layer: &CompositionLayer,
        target_size: (u32, u32),
        drawing: ProcessedDrawing,
    ) -> Option<Self> {
        Some(Self {
            source: cached_layer_storage(&layer.frame)?,
            source_size: (layer.frame.width(), layer.frame.height()),
            target_size,
            drawing,
            adjust: layer.adjust.map(cached_adjust),
        })
    }
}

impl ProcessedLayers {
    fn get(&mut self, key: Option<&ProcessedLayerKey>) -> Option<Canvas> {
        let key = key?;
        self.uses = self.uses.saturating_add(1);
        let entry = self.entries.iter_mut().find(|entry| entry.key == *key)?;
        entry.last_used = self.uses;
        Some(entry.canvas.clone())
    }

    fn insert(&mut self, key: Option<ProcessedLayerKey>, canvas: &Canvas) {
        let Some(key) = key else {
            return;
        };
        if self.entries.len() >= PROCESSED_LAYER_CAPACITY
            && let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(index, _)| index)
        {
            self.entries.swap_remove(oldest);
        }
        self.entries.push(ProcessedLayer {
            key,
            canvas: canvas.clone(),
            last_used: self.uses,
        });
    }
}

impl CpuSparkleFlinger {
    pub(super) fn new() -> Self {
        Self::default()
    }

    #[allow(
        dead_code,
        reason = "direct CPU compose is used by GPU comparison tests"
    )]
    pub(super) fn compose(
        &mut self,
        plan: CompositionPlan,
        requires_cpu_sampling_canvas: bool,
        preview_surface_request: Option<PreviewSurfaceRequest>,
    ) -> ComposedFrameSet {
        let mut preview_surface_pool =
            RenderSurfacePool::with_slot_count(SurfaceDescriptor::rgba8888(1, 1), 2);
        let mut composition_surface_pool =
            RenderSurfacePool::with_slot_count(SurfaceDescriptor::rgba8888(1, 1), 2);
        self.compose_with_surface_pools(
            plan,
            requires_cpu_sampling_canvas,
            preview_surface_request,
            &mut preview_surface_pool,
            &mut composition_surface_pool,
        )
    }

    #[allow(
        clippy::unused_self,
        reason = "the CPU compositor keeps an instance method to match the GPU flinger API"
    )]
    pub(super) fn compose_with_surface_pools(
        &mut self,
        plan: CompositionPlan,
        requires_cpu_sampling_canvas: bool,
        preview_surface_request: Option<PreviewSurfaceRequest>,
        preview_surface_pool: &mut RenderSurfacePool,
        composition_surface_pool: &mut RenderSurfacePool,
    ) -> ComposedFrameSet {
        let CompositionPlan {
            width,
            height,
            mut layers,
            cpu_replay_cacheable,
            preserves_scene_preview: _,
            cpu_only: _,
        } = plan;
        let requires_full_size_preview =
            preview_request_matches_plan(preview_surface_request, width, height);
        let requires_published_surface =
            preview_surface_request.is_some() && requires_full_size_preview;

        if layers.len() == 1
            && layers
                .first()
                .is_some_and(|layer| layer.can_bypass_for_size(width, height))
        {
            let layer = layers.pop().expect("single layer should still be present");
            let Some((canvas, surface)) = layer.frame.into_cpu_render_frame() else {
                return cpu_frame_without_surfaces();
            };
            let preview_surface = preview_surface_request.and_then(|request| {
                scaled_preview_surface_from_rgba(
                    canvas.as_rgba_bytes(),
                    canvas.width(),
                    canvas.height(),
                    request,
                    preview_surface_pool,
                )
            });
            let mut composed = publish_composed_frame(
                (canvas, surface),
                true,
                requires_cpu_sampling_canvas,
                requires_published_surface,
            );
            if !requires_full_size_preview {
                composed.preview_surface = preview_surface;
            }
            return composed;
        }

        let cached_key = cpu_replay_cacheable
            .then(|| cached_composition_key(width, height, &layers))
            .flatten();
        if let Some(cached_surface) = cached_key.as_ref().and_then(|key| {
            self.cached_composition
                .as_ref()
                .filter(|cached| cached.key == *key)
                .map(|cached| cached.surface.clone())
        }) {
            return cached_surface_frame(
                cached_surface,
                requires_cpu_sampling_canvas,
                preview_surface_request,
                width,
                height,
                preview_surface_pool,
            );
        }

        let (sampling_canvas, sampling_surface) =
            if can_reuse_first_replace_canvas(&layers, width, height) {
                let sampling_canvas = compose_layers_into_owned_canvas(
                    width,
                    height,
                    layers,
                    &mut self.processed_layers,
                );
                (sampling_canvas, None)
            } else {
                let sampling_surface = compose_layers_into_surface(
                    width,
                    height,
                    layers,
                    composition_surface_pool,
                    &mut self.processed_layers,
                );
                (
                    Canvas::from_published_surface(&sampling_surface),
                    Some(sampling_surface),
                )
            };
        let preview_surface = preview_surface_request.and_then(|request| {
            let (rgba, width, height) = sampling_surface.as_ref().map_or_else(
                || {
                    (
                        sampling_canvas.as_rgba_bytes(),
                        sampling_canvas.width(),
                        sampling_canvas.height(),
                    )
                },
                |surface| (surface.rgba_bytes(), surface.width(), surface.height()),
            );
            scaled_preview_surface_from_rgba(rgba, width, height, request, preview_surface_pool)
        });

        let mut composed = publish_composed_frame(
            (sampling_canvas, sampling_surface),
            false,
            requires_cpu_sampling_canvas,
            requires_published_surface || cached_key.is_some(),
        );
        if !requires_full_size_preview {
            composed.preview_surface = preview_surface;
        }
        if let Some(key) = cached_key
            && let Some(surface) = composed.sampling_surface.clone()
        {
            self.cached_composition = Some(CachedCpuComposition { key, surface });
        }
        composed
    }
}

fn cached_composition_key(
    width: u32,
    height: u32,
    layers: &[CompositionLayer],
) -> Option<CachedCpuCompositionKey> {
    let mut cached_layers = Vec::with_capacity(layers.len());
    for layer in layers {
        cached_layers.push(CachedCpuCompositionLayer {
            storage: cached_layer_storage(&layer.frame)?,
            mode: layer.mode,
            opacity_bits: layer.opacity.to_bits(),
            opaque_hint: layer.opaque_hint,
            transform: layer.transform.map(cached_transform),
            adjust: layer.adjust.map(cached_adjust),
            placement: layer.placement.as_ref().map(LayerPlacement::key),
        });
    }

    Some(CachedCpuCompositionKey {
        width,
        height,
        layers: cached_layers,
    })
}

fn cached_layer_storage(frame: &ProducerFrame) -> Option<PublishedSurfaceStorageIdentity> {
    match frame {
        ProducerFrame::Surface(surface) => Some(surface.storage_identity()),
        ProducerFrame::Canvas(canvas) if canvas.is_shared() => Some(canvas.storage_identity()),
        ProducerFrame::Canvas(_) | ProducerFrame::ScreenPublication(_) => None,
        #[cfg(feature = "servo-gpu-import")]
        ProducerFrame::Gpu(_) => None,
        #[cfg(feature = "wgpu")]
        ProducerFrame::GpuTexture(_) => None,
    }
}

fn cached_surface_frame(
    surface: PublishedSurface,
    requires_cpu_sampling_canvas: bool,
    preview_surface_request: Option<PreviewSurfaceRequest>,
    width: u32,
    height: u32,
    preview_surface_pool: &mut RenderSurfacePool,
) -> ComposedFrameSet {
    let requires_published_surface = preview_surface_request
        .is_some_and(|request| request.width == width && request.height == height);
    let preview_surface = preview_surface_request.and_then(|request| {
        scaled_preview_surface_from_rgba(
            surface.rgba_bytes(),
            width,
            height,
            request,
            preview_surface_pool,
        )
    });
    let mut composed = publish_composed_frame(
        (Canvas::from_published_surface(&surface), Some(surface)),
        false,
        requires_cpu_sampling_canvas,
        requires_published_surface,
    );
    if !requires_published_surface {
        composed.preview_surface = preview_surface;
    }
    composed
}

fn preview_request_matches_plan(
    request: Option<PreviewSurfaceRequest>,
    width: u32,
    height: u32,
) -> bool {
    request.is_some_and(|request| request.width == width && request.height == height)
}

fn can_reuse_first_replace_canvas(layers: &[CompositionLayer], width: u32, height: u32) -> bool {
    layers.first().is_some_and(|layer| {
        layer.can_bypass_for_size(width, height)
            && matches!(&layer.frame, ProducerFrame::Canvas(canvas) if !canvas.is_shared())
    })
}

fn compose_layers_into_owned_canvas(
    width: u32,
    height: u32,
    layers: Vec<CompositionLayer>,
    processed: &mut ProcessedLayers,
) -> Canvas {
    let mut layers = layers.into_iter();
    let (mut canvas, mut opaque) = if let Some(first_layer) = layers.next() {
        take_base_canvas(first_layer, width, height, processed)
    } else {
        (Canvas::new(width, height), true)
    };
    for layer in layers {
        opaque = compose_layer(&mut canvas, opaque, layer, processed);
    }
    canvas
}

fn cpu_frame_without_surfaces() -> ComposedFrameSet {
    ComposedFrameSet {
        sampling_canvas: None,
        sampling_surface: None,
        preview_surface: None,
        bypassed: false,
        backend: CompositorBackendKind::Cpu,
        gpu_readback_failed: false,
        compositor_acceleration_downgraded: false,
    }
}

fn take_base_canvas(
    layer: CompositionLayer,
    width: u32,
    height: u32,
    processed: &mut ProcessedLayers,
) -> (Canvas, bool) {
    if layer.can_bypass_for_size(width, height) {
        let Some((canvas, _)) = layer.frame.into_cpu_render_frame() else {
            return (Canvas::new(width, height), true);
        };
        return (canvas, layer.opaque_hint);
    }

    let mut canvas = Canvas::new(width, height);
    let opaque = compose_layer(&mut canvas, true, layer, processed);
    (canvas, opaque)
}

fn compose_layers_into_surface(
    width: u32,
    height: u32,
    layers: Vec<CompositionLayer>,
    composition_surface_pool: &mut RenderSurfacePool,
    processed: &mut ProcessedLayers,
) -> PublishedSurface {
    let descriptor = SurfaceDescriptor::rgba8888(width, height);
    if composition_surface_pool.descriptor() != descriptor {
        *composition_surface_pool = RenderSurfacePool::with_slot_count(descriptor, 2);
    }

    let Some(mut lease) = composition_surface_pool.dequeue() else {
        let mut canvas = Canvas::new(width, height);
        compose_layers_into_canvas(&mut canvas, layers, processed);
        return PublishedSurface::from_owned_canvas(canvas, 0, 0);
    };

    compose_layers_into_canvas(lease.canvas_mut(), layers, processed);
    lease.submit(0, 0)
}

fn compose_layers_into_canvas(
    target: &mut Canvas,
    layers: Vec<CompositionLayer>,
    processed: &mut ProcessedLayers,
) {
    target.clear();
    let mut opaque = true;
    for layer in layers {
        opaque = compose_layer(target, opaque, layer, processed);
    }
}

fn compose_layer(
    target: &mut Canvas,
    target_opaque: bool,
    layer: CompositionLayer,
    processed: &mut ProcessedLayers,
) -> bool {
    let layer_opaque_hint =
        layer.opaque_hint && !layer.needs_processing_for_size(target.width(), target.height());
    let transform = layer.transform;
    let adjust = layer.adjust;
    if let Some(placement) = layer.placement {
        return compose_placed_layer(target, target_opaque, layer, &placement, processed);
    }
    if transform.is_none()
        && adjust.is_none()
        && layer.frame.width() == target.width()
        && layer.frame.height() == target.height()
    {
        let Some(source_rgba) = layer.frame.cpu_rgba_bytes() else {
            return target_opaque;
        };
        return compose_rgba_layer(
            target,
            target_opaque,
            layer.mode,
            layer.opacity,
            layer_opaque_hint,
            source_rgba,
        );
    }
    let target_size = (target.width(), target.height());
    let key = ProcessedLayerKey::of(
        &layer,
        target_size,
        ProcessedDrawing::Transformed(transform.map(cached_transform)),
    );
    let source_canvas = if let Some(drawn) = processed.get(key.as_ref()) {
        drawn
    } else {
        let Some((source_canvas, _)) = layer.frame.into_cpu_render_frame() else {
            return target_opaque;
        };
        let drawn = process_layer_canvas(
            source_canvas,
            target_size.0,
            target_size.1,
            transform,
            adjust,
        );
        processed.insert(key, &drawn);
        drawn
    };

    compose_rgba_layer(
        target,
        target_opaque,
        layer.mode,
        layer.opacity,
        layer_opaque_hint,
        source_canvas.as_rgba_bytes(),
    )
}

/// Compose a placed layer: its source drawn through `placement`, and the
/// target left as it is wherever the placement draws nothing, for every
/// mode.
///
/// `Replace` writes the whole target otherwise, so it composes here as
/// alpha with the source treated as opaque wherever the placement draws:
/// that region is replaced, black where the placed source does not reach,
/// and the canvas around a clipped frame stays.
fn compose_placed_layer(
    target: &mut Canvas,
    target_opaque: bool,
    layer: CompositionLayer,
    placement: &LayerPlacement,
    processed: &mut ProcessedLayers,
) -> bool {
    let replaces_frame = layer.mode == CompositionMode::Replace;
    let target_size = (target.width(), target.height());
    let key = ProcessedLayerKey::of(
        &layer,
        target_size,
        ProcessedDrawing::Placed {
            placement: placement.key(),
            opaque_frame: replaces_frame,
        },
    );
    let source_canvas = if let Some(drawn) = processed.get(key.as_ref()) {
        drawn
    } else {
        let Some((source_canvas, _)) = layer.frame.into_cpu_render_frame() else {
            return target_opaque;
        };
        let drawn = process_placed_layer_canvas(
            &source_canvas,
            target_size.0,
            target_size.1,
            placement,
            replaces_frame,
            layer.adjust,
        );
        processed.insert(key, &drawn);
        drawn
    };
    let mode = if replaces_frame {
        CompositionMode::Alpha
    } else {
        layer.mode
    };
    compose_rgba_layer(
        target,
        target_opaque,
        mode,
        layer.opacity,
        false,
        source_canvas.as_rgba_bytes(),
    )
}

fn compose_rgba_layer(
    target: &mut Canvas,
    target_opaque: bool,
    mode: CompositionMode,
    opacity: f32,
    layer_opaque_hint: bool,
    source_rgba: &[u8],
) -> bool {
    let opacity = opacity.clamp(0.0, 1.0);
    if mode == CompositionMode::Replace && opacity >= 1.0 {
        target.as_rgba_bytes_mut().copy_from_slice(source_rgba);
        return layer_opaque_hint;
    }

    if opacity <= 0.0 {
        return target_opaque;
    }

    match mode {
        CompositionMode::Tint => {
            blend_material_tint_rgba(target.as_rgba_bytes_mut(), source_rgba, opacity);
            return target_opaque;
        }
        CompositionMode::LumaReveal => {
            blend_luma_reveal_rgba(target.as_rgba_bytes_mut(), source_rgba, opacity);
            return target_opaque;
        }
        _ => {}
    }

    let blend_mode = match mode {
        CompositionMode::Replace | CompositionMode::Alpha => PixelBlendMode::Normal,
        CompositionMode::Add => PixelBlendMode::Add,
        CompositionMode::Screen => PixelBlendMode::Screen,
        CompositionMode::Multiply => PixelBlendMode::Multiply,
        CompositionMode::Overlay => PixelBlendMode::Overlay,
        CompositionMode::SoftLight => PixelBlendMode::SoftLight,
        CompositionMode::ColorDodge => PixelBlendMode::ColorDodge,
        CompositionMode::Difference => PixelBlendMode::Difference,
        CompositionMode::Tint | CompositionMode::LumaReveal => PixelBlendMode::Normal,
    };
    let result_opaque = target_opaque && layer_opaque_hint;
    if blend_mode == PixelBlendMode::Normal && result_opaque {
        blend_opaque_normal_rgba_pixels_in_place(target.as_rgba_bytes_mut(), source_rgba, opacity);
        return true;
    }
    blend_rgba_pixels_in_place(target.as_rgba_bytes_mut(), source_rgba, blend_mode, opacity);
    result_opaque
}

fn cached_transform(transform: super::CompositionTransform) -> CachedCpuCompositionTransform {
    CachedCpuCompositionTransform {
        anchor_x_bits: transform.anchor.x.to_bits(),
        anchor_y_bits: transform.anchor.y.to_bits(),
        scale_x_bits: transform.scale[0].to_bits(),
        scale_y_bits: transform.scale[1].to_bits(),
        rotation_bits: transform.rotation.to_bits(),
        fit: transform.fit,
    }
}

fn cached_adjust(adjust: super::CompositionAdjust) -> CachedCpuCompositionAdjust {
    CachedCpuCompositionAdjust {
        brightness: adjust.brightness.to_bits(),
        saturation: adjust.saturation.to_bits(),
        hue_shift: adjust.hue_shift.to_bits(),
        tint: adjust.tint.map(f32::to_bits),
        tint_strength: adjust.tint_strength.to_bits(),
        contrast: adjust.contrast.to_bits(),
    }
}
