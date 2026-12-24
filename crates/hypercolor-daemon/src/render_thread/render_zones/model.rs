use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use hypercolor_core::bus::{DisplayZoneFrame, DisplayZoneOutputRoute, DisplayZoneTarget};
use hypercolor_core::effect::media::MediaProducer;
use hypercolor_core::effect::{EffectRegistry, FrameDataSources, InputSourceAvailability};
use hypercolor_core::input::{InteractionData, ScreenBranchPublication};
use hypercolor_core::spatial::SpatialEngine;
use hypercolor_types::audio::AudioData;
#[cfg(test)]
use hypercolor_types::canvas::PublishedSurface;
use hypercolor_types::display::DisplayDescriptor;
use hypercolor_types::event::{HypercolorEvent, LayerHealth};
use hypercolor_types::lighting::LightingState;
use hypercolor_types::media::MediaState;
use hypercolor_types::net::NetStats;
use hypercolor_types::scene::{DisplayFaceTarget, SceneId, Zone, ZoneId};
use hypercolor_types::sensor::SystemSnapshot;

use super::super::display_lane::PlacedScreen;
use super::super::frame_sampling::{LedSamplingStrategy, RetainedLedSamplingStrategy};
use super::super::producer_queue::{ProducerFrame, ProducerFrameIdentity};
use super::super::scene_dependency::SceneDependencyKey;
use super::super::sparkleflinger::{CompositionLayer, CompositionLayerIdentity};
use super::display_retention::DisplayFrameCadence;
use super::scope_classes::{ScopeClassIndex, ZoneClassKey, ZoneScopeClasses};
use crate::performance::FullFrameCopyMetrics;

#[derive(Clone)]
pub(crate) struct PendingDisplayZoneFrame {
    pub frame: ProducerFrame,
    pub display_target: DisplayFaceTarget,
    pub(crate) empty_direct_shell: bool,
}

#[cfg(test)]
impl PendingDisplayZoneFrame {
    pub(super) fn surface_for_test(&self) -> &PublishedSurface {
        match &self.frame {
            ProducerFrame::Surface(surface) => surface,
            ProducerFrame::Canvas(_) => panic!("direct zone test expected a published surface"),
            ProducerFrame::ScreenPublication(_) => {
                panic!("direct zone test expected a published surface")
            }
            #[cfg(feature = "servo-gpu-import")]
            ProducerFrame::Gpu(_) => panic!("direct zone test expected a CPU surface"),
            #[cfg(feature = "wgpu")]
            ProducerFrame::GpuTexture(_) => panic!("direct zone test expected a CPU surface"),
        }
    }
}

#[derive(Clone)]
pub(crate) struct DisplayZoneCanvasFrame {
    pub frame: DisplayZoneFrame,
    pub display_target: DisplayZoneTarget,
}

/// The frames of a scene pass's scope classes beyond each zone's base
/// class. Empty for a scene with no scoped layer.
///
/// A zone's entry in `zone_canvases` is its base class: what the canvas
/// shows where no output sits, and the whole zone when no layer is scoped.
/// An output in another class reads its frame from here, through the
/// grouping the pass that rendered these frames used, so a retained result
/// handed out again keeps the classes its frames were rendered for.
#[derive(Clone, Default)]
pub(crate) struct ClassFrames {
    /// The classes of each zone that has more than one.
    pub(crate) zones: Vec<(ZoneId, Arc<ZoneScopeClasses>)>,
    pub(crate) frames: Vec<(ZoneClassKey, ProducerFrame)>,
    /// The content revision of each class frame that says what it was made
    /// from.
    pub(crate) revisions: Vec<(ZoneClassKey, ZoneContentRevision)>,
    /// A picture of each zone with several classes that a preview asked
    /// for: its base class with every other output's box drawn from that
    /// output's class.
    pub(crate) pictures: Vec<(ZoneId, ProducerFrame)>,
}

