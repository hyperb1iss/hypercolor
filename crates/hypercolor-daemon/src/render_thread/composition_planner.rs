use std::sync::Arc;

use hypercolor_core::scene::TransitionScope;
use hypercolor_core::spatial::{LayerFrame, LayerPlacement, is_led_sampled_zone};
use hypercolor_types::scene::{SceneId, Zone, ZoneId};

use super::producer_queue::ProducerFrame;
use super::render_zones::zone_is_active;
use super::scene_snapshot::SceneRuntimeSnapshot;
use super::sparkleflinger::{CompositionLayer, CompositionMode, CompositionPlan};

#[derive(Debug, Clone)]
pub(crate) struct PlannedSceneLayer {
    frame: ProducerFrame,
    mode: CompositionMode,
    opacity: f32,
    opaque_hint: bool,
    /// The part of the canvas the layer is drawn in, or all of it.
    window: Option<LayerPlacement>,
}

impl PlannedSceneLayer {
    pub(crate) fn replace(frame: ProducerFrame, opaque_hint: bool) -> Self {
        Self {
            frame,
            mode: CompositionMode::Replace,
            opacity: 1.0,
            opaque_hint,
            window: None,
        }
    }

    pub(crate) fn alpha(frame: ProducerFrame, opacity: f32, opaque_hint: bool) -> Self {
        Self {
            frame,
            mode: CompositionMode::Alpha,
            opacity,
            opaque_hint,
            window: None,
        }
    }

