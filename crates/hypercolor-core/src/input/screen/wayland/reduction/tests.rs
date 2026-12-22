use std::num::{NonZeroU32, NonZeroUsize};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hypercolor_linux_gpu_interop::reduction::capture_textures;

use super::super::{
    CaptureExactRuntimeOwner, ScreenComputeCapacityPolicy, WaylandExactPublicationShared,
    WaylandPublicationSource, prepare_wayland_exact_runtime,
};
use super::{PreparedWaylandReduction, ReductionError};
use crate::input::screen::{
    CaptureBackendId, CaptureColorimetry, CaptureCursor, CaptureDamage, CaptureEpoch, CaptureFrame,
    CaptureFrameMetadata, CaptureGeometry, CapturePixelFormat, CaptureRotation, CaptureSourceId,
    CaptureStorage, CpuCaptureStorage, CpuReductionBatchJob, CpuReductionExecutor,
    InputPublicationDemandRevision, LedToneMapCalibration, PhysicalOrigin, PixelExtent, PixelRect,
    RegisteredScreenBranchDemand, ResolvedScreenBranchDemand, ResolvedScreenSourceConfig,
    ScreenAdmissionCapacity, ScreenAspectPolicy, ScreenBackendResourceIdentity,
    ScreenBranchPayload, ScreenExtentRequest, ScreenInputGraphGeneration, ScreenPlanBuilder,
    ScreenProcessingProfile, ScreenProcessingProfileConfig, ScreenPublicationExecutorRequest,
    ScreenPublicationHealth, ScreenPublicationKind, ScreenPublicationRequest,
    ScreenReductionFilter, ScreenResourceApi, ScreenSourceReflection, ScreenSourceSelector,
    ScreenUpscalePolicy, SourceScale,
};

struct Fixture {
    device: wgpu::Device,
    queue: wgpu::Queue,
    cpu: CpuReductionExecutor,
}

impl Fixture {
    fn new() -> Option<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let Ok(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        else {
            assert!(
                std::env::var_os("HYPERCOLOR_REQUIRE_GPU_TESTS").is_none(),
                "Vulkan adapter required"
            );
            return None;
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("synthetic Vulkan fixture");
        let cpu = CpuReductionExecutor::new(
            NonZeroUsize::new(4).expect("positive workers"),
            NonZeroU32::new(8).expect("positive tile height"),
        )
        .expect("CPU reduction worker pool");
        Some(Self { device, queue, cpu })
    }

    fn source(
        native: PixelExtent,
        rotation: CaptureRotation,
        crop: Option<PixelRect>,
    ) -> anyhow::Result<WaylandPublicationSource> {
        let geometry = CaptureGeometry::new(
            PhysicalOrigin::default(),
            native,
            native,
            rotation,
            crop,
            SourceScale::ONE,
        )?;
        let logical = rotation.apply_to_extent(crop.map_or(native, PixelRect::extent));
        let epoch = CaptureEpoch {
            source_id: CaptureSourceId::new("synthetic:wayland")?,
            topology_generation: 3,
            session_generation: 5,
        };
        Ok(WaylandPublicationSource {
            epoch,
            config: ResolvedScreenSourceConfig::new(
                geometry,
                logical,
                ScreenSourceReflection::None,
                CapturePixelFormat::Rgba8,
                CaptureColorimetry::SRGB,
                ScreenBackendResourceIdentity::new(
                    CaptureBackendId::Synthetic,
                    ScreenResourceApi::Cpu,
                    5,
                    3,
                ),
            ),
        })
    }

    fn demand(
        &self,
        source: &WaylandPublicationSource,
        target: [u32; 2],
        profile: ScreenProcessingProfile,
        kind: ScreenPublicationKind,
        hz: u32,
    ) -> anyhow::Result<ResolvedScreenBranchDemand> {
        let selector = ScreenSourceSelector::Exact(source.epoch.source_id.clone());
        Ok(RegisteredScreenBranchDemand::new(
            ScreenPublicationRequest::new(
                selector.clone(),
                kind,
                ScreenPublicationExecutorRequest::Cpu,
                ScreenExtentRequest::bounded(
                    NonZeroU32::new(target[0]),
                    NonZeroU32::new(target[1]),
                    ScreenUpscalePolicy::Allow,
                ),
                ScreenAspectPolicy::Cover,
                Arc::new(profile),
            ),
            NonZeroU32::new(hz).expect("valid frequency"),
        )
        .resolve_with_color_capabilities(&source.resolved(selector), self.cpu.capabilities())?)
    }

    fn upload(&self, texture: &wgpu::Texture, pixels: &[u8]) {
        self.queue.write_texture(
            texture.as_image_copy(),
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(texture.width() * 4),
                rows_per_image: None,
            },
            texture.size(),
        );
    }

