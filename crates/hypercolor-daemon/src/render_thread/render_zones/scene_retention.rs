use hypercolor_types::event::ZoneColors;
use hypercolor_types::scene::{Zone, ZoneId};

use super::ZoneRuntime;
use super::frame_helpers::{opaque_black_frame, producer_frame_is_gpu};
use super::model::{RetainedRenderZoneFrame, ScenePicture, ZoneResult};
#[cfg(feature = "wgpu")]
use super::projection::zones_support_projection_composition;
#[cfg(feature = "wgpu")]
use super::render_pass::ProjectedSceneFrames;
use super::scope_classes::{ScopeClassIndex, ZoneClassKey};
#[cfg(feature = "wgpu")]
use super::zone_state::zone_contributes_to_scene_canvas;
use crate::performance::FullFrameCopyMetrics;
use crate::render_thread::frame_sampling::LedSamplingStrategy;
use crate::render_thread::producer_queue::ProducerFrame;
use crate::render_thread::scene_dependency::SceneDependencyKey;
#[cfg(feature = "wgpu")]
use crate::render_thread::sparkleflinger::CompositionLayer;
use crate::render_thread::sparkleflinger::SparkleFlinger;

/// What an output showed in the last scene pass that rendered.
#[cfg(feature = "wgpu")]
pub(crate) enum RetainedOutputFrame<'a> {
    /// Nobody kept that pass, so what it showed is not known.
    NotKept,
    /// The output's zone rendered nothing.
    Nothing,
    Frame(&'a ProducerFrame),
}

impl ZoneRuntime {
    pub(crate) fn release_retained_scene_frame(&mut self) {
        self.retained_frame = None;
    }

    pub(crate) fn reuse_scene(&self, dependency_key: SceneDependencyKey) -> Option<ZoneResult> {
        let retained = self.retained_frame.as_ref()?;
        if retained.dependency_key != dependency_key {
            return None;
        }

        Some(zone_result_from_retained(retained))
    }

    /// The retained frame for a frame that skips its scene pass, with every
    /// picture this frame's consumers read: the scene canvas if one is
    /// wanted, and the picture of each previewed zone with several classes.
    /// A picture the retained pass did not compose is composed now from the
    /// frames it retained, the class textures its LEDs and screens sampled.
    /// The frame never renders in its place, so a frame that skips its pass
    /// under load costs no more for being watched, and its LEDs are the
    /// retained ones either way.
    ///
    /// A missing picture is left out, and its consumers take the next one,
    /// after a pass that failed partway, which may have rendered over those
    /// textures in place, and, for the scene canvas, when the scene cannot be
    /// projected on the GPU: a zone without a cached projection, which the
    /// live pass would reconstruct on the CPU from canvases a GPU-resident
    /// pass never fills, or a projection the compositor refuses.
    pub(crate) fn reuse_scene_with_pictures(
        &mut self,
        dependency_key: SceneDependencyKey,
        zones: &[Zone],
        sparkleflinger: &mut SparkleFlinger,
    ) -> Option<ZoneResult> {
        let mut result = self.reuse_scene(dependency_key)?;
        if self.retained_textures_overwritten {
            return Some(result);
        }
        #[cfg(feature = "wgpu")]
        if self.scene_picture_wanted
            && result.scene_picture != ScenePicture::Composed
            && let Some(picture) = self.project_retained_scene(&result, zones, sparkleflinger)
        {
            result.scene_frame = picture;
            result.scene_picture = ScenePicture::Composed;
        }
        if let Some(selection) = self.pictured_zones.clone() {
            for (zone_id, classes) in result.class_frames.zones.clone() {
                if !selection.includes(&zone_id)
                    || result
                        .class_frames
                        .pictures
                        .iter()
                        .any(|(pictured, _)| *pictured == zone_id)
                {
                    continue;
                }
                let Some(zone) = zones.iter().find(|zone| zone.id == zone_id) else {
                    continue;
                };
                let frames = classes
                    .iter()
                    .filter_map(|(class, _)| {
                        retained_class_frame(&result, zone_id, class)
                            .map(|frame| (class, frame.clone()))
                    })
                    .collect::<Vec<_>>();
                let gpu_resident = frames.iter().any(|(_, frame)| producer_frame_is_gpu(frame));
                if let Some(picture) =
                    self.compose_zone_picture(zone, &classes, &frames, sparkleflinger, gpu_resident)
                {
                    result.class_frames.pictures.push((zone_id, picture));
                }
            }
        }
        // Keep what was composed, so the skipped frames after this one reuse
        // it and a later pass that composes none can carry it.
        if let Some(retained) = self.retained_frame.as_mut() {
            retained.scene_frame = result.scene_frame.clone();
            retained.scene_picture = result.scene_picture;
            retained
                .class_frames
                .pictures
                .clone_from(&result.class_frames.pictures);
        }
        Some(result)
    }