    fn in_window(self, window: LayerPlacement) -> Self {
        Self {
            window: Some(window),
            ..self
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CompiledCompositionMetadata {
    pub logical_layer_count: u32,
    pub render_zone_count: u32,
    pub scene_active: bool,
    pub transition_active: bool,
}

pub(crate) struct CompiledCompositionPlan {
    pub plan: CompositionPlan,
    pub metadata: CompiledCompositionMetadata,
}

pub(crate) struct TransitionHandoff {
    pub(crate) frame: Option<ProducerFrame>,
    pub(crate) opaque: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SceneTransitionKey {
    epoch: u64,
    from_scene: SceneId,
    to_scene: SceneId,
}

#[derive(Debug, Default)]
pub(crate) struct CompositionPlanner {
    active_transition: Option<SceneTransitionKey>,
    transition_base_frame: Option<ProducerFrame>,
    transition_base_opaque: bool,
    /// The zones with a picture in the base frame.
    transition_base_zones: Vec<ZoneId>,
    last_stable_frame: Option<ProducerFrame>,
    last_stable_opaque: bool,
    last_composed_frame: Option<ProducerFrame>,
    last_composed_opaque: bool,
    /// The zones of the last frame compiled here.
    last_zones: Option<Arc<[Zone]>>,
    /// What the last transition frame compiled here was moving.
    last_scope: TransitionScope,
}

impl CompositionPlanner {
    pub const fn new() -> Self {
        Self {
            active_transition: None,
            transition_base_frame: None,
            transition_base_opaque: false,
            transition_base_zones: Vec::new(),
            last_stable_frame: None,
            last_stable_opaque: false,
            last_composed_frame: None,
            last_composed_opaque: false,
            last_zones: None,
            last_scope: TransitionScope::WholeRig,
        }
    }

    pub(crate) fn take_interruption_handoff(
        &mut self,
        scene_runtime: &SceneRuntimeSnapshot,
    ) -> Option<TransitionHandoff> {
        let interrupts_active = self.active_transition.is_some()
            && transition_key(scene_runtime).is_some_and(|key| Some(key) != self.active_transition);
        if !interrupts_active {
            return None;
        }

        let frame = self.last_composed_frame.take();
        let opaque = self.last_composed_opaque;
        self.active_transition = None;
        self.transition_base_frame = None;
        self.transition_base_opaque = false;
        self.last_stable_frame = None;
        self.last_stable_opaque = false;
        self.last_composed_opaque = false;
        Some(TransitionHandoff { frame, opaque })
    }

    /// Forget the frame a transition would start from, when the last frame
    /// was no picture of its scene. A transition then fades from its own
    /// first frame. A transition in progress keeps its base.
    pub(crate) fn forget_stable_frame(&mut self) {
        if self.active_transition.is_none() {
            self.last_stable_frame = None;
            self.last_stable_opaque = false;
        }
    }

    pub(crate) fn observe_composed_frame(
        &mut self,
        scene_runtime: &SceneRuntimeSnapshot,
        frame: Option<ProducerFrame>,
    ) {
        if transition_key(scene_runtime).is_some() {
            self.last_composed_frame = frame;
        } else {
            self.last_composed_frame = None;
            self.last_composed_opaque = false;
        }
    }

    pub(crate) fn compile(
        width: u32,
        height: u32,
        scene_runtime: &SceneRuntimeSnapshot,
        layers: Vec<PlannedSceneLayer>,
    ) -> CompiledCompositionPlan {
        let metadata = composition_metadata(scene_runtime, layers.len());
        let composition_layers = layers
            .into_iter()
            .map(|layer| {
                let composed = CompositionLayer::from_parts(
                    layer.frame,
                    layer.mode,
                    layer.opacity,
                    layer.opaque_hint,
                );
                match layer.window {
                    Some(window) => composed.with_placement(window),
                    None => composed,
                }
            })
            .collect::<Vec<_>>();
        let plan = if composition_layers.len() == 1 {
            let layer = composition_layers
                .into_iter()
                .next()
                .expect("single layer should exist");
            CompositionPlan::single(width, height, layer)
        } else {
            CompositionPlan::with_layers(width, height, composition_layers)
        };

        CompiledCompositionPlan { plan, metadata }
    }

    pub(crate) fn compile_primary_frame(
        &mut self,
        width: u32,
        height: u32,
        scene_runtime: &SceneRuntimeSnapshot,
        current_frame: ProducerFrame,
        current_frame_opaque: bool,
        interrupted_frame: Option<(ProducerFrame, bool)>,
    ) -> CompiledCompositionPlan {
        if transition_key(scene_runtime).is_none() {
            self.active_transition = None;
            self.transition_base_frame = None;
            self.transition_base_opaque = false;
            self.last_composed_frame = None;
            self.last_composed_opaque = false;
            self.last_stable_frame = Some(current_frame.clone());
            self.last_stable_opaque = current_frame_opaque;
            self.last_zones = Some(Arc::clone(&scene_runtime.resolved_zones));
            return CompiledCompositionPlan {
                plan: CompositionPlan::single(
                    width,
                    height,
                    CompositionLayer::from_parts(
                        current_frame,
                        CompositionMode::Replace,
                        1.0,
                        current_frame_opaque,
                    ),
                ),
                metadata: composition_metadata(scene_runtime, 1),
            };
        }

        let layers = self.transition_layers(
            scene_runtime,
            &current_frame,
            current_frame_opaque,
            interrupted_frame,
        );
        self.last_zones = Some(Arc::clone(&scene_runtime.resolved_zones));
        if let Some(transition) = &scene_runtime.active_transition {
            self.last_scope.clone_from(&transition.scope);
        }
        Self::compile(width, height, scene_runtime, layers)
    }

    fn transition_layers(
        &mut self,
        scene_runtime: &SceneRuntimeSnapshot,
        current_frame: &ProducerFrame,
        current_frame_opaque: bool,
        interrupted_frame: Option<(ProducerFrame, bool)>,
    ) -> Vec<PlannedSceneLayer> {
        let transition = scene_runtime.active_transition.as_ref();
        let transition_key = transition_key(scene_runtime);

        if let Some(key) = transition_key {
            if self.active_transition != Some(key) {
                self.active_transition = Some(key);
                self.begin_base_zones(scene_runtime, interrupted_frame.is_some());
                let (interrupted_frame, interrupted_opaque) = interrupted_frame.unzip();
                self.transition_base_opaque = interrupted_opaque.unwrap_or_else(|| {
                    if self.last_stable_frame.is_some() {
                        self.last_stable_opaque
                    } else {
                        current_frame_opaque
                    }
                });
                self.transition_base_frame = interrupted_frame
                    .or_else(|| self.last_stable_frame.clone())
                    .or_else(|| Some(current_frame.clone()));
            }

            let opacity =
                transition.map_or(1.0, |transition| transition.eased_progress.clamp(0.0, 1.0));
            if let Some(windows) = self.partial_windows(scene_runtime) {
                self.last_composed_opaque = current_frame_opaque;
                return self.partial_transition_layers(
                    &windows,
                    current_frame,
                    current_frame_opaque,
                    opacity,
                );
            }
            self.last_composed_opaque =
                self.transition_base_opaque || opacity >= 1.0 && current_frame_opaque;
            let mut layers = Vec::with_capacity(2);
            if let Some(base_frame) = self.transition_base_frame.clone() {
                layers.push(PlannedSceneLayer::replace(
                    base_frame,
                    self.transition_base_opaque,
                ));
            }
            if opacity < 1.0 {
                layers.push(PlannedSceneLayer::alpha(
                    current_frame.clone(),
                    opacity,
                    current_frame_opaque,
                ));
            } else {
                layers.push(PlannedSceneLayer::replace(
                    current_frame.clone(),
                    current_frame_opaque,
                ));
            }
            layers
        } else {
            self.active_transition = None;
            self.transition_base_frame = None;
            self.transition_base_opaque = false;
            vec![PlannedSceneLayer::replace(
                current_frame.clone(),
                current_frame_opaque,
            )]
        }
    }

    /// Note whose pictures the base of a transition holds. One taken from an
    /// interrupted transition also holds what that one was fading out, and
    /// nothing of a zone that had gone dark outside it.
    fn begin_base_zones(&mut self, scene_runtime: &SceneRuntimeSnapshot, interrupted: bool) {
        self.transition_base_zones
            .retain(|zone| interrupted && self.last_scope.includes(*zone));
        let zones = self
            .last_zones
            .as_ref()
            .filter(|_| interrupted || self.last_stable_frame.is_some())
            .unwrap_or(&scene_runtime.resolved_zones);
        for zone in zones.iter().filter(|zone| draws(zone)) {
            if !self.transition_base_zones.contains(&zone.id) {
                self.transition_base_zones.push(zone.id);
            }
        }
    }

    /// The boxes of the canvas, in the order they are drawn, and whether each
    /// fades, for a transition that leaves another part of the picture alone.
    /// Where boxes overlap, the last one listed decides. `None` when the
    /// transition moves every zone in either picture, and the whole canvas
    /// fades.
    ///
    /// A pixel fades when the old picture shows a zone that takes part, or
    /// nothing under one that does now. Old pixels of a zone that goes on
    /// without the transition are never shown.
    fn partial_windows(&self, scene_runtime: &SceneRuntimeSnapshot) -> Option<Vec<PartialWindow>> {
        let scope = &scene_runtime.active_transition.as_ref()?.scope;
        let drew = |zone: &Zone| self.transition_base_zones.contains(&zone.id);
        let zones = || {
            let zones = scene_runtime.resolved_zones.iter();
            zones.filter(|zone| zone.display_target.is_none() && (draws(zone) || drew(zone)))
        };
        if zones().all(|zone| scope.includes(zone.id)) {
            return None;
        }
        let appearing = zones().filter(|zone| scope.includes(zone.id) && !drew(zone));
        let standing = [true, false].into_iter().flat_map(|led_sampled| {
            zones()
                .filter(|zone| !scope.includes(zone.id) || drew(zone))
                .flat_map(|zone| zone.layout.zones.iter().map(move |output| (zone, output)))
                .filter(move |(_, output)| is_led_sampled_zone(output) == led_sampled)
        });
        Some(
            appearing
                .flat_map(|zone| zone.layout.zones.iter().map(move |output| (zone, output)))
                .chain(standing)
                .filter_map(|(zone, output)| {
                    Some(PartialWindow {
                        shown: LayerFrame::of_output(output)?,
                        fades: scope.includes(zone.id),
                    })
                })
                .collect(),
        )
    }

    /// The live picture, with the old one fading out over it in the windows
    /// that fade. A window that overlaps one that already fades shows the
    /// live picture again first, so no pixel is faded twice.
    fn partial_transition_layers(
        &self,
        windows: &[PartialWindow],
        current_frame: &ProducerFrame,
        current_frame_opaque: bool,
        opacity: f32,
    ) -> Vec<PlannedSceneLayer> {
        let live = || PlannedSceneLayer::replace(current_frame.clone(), current_frame_opaque);
        let mut layers = vec![live()];
        let Some(base) = self
            .transition_base_frame
            .as_ref()
            .filter(|_| opacity < 1.0)
        else {
            return layers;
        };
        let size = |frame: &ProducerFrame| (frame.width(), frame.height());
        for (index, window) in windows.iter().enumerate() {
            let placed =
                |frame| LayerPlacement::window(&window.shown, size(frame), size(current_frame));
            let covers_a_fade = windows[..index]
                .iter()
                .any(|under| under.fades && boxes_meet(&under.shown, &window.shown));
            if covers_a_fade && let Some(placement) = placed(current_frame) {
                layers.push(live().in_window(placement));
            }
            if window.fades
                && let Some(placement) = placed(base)
            {
                let fading = PlannedSceneLayer::alpha(
                    base.clone(),
                    1.0 - opacity,
                    self.transition_base_opaque,
                );
                layers.push(fading.in_window(placement));
            }
        }
        layers
    }
}

/// One output's box on the canvas during a partial transition.
struct PartialWindow {
    shown: LayerFrame,
    /// Whether the old picture fades out in it. The live one shows alone
    /// otherwise.
    fades: bool,
}

/// Whether a zone has a picture on the scene canvas.
fn draws(zone: &Zone) -> bool {
    zone.display_target.is_none() && zone_is_active(zone)
}

/// Whether the upright boxes around two placed ones touch.
fn boxes_meet(a: &LayerFrame, b: &LayerFrame) -> bool {
    let reach = |shown: &LayerFrame| {
        let (sin, cos) = shown.rotation.sin_cos();
        let (x, y) = (shown.extent.x * 0.5, shown.extent.y * 0.5);
        (
            (x * cos).abs() + (y * sin).abs(),
            (x * sin).abs() + (y * cos).abs(),
        )
    };
    let ((a_x, a_y), (b_x, b_y)) = (reach(a), reach(b));
    (a.center.x - b.center.x).abs() <= a_x + b_x && (a.center.y - b.center.y).abs() <= a_y + b_y
}

fn composition_metadata(
    scene_runtime: &SceneRuntimeSnapshot,
    logical_layer_count: usize,
) -> CompiledCompositionMetadata {
    let logical_layer_count = u32::try_from(logical_layer_count).unwrap_or(u32::MAX);
    let transition_active = scene_runtime
        .active_transition
        .as_ref()
        .is_some_and(|transition| {
            transition.progress < 1.0
                || transition.eased_progress < 1.0
                || transition.from_scene.is_some()
                || transition.to_scene.is_some()
        });

    CompiledCompositionMetadata {
        logical_layer_count,
        render_zone_count: scene_runtime.active_render_zone_count(),
        scene_active: scene_runtime.active_scene_id.is_some(),
        transition_active,
    }
}

fn transition_key(scene_runtime: &SceneRuntimeSnapshot) -> Option<SceneTransitionKey> {
    let transition = scene_runtime.active_transition.as_ref()?;
    Some(SceneTransitionKey {
        epoch: transition.epoch,
        from_scene: transition.from_scene?,
        to_scene: transition.to_scene?,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use hypercolor_core::scene::TransitionScope;
    use hypercolor_types::canvas::{Canvas, Rgba};
    #[cfg(feature = "wgpu")]
    use hypercolor_types::config::RenderAccelerationMode;
    use hypercolor_types::effect::EffectId;
    use hypercolor_types::layer::{SceneLayer, SceneLayerId};
    use hypercolor_types::scene::{UnassignedBehavior, Zone, ZoneId, ZoneRole};
    use hypercolor_types::spatial::{
        EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
        StripDirection,
    };
    use uuid::Uuid;

    use super::{CompositionPlanner, PlannedSceneLayer};
    use crate::render_thread::producer_queue::ProducerFrame;
    use crate::render_thread::scene_snapshot::{SceneRuntimeSnapshot, SceneTransitionSnapshot};
    use crate::render_thread::sparkleflinger::SparkleFlinger;
    #[cfg(feature = "wgpu")]
    use crate::render_thread::sparkleflinger::{CompositionLayer, CompositionPlan};

    fn solid_canvas(color: Rgba) -> Canvas {
        let mut canvas = Canvas::new(2, 2);
        canvas.fill(color);
        canvas
    }

    fn sample_zone() -> Zone {
        let effect_id = EffectId::from(Uuid::now_v7());
        Zone {
            audio: hypercolor_types::scene::ZoneAudio::Rig,
            id: ZoneId::new(),
            name: "Desk".into(),
            description: None,
            layers: vec![SceneLayer::from_effect(
                SceneLayerId::new(),
                effect_id,
                HashMap::new(),
                HashMap::new(),
                None,
            )],
            layout: SpatialLayout {
                id: "desk".into(),
                name: "Desk".into(),
                description: None,
                canvas_width: 2,
                canvas_height: 2,
                zones: vec![Output {
                    id: "desk:main".into(),
                    name: "Desk".into(),
                    device_id: "mock:device".into(),
                    zone_name: None,
                    position: NormalizedPosition::new(0.5, 0.5),
                    size: NormalizedPosition::new(1.0, 1.0),
                    rotation: 0.0,
                    scale: 1.0,
                    display_order: 0,
                    orientation: None,
                    topology: LedTopology::Strip {
                        count: 1,
                        direction: StripDirection::LeftToRight,
                    },
                    led_positions: Vec::new(),
                    led_mapping: None,
                    sampling_mode: Some(SamplingMode::Bilinear),
                    edge_behavior: Some(EdgeBehavior::Clamp),
                    shape: None,
                    shape_preset: None,
                    attachment: None,
                    brightness: None,
                }],
                default_sampling_mode: SamplingMode::Bilinear,
                default_edge_behavior: EdgeBehavior::Clamp,
                version: 1,
            },
            brightness: 1.0,
            enabled: true,
            color: None,
            display_target: None,
            role: ZoneRole::Custom,
            controls_version: 0,
            layers_version: 0,
        }
    }

    #[test]
    fn planner_marks_scene_transition_metadata() {
        let compiled = CompositionPlanner::compile(
            2,
            2,
            &SceneRuntimeSnapshot {
                active_scene_id: Some(hypercolor_types::scene::SceneId::new()),
                active_scene_name: None,
                active_transition: Some(SceneTransitionSnapshot {
                    epoch: 1,
                    from_scene: Some(hypercolor_types::scene::SceneId::new()),
                    to_scene: Some(hypercolor_types::scene::SceneId::new()),
                    progress: 0.25,
                    eased_progress: 0.5,
                    awaits_content: true,
                    color_interpolation: hypercolor_types::scene::ColorInterpolation::Srgb,
                    scope: hypercolor_core::scene::TransitionScope::WholeRig,
                }),
                arrived_transition: None,
                resolved_zones: vec![sample_zone()].into(),
                resolved_zones_revision: 1,
                zone_layout_preview_generation: 0,
                active_render_zone_count: 1,
                active_display_zone_target_fps: std::collections::HashMap::new(),
                active_display_zone_output_routes: std::collections::HashMap::new(),
                active_display_zone_descriptors: std::collections::HashMap::new(),
                unassigned_behavior: UnassignedBehavior::default(),
                device_registry_generation: 0,
            },
            vec![PlannedSceneLayer::replace(
                ProducerFrame::Canvas(solid_canvas(Rgba::new(12, 34, 56, 255))),
                true,
            )],
        );

        assert_eq!(compiled.metadata.logical_layer_count, 1);
        assert_eq!(compiled.metadata.render_zone_count, 1);
        assert!(compiled.metadata.scene_active);
        assert!(compiled.metadata.transition_active);
    }

    #[test]
    fn planner_compiles_multi_layer_plan_for_sparkleflinger() {
        let compiled = CompositionPlanner::compile(
            2,
            2,
            &SceneRuntimeSnapshot::default(),
            vec![
                PlannedSceneLayer::replace(
                    ProducerFrame::Canvas(solid_canvas(Rgba::new(255, 0, 0, 255))),
                    true,
                ),
                PlannedSceneLayer::alpha(
                    ProducerFrame::Canvas(solid_canvas(Rgba::new(0, 0, 255, 255))),
                    0.5,
                    true,
                ),
            ],
        );
        let mut sparkleflinger = SparkleFlinger::cpu();
        let composed = sparkleflinger.compose(compiled.plan);

        assert_eq!(compiled.metadata.logical_layer_count, 2);
        assert_eq!(compiled.metadata.render_zone_count, 0);
        assert!(!composed.bypassed);
        let canvas = composed
            .sampling_canvas
            .as_ref()
            .expect("planner test expects a materialized canvas");
        assert_eq!(canvas.width(), 2);
        assert_eq!(canvas.height(), 2);
    }

    #[test]
    fn planner_crossfades_from_last_stable_frame_during_scene_transition() {
        let mut planner = CompositionPlanner::new();
        let stable = ProducerFrame::Canvas(solid_canvas(Rgba::new(255, 0, 0, 255)));
        let entering = ProducerFrame::Canvas(solid_canvas(Rgba::new(0, 0, 255, 255)));
        let stable_runtime = SceneRuntimeSnapshot::default();
        let _ = planner.compile_primary_frame(2, 2, &stable_runtime, stable, true, None);

        let transition_runtime = SceneRuntimeSnapshot {
            active_scene_id: Some(hypercolor_types::scene::SceneId::new()),
            active_scene_name: None,
            active_transition: Some(SceneTransitionSnapshot {
                epoch: 1,
                from_scene: Some(hypercolor_types::scene::SceneId::new()),
                to_scene: Some(hypercolor_types::scene::SceneId::new()),
                progress: 0.5,
                eased_progress: 0.5,
                awaits_content: true,
                color_interpolation: hypercolor_types::scene::ColorInterpolation::Srgb,
                scope: hypercolor_core::scene::TransitionScope::WholeRig,
            }),
            arrived_transition: None,
            resolved_zones: Vec::new().into(),
            resolved_zones_revision: 0,
            zone_layout_preview_generation: 0,
            active_render_zone_count: 0,
            active_display_zone_target_fps: std::collections::HashMap::new(),
            active_display_zone_output_routes: std::collections::HashMap::new(),
            active_display_zone_descriptors: std::collections::HashMap::new(),
            unassigned_behavior: UnassignedBehavior::default(),
            device_registry_generation: 0,
        };
        let compiled =
            planner.compile_primary_frame(2, 2, &transition_runtime, entering, true, None);
        let mut sparkleflinger = SparkleFlinger::cpu();
        let composed = sparkleflinger.compose(compiled.plan);

        assert_eq!(compiled.metadata.logical_layer_count, 2);
        assert_eq!(compiled.metadata.render_zone_count, 0);
        assert!(!composed.bypassed);
        let pixel = &composed
            .sampling_canvas
            .as_ref()
            .expect("planner transition test expects a materialized canvas")
            .as_rgba_bytes()[0..4];
        assert_ne!(pixel, [255, 0, 0, 255].as_slice());
        assert_ne!(pixel, [0, 0, 255, 255].as_slice());
    }

    /// A canvas of eight pixels in one row and the color of each.
    fn row(color: Rgba) -> ProducerFrame {
        let mut canvas = Canvas::new(8, 1);
        canvas.fill(color);
        ProducerFrame::Canvas(canvas)
    }

    /// A zone whose outputs cover `spans` of that row, lit or dark.
    fn row_zone(lit: bool, spans: &[(u8, u8)]) -> Zone {
        let mut zone = sample_zone();
        let output = zone.layout.zones.remove(0);
        zone.layout.zones = spans
            .iter()
            .enumerate()
            .map(|(index, (start, end))| {
                let (start, end) = (f32::from(*start) / 8.0, f32::from(*end) / 8.0);
                let mut output = output.clone();
                output.id = format!("{}:{index}", zone.id);
                output.position = NormalizedPosition::new(f32::midpoint(start, end), 0.5);
                output.size = NormalizedPosition::new(end - start, 1.0);
                output
            })
            .collect();
        if !lit {
            zone.layers.clear();
        }
        zone
    }

    /// A planner whose pictures are rows of one color.
    struct Rows {
        planner: CompositionPlanner,
        sparkleflinger: SparkleFlinger,
    }

    impl Rows {
        fn new() -> Self {
            Self {
                planner: CompositionPlanner::new(),
                sparkleflinger: SparkleFlinger::cpu(),
            }
        }

        /// The row shown when `zones` draw `color`, in the transition with
        /// this epoch, progress, and moving zone if there is one.
        fn show(
            &mut self,
            color: [u8; 3],
            zones: &[&Zone],
            transition: Option<(u64, f32, &Zone)>,
        ) -> Vec<[u8; 3]> {
            let zones = zones.iter().copied().cloned().collect::<Vec<_>>();
            let runtime = SceneRuntimeSnapshot {
                resolved_zones: zones.into(),
                active_transition: transition.map(|(epoch, progress, moving)| {
                    SceneTransitionSnapshot {
                        epoch,
                        from_scene: Some(hypercolor_types::scene::SceneId::DEFAULT),
                        to_scene: Some(hypercolor_types::scene::SceneId::DEFAULT),
                        progress,
                        eased_progress: progress,
                        scope: TransitionScope::zones([moving.id], false),
                        ..SceneTransitionSnapshot::default()
                    }
                }),
                ..SceneRuntimeSnapshot::default()
            };
            let interrupted = self
                .planner
                .take_interruption_handoff(&runtime)
                .and_then(|handoff| Some((handoff.frame?, handoff.opaque)));
            let live = row(Rgba::new(color[0], color[1], color[2], 255));
            let compiled =
                self.planner
                    .compile_primary_frame(8, 1, &runtime, live, true, interrupted);
            let composed = self.sparkleflinger.compose(compiled.plan);
            let canvas = composed.sampling_canvas.expect("a CPU canvas");
            let shown = canvas
                .as_rgba_bytes()
                .chunks(4)
                .map(|pixel| [pixel[0], pixel[1], pixel[2]])
                .collect();
            self.planner
                .observe_composed_frame(&runtime, Some(ProducerFrame::Canvas(canvas)));
            shown
        }
    }

    /// A partial transition halfway, from a blue picture to a green one, over
    /// zones as they were and as they are. `M` is a pixel halfway between the
    /// two, `g` one of the live picture, `?` any other mix.
    fn halfway(before: &[&Zone], now: &[&Zone], moving: &Zone) -> String {
        let mut rows = Rows::new();
        rows.show([0, 0, 255], before, None);
        rows.show([0, 255, 0], now, Some((1, 0.5, moving)))
            .into_iter()
            .map(|pixel| match pixel {
                [0, 255, 0] => 'g',
                // Half of each color's light.
                [0, green @ 180..=195, blue @ 180..=195] if green.abs_diff(blue) < 4 => 'M',
                _ => '?',
            })
            .collect()
    }

    /// Where boxes overlap, the canvas shows the zone drawn last, and only
    /// what that zone shows decides whether the pixel fades.
    #[test]
    fn a_partial_canvas_fade_follows_the_zone_on_top() {
        let theater = row_zone(true, &[(0, 4)]);
        let desk = row_zone(true, &[(2, 6)]);
        let zones = [&theater, &desk];
        assert_eq!(halfway(&zones, &zones, &theater), "MMgggggg", "desk on top");
        assert_eq!(halfway(&zones, &zones, &desk), "ggMMMMgg", "desk on top");
    }

    #[test]
    fn a_partial_canvas_fade_blends_overlapping_outputs_once() {
        let shared = row_zone(true, &[(0, 4), (2, 6)]);
        let shelf = row_zone(true, &[(7, 8)]);
        let zones = [&shared, &shelf];
        assert_eq!(halfway(&zones, &zones, &shared), "MMMMMMgg");
    }

    /// Old pixels of a zone that goes on are never shown, where a zone that
    /// was dark lights up over it or one that was lit goes dark.
    #[test]
    fn a_partial_canvas_fade_shows_no_old_pixels_of_a_zone_left_out() {
        // Under the theater's first output was the desk, which is still
        // moving. Under the second was nothing.
        let theater = row_zone(true, &[(2, 4), (6, 8)]);
        let mut dark = theater.clone();
        dark.layers.clear();
        let desk = row_zone(true, &[(0, 4)]);
        assert_eq!(
            halfway(&[&desk, &dark], &[&desk, &theater], &theater),
            "ggggggMM",
            "a zone that was dark"
        );
        assert_eq!(
            halfway(&[&desk, &theater], &[&desk, &dark], &theater),
            "ggMMggMM",
            "a zone that goes dark"
        );
    }

    /// The desk goes dark while the theater under it fades. From then on its
    /// box shows the theater, and an interruption fades the theater there as
    /// it does beside it.
    #[test]
    fn a_zone_dark_before_an_interruption_is_no_window_of_the_next_fade() {
        let theater = row_zone(true, &[(0, 4)]);
        let desk = row_zone(true, &[(2, 4)]);
        let shelf = row_zone(true, &[(6, 8)]);
        let mut dark = desk.clone();
        dark.enabled = false;
        let mut rows = Rows::new();
        rows.show([255, 0, 0], &[&theater, &desk, &shelf], None);
        let lit = [&theater, &desk, &shelf];
        rows.show([0, 0, 255], &lit, Some((1, 0.5, &theater)));
        let now = [&theater, &dark, &shelf];
        let last = rows.show([0, 0, 255], &now, Some((1, 0.5, &theater)));
        let next = rows.show([0, 255, 0], &now, Some((2, 0.0, &theater)));
        assert_eq!(
            next[..4],
            last[..4],
            "the theater starts from what it showed"
        );
        assert_eq!(next[6..], [[0, 255, 0]; 2], "the shelf is live");
    }

    #[test]
    fn interruptions_note_each_zone_of_the_base_once() {
        let theater = row_zone(true, &[(0, 4)]);
        let desk = row_zone(true, &[(4, 8)]);
        let zones = [&theater, &desk];
        let mut rows = Rows::new();
        rows.show([255, 0, 0], &zones, None);
        for epoch in 1..6 {
            let moving = zones[usize::from(epoch % 2 == 0)];
            rows.show([0, 0, 255], &zones, Some((epoch, 0.5, moving)));
            let noted = &rows.planner.transition_base_zones;
            assert!(
                noted.len() == 2 && zones.iter().all(|zone| noted.contains(&zone.id)),
                "transition {epoch}: {noted:?}"
            );
        }
    }

    #[test]
    fn interrupted_transition_starts_from_latest_composed_frame() {
        let mut planner = CompositionPlanner::new();
        let stable = ProducerFrame::Canvas(solid_canvas(Rgba::new(255, 0, 0, 255)));
        let entering = ProducerFrame::Canvas(solid_canvas(Rgba::new(0, 0, 255, 255)));
        let stable_runtime = SceneRuntimeSnapshot::default();
        let _ = planner.compile_primary_frame(2, 2, &stable_runtime, stable, true, None);

        let from_scene = hypercolor_types::scene::SceneId::new();
        let to_scene = hypercolor_types::scene::SceneId::new();
        let transition_runtime = SceneRuntimeSnapshot {
            active_scene_id: Some(to_scene),
            active_transition: Some(SceneTransitionSnapshot {
                epoch: 1,
                from_scene: Some(from_scene),
                to_scene: Some(to_scene),
                progress: 0.5,
                eased_progress: 0.5,
                awaits_content: true,
                color_interpolation: hypercolor_types::scene::ColorInterpolation::Srgb,
                scope: hypercolor_core::scene::TransitionScope::WholeRig,
            }),
            ..SceneRuntimeSnapshot::default()
        };
        let compiled =
            planner.compile_primary_frame(2, 2, &transition_runtime, entering, true, None);
        let mut sparkleflinger = SparkleFlinger::cpu();
        let composed = sparkleflinger.compose(compiled.plan);
        let blended = composed
            .sampling_canvas
            .as_ref()
            .expect("transition should produce a canvas")
            .clone();
        let blended_pixel = blended.as_rgba_bytes()[0..4].to_vec();
        planner.observe_composed_frame(&transition_runtime, Some(ProducerFrame::Canvas(blended)));

        let next_scene = hypercolor_types::scene::SceneId::new();
        let interrupted_runtime = SceneRuntimeSnapshot {
            active_scene_id: Some(next_scene),
            active_transition: Some(SceneTransitionSnapshot {
                epoch: 2,
                from_scene: Some(to_scene),
                to_scene: Some(next_scene),
                progress: 0.0,
                eased_progress: 0.0,
                awaits_content: true,
                color_interpolation: hypercolor_types::scene::ColorInterpolation::Srgb,
                scope: hypercolor_core::scene::TransitionScope::WholeRig,
            }),
            ..SceneRuntimeSnapshot::default()
        };
        let handoff = planner
            .take_interruption_handoff(&interrupted_runtime)
            .expect("new transition identity should interrupt the active transition");
        let frozen = handoff.frame.map(|frame| (frame, handoff.opaque));
        let compiled = planner.compile_primary_frame(
            2,
            2,
            &interrupted_runtime,
            ProducerFrame::Canvas(solid_canvas(Rgba::new(0, 255, 0, 255))),
            true,
            frozen,
        );
        let composed = sparkleflinger.compose(compiled.plan);
        let interrupted_pixel = &composed
            .sampling_canvas
            .as_ref()
            .expect("interrupted transition should produce a canvas")
            .as_rgba_bytes()[0..4];

        assert_eq!(interrupted_pixel, blended_pixel.as_slice());
    }

    /// A fade holds its frozen base for the whole transition while each
    /// render holds the previous retained generation until the next one is
    /// snapshotted, so every frame of a fade still finds a snapshot slot.
    #[cfg(feature = "wgpu")]
    #[test]
    fn transition_base_leaves_room_for_retained_and_incoming_snapshots() {
        let Ok(mut sparkleflinger) = SparkleFlinger::new(RenderAccelerationMode::Gpu) else {
            return;
        };
        let preparation = sparkleflinger
            .prepare_canvas_resize(2, 2)
            .expect("GPU fade test canvas should prepare");
        if !preparation.gpu_output_admitted() {
            return;
        }
        sparkleflinger.apply_canvas_resize(preparation);
        let snapshot = |sparkleflinger: &mut SparkleFlinger, color| {
            sparkleflinger.compose_for_outputs(
                CompositionPlan::single(
                    2,
                    2,
                    CompositionLayer::replace(ProducerFrame::Canvas(solid_canvas(color))),
                ),
                false,
                None,
            );
            sparkleflinger
                .immutable_current_output_frame()
                .expect("a fade frame should snapshot beside the base and the retained frame")
                .expect("the fade frame snapshot should exist")
        };

        let transition_base = snapshot(&mut sparkleflinger, Rgba::new(255, 0, 0, 255));
        let mut retained = snapshot(&mut sparkleflinger, Rgba::new(0, 0, 255, 255));
        for color in [
            Rgba::new(0, 255, 0, 255),
            Rgba::new(255, 255, 0, 255),
            Rgba::new(0, 255, 255, 255),
        ] {
            // Retention drops the previous generation once its replacement
            // exists.
            retained = snapshot(&mut sparkleflinger, color);
        }
        assert_ne!(retained.width(), 0);
        assert_ne!(transition_base.width(), 0);
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn interruption_releases_gpu_slots_for_frozen_and_incoming_frames() {
        let Ok(mut sparkleflinger) = SparkleFlinger::new(RenderAccelerationMode::Gpu) else {
            return;
        };
        let preparation = sparkleflinger
            .prepare_canvas_resize(2, 2)
            .expect("GPU interruption test canvas should prepare");
        if !preparation.gpu_output_admitted() {
            return;
        }
        sparkleflinger.apply_canvas_resize(preparation);
        let compose = |sparkleflinger: &mut SparkleFlinger, color| {
            sparkleflinger.compose_for_outputs(
                CompositionPlan::single(
                    2,
                    2,
                    CompositionLayer::replace(ProducerFrame::Canvas(solid_canvas(color))),
                ),
                false,
                None,
            );
        };

        compose(&mut sparkleflinger, Rgba::new(255, 0, 0, 255));
        let first = sparkleflinger
            .immutable_current_output_frame()
            .expect("first snapshot should succeed")
            .expect("first snapshot should exist");
        compose(&mut sparkleflinger, Rgba::new(0, 0, 255, 255));
        let retained_second = sparkleflinger
            .immutable_current_output_frame()
            .expect("second snapshot should succeed")
            .expect("second snapshot should exist");
        compose(&mut sparkleflinger, Rgba::new(0, 255, 0, 255));

        let from_scene = hypercolor_types::scene::SceneId::new();
        let to_scene = hypercolor_types::scene::SceneId::new();
        let mut planner = CompositionPlanner::new();
        planner.active_transition = Some(super::SceneTransitionKey {
            epoch: 1,
            from_scene,
            to_scene,
        });
        planner.last_stable_frame = Some(first.clone());
        planner.transition_base_frame = Some(first);
        planner.last_composed_opaque = true;
        let interrupted_runtime = SceneRuntimeSnapshot {
            active_scene_id: Some(hypercolor_types::scene::SceneId::new()),
            active_transition: Some(SceneTransitionSnapshot {
                epoch: 2,
                from_scene: Some(to_scene),
                to_scene: Some(hypercolor_types::scene::SceneId::new()),
                progress: 0.0,
                eased_progress: 0.0,
                awaits_content: true,
                color_interpolation: hypercolor_types::scene::ColorInterpolation::Srgb,
                scope: hypercolor_core::scene::TransitionScope::WholeRig,
            }),
            ..SceneRuntimeSnapshot::default()
        };

        let handoff = planner
            .take_interruption_handoff(&interrupted_runtime)
            .expect("new transition should release the prior planner state");
        assert!(handoff.frame.is_none());
        assert!(handoff.opaque);
        assert!(planner.last_stable_frame.is_none());
        assert!(planner.transition_base_frame.is_none());
        drop(retained_second);
        let frozen = sparkleflinger
            .immutable_current_output_frame()
            .expect("released outgoing leases should make the blend snapshot available")
            .expect("the frozen blend snapshot should exist");
        compose(&mut sparkleflinger, Rgba::new(255, 255, 0, 255));
        let incoming = sparkleflinger
            .immutable_current_output_frame()
            .expect("the incoming scene should fit beside the frozen blend")
            .expect("the incoming scene snapshot should exist");
        assert_ne!(frozen.width(), 0);
        assert_ne!(incoming.width(), 0);
    }
}