    fn compare(
        &self,
        native: PixelExtent,
        rotation: CaptureRotation,
        crop: Option<PixelRect>,
        target: [u32; 2],
        profile: ScreenProcessingProfile,
        count: usize,
    ) -> anyhow::Result<()> {
        let source = Self::source(native, rotation, crop)?;
        let filter = profile.reduction_filter();
        let demand = self.demand(&source, target, profile, ScreenPublicationKind::Surface, 60)?;
        let mut builder = ScreenPlanBuilder::new();
        let plan = builder.prepare(
            [demand],
            InputPublicationDemandRevision::new(1),
            ScreenInputGraphGeneration::new(1),
            ScreenAdmissionCapacity::new(u64::MAX, u64::MAX),
        )?;
        let resolved = source.resolved(ScreenSourceSelector::Exact(source.epoch.source_id.clone()));
        let batch = self.cpu.prepare_batch(&resolved, plan.candidate_plan())?;
        assert_eq!(batch.len(), 1);
        let mut gpu = PreparedWaylandReduction::new(&self.device, &batch)?;
        let (width, height) = (native.width(), native.height());
        let pixels: Arc<[u8]> = (0..width * height)
            .flat_map(|n| n.wrapping_mul(0x9E37_79B9).to_le_bytes())
            .collect();
        let [texture, _] =
            capture_textures(&self.device, width, height, wgpu::TextureFormat::Rgba8Unorm)?;
        self.upload(&texture, &pixels);
        let epoch = source.epoch;
        let now = Instant::now();
        let frame = CaptureFrame::new(
            CaptureFrameMetadata {
                source_id: epoch.source_id,
                topology_generation: epoch.topology_generation,
                session_generation: epoch.session_generation,
                sequence: 11,
                captured_at: now,
                fresh_until: now + Duration::from_secs(1),
                geometry: source.config.geometry(),
                colorimetry: CaptureColorimetry::SRGB,
                cursor: CaptureCursor::default(),
            },
            CaptureStorage::Cpu(CpuCaptureStorage::new(
                pixels,
                CapturePixelFormat::Rgba8,
                i64::from(width) * 4,
                0,
            )),
            CaptureDamage::default(),
        )?;
        let descriptor = batch.descriptor(0).expect("one physical output");
        let mut output = vec![0; batch.output_byte_len(0).expect("output size")];
        let mut timings = [Vec::new(), Vec::new()];
        for round in 0..=count {
            let start = Instant::now();
            self.cpu.execute_batch(
                &batch,
                &frame,
                &mut [CpuReductionBatchJob::new(descriptor, &mut output)],
            )?;
            let cpu_time = start.elapsed();
            let start = Instant::now();
            let reduced = gpu
                .0
                .execute(&self.device, &self.queue, &texture, false, |_| true)?;
            let gpu_time = start.elapsed();
            let (index, actual) = reduced.iter().next().expect("mapped output");
            assert_eq!(index, 0);
            assert_eq!(actual.len(), output.len());
            let max_error = output.iter().zip(actual).map(|(a, b)| a.abs_diff(*b)).max();
            let tolerance = u8::from(filter != ScreenReductionFilter::Nearest);
            assert!(
                max_error.is_some_and(|error| error <= tolerance),
                "filter={filter:?}, rotation={rotation:?}, target={target:?}, error={max_error:?}"
            );
            if round != 0 {
                timings[0].push(cpu_time);
                timings[1].push(gpu_time);
            }
        }
        if count > 0 {
            let [cpu, gpu] = timings.map(|mut samples| {
                samples.sort_unstable();
                (samples[count / 2], samples[(count * 95).div_ceil(100) - 1])
            });
            eprintln!(
                "{width}x{height} -> {target:?} {count} pairs p50/p95 CPU {cpu:?} GPU {gpu:?} {} bytes",
                output.len()
            );
        }
        Ok(())
    }
}