    /// Project the scene canvas from a retained pass's class frames, or
    /// `None` when some zone cannot be projected on the GPU.
    #[cfg(feature = "wgpu")]
    fn project_retained_scene(
        &mut self,
        result: &ZoneResult,
        zones: &[Zone],
        sparkleflinger: &mut SparkleFlinger,
    ) -> Option<ProducerFrame> {
        if !zones_support_projection_composition(zones, &self.scene_projection_cache) {
            return None;
        }
        let mut projected_scene = ProjectedSceneFrames {
            layers: std::mem::take(&mut self.projected_scene_layers),
            ..ProjectedSceneFrames::default()
        };
        projected_scene.layers.clear();
        if let Some(opaque_black) = sparkleflinger.opaque_black_gpu_frame() {
            if projected_scene.layers.len() == projected_scene.layers.capacity() {
                self.projected_scene_layers = projected_scene.layers;
                return None;
            }
            projected_scene
                .layers
                .push(CompositionLayer::replace_opaque(opaque_black));
        }
        projected_scene.display_layer_start = projected_scene.layers.len();
        let lone = self.lone_scene_zone(zones).is_some();
        let mut projected_every_zone = true;
        for zone in zones
            .iter()
            .filter(|zone| zone_contributes_to_scene_canvas(zone))
        {
            projected_every_zone &= self.project_zone(
                zone,
                result.class_frames.classes(zone.id).map(AsRef::as_ref),
                |class| retained_class_frame(result, zone.id, class),
                lone,
                &mut projected_scene,
            );
        }
        if !projected_every_zone {
            projected_scene.layers.clear();
            self.projected_scene_layers = projected_scene.layers;
            return None;
        }
        self.compose_projected_scene_frame(projected_scene.layers, sparkleflinger)
    }

    /// The scene frame of a pass that composes no scene canvas: the last
    /// picture an earlier pass composed of the same scene, kept so a
    /// transition starts from it and a failed frame can show it again, or
    /// black when no pass of this scene composed one.
    pub(super) fn held_scene_picture(
        &mut self,
        dependency_key: SceneDependencyKey,
    ) -> anyhow::Result<(ProducerFrame, ScenePicture)> {
        if let Some(retained) = self.retained_frame.as_ref().filter(|retained| {
            retained.dependency_key == dependency_key
                && retained.scene_picture != ScenePicture::Absent
        }) {
            return Ok((retained.scene_frame.clone(), ScenePicture::Held));
        }
        let black = opaque_black_frame(
            &mut self.static_layer_surface_cache,
            self.scene_width,
            self.scene_height,
        )?;
        Ok((black, ScenePicture::Absent))
    }

