use std::borrow::Cow;
use std::sync::Arc;

use hypercolor_core::device::BackendManager;
use hypercolor_core::spatial::{SpatialEngine, SpatialPlanError};
use hypercolor_types::canvas::Canvas;
use hypercolor_types::event::ZoneColors;
use hypercolor_types::scene::{UnassignedBehavior, Zone, ZoneId};
use hypercolor_types::spatial::{Output, SpatialLayout};

#[cfg(feature = "wgpu")]
use super::pipeline_runtime::GpuFallbackSampling;
use super::pipeline_runtime::{
    CachedUnassignedOutput, UnassignedOutputCache, UnassignedOutputCacheKey,
};
use super::producer_queue::ProducerFrame;

pub(crate) struct UnassignedOutputPlanner<'a> {
    manager: &'a BackendManager,
    cache: &'a mut UnassignedOutputCache,
}

impl<'a> UnassignedOutputPlanner<'a> {
    pub(crate) fn new(manager: &'a BackendManager, cache: &'a mut UnassignedOutputCache) -> Self {
        Self { manager, cache }
    }

    pub(crate) fn plan(
        &mut self,
        layout: Arc<SpatialLayout>,
        behavior: &UnassignedBehavior,
        zones: &[Zone],
        zone_canvases: &[(ZoneId, ProducerFrame)],
    ) -> Result<UnassignedOutputPlan, SpatialPlanError> {
        // Registered again below whenever the fallback zone is GPU-backed.
        #[cfg(feature = "wgpu")]
        self.cache.set_gpu_fallback(None);
        if matches!(behavior, UnassignedBehavior::Hold) {
            return Ok(UnassignedOutputPlan {
                layout,
                appended_zones: UnassignedOutputZones::None,
            });
        }

        let cached = self.cached_unassigned_outputs(layout);
        if cached.zones.is_empty() {
            return Ok(UnassignedOutputPlan {
                layout: Arc::clone(&cached.source_layout),
                appended_zones: UnassignedOutputZones::None,
            });
        }

        let appended_zones = match behavior {
            UnassignedBehavior::Off => {
                UnassignedOutputZones::Cached(Arc::clone(&cached.black_zones))
            }
            UnassignedBehavior::Hold => UnassignedOutputZones::None,
            UnassignedBehavior::Fallback(zone_id) => {
                match self.fallback_zone_colors(*zone_id, zones, zone_canvases, &cached)? {
                    Some(zones) => UnassignedOutputZones::Owned(zones),
                    None => UnassignedOutputZones::Cached(Arc::clone(&cached.black_zones)),
                }
            }
        };

        Ok(UnassignedOutputPlan {
            layout: Arc::clone(&cached.merged_layout),
            appended_zones,
        })
    }

    fn cached_unassigned_outputs(&mut self, layout: Arc<SpatialLayout>) -> CachedUnassignedOutput {
        let key = UnassignedOutputCacheKey::new(&layout, self.manager.routing_mapping_generation());
        if let Some(cached) = self.cache.get(key) {
            return cached;
        }

        let unassigned_zones = self.manager.unassigned_output_zones(layout.as_ref());
        let merged_layout = if unassigned_zones.is_empty() {
            Arc::clone(&layout)
        } else {
            Arc::new(layout_with_unassigned_zones(
                layout.as_ref(),
                &unassigned_zones,
            ))
        };
        let black_zones = black_zone_colors(&unassigned_zones).into();
        self.cache.store(
            key,
            CachedUnassignedOutput {
                source_layout: layout,
                merged_layout,
                zones: unassigned_zones.into(),
                black_zones,
            },
        )
    }