#[test]
fn gpu_matches_cpu_for_every_transform_and_subpixel_cover() -> anyhow::Result<()> {
    let Some(fixture) = Fixture::new() else {
        return Ok(());
    };
    // Non-integer edges exercise the sum offsets. Reducing the same
    // source to one pixel also needs the intermediate folding dispatch.
    for target in [[4, 3], [1, 1]] {
        fixture.compare(
            PixelExtent::new(197, 149)?,
            CaptureRotation::Flipped180,
            None,
            target,
            ScreenProcessingProfile::new(ScreenProcessingProfileConfig {
                reduction_filter: ScreenReductionFilter::Area,
                ..Default::default()
            }),
            0,
        )?;
    }
    for rotation in [
        CaptureRotation::Identity,
        CaptureRotation::Clockwise90,
        CaptureRotation::Clockwise180,
        CaptureRotation::Clockwise270,
        CaptureRotation::Flipped,
        CaptureRotation::Flipped90,
        CaptureRotation::Flipped180,
        CaptureRotation::Flipped270,
    ] {
        for (filter, target, calibrated) in [
            (ScreenReductionFilter::Nearest, [9, 6], false),
            (ScreenReductionFilter::Bilinear, [37, 41], false),
            (ScreenReductionFilter::Area, [7, 5], false),
            (ScreenReductionFilter::Area, [9, 8], true),
            (ScreenReductionFilter::Area, [1, 1], false),
        ] {
            let mut profile = ScreenProcessingProfile::new(ScreenProcessingProfileConfig {
                reduction_filter: filter,
                target_pixel_format: if calibrated {
                    CapturePixelFormat::Bgra8
                } else {
                    CapturePixelFormat::Rgba8
                },
                ..Default::default()
            });
            if calibrated {
                profile = profile.with_led_tone_map(LedToneMapCalibration::try_new(
                    0.37, 0.38, 203.0, 406.0, 0.75,
                )?);
            }
            fixture.compare(
                PixelExtent::new(41, 29)?,
                rotation,
                Some(PixelRect::new(2, 3, 35, 19)?),
                target,
                profile,
                0,
            )?;
        }
    }
    Ok(())
}