impl ClassFrames {
    pub(crate) fn classes(&self, zone_id: ZoneId) -> Option<&Arc<ZoneScopeClasses>> {
        self.zones
            .iter()
            .find_map(|(id, classes)| (*id == zone_id).then_some(classes))
    }

    /// The class of the output at `output_index` of `zone_id`'s layout.
    /// `None` is the zone's whole canvas, which is its base class.
    pub(crate) fn class_of(&self, zone_id: ZoneId, output_index: Option<usize>) -> ScopeClassIndex {
        output_index
            .zip(self.classes(zone_id))
            .map_or(ScopeClassIndex::BASE, |(index, classes)| {
                classes.class_of_output(index)
            })
    }

    pub(crate) fn frame(&self, key: ZoneClassKey) -> Option<&ProducerFrame> {
        self.frames
            .iter()
            .find_map(|(id, frame)| (*id == key).then_some(frame))
    }

    pub(crate) fn revision(&self, key: ZoneClassKey) -> Option<ZoneContentRevision> {
        self.revisions
            .iter()
            .find_map(|(id, revision)| (*id == key).then_some(*revision))
    }
}

/// How a scene pass's scene frame came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScenePicture {
    /// The pass composed it.
    Composed,
    /// Nothing read the scene canvas, so the pass composed none: the frame
    /// is the last picture an earlier pass composed of the same scene.
    Held,
    /// Nothing read the scene canvas and no earlier pass of the scene
    /// composed one: the frame is black and pictures nothing.
    Absent,
}

pub(crate) struct ZoneResult {
    pub scene_frame: ProducerFrame,
    /// Whether `scene_frame` is this pass's picture of the scene.
    pub scene_picture: ScenePicture,
    /// The zone whose own frame is the scene frame: a lone scene zone at the
    /// scene extent. `None` when the scene frame is a picture of several
    /// zones, which no zone's screens or LEDs read as their own.
    pub scene_frame_zone: Option<ZoneId>,
    pub display_zone_frames: Vec<(ZoneId, PendingDisplayZoneFrame)>,
    pub zone_canvases: Vec<(ZoneId, ProducerFrame)>,
    /// The content revision of each zone canvas that says what it was made
    /// from. It belongs to these frames: a result retained and handed out
    /// again keeps the revisions its frames were rendered with, whatever
    /// the zones have rendered, or failed to render, since.
    pub zone_revisions: Vec<(ZoneId, ZoneContentRevision)>,
    /// The frames of every scope class beyond a zone's base class.
    pub class_frames: ClassFrames,
    /// Scope classes the scene's zones compose: one per zone with no scoped
    /// layer.
    pub scope_class_count: u32,
    pub active_display_zone_ids: Vec<ZoneId>,
    pub led_sampling_strategy: LedSamplingStrategy,
    pub producer_full_frame_copy: FullFrameCopyMetrics,
    /// Scene zones that reused their held frame instead of composing.
    pub zone_composition_skips: u32,
    pub render_us: u32,
    pub sample_us: u32,
    pub scene_compose_us: u32,
    pub logical_layer_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("GPU scene projection failed without a complete CPU replay or retained scene")]
pub(crate) struct GpuProjectionReplayUnavailable;

#[derive(Clone, Copy)]
pub(crate) struct ZoneFrameInputs<'a> {
    pub(crate) delta_secs: f32,
    pub(crate) audio: &'a AudioData,
    pub(crate) interaction: &'a InteractionData,
    pub(crate) screen: Option<&'a Arc<ScreenBranchPublication>>,
    /// Whether `screen` is missing because capture has yet to deliver, and not
    /// because it cannot.
    pub(crate) screen_starting: bool,
    pub(crate) sensors: &'a SystemSnapshot,
    pub(crate) input_availability: InputSourceAvailability,
    pub(crate) media: Option<&'a MediaState>,
    pub(crate) net: Option<&'a NetStats>,
    pub(crate) lighting: Option<&'a LightingState>,
}