    fn fallback_zone_colors(
        &mut self,
        fallback_zone_id: ZoneId,
        zones: &[Zone],
        zone_canvases: &[(ZoneId, ProducerFrame)],
        unassigned: &CachedUnassignedOutput,
    ) -> Result<Option<Vec<ZoneColors>>, SpatialPlanError> {
        let Some(fallback_zone) = zones
            .iter()
            .find(|zone| zone.id == fallback_zone_id && zone.display_target.is_none())
        else {
            return Ok(None);
        };
        let Some(fallback_frame) = zone_canvases
            .iter()
            .find(|(zone_id, _)| *zone_id == fallback_zone_id)
            .map(|(_, frame)| frame)
        else {
            return Ok(None);
        };
        // A GPU-backed zone never materializes on the CPU: its fallback
        // outputs ride the next LED dispatch against the zone's texture, and
        // this frame takes the colors the latest dispatch returned.
        #[cfg(feature = "wgpu")]
        if matches!(fallback_frame, ProducerFrame::GpuTexture(_)) {
            let engine = self.fallback_spatial_engine(
                fallback_zone,
                &unassigned.zones,
                fallback_frame.width(),
                fallback_frame.height(),
            )?;
            self.cache.set_gpu_fallback(Some(GpuFallbackSampling {
                zone_id: fallback_zone_id,
                engine,
            }));
            return Ok(self
                .cache
                .gpu_fallback_colors(fallback_zone_id, &unassigned.black_zones)
                .map(<[ZoneColors]>::to_vec));
        }
        let Some(fallback_canvas) = producer_frame_canvas(fallback_frame) else {
            return Ok(None);
        };
        let engine = self.fallback_spatial_engine(
            fallback_zone,
            &unassigned.zones,
            fallback_canvas.width(),
            fallback_canvas.height(),
        )?;
        Ok(Some(engine.sample(&fallback_canvas)))
    }

    /// The unassigned outputs laid out over a `width` x `height` image of
    /// the fallback zone, cached while that layout holds.
    fn fallback_spatial_engine(
        &mut self,
        fallback_zone: &Zone,
        unassigned_zones: &Arc<[Output]>,
        width: u32,
        height: u32,
    ) -> Result<SpatialEngine, SpatialPlanError> {
        if let Some(engine) = self.cache.fallback_spatial_engine(
            &fallback_zone.layout,
            unassigned_zones,
            width,
            height,
        ) {
            return Ok(engine);
        }

        let mut fallback_layout = fallback_zone.layout.clone();
        fallback_layout.zones = unassigned_zones.to_vec();
        fallback_layout.canvas_width = width;
        fallback_layout.canvas_height = height;

        let engine = SpatialEngine::try_new(fallback_layout)?;
        self.cache
            .store_fallback_spatial_engine(Arc::clone(unassigned_zones), engine.clone());
        Ok(engine)
    }
}

pub(crate) struct UnassignedOutputPlan {
    layout: Arc<SpatialLayout>,
    appended_zones: UnassignedOutputZones,
}

impl UnassignedOutputPlan {
    pub(crate) fn layout(&self) -> &Arc<SpatialLayout> {
        &self.layout
    }

    pub(crate) fn zones_for<'a>(&self, base: &'a [ZoneColors]) -> Cow<'a, [ZoneColors]> {
        if self.appended_zones.is_empty() {
            return Cow::Borrowed(base);
        }

        let mut zones = Vec::with_capacity(base.len().saturating_add(self.appended_zones.len()));
        zones.extend_from_slice(base);
        zones.extend_from_slice(self.appended_zones.as_slice());
        Cow::Owned(zones)
    }
}

enum UnassignedOutputZones {
    None,
    Cached(Arc<[ZoneColors]>),
    Owned(Vec<ZoneColors>),
}

impl UnassignedOutputZones {
    fn is_empty(&self) -> bool {
        match self {
            Self::None => true,
            Self::Cached(zones) => zones.is_empty(),
            Self::Owned(zones) => zones.is_empty(),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::None => 0,
            Self::Cached(zones) => zones.len(),
            Self::Owned(zones) => zones.len(),
        }
    }

    fn as_slice(&self) -> &[ZoneColors] {
        match self {
            Self::None => &[],
            Self::Cached(zones) => zones,
            Self::Owned(zones) => zones,
        }
    }
}

fn layout_with_unassigned_zones(
    layout: &SpatialLayout,
    unassigned_zones: &[Output],
) -> SpatialLayout {
    let mut zones = Vec::with_capacity(layout.zones.len().saturating_add(unassigned_zones.len()));
    zones.extend_from_slice(&layout.zones);
    zones.extend_from_slice(unassigned_zones);

    SpatialLayout {
        id: layout.id.clone(),
        name: layout.name.clone(),
        description: layout.description.clone(),
        canvas_width: layout.canvas_width,
        canvas_height: layout.canvas_height,
        zones,
        default_sampling_mode: layout.default_sampling_mode.clone(),
        default_edge_behavior: layout.default_edge_behavior,
        version: layout.version,
    }
}

fn black_zone_colors(zones: &[Output]) -> Vec<ZoneColors> {
    zones
        .iter()
        .map(|zone| ZoneColors {
            zone_id: zone.id.clone(),
            colors: vec![[0, 0, 0]; usize::try_from(zone.topology.led_count()).unwrap_or_default()],
        })
        .collect()
}