#[test]
fn due_routes_publish_only_the_requested_planes_and_reuse_staging() -> anyhow::Result<()> {
    let Some(fixture) = Fixture::new() else {
        return Ok(());
    };
    let source = Fixture::source(PixelExtent::new(8, 4)?, CaptureRotation::Identity, None)?;
    let demand = |target, kind, hz| {
        fixture.demand(
            &source,
            target,
            ScreenProcessingProfile::default(),
            kind,
            hz,
        )
    };
    let zones = ScreenPublicationKind::Zones {
        columns: NonZeroU32::new(2).expect("two columns"),
        rows: NonZeroU32::MIN,
    };
    let demands = [
        demand([4, 2], ScreenPublicationKind::Surface, 2)?,
        demand([4, 2], zones, 1)?,
        demand([2, 1], ScreenPublicationKind::Surface, 1)?,
    ];
    let mut builder = ScreenPlanBuilder::new();
    let hub = builder.publication_hub();
    let revision = InputPublicationDemandRevision::new(1);
    let graph = ScreenInputGraphGeneration::new(1);
    let mut preparing = builder.prepare(
        demands,
        revision,
        graph,
        ScreenAdmissionCapacity::new(u64::MAX, u64::MAX),
    )?;
    let ticket = preparing.worker_ticket(&source.epoch.source_id)?;
    let (token, runtime) = prepare_wayland_exact_runtime(
        ticket,
        Some(&source),
        &WaylandExactPublicationShared::default(),
        ScreenComputeCapacityPolicy::UNBOUNDED,
    )?;
    let (mut runtime, _owner) = runtime.expect("executable routes");
    preparing.acknowledge(token)?;
    let armed = preparing
        .arm(builder.current().generation(), revision, graph)
        .unwrap_or_else(|failure| panic!("arm: {}", failure.error()));
    let committed = builder
        .commit(armed, revision, graph)
        .unwrap_or_else(|failure| panic!("commit: {}", failure.error()));
    committed
        .into_parts()
        .1
        .try_reclaim()
        .expect("no retired publications");
    runtime.bind_routes(&builder.committed_state())?;
    let fanout = runtime.fanout.as_mut().expect("bound fanout");
    assert_eq!(fanout.len(), 2);
    assert_eq!(fanout.branch_count(), 3);
    let mut gpu = PreparedWaylandReduction::new(&fixture.device, fanout.batch())?;
    let [texture, _] = capture_textures(&fixture.device, 8, 4, wgpu::TextureFormat::Rgba8Unorm)?;
    // Advance only the scheduler, keeping frame timestamps fresh without sleeps.
    let start = Instant::now() + Duration::from_secs(10);
    let mut publish = |ms, sequence, red| {
        fixture.upload(&texture, &[red, 71, 53, 0].repeat(32));
        fanout.publish_due(
            &hub,
            None,
            start + Duration::from_millis(ms),
            ScreenPublicationHealth::Healthy,
        )?;
        gpu.publish(
            &fixture.device,
            &fixture.queue,
            &texture,
            true,
            fanout,
            &hub,
            sequence,
            Instant::now(),
        )
    };
    assert!(matches!(
        publish(0, 0, 20),
        Err(ReductionError::Publication(_))
    ));
    assert_eq!(publish(0, 1, 31)?, 40);
    assert_eq!(publish(10, 2, 47)?, 0);
    assert_eq!(publish(510, 3, 59)?, 32);
    for branch in builder.current().branches() {
        let lease = hub.lease(branch.descriptor())?;
        let frame = lease.read().expect("first publication");
        let sequence = frame.native_sequence().get();
        match frame.payload() {
            ScreenBranchPayload::Surface(surface) => {
                let fast = surface.extent().width() == 4;
                assert_eq!(sequence, if fast { 3 } else { 1 });
                let color = [if fast { 59 } else { 31 }, 71, 53, 255];
                assert_eq!(surface.pixels(), color.repeat(if fast { 8 } else { 2 }));
            }
            ScreenBranchPayload::Zones(zones) => {
                assert_eq!(sequence, 1);
                assert_eq!(zones.colors().len(), 2);
            }
            _ => panic!("expected CPU publication"),
        }
    }
    assert_eq!(publish(1010, 4, 89)?, 40);
    for branch in builder.current().branches() {
        let lease = hub.lease(branch.descriptor())?;
        assert_eq!(lease.read().expect("new frame").native_sequence().get(), 4);
    }
    // A late frame can push the fanout deadline past the next worker tick.
    // Only the 2 Hz surface follows that tick. Both 1 Hz consumers wait.
    fanout.note_capture_tick(crate::input::screen::CaptureCadence::new(2)?);
    assert_eq!(
        gpu.publish(
            &fixture.device,
            &fixture.queue,
            &texture,
            true,
            fanout,
            &hub,
            5,
            Instant::now(),
        )?,
        32
    );
    for branch in builder.current().branches() {
        let lease = hub.lease(branch.descriptor())?;
        let sequence = lease.read().expect("published frame").native_sequence();
        let expected = if branch.requested_hz().get() == 2 {
            5
        } else {
            4
        };
        assert_eq!(sequence.get(), expected);
    }
    Ok(())
}

#[test]
#[ignore = "paired 4K synthetic CPU and Vulkan reduction benchmark"]
fn measure_wayland_reduction_and_readback() -> anyhow::Result<()> {
    let fixture = Fixture::new().expect("Vulkan adapter");
    for target in [[640, 360], [64, 36], [1, 1]] {
        fixture.compare(
            PixelExtent::new(3840, 2160)?,
            CaptureRotation::Identity,
            None,
            target,
            ScreenProcessingProfile::new(ScreenProcessingProfileConfig {
                reduction_filter: ScreenReductionFilter::Area,
                ..Default::default()
            }),
            20,
        )?;
    }
    Ok(())
}