impl<'a> ZoneFrameInputs<'a> {
    /// Frame-wide sources. Device-surface placement is per zone, so the
    /// zone runtime fills it in for each zone it renders.
    pub(crate) fn sources(&self, media_time: Duration) -> FrameDataSources<'a> {
        FrameDataSources {
            input_availability: self.input_availability,
            media: self.media,
            media_time: Some(media_time),
            net: self.net,
            lighting: self.lighting,
            device_surfaces: None,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RenderSceneContext<'a> {
    pub(crate) zones: &'a [Zone],
    pub(crate) active_scene_id: Option<SceneId>,
    pub(crate) dependency_key: SceneDependencyKey,
    pub(crate) elapsed_ms: u64,
    pub(crate) media_time: Duration,
    pub(crate) display_zone_target_fps: &'a HashMap<ZoneId, u32>,
    pub(crate) display_zone_descriptors: &'a HashMap<ZoneId, DisplayDescriptor>,
    pub(crate) registry: &'a EffectRegistry,
    pub(crate) authoritative_spatial_engine: Option<&'a SpatialEngine>,
    pub(crate) inputs: ZoneFrameInputs<'a>,
}

#[derive(Clone, Copy)]
pub(super) struct ZoneFrameContext<'a> {
    pub(super) active_scene_id: Option<SceneId>,
    pub(super) elapsed_ms: u64,
    pub(super) media_time: Duration,
    pub(super) registry: &'a EffectRegistry,
    pub(super) inputs: ZoneFrameInputs<'a>,
}