fn producer_frame_canvas(frame: &ProducerFrame) -> Option<Canvas> {
    match frame {
        ProducerFrame::Canvas(canvas) => Some(canvas.clone()),
        ProducerFrame::Surface(surface) => Some(Canvas::from_published_surface(surface)),
        ProducerFrame::ScreenPublication(_) => frame
            .clone()
            .into_cpu_render_frame()
            .map(|(canvas, _)| canvas),
        #[cfg(feature = "servo-gpu-import")]
        ProducerFrame::Gpu(_) => {
            frame.record_cpu_materialization_blocked();
            None
        }
        #[cfg(feature = "wgpu")]
        ProducerFrame::GpuTexture(_) => {
            frame.record_cpu_materialization_blocked();
            None
        }
    }
}

pub(crate) fn unassigned_behavior_generation(behavior: &UnassignedBehavior) -> u64 {
    match behavior {
        UnassignedBehavior::Off => 0,
        UnassignedBehavior::Hold => 1,
        UnassignedBehavior::Fallback(zone_id) => {
            let raw = zone_id.0.as_u128();
            2 ^ ((raw >> 64) as u64) ^ (raw as u64)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hypercolor_core::device::{BackendManager, SegmentRange};
    use hypercolor_types::canvas::Canvas;
    use hypercolor_types::device::DeviceId;
    use hypercolor_types::scene::{UnassignedBehavior, Zone, ZoneId, ZoneRole};
    use hypercolor_types::spatial::{
        EdgeBehavior, LedTopology, NormalizedPosition, Output, SamplingMode, SpatialLayout,
    };

    use super::UnassignedOutputPlanner;
    use crate::render_thread::pipeline_runtime::UnassignedOutputCache;
    use crate::render_thread::producer_queue::ProducerFrame;

    fn sample_layout(zone_ids: &[&str]) -> SpatialLayout {
        SpatialLayout {
            id: "layout".to_owned(),
            name: "layout".to_owned(),
            description: None,
            canvas_width: 1,
            canvas_height: 1,
            zones: zone_ids
                .iter()
                .map(|zone_id| Output {
                    id: (*zone_id).to_owned(),
                    name: (*zone_id).to_owned(),
                    device_id: "device".to_owned(),
                    zone_name: None,
                    position: NormalizedPosition::new(0.5, 0.5),
                    size: NormalizedPosition::new(1.0, 1.0),
                    rotation: 0.0,
                    scale: 1.0,
                    display_order: 0,
                    orientation: None,
                    topology: LedTopology::Point,
                    led_positions: vec![NormalizedPosition::new(0.5, 0.5)],
                    led_mapping: None,
                    sampling_mode: Some(SamplingMode::Nearest),
                    edge_behavior: Some(EdgeBehavior::Clamp),
                    shape: None,
                    shape_preset: None,
                    attachment: None,
                    brightness: None,
                })
                .collect(),
            default_sampling_mode: SamplingMode::Nearest,
            default_edge_behavior: EdgeBehavior::Clamp,
            version: 1,
        }
    }

    fn render_zone(id: ZoneId, layout: SpatialLayout) -> Zone {
        Zone {
            audio: hypercolor_types::scene::ZoneAudio::Rig,
            id,
            name: "fallback".to_owned(),
            description: None,
            layers: Vec::new(),
            layout,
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
    fn unassigned_output_plan_appends_black_zones_for_off_behavior() {
        let mut manager = BackendManager::new();
        let device_id = DeviceId::new();
        manager.map_device_with_segment(
            "usb:unassigned",
            "mock",
            device_id,
            Some(SegmentRange::new(0, 2)),
        );

        let mut cache = UnassignedOutputCache::default();
        let plan = UnassignedOutputPlanner::new(&manager, &mut cache)
            .plan(
                Arc::new(sample_layout(&[])),
                &UnassignedBehavior::Off,
                &[],
                &[],
            )
            .expect("black output should not require a sampling plan");
        let zones = plan.zones_for(&[]);

        assert_eq!(plan.layout().zones.len(), 1);
        assert_eq!(plan.layout().zones[0].device_id, "usb:unassigned");
        assert_eq!(zones.len(), 1);
        assert_eq!(zones[0].colors, vec![[0, 0, 0]; 2]);
    }

    #[test]
    fn unassigned_output_cache_reuses_zone_metadata_for_stable_mapping() {
        let mut manager = BackendManager::new();
        let device_id = DeviceId::new();
        manager.map_device_with_segment(
            "usb:unassigned",
            "mock",
            device_id,
            Some(SegmentRange::new(0, 2)),
        );

        let layout = Arc::new(sample_layout(&[]));
        let mut cache = UnassignedOutputCache::default();
        let first = UnassignedOutputPlanner::new(&manager, &mut cache)
            .cached_unassigned_outputs(Arc::clone(&layout));
        let second =
            UnassignedOutputPlanner::new(&manager, &mut cache).cached_unassigned_outputs(layout);

        assert!(Arc::ptr_eq(&first.zones, &second.zones));
        assert!(Arc::ptr_eq(&first.black_zones, &second.black_zones));
        assert!(Arc::ptr_eq(&first.merged_layout, &second.merged_layout));
    }

    #[test]
    fn unassigned_output_plan_borrows_base_zones_without_cloning_when_no_unassigned_appended() {
        let manager = BackendManager::new();
        let layout = Arc::new(sample_layout(&["zone-a"]));
        let base = vec![hypercolor_types::event::ZoneColors {
            zone_id: "zone-a".to_owned(),
            colors: vec![[12, 34, 56]],
        }];

        let mut cache = UnassignedOutputCache::default();
        for behavior in [UnassignedBehavior::Hold, UnassignedBehavior::Off] {
            let plan = UnassignedOutputPlanner::new(&manager, &mut cache)
                .plan(Arc::clone(&layout), &behavior, &[], &[])
                .expect("plan with no unassigned outputs should succeed");
            let zones = plan.zones_for(&base);
            assert!(
                matches!(zones, std::borrow::Cow::Borrowed(slice) if std::ptr::eq(slice, base.as_slice())),
                "expected zero-clone Cow::Borrowed for {behavior:?}"
            );
        }
    }

    #[test]
    fn unassigned_output_plan_samples_fallback_zone_canvas() {
        let mut manager = BackendManager::new();
        let device_id = DeviceId::new();
        manager.map_device_with_segment(
            "usb:unassigned",
            "mock",
            device_id,
            Some(SegmentRange::new(0, 2)),
        );

        let zone_id = ZoneId::new();
        let fallback_canvas = Canvas::from_rgba(&[255, 0, 0, 255], 1, 1);
        let authored_zones = vec![render_zone(zone_id, sample_layout(&[]))];
        let zone_canvases = vec![(zone_id, ProducerFrame::Canvas(fallback_canvas))];
        let source_layout = Arc::new(sample_layout(&[]));
        let mut cache = UnassignedOutputCache::default();
        let plan = UnassignedOutputPlanner::new(&manager, &mut cache)
            .plan(
                Arc::clone(&source_layout),
                &UnassignedBehavior::Fallback(zone_id),
                &authored_zones,
                &zone_canvases,
            )
            .expect("fallback layout should be addressable");
        let zone_colors = plan.zones_for(&[]);

        assert_eq!(zone_colors.len(), 1);
        assert_eq!(zone_colors[0].colors, vec![[255, 0, 0]; 2]);

        let cached = UnassignedOutputPlanner::new(&manager, &mut cache)
            .cached_unassigned_outputs(Arc::clone(&source_layout));
        let first_sampling_plan = cache
            .fallback_spatial_engine(&authored_zones[0].layout, &cached.zones, 1, 1)
            .expect("fallback engine should be cached")
            .sampling_plan();

        UnassignedOutputPlanner::new(&manager, &mut cache)
            .plan(
                source_layout,
                &UnassignedBehavior::Fallback(zone_id),
                &authored_zones,
                &zone_canvases,
            )
            .expect("cached fallback layout should remain addressable");
        let second_sampling_plan = cache
            .fallback_spatial_engine(&authored_zones[0].layout, &cached.zones, 1, 1)
            .expect("fallback engine should remain cached")
            .sampling_plan();

        assert!(Arc::ptr_eq(&first_sampling_plan, &second_sampling_plan));

        // A source layout that only changed identity (a transition's routing
        // layout, say) keeps the fallback engine and its plan identity.
        UnassignedOutputPlanner::new(&manager, &mut cache)
            .plan(
                Arc::new(sample_layout(&[])),
                &UnassignedBehavior::Fallback(zone_id),
                &authored_zones,
                &zone_canvases,
            )
            .expect("an equal source layout should remain addressable");
        let third_sampling_plan = cache
            .fallback_spatial_engine(&authored_zones[0].layout, &cached.zones, 1, 1)
            .expect("fallback engine should survive a new layout identity")
            .sampling_plan();

        assert!(Arc::ptr_eq(&first_sampling_plan, &third_sampling_plan));
    }
}