    /// What the output at `output_index` of `zone_id` showed in the last
    /// scene pass that rendered, while its frames are still retained: the
    /// frame of the output's scope class, or of the zone's whole canvas for
    /// `None`.
    #[cfg(feature = "wgpu")]
    pub(crate) fn retained_output_frame(
        &self,
        zone_id: ZoneId,
        output_index: Option<usize>,
    ) -> RetainedOutputFrame<'_> {
        let Some(retained) = self.retained_frame.as_ref() else {
            return RetainedOutputFrame::NotKept;
        };
        let class = retained.class_frames.class_of(zone_id, output_index);
        let frame = if class.is_base() {
            retained
                .zone_canvases
                .iter()
                .find_map(|(id, frame)| (*id == zone_id).then_some(frame))
        } else {
            retained
                .class_frames
                .frame(super::scope_classes::ZoneClassKey::new(zone_id, class))
        };
        frame.map_or(RetainedOutputFrame::Nothing, RetainedOutputFrame::Frame)
    }

    /// Stand in for a scene pass that rendered `zone_frames`, for a test of
    /// what the frame after it reads back.
    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn retain_zone_frames_for_test(&mut self, zone_frames: &[(ZoneId, ProducerFrame)]) {
        use crate::render_thread::frame_sampling::RetainedLedSamplingStrategy;

        self.retained_frame = Some(RetainedRenderZoneFrame {
            dependency_key: SceneDependencyKey::default(),
            scene_frame: ProducerFrame::Canvas(hypercolor_types::canvas::Canvas::new(1, 1)),
            scene_picture: ScenePicture::Absent,
            scene_frame_zone: None,
            display_zone_frames: Vec::new(),
            active_display_zone_ids: Vec::new(),
            zone_canvases: zone_frames.to_vec(),
            zone_revisions: Vec::new(),
            class_frames: super::model::ClassFrames::default(),
            scope_class_count: 0,
            led_sampling_strategy: RetainedLedSamplingStrategy::PreSampled {
                layout: std::sync::Arc::clone(&self.combined_led_layout),
                zones: std::sync::Arc::from(Vec::new()),
            },
            logical_layer_count: 0,
        });
    }

    pub(super) fn reuse_last_good_scene(&self) -> Option<ZoneResult> {
        self.retained_frame.as_ref().map(zone_result_from_retained)
    }

    pub(super) fn retain_frame(
        &mut self,
        dependency_key: SceneDependencyKey,
        result: &ZoneResult,
        zones: &[ZoneColors],
    ) {
        self.retained_textures_overwritten = false;
        let recycled = self
            .retained_frame
            .take()
            .map(|frame| frame.led_sampling_strategy);
        self.retained_frame = Some(RetainedRenderZoneFrame {
            dependency_key,
            scene_frame: result.scene_frame.clone(),
            scene_picture: result.scene_picture,
            scene_frame_zone: result.scene_frame_zone,
            display_zone_frames: result.display_zone_frames.clone(),
            active_display_zone_ids: result.active_display_zone_ids.clone(),
            zone_canvases: result.zone_canvases.clone(),
            zone_revisions: result.zone_revisions.clone(),
            class_frames: result.class_frames.clone(),
            scope_class_count: result.scope_class_count,
            led_sampling_strategy: result.led_sampling_strategy.retain(zones, recycled),
            logical_layer_count: result.logical_layer_count,
        });
    }
}

/// The frame a retained pass kept for one scope class of a zone: the zone's
/// own frame for its base class.
fn retained_class_frame(
    result: &ZoneResult,
    zone_id: ZoneId,
    class: ScopeClassIndex,
) -> Option<&ProducerFrame> {
    if class.is_base() {
        return result
            .zone_canvases
            .iter()
            .find_map(|(id, frame)| (*id == zone_id).then_some(frame));
    }
    result.class_frames.frame(ZoneClassKey::new(zone_id, class))
}

fn zone_result_from_retained(retained: &RetainedRenderZoneFrame) -> ZoneResult {
    ZoneResult {
        scene_frame: retained.scene_frame.clone(),
        scene_picture: retained.scene_picture,
        scene_frame_zone: retained.scene_frame_zone,
        display_zone_frames: retained.display_zone_frames.clone(),
        zone_canvases: retained.zone_canvases.clone(),
        zone_revisions: retained.zone_revisions.clone(),
        class_frames: retained.class_frames.clone(),
        scope_class_count: retained.scope_class_count,
        active_display_zone_ids: retained.active_display_zone_ids.clone(),
        led_sampling_strategy: LedSamplingStrategy::from_retained(&retained.led_sampling_strategy),
        producer_full_frame_copy: FullFrameCopyMetrics::default(),
        zone_composition_skips: 0,
        render_us: 0,
        sample_us: 0,
        scene_compose_us: 0,
        logical_layer_count: retained.logical_layer_count,
    }
}