impl<'a> RenderSceneContext<'a> {
    pub(super) fn zone_context(&self, zone: &Zone) -> ZoneFrameContext<'a> {
        static SILENCE: std::sync::LazyLock<AudioData> =
            std::sync::LazyLock::new(AudioData::silence);
        let mut inputs = self.inputs;
        if !zone.audio.is_rig() {
            inputs.audio = &SILENCE;
        }
        ZoneFrameContext {
            active_scene_id: self.active_scene_id,
            elapsed_ms: self.elapsed_ms,
            media_time: self.media_time,
            registry: self.registry,
            inputs,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ZoneFrameRequirements {
    pub(super) requires_cpu_sampling_canvas: bool,
    pub(super) requires_published_surface: bool,
    /// Reuse the zone's held frame instead of composing when its layers are
    /// identical to the ones that produced it (Spec 86 §2.1).
    pub(super) reuse_unchanged_composition: bool,
}

impl ZoneFrameRequirements {
    /// Whether the composition is only usable as a GPU frame: it asks for no
    /// CPU output, so a plan the GPU compositor refuses yields no frame.
    #[cfg(feature = "wgpu")]
    pub(super) const fn requires_gpu_output(self) -> bool {
        !self.requires_cpu_sampling_canvas && !self.requires_published_surface
    }
}

/// The pixel-free description of the layers whose composition a zone's held
/// frame shows.
#[derive(Clone, PartialEq)]
pub(super) struct ZoneCompositionIdentity {
    width: u32,
    height: u32,
    layers: Vec<CompositionLayerIdentity>,
}

impl ZoneCompositionIdentity {
    /// `None` when any layer has no stable identity, which makes the zone
    /// recompose every frame.
    pub(super) fn of(zone: &Zone, layers: &[CompositionLayer]) -> Option<Self> {
        Some(Self {
            width: zone.layout.canvas_width,
            height: zone.layout.canvas_height,
            layers: layers
                .iter()
                .map(CompositionLayer::identity)
                .collect::<Option<Vec<_>>>()?,
        })
    }

    pub(super) fn matches(&self, zone: &Zone, layers: &[CompositionLayer]) -> bool {
        self.width == zone.layout.canvas_width
            && self.height == zone.layout.canvas_height
            && self.layers.len() == layers.len()
            && self
                .layers
                .iter()
                .zip(layers)
                .all(|(stored, layer)| layer.identity().is_some_and(|current| current == *stored))
    }
}

/// What a zone's frame shows, told without its pixels.
#[derive(Clone, PartialEq)]
pub(super) enum ZoneContentKey {
    /// The layers composed into the frame.
    Layers(ZoneCompositionIdentity),
    /// The one layer frame passed through as the zone's own.
    Frame(ProducerFrameIdentity),
}

/// A count that moves whenever a zone's frame may show something new.
///
/// A zone's frame is copied, snapshotted and re-composed on its way out, so
/// its identity changes on ticks where its pixels do not. The revision
/// follows what the frame was made from instead: it holds while a zone's
/// layers are the ones that drew its last frame, and moves when they change
/// or cannot be told apart. A screen holds its picture by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ZoneContentRevision(pub(crate) u64);

/// The content a zone last rendered, and the scene pass that rendered it.
pub(super) struct ZoneContent {
    pub(super) key: Option<ZoneContentKey>,
    pub(super) revision: ZoneContentRevision,
    pub(super) pass: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RenderedZoneFrameTarget {
    Scene,
    Display,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RenderedZoneResidency {
    Cpu,
    #[cfg_attr(
        not(any(feature = "wgpu", feature = "servo-gpu-import")),
        allow(dead_code)
    )]
    Gpu,
}

impl RenderedZoneResidency {
    fn from_producer_frame(frame: &ProducerFrame) -> Self {
        match frame {
            ProducerFrame::Canvas(_)
            | ProducerFrame::Surface(_)
            | ProducerFrame::ScreenPublication(_) => Self::Cpu,
            #[cfg(feature = "servo-gpu-import")]
            ProducerFrame::Gpu(_) => Self::Gpu,
            #[cfg(feature = "wgpu")]
            ProducerFrame::GpuTexture(_) => Self::Gpu,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RenderedZoneFreshness {
    Fresh,
    Retained,
}

#[derive(Clone)]
enum RenderedZoneFramePayload {
    Scene(ProducerFrame),
    Display(PendingDisplayZoneFrame),
}

#[derive(Clone)]
pub(super) struct RenderedZoneFrame {
    pub(super) zone_id: ZoneId,
    pub(super) target: RenderedZoneFrameTarget,
    pub(super) residency: RenderedZoneResidency,
    pub(super) freshness: RenderedZoneFreshness,
    payload: RenderedZoneFramePayload,
}

pub(super) struct RenderedZoneParts {
    pub(super) display_zone_frames: Vec<(ZoneId, PendingDisplayZoneFrame)>,
    pub(super) zone_canvases: Vec<(ZoneId, ProducerFrame)>,
    pub(super) class_frames: Vec<(ZoneClassKey, ProducerFrame)>,
    pub(super) zone_classes: Vec<(ZoneId, Arc<ZoneScopeClasses>)>,
    pub(super) zone_pictures: Vec<(ZoneId, ProducerFrame)>,
    pub(super) active_display_zone_ids: Vec<ZoneId>,
}

#[derive(Default)]
pub(super) struct RenderedZoneSet {
    scene_frames: Vec<RenderedZoneFrame>,
    display_frames: Vec<RenderedZoneFrame>,
    /// Frames of scope classes beyond their zone's base class.
    class_frames: Vec<(ZoneClassKey, ProducerFrame)>,
    /// The classes of each zone rendered with more than one.
    zone_classes: Vec<(ZoneId, Arc<ZoneScopeClasses>)>,
    /// Pictures of zones with several classes, made for previews.
    zone_pictures: Vec<(ZoneId, ProducerFrame)>,
    active_display_zone_ids: Vec<ZoneId>,
}

impl RenderedZoneSet {
    /// Record the classes a zone with more than one was rendered with.
    pub(super) fn note_zone_classes(&mut self, zone_id: ZoneId, classes: Arc<ZoneScopeClasses>) {
        self.zone_classes.push((zone_id, classes));
    }

    /// Record the picture of a zone with several classes.
    pub(super) fn push_zone_picture(&mut self, zone_id: ZoneId, frame: ProducerFrame) {
        self.zone_pictures.push((zone_id, frame));
    }

    /// Record the frame of a scope class beyond its zone's base class.
    pub(super) fn push_class_frame(&mut self, key: ZoneClassKey, frame: ProducerFrame) {
        debug_assert!(!key.class.is_base(), "a base class frame is its zone's");
        self.class_frames.push((key, frame));
    }

    pub(super) fn mark_direct_zone_active(&mut self, zone_id: ZoneId) {
        self.active_display_zone_ids.push(zone_id);
    }

    pub(super) fn push_fresh_direct_zone_frame(
        &mut self,
        zone_id: ZoneId,
        frame: PendingDisplayZoneFrame,
    ) {
        self.push_direct_zone_frame(zone_id, frame, RenderedZoneFreshness::Fresh);
    }

    pub(super) fn push_retained_direct_zone_frame(
        &mut self,
        zone_id: ZoneId,
        frame: PendingDisplayZoneFrame,
    ) {
        self.push_direct_zone_frame(zone_id, frame, RenderedZoneFreshness::Retained);
    }

    pub(super) fn push_fresh_scene_zone_frame(&mut self, zone_id: ZoneId, frame: ProducerFrame) {
        let residency = RenderedZoneResidency::from_producer_frame(&frame);
        self.scene_frames.push(RenderedZoneFrame {
            zone_id,
            target: RenderedZoneFrameTarget::Scene,
            residency,
            freshness: RenderedZoneFreshness::Fresh,
            payload: RenderedZoneFramePayload::Scene(frame),
        });
    }

    pub(super) fn into_parts(self) -> RenderedZoneParts {
        let mut parts = RenderedZoneParts {
            display_zone_frames: Vec::new(),
            zone_canvases: Vec::new(),
            class_frames: self.class_frames,
            zone_classes: self.zone_classes,
            zone_pictures: self.zone_pictures,
            active_display_zone_ids: self.active_display_zone_ids,
        };
        for frame in self.scene_frames {
            push_rendered_zone_frame(&mut parts, frame);
        }
        for frame in self.display_frames {
            push_rendered_zone_frame(&mut parts, frame);
        }
        parts
    }

    pub(super) fn into_parts_for_zone_order(self, zones: &[Zone]) -> RenderedZoneParts {
        let mut parts = RenderedZoneParts {
            display_zone_frames: Vec::new(),
            zone_canvases: Vec::new(),
            class_frames: self.class_frames,
            zone_classes: self.zone_classes,
            zone_pictures: self.zone_pictures,
            active_display_zone_ids: self.active_display_zone_ids,
        };
        let mut frames = self.scene_frames;
        frames.extend(self.display_frames);
        for zone in zones {
            while let Some(position) = frames.iter().position(|frame| frame.zone_id == zone.id) {
                push_rendered_zone_frame(&mut parts, frames.remove(position));
            }
        }
        for frame in frames {
            push_rendered_zone_frame(&mut parts, frame);
        }
        parts
    }

    fn push_direct_zone_frame(
        &mut self,
        zone_id: ZoneId,
        frame: PendingDisplayZoneFrame,
        freshness: RenderedZoneFreshness,
    ) {
        let residency = RenderedZoneResidency::from_producer_frame(&frame.frame);
        self.display_frames.push(RenderedZoneFrame {
            zone_id,
            target: RenderedZoneFrameTarget::Display,
            residency,
            freshness,
            payload: RenderedZoneFramePayload::Display(frame),
        });
    }
}

fn push_rendered_zone_frame(parts: &mut RenderedZoneParts, frame: RenderedZoneFrame) {
    let RenderedZoneFrame {
        zone_id,
        target,
        residency,
        freshness,
        payload,
    } = frame;
    debug_assert!(matches!(
        freshness,
        RenderedZoneFreshness::Fresh | RenderedZoneFreshness::Retained
    ));
    match payload {
        RenderedZoneFramePayload::Scene(scene_frame) => {
            debug_assert_eq!(target, RenderedZoneFrameTarget::Scene);
            debug_assert_eq!(
                residency,
                RenderedZoneResidency::from_producer_frame(&scene_frame)
            );
            parts.zone_canvases.push((zone_id, scene_frame));
        }
        RenderedZoneFramePayload::Display(display_frame) => {
            debug_assert_eq!(target, RenderedZoneFrameTarget::Display);
            debug_assert_eq!(
                residency,
                RenderedZoneResidency::from_producer_frame(&display_frame.frame)
            );
            parts
                .zone_canvases
                .push((zone_id, display_frame.frame.clone()));
            parts.display_zone_frames.push((zone_id, display_frame));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("zone '{zone_name}' effect '{effect_name}' ({effect_id}) failed: {error}")]
pub(crate) struct ZoneEffectError {
    pub(crate) effect_id: String,
    pub(crate) effect_name: String,
    pub(crate) zone_id: ZoneId,
    pub(crate) zone_name: String,
    pub(crate) error: String,
}

impl ZoneEffectError {
    pub(crate) fn event(&self) -> HypercolorEvent {
        HypercolorEvent::EffectError {
            effect_id: self.effect_id.clone(),
            error: self.to_string(),
            fallback: None,
        }
    }
}

#[derive(Clone)]
pub(super) struct RetainedRenderZoneFrame {
    pub(super) dependency_key: SceneDependencyKey,
    pub(super) scene_frame: ProducerFrame,
    pub(super) scene_picture: ScenePicture,
    pub(super) scene_frame_zone: Option<ZoneId>,
    pub(super) display_zone_frames: Vec<(ZoneId, PendingDisplayZoneFrame)>,
    pub(super) active_display_zone_ids: Vec<ZoneId>,
    pub(super) zone_canvases: Vec<(ZoneId, ProducerFrame)>,
    pub(super) zone_revisions: Vec<(ZoneId, ZoneContentRevision)>,
    pub(super) class_frames: ClassFrames,
    pub(super) scope_class_count: u32,
    pub(super) led_sampling_strategy: RetainedLedSamplingStrategy,
    pub(super) logical_layer_count: u32,
}

#[derive(Clone)]
pub(super) struct RetainedDirectZoneFrame {
    pub(super) frame: PendingDisplayZoneFrame,
    pub(super) cadence: Option<DisplayFrameCadence>,
    pub(super) dependency_key: SceneDependencyKey,
}

#[derive(Clone)]
pub(super) struct RetainedMaterializedZoneFrame {
    pub(super) frame: DisplayZoneCanvasFrame,
    pub(super) cadence: Option<DisplayFrameCadence>,
    pub(super) dependency_key: SceneDependencyKey,
    pub(super) display_target: DisplayFaceTarget,
    pub(super) display_route: DisplayZoneOutputRoute,
    pub(super) empty_direct_shell: bool,
}

/// The last frame finalized for a screen that shows its backdrop alone.
pub(super) struct RetainedBackdropFrame {
    pub(super) frame: DisplayZoneCanvasFrame,
    pub(super) cadence: Option<DisplayFrameCadence>,
    /// The screen as the scene placed it when `frame` was finalized.
    pub(super) screen: PlacedScreen,
    /// What the screen's zone showed when `frame` was made from it.
    pub(super) content: Option<ZoneContentRevision>,
}

pub(super) struct CachedMediaProducer {
    pub(super) hash_sha256: String,
    pub(super) mime_type: String,
    pub(super) producer: MediaProducer,
}

pub(super) enum MediaLayerFrame {
    Ready {
        frame: ProducerFrame,
        health: LayerHealth,
    },
    Loading,
    Missing,
    Failed(String),
}
