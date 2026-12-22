use std::num::{NonZeroU32, NonZeroU64};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use super::{
    AdoptionAuthority, AdoptionWaitError, AnalysisEvent, AnalysisExchange, CaptureCallbackMetrics,
    CaptureExactCommand, CaptureFormatRequest, ChunkDropReason, CopyStats, DoubleBuffer,
    FormatOffer, NegotiatedFormat, NegotiatedVideoFormat, PackedVideoFormat,
    PendingPipeWireAdoption, PipeWireFormatAcknowledgment, PipeWireFormatState, PipeWireLoopExit,
    RestoreTokenSink, SharedSettings, SpaChunkView, UnavailablePark, VersionedCaptureSettings,
    WaylandAnalysisState, WaylandCaptureActivity, WaylandCaptureUserData, WaylandCaptureWorker,
    WaylandExactPublicationShared, WaylandScreenCaptureInput, WaylandSourceMetadata,
    WaylandTopologySignature, commit_if_authorized, convert_packed_to_rgba, decode_chunk,
    format_matches, initial_worker_demand, park_unavailable_worker, prepare_wayland_exact_runtime,
    publish_unexpected_exit_status, request_active_worker_demand, set_worker_demand,
    settle_pipewire_restoration, unavailable_format_outcome, wait_for_adoption_result,
    worker_demand_epoch, worker_demanded,
};
use crate::input::screen::adapter::{CaptureSessionAuthority, reap_capture_exact_runtimes};
use crate::input::screen::{
    CaptureBackendId, CaptureColorimetry, CaptureConfig, CaptureEpoch, CaptureFrame,
    CaptureFrameError, CaptureRotation, CaptureSourceId, InputPublicationDemandRevision,
    MAX_REPRESENTABLE_CAPTURE_FPS, PhysicalOrigin, PixelExtent, PixelRect, RawCaptureSurface,
    RegisteredScreenBranchDemand, ResolvedScreenBranchDemand, ScreenAdmissionCapacity,
    ScreenAspectPolicy, ScreenBranchPayload, ScreenByteAdmissionCoordinator, ScreenCaptureDemand,
    ScreenComputeCapacityPolicy, ScreenExtentRequest, ScreenInputGraphGeneration,
    ScreenPlanBuilder, ScreenProcessingProfile, ScreenPublicationExecutorRequest,
    ScreenPublicationKind, ScreenPublicationRequest, ScreenResourceApi, ScreenResourceKind,
    ScreenSourceSelector, ScreenUpscalePolicy, ScreenWorkerBindingState, SourceScale,
};
use crate::input::{SourceIssue, SourceKind, SourceState, SourceStatusReporter};

fn settings(session_generation: u64) -> Arc<SharedSettings> {
    let publication = Arc::new(Mutex::new(WaylandCaptureActivity::default()));
    let exact = Arc::new(WaylandExactPublicationShared::default());
    let mut reservation = None;
    for _ in 0..session_generation {
        reservation = Some(exact.reserve_authority().expect("test authority reserves"));
    }
    let reservation = reservation.expect("test session generation is nonzero");
    assert_eq!(reservation.authority().generation(), session_generation);
    drop(
        exact
            .activate_reserved_authority(reservation)
            .expect("test authority activates"),
    );
    Arc::new(SharedSettings {
        values: Arc::new(VersionedCaptureSettings::new(
            CaptureConfig::default(),
            active_demand(),
        )),
        admission_coordinator: ScreenByteAdmissionCoordinator::default(),
        compute_capacity_policy: ScreenComputeCapacityPolicy::UNBOUNDED,
        topology_generation: 0.into(),
        topology: Mutex::new(None),
        session_guard: Mutex::new(()),
        publication,
        exact,
    })
}

#[test]
fn adapter_and_wayland_settings_share_capture_state() {
    let input = WaylandScreenCaptureInput::new(CaptureConfig::default());
    let settings = input.shell.adapter.settings_handle();
    let publication = input.shell.adapter.activity_handle();
    let exact = input.shell.adapter.exact_state_handle();

    assert!(Arc::ptr_eq(&settings, &input.settings.values));
    assert!(Arc::ptr_eq(&publication, &input.settings.publication));
    assert!(Arc::ptr_eq(&exact, &input.settings.exact));
}

#[test]
fn portal_pending_worker_retirement_does_not_wait_for_picker_exit() {
    let mut input = WaylandScreenCaptureInput::new(CaptureConfig::default());
    let (command_tx, _command_rx) = super::loop_channel();
    let (start_tx, _start_rx) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let portal_pending = Arc::new(AtomicBool::new(true));
    let demand_state = Arc::new(AtomicU64::new(initial_worker_demand(false)));
    let session_generation = Arc::new(AtomicU64::new(1));
    let (started_tx, started_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let join_handle = thread::spawn(move || {
        started_tx.send(()).expect("test worker reports startup");
        release_rx.recv().expect("test releases portal picker");
    });
    assert!(
        input
            .shell
            .adapter
            .install_worker_for_test(WaylandCaptureWorker {
                command_tx,
                start_tx,
                join_handle: Some(join_handle),
                cancel: Arc::clone(&cancel),
                portal_pending,
                demand_state,
                status_writer: None,
                session_generation,
                settings: Arc::clone(&input.settings),
            })
            .is_ok()
    );
    started_rx.recv().expect("portal worker is running");
    let (returned_tx, returned_rx) = mpsc::sync_channel(0);

    thread::spawn(move || {
        input.shutdown_worker();
        assert!(input.shell.adapter.active_worker().is_none());
        assert!(input.shell.adapter.can_install_successor());
        returned_tx.send(()).expect("retirement reports completion");
    });

    returned_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("portal retirement returns before picker exit");
    assert!(cancel.load(Ordering::Acquire));
    release_tx.send(()).expect("portal worker may exit");
}

fn source_id(value: &str) -> CaptureSourceId {
    CaptureSourceId::new(Arc::<str>::from(value)).expect("test source id is valid")
}

fn extent(width: u32, height: u32) -> PixelExtent {
    PixelExtent::new(width, height).expect("test extent is valid")
}

fn active_demand() -> ScreenCaptureDemand {
    ScreenCaptureDemand::active()
}

fn format_offer(width: u32, height: u32, target_fps: u32) -> FormatOffer {
    FormatOffer::new(CaptureFormatRequest {
        width,
        height,
        target_fps,
    })
    .expect("test format offer is valid")
}

fn negotiated_format(width: u32, height: u32, target_fps: u32) -> NegotiatedVideoFormat {
    NegotiatedVideoFormat {
        width,
        height,
        format: PackedVideoFormat::Rgba,
        framerate: hypercolor_pipewire_interop::VideoFraction {
            numerator: target_fps,
            denominator: 1,
        },
    }
}

fn pending_adoption(id: u64, offer: FormatOffer) -> PendingPipeWireAdoption {
    pending_adoption_with_done(id, offer).0
}

fn pending_adoption_with_done(
    id: u64,
    offer: FormatOffer,
) -> (PendingPipeWireAdoption, mpsc::Receiver<Result<(), String>>) {
    let (_analysis_adoption, analysis) =
        crate::input::screen::adapter::begin_capture_settings_adoption::<(), bool>(());
    let (done, done_rx) = mpsc::sync_channel(1);
    (
        PendingPipeWireAdoption {
            id,
            offer,
            analysis,
            done,
            authority: Arc::new(AdoptionAuthority::default()),
        },
        done_rx,
    )
}

fn source(
    session_generation: u64,
    origin: PhysicalOrigin,
    logical_extent: PixelExtent,
) -> WaylandSourceMetadata {
    WaylandSourceMetadata {
        signature: WaylandTopologySignature {
            source_id: source_id("wayland:portal:stable"),
            origin,
            logical_extent: Some(logical_extent),
            native_extent: None,
            transform: CaptureRotation::Identity,
        },
        session_generation,
        topology: None,
        portal_scale: None,
    }
}

fn capture_raw(
    state: &mut WaylandAnalysisState,
    width: u32,
    height: u32,
    fill: u8,
) -> CaptureFrame<RawCaptureSurface> {
    capture_raw_with_transform(state, width, height, fill, CaptureRotation::Identity)
}

fn capture_raw_with_transform(
    state: &mut WaylandAnalysisState,
    width: u32,
    height: u32,
    fill: u8,
    transform: CaptureRotation,
) -> CaptureFrame<RawCaptureSurface> {
    let plane_len = usize::try_from(width)
        .expect("test width fits usize")
        .checked_mul(usize::try_from(height).expect("test height fits usize"))
        .and_then(|pixels| pixels.checked_mul(4))
        .expect("test plane length fits usize");
    let mut plane = state
        .plane_pool()
        .try_acquire(plane_len)
        .expect("test plane allocation succeeds");
    plane.resize(plane_len, fill);
    state
        .capture_frame(
            Instant::now(),
            width,
            height,
            None,
            transform,
            super::rgba_storage(width, plane.freeze()),
            CaptureColorimetry::SRGB,
        )
        .expect("test frame is valid")
}

fn exact_demand(
    source: &super::WaylandPublicationSource,
    exact: &WaylandExactPublicationShared,
    kind: ScreenPublicationKind,
) -> ResolvedScreenBranchDemand {
    let executor = exact
        .cpu_executor
        .executor()
        .expect("test CPU executor prepares");
    RegisteredScreenBranchDemand::new(
        ScreenPublicationRequest::new(
            ScreenSourceSelector::Exact(source.epoch.source_id.clone()),
            kind,
            ScreenPublicationExecutorRequest::Cpu,
            ScreenExtentRequest::bounded(
                NonZeroU32::new(4),
                NonZeroU32::new(2),
                ScreenUpscalePolicy::Never,
            ),
            ScreenAspectPolicy::Contain,
            Arc::new(ScreenProcessingProfile::default()),
        ),
        NonZeroU32::new(60).expect("test cadence is nonzero"),
    )
    .resolve_with_color_capabilities(
        &source.resolved(ScreenSourceSelector::Exact(source.epoch.source_id.clone())),
        executor.capabilities(),
    )
    .expect("test exact branch resolves")
}

fn rgba_view(
    data: &[u8],
    offset: usize,
    size: usize,
    stride: i32,
    width: u32,
    height: u32,
) -> SpaChunkView<'_> {
    SpaChunkView::new(
        data,
        offset,
        size,
        stride,
        width,
        height,
        PackedVideoFormat::Rgba,
        None,
        CaptureRotation::Identity,
    )
}

#[test]
fn physical_topology_advances_for_extent_transform_and_source_changes() {
    let settings = settings(7);
    let physical_origin = PhysicalOrigin { x: -1920, y: 0 };
    let mut first_worker = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(7, physical_origin, extent(2, 1)),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");

    let first = capture_raw(&mut first_worker, 4, 2, 1);
    let resized = capture_raw(&mut first_worker, 2, 1, 2);
    assert_eq!(first.metadata().topology_generation, 1);
    assert_eq!(resized.metadata().topology_generation, 2);
    assert_eq!(resized.metadata().geometry.native_extent(), extent(2, 1));
    assert_eq!(resized.metadata().geometry.storage_extent(), extent(2, 1));

    let stable = capture_raw(&mut first_worker, 2, 1, 3);
    assert_eq!(stable.metadata().topology_generation, 2);

    let transformed =
        capture_raw_with_transform(&mut first_worker, 2, 1, 4, CaptureRotation::Clockwise90);
    assert_eq!(transformed.metadata().topology_generation, 3);
    assert_eq!(
        transformed.metadata().geometry.source_scale(),
        SourceScale::ONE,
        "half a logical pixel cannot describe the rotated width"
    );

    let next_session = settings.begin_session();
    let mut successor = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(next_session, physical_origin, extent(2, 1)),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");
    let restarted = capture_raw(&mut successor, 2, 1, 5);
    assert_eq!(restarted.metadata().topology_generation, 4);
    assert_eq!(restarted.metadata().geometry.native_extent(), extent(2, 1));

    let mut moved_source = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(
            next_session,
            PhysicalOrigin { x: 0, y: -1080 },
            extent(2, 1),
        ),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");
    let moved = capture_raw(&mut moved_source, 2, 1, 6);
    assert_eq!(moved.metadata().topology_generation, 5);
    assert_eq!(moved.metadata().geometry.native_extent(), extent(2, 1));
}

#[test]
fn exact_publication_source_is_stable_until_capture_identity_changes() {
    let settings = settings(31);
    let mut worker = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(31, PhysicalOrigin { x: -2560, y: 0 }, extent(2560, 1440)),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");

    let first = capture_raw(&mut worker, 16, 9, 7);
    let first_revision = settings.exact.resolution_revision();
    let publication = settings
        .exact
        .source()
        .expect("first capture resolves an exact publication source");

    assert_eq!(first_revision, 1);
    assert_eq!(publication.epoch.source_id, first.metadata().source_id);
    assert!(publication.matches_selector(&ScreenSourceSelector::Configured));
    assert!(publication.matches_selector(&ScreenSourceSelector::Primary));
    assert!(publication.matches_selector(&ScreenSourceSelector::Exact(
        publication.epoch.source_id.clone()
    )));
    assert!(
        !publication.matches_selector(&ScreenSourceSelector::Exact(source_id(
            "wayland:portal:other"
        )))
    );
    assert_eq!(
        publication.config.geometry().storage_extent(),
        extent(16, 9)
    );
    assert_eq!(publication.config.logical_extent(), extent(2560, 1440));
    assert_eq!(
        publication.config.resources().backend(),
        &CaptureBackendId::PipeWire
    );
    assert_eq!(
        publication.config.resources().api(),
        &ScreenResourceApi::Cpu
    );

    capture_raw(&mut worker, 16, 9, 8);
    assert_eq!(
        settings.exact.resolution_revision(),
        first_revision,
        "pixel contents and sequence changes do not invalidate prepared resources"
    );

    capture_raw(&mut worker, 2, 1, 9);
    assert!(settings.exact.resolution_revision() > first_revision);
}

#[test]
fn exact_box_list_mutation_preserves_node_exactness_and_iterative_cleanup() {
    let mut values = crate::input::screen::ExactBoxList::default();
    for value in 0_u64..10_000 {
        values.push_boxed(crate::input::screen::ExactBoxList::boxed_node(value));
    }

    assert_eq!(values.iter().count(), 10_000);
    values.retain(|value| *value % 2 == 0);
    assert_eq!(values.iter().count(), 5_000);
    for value in values.iter_mut() {
        *value += 1;
    }
    assert!(values.iter().all(|value| value % 2 == 1));

    values.clear();
    assert_eq!(values.iter().count(), 0);
}

#[test]
fn cpu_executor_is_shared_across_exact_plan_generations() {
    let exact = WaylandExactPublicationShared::default();
    let first = exact
        .cpu_executor
        .executor()
        .expect("test CPU executor prepares");

    for _ in 0..100 {
        let next = exact
            .cpu_executor
            .executor()
            .expect("test CPU executor is reused");
        assert!(Arc::ptr_eq(&first, &next));
    }
}

fn assert_retired_publication(
    worker: &mut WaylandAnalysisState,
    hub: &super::ScreenPublicationHub,
    binding: &super::ScreenWorkerBinding,
    frame: &CaptureFrame<RawCaptureSurface>,
) {
    let cancel = AtomicBool::new(false);
    let runtime = worker
        .exact_runtimes
        .iter_mut()
        .find(|runtime| runtime.binding.is_same(binding))
        .expect("the worker still holds the replaced plan");
    let fanout = runtime.fanout.as_mut().expect("runtime was bound");
    let now = Instant::now() + Duration::from_secs(1);
    let health = super::ScreenPublicationHealth::Healthy;
    let rejected = fanout
        .publish_due(hub, Some(frame), now, health)
        .expect_err("the hub rejects a late frame");
    let reduced = fanout
        .publish_prereduced_physical(hub, 0, &[0; 4 * 2 * 4], 4, now, now, health)
        .expect_err("the hub rejects a late reduction");
    let malformed = fanout
        .publish_prereduced_physical(hub, 0, &[], 4, now, now, health)
        .expect_err("invalid pixels still fail validation");
    assert!(runtime.is_retired_publication(hub, &cancel, &rejected.into()));
    assert!(runtime.is_retired_publication(hub, &cancel, &reduced.into()));
    assert!(!runtime.is_retired_publication(hub, &cancel, &malformed.into()));
}

#[test]
fn exact_runtime_publishes_surface_and_zones_from_one_captured_frame() {
    let settings = settings(73);
    let cancel = AtomicBool::new(false);
    let mut worker = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(73, PhysicalOrigin::default(), extent(4, 2)),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");
    let frame = capture_raw(&mut worker, 4, 2, 19);
    let source = settings
        .exact
        .source()
        .expect("captured frame resolves the publication source");
    let demands = [
        exact_demand(&source, &settings.exact, ScreenPublicationKind::Surface),
        exact_demand(
            &source,
            &settings.exact,
            ScreenPublicationKind::Zones {
                columns: NonZeroU32::new(2).expect("test grid width is nonzero"),
                rows: NonZeroU32::MIN,
            },
        ),
    ];
    let retained_demands = [demands[0].clone()];
    let mixed_demands = demands.clone();
    let mut builder = ScreenPlanBuilder::new();
    let hub = builder.publication_hub();
    settings.exact.install_hub(Arc::clone(&hub));
    let revision = InputPublicationDemandRevision::new(1);
    let graph_generation = ScreenInputGraphGeneration::new(1);
    let mut preparing = builder
        .prepare(
            demands,
            revision,
            graph_generation,
            ScreenAdmissionCapacity::new(u64::MAX, u64::MAX),
        )
        .expect("test exact plan prepares");
    let ticket = preparing
        .worker_ticket(&source.epoch.source_id)
        .expect("test source owns an exact worker ticket");
    let (token, runtime) = prepare_wayland_exact_runtime(
        ticket,
        Some(&source),
        &settings.exact,
        ScreenComputeCapacityPolicy::UNBOUNDED,
    )
    .expect("Wayland exact runtime prepares");
    let (runtime, owned_source) = runtime.expect("test plan owns exact branches");
    worker
        .exact_runtimes
        .push_boxed(super::WaylandExactRuntimes::boxed_node(runtime));
    settings
        .exact
        .register_test_owned_source(crate::input::screen::ExactBoxList::boxed_node(owned_source));
    preparing
        .acknowledge(token)
        .expect("exact worker token belongs to the candidate plan");
    let armed = preparing
        .arm(builder.current().generation(), revision, graph_generation)
        .unwrap_or_else(|failure| panic!("test exact plan arms: {}", failure.error()));
    let committed = builder
        .commit(armed, revision, graph_generation)
        .unwrap_or_else(|failure| panic!("test exact plan commits: {}", failure.error()));
    let (_, retirement) = committed.into_parts();
    retirement
        .try_reclaim()
        .expect("initial plan has no observed retired publications");
    let initial_generation = builder.current().generation();

    worker
        .publish_exact(&frame, &cancel)
        .expect("captured frame fans out into exact publications");

    let plan = builder.current();
    assert_eq!(plan.branches().len(), 2);
    let mut surface_seen = false;
    let mut zones_seen = false;
    for branch in plan.branches() {
        let publication = hub
            .lease(branch.descriptor())
            .expect("committed branch has a lease")
            .read()
            .expect("first captured frame publishes every branch");
        match publication.payload() {
            ScreenBranchPayload::Surface(surface) => {
                surface_seen = true;
                assert_eq!(surface.extent(), extent(4, 2));
                assert_eq!(surface.pixels().len(), 32);
            }
            ScreenBranchPayload::Zones(zones) => {
                zones_seen = true;
                assert_eq!(zones.columns(), NonZeroU32::new(2).expect("nonzero"));
                assert_eq!(zones.rows(), NonZeroU32::MIN);
                assert_eq!(zones.colors().len(), 2);
            }
            ScreenBranchPayload::GpuSurface(_) | ScreenBranchPayload::NativeWork(_) => {
                panic!("Wayland exact CPU runtime cannot publish a GPU surface")
            }
        }
    }
    assert!(surface_seen && zones_seen);
    drop(plan);

    let retained_revision = revision.next().expect("test revision advances");
    let mut retained_preparing = builder
        .prepare(
            retained_demands,
            retained_revision,
            graph_generation,
            ScreenAdmissionCapacity::new(u64::MAX, u64::MAX),
        )
        .expect("retained-only successor plan prepares");
    let retained_ticket = retained_preparing
        .worker_ticket(&source.epoch.source_id)
        .expect("retained source owns a successor worker ticket");
    assert!(
        retained_ticket
            .required_minimums()
            .iter()
            .all(|minimum| { minimum.resource() != ScreenResourceKind::ProcessingProfileState })
    );
    let (retained_token, retained_runtime) = prepare_wayland_exact_runtime(
        retained_ticket,
        Some(&source),
        &settings.exact,
        ScreenComputeCapacityPolicy::UNBOUNDED,
    )
    .expect("retained-only Wayland exact runtime prepares");
    let (retained_runtime, retained_owned_source) =
        retained_runtime.expect("retained-only plan owns an exact runtime");
    assert!(
        retained_token
            .exact_ledger()
            .resources()
            .iter()
            .any(|resource| { resource.name().as_ref() == "wayland-cpu-fanout" })
    );
    let retained_runtime_binding = retained_token.binding().clone();
    worker
        .exact_runtimes
        .push_boxed(super::WaylandExactRuntimes::boxed_node(retained_runtime));
    settings
        .exact
        .register_test_owned_source(crate::input::screen::ExactBoxList::boxed_node(
            retained_owned_source,
        ));
    retained_preparing
        .acknowledge(retained_token)
        .expect("retained-only token belongs to the successor plan");
    // Cleanup for an older plan can arrive while its successor awaits commit.
    let reap_and_check = |worker: &mut WaylandAnalysisState, expected| {
        reap_capture_exact_runtimes(
            CaptureSessionAuthority::new(source.epoch.session_generation),
            &mut worker.exact_runtimes,
            &settings.exact,
        );
        assert_eq!(worker.exact_runtimes.iter().count(), expected);
        assert_eq!(settings.exact.owned_source_count(), expected);
    };
    reap_and_check(&mut worker, 2);
    let armed = retained_preparing
        .arm(
            builder.current().generation(),
            retained_revision,
            graph_generation,
        )
        .unwrap_or_else(|failure| panic!("retained-only plan arms: {}", failure.error()));
    reap_and_check(&mut worker, 2);
    let committed = builder
        .commit(armed, retained_revision, graph_generation)
        .unwrap_or_else(|failure| panic!("retained-only plan commits: {}", failure.error()));
    let (_, retained_retirement) = committed.into_parts();
    let retained_generation = builder.current().generation();
    assert!(
        builder
            .committed_state()
            .owns_runtime_binding(&retained_runtime_binding)
    );
    assert_eq!(
        retained_runtime_binding.state(),
        ScreenWorkerBindingState::Retired
    );
    reap_and_check(&mut worker, 1);

    let retained_frame = capture_raw(&mut worker, 4, 2, 29);
    worker
        .publish_exact(&retained_frame, &cancel)
        .expect("retained-only runtime publishes through inherited branch authority");
    let retained_plan = builder.current();
    assert_eq!(retained_plan.branches().len(), 1);
    let retained_publication = hub
        .lease(retained_plan.branches()[0].descriptor())
        .expect("retained surface has a lease")
        .read()
        .expect("retained surface receives the second frame");
    assert_eq!(
        retained_publication.native_sequence(),
        NonZeroU64::new(2).expect("test sequence is nonzero")
    );
    assert_eq!(retained_publication.plan_generation(), retained_generation);
    assert_eq!(
        retained_publication.worker_plan_generation(),
        initial_generation
    );
    drop(retained_publication);
    drop(retained_plan);

    let mixed_revision = retained_revision.next().expect("test revision advances");
    let mut mixed_preparing = builder
        .prepare(
            mixed_demands,
            mixed_revision,
            graph_generation,
            ScreenAdmissionCapacity::new(u64::MAX, u64::MAX),
        )
        .expect("mixed retained and added plan prepares");
    let mixed_ticket = mixed_preparing
        .worker_ticket(&source.epoch.source_id)
        .expect("mixed successor owns a worker ticket");
    let (mixed_token, mixed_runtime) = prepare_wayland_exact_runtime(
        mixed_ticket,
        Some(&source),
        &settings.exact,
        ScreenComputeCapacityPolicy::UNBOUNDED,
    )
    .expect("mixed retained and added Wayland runtime prepares");
    let (mixed_runtime, mixed_owned_source) =
        mixed_runtime.expect("mixed plan owns an exact runtime");
    let mixed_runtime_binding = mixed_token.binding().clone();
    worker
        .exact_runtimes
        .push_boxed(super::WaylandExactRuntimes::boxed_node(mixed_runtime));
    settings
        .exact
        .register_test_owned_source(crate::input::screen::ExactBoxList::boxed_node(
            mixed_owned_source,
        ));
    mixed_preparing
        .acknowledge(mixed_token)
        .expect("mixed worker token belongs to the successor plan");
    let armed = mixed_preparing
        .arm(
            builder.current().generation(),
            mixed_revision,
            graph_generation,
        )
        .unwrap_or_else(|failure| panic!("mixed successor plan arms: {}", failure.error()));
    let committed = builder
        .commit(armed, mixed_revision, graph_generation)
        .unwrap_or_else(|failure| panic!("mixed successor plan commits: {}", failure.error()));
    let (_, mixed_retirement) = committed.into_parts();
    let mixed_generation = builder.current().generation();
    assert!(
        builder
            .committed_state()
            .owns_runtime_binding(&mixed_runtime_binding)
    );
    assert_retired_publication(
        &mut worker,
        &hub,
        &retained_runtime_binding,
        &retained_frame,
    );
    reap_and_check(&mut worker, 1);

    let mixed_frame = capture_raw(&mut worker, 4, 2, 31);
    worker
        .publish_exact(&mixed_frame, &cancel)
        .expect("mixed runtime publishes retained and added branches atomically");
    let mixed_plan = builder.current();
    assert_eq!(mixed_plan.branches().len(), 2);
    for branch in mixed_plan.branches() {
        let publication = hub
            .lease(branch.descriptor())
            .expect("mixed branch has a lease")
            .read()
            .expect("mixed branch receives the third frame");
        assert_eq!(
            publication.native_sequence(),
            NonZeroU64::new(3).expect("test sequence is nonzero")
        );
        assert_eq!(publication.plan_generation(), mixed_generation);
        match publication.payload() {
            ScreenBranchPayload::Surface(_) => {
                assert_eq!(publication.worker_plan_generation(), initial_generation);
            }
            ScreenBranchPayload::Zones(_) => {
                assert_eq!(publication.worker_plan_generation(), mixed_generation);
            }
            ScreenBranchPayload::GpuSurface(_) | ScreenBranchPayload::NativeWork(_) => {
                panic!("Wayland exact CPU runtime cannot publish a GPU surface")
            }
        }
    }
    drop(mixed_plan);

    let active_error: anyhow::Error = crate::input::screen::CpuPublicationFanoutError::Publisher(
        crate::input::screen::ScreenPublicationHubError::PublisherStale {
            expected: mixed_generation,
            observed: initial_generation,
        },
    )
    .into();
    let active = worker
        .exact_runtimes
        .iter()
        .next()
        .expect("current runtime");
    assert!(!active.is_retired_publication(&hub, &cancel, &active_error));
    assert!(active.is_retired_publication(&hub, &AtomicBool::new(true), &active_error));
    let last_frame = capture_raw(&mut worker, 4, 2, 33);
    let owned_source_id = source.epoch.source_id.clone();
    settings.exact.replace_source_if_current(
        CaptureSessionAuthority::new(source.epoch.session_generation),
        None,
    );
    assert!(settings.exact.owns_source(&owned_source_id));
    let retirement_revision = mixed_revision.next().expect("test revision advances");
    let mut preparing = builder
        .prepare(
            std::iter::empty::<ResolvedScreenBranchDemand>(),
            retirement_revision,
            graph_generation,
            ScreenAdmissionCapacity::new(u64::MAX, u64::MAX),
        )
        .expect("empty successor plan prepares");
    let removal_ticket = preparing
        .worker_ticket(&owned_source_id)
        .expect("retiring source owns a removal-only worker ticket");
    assert!(removal_ticket.source_delta().added_branches().is_empty());
    assert!(removal_ticket.source_delta().retained_branches().is_empty());
    let (removal_token, removal_runtime) = prepare_wayland_exact_runtime(
        removal_ticket,
        None,
        &settings.exact,
        ScreenComputeCapacityPolicy::UNBOUNDED,
    )
    .expect("removal-only Wayland acknowledgement prepares");
    assert!(removal_runtime.is_none());
    preparing
        .acknowledge(removal_token)
        .expect("removal-only token belongs to the empty successor");
    let armed = preparing
        .arm(
            builder.current().generation(),
            retirement_revision,
            graph_generation,
        )
        .unwrap_or_else(|failure| panic!("empty successor plan arms: {}", failure.error()));
    let committed = builder
        .commit(armed, retirement_revision, graph_generation)
        .unwrap_or_else(|failure| panic!("empty successor plan commits: {}", failure.error()));
    let (_, retirement) = committed.into_parts();
    assert_retired_publication(&mut worker, &hub, &mixed_runtime_binding, &last_frame);
    reap_and_check(&mut worker, 0);
    assert!(!settings.exact.owns_source(&owned_source_id));
    for retirement in [retained_retirement, mixed_retirement, retirement] {
        retirement
            .try_reclaim()
            .expect("retired exact resources reclaim after runtime ownership is reaped");
    }
}

#[test]
fn cancelled_exact_preparation_leaves_no_runtime_before_or_after_installation() {
    let settings = settings(74);
    let mut worker = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(74, PhysicalOrigin::default(), extent(4, 2)),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");
    drop(capture_raw(&mut worker, 4, 2, 23));
    let source = settings
        .exact
        .source()
        .expect("captured frame resolves the publication source");
    let mut builder = ScreenPlanBuilder::new();
    settings.exact.install_hub(builder.publication_hub());
    let revision = InputPublicationDemandRevision::new(1);
    let graph_generation = ScreenInputGraphGeneration::new(1);
    let authority = CaptureSessionAuthority::new(source.epoch.session_generation);
    for already_cancelled in [true, false] {
        let mut preparing = builder
            .prepare(
                [exact_demand(
                    &source,
                    &settings.exact,
                    ScreenPublicationKind::Surface,
                )],
                revision,
                graph_generation,
                ScreenAdmissionCapacity::new(u64::MAX, u64::MAX),
            )
            .expect("test exact plan prepares");
        let ticket = preparing
            .worker_ticket(&source.epoch.source_id)
            .expect("test source owns an exact worker ticket");
        let (completion, completed) = tokio::sync::oneshot::channel();

        worker.handle_exact_command(CaptureExactCommand::Prepare {
            authority,
            ticket,
            cancelled: Arc::new(AtomicBool::new(already_cancelled)),
            completion,
        });

        let result = completed
            .blocking_recv()
            .expect("preparation reports completion");
        if already_cancelled {
            let error = result.expect_err("cancelled preparation cannot return a worker token");
            assert!(error.to_string().contains("was cancelled"));
            drop(preparing.abort());
        } else {
            let token = result.expect("worker installs the candidate");
            preparing
                .acknowledge(token)
                .expect("candidate accepts the token");
            assert_eq!(worker.exact_runtimes.iter().count(), 1);
            assert_eq!(settings.exact.owned_source_count(), 1);
            drop(preparing.abort());
            worker.handle_exact_command(CaptureExactCommand::Reap {
                authority,
                completion: None,
            });
        }
        assert_eq!(worker.exact_runtimes.iter().count(), 0);
        assert_eq!(settings.exact.owned_source_count(), 0);
    }
}

#[test]
fn stale_frame_cannot_replace_the_resolved_exact_source() {
    let settings = settings(42);
    let mut worker = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(42, PhysicalOrigin::default(), extent(1, 1)),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");
    capture_raw(&mut worker, 1, 1, 1);
    settings.clear_expected_epoch();

    let mut plane = worker
        .plane_pool()
        .try_acquire(4)
        .expect("test plane allocation succeeds");
    plane.resize(4, 2);
    let error = worker
        .capture_frame(
            Instant::now(),
            1,
            1,
            None,
            CaptureRotation::Identity,
            super::rgba_storage(1, plane.freeze()),
            CaptureColorimetry::SRGB,
        )
        .expect_err("capture without an active epoch is stale");

    assert!(settings.exact.source().is_none());
    let mut latched = false;
    super::latch_wayland_analysis_failure(None, &AtomicBool::new(true), &mut latched, &error);
    assert!(
        !latched,
        "a frame finishing after stop cannot degrade the source"
    );
    super::latch_wayland_analysis_failure(None, &AtomicBool::new(false), &mut latched, &error);
    assert!(latched, "a missing epoch during capture is still an error");
}

#[test]
fn stale_worker_cannot_overwrite_the_successor_snapshot() {
    let settings = settings(9);
    let latest = Arc::clone(&settings.publication);
    let physical_origin = PhysicalOrigin::default();
    let logical_extent = extent(1920, 1080);
    let mut retiring = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(9, physical_origin, logical_extent),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");
    let stale = capture_raw(&mut retiring, 4, 2, 1);

    let active_session = settings.begin_session();
    let mut active = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(active_session, physical_origin, logical_extent),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");
    let current = capture_raw(&mut active, 2, 1, 2);
    let stale_epoch = CaptureEpoch {
        source_id: stale.metadata().source_id.clone(),
        topology_generation: stale.metadata().topology_generation,
        session_generation: stale.metadata().session_generation,
    };
    let current_epoch = CaptureEpoch {
        source_id: current.metadata().source_id.clone(),
        topology_generation: current.metadata().topology_generation,
        session_generation: current.metadata().session_generation,
    };
    drop(retiring);

    assert_eq!(
        settings
            .exact
            .source()
            .expect("successor exact source remains installed")
            .epoch
            .session_generation,
        active_session
    );

    let mut activity = latest.lock().expect("latest activity mutex is healthy");
    assert!(activity.activate(stale_epoch).is_err());
    assert!(matches!(activity.activate(current_epoch.clone()), Ok(None)));
    assert_eq!(activity.active(), Some(&current_epoch));
    drop(activity);
}

#[test]
fn retired_worker_cannot_read_or_update_successor_settings() {
    let settings = settings(31);
    settings.values.lock_config().restore_token = Some("retiring".to_owned());
    let not_cancelled = AtomicBool::new(false);
    let active_session_generation = AtomicU64::new(31);
    assert_eq!(
        settings
            .snapshot_for_session(31, &not_cancelled)
            .expect("current worker may read its settings")
            .config
            .restore_token
            .as_deref(),
        Some("retiring")
    );

    let successor_generation = settings.begin_session();
    settings.values.lock_config().restore_token = Some("successor".to_owned());
    let sink_calls = Arc::new(AtomicUsize::new(0));
    let sink_calls_for_callback = Arc::clone(&sink_calls);
    let publication_for_callback = Arc::clone(&settings.publication);
    let sink: RestoreTokenSink = Arc::new(move |_| {
        assert!(publication_for_callback.try_lock().is_ok());
        sink_calls_for_callback.fetch_add(1, Ordering::Relaxed);
    });

    assert!(settings.snapshot_for_session(31, &not_cancelled).is_none());
    assert!(!settings.persist_restore_token_for_session(
        31,
        &not_cancelled,
        Some("stale".to_owned()),
        Some(&sink),
    ));
    assert!(
        settings
            .begin_successor_session(31, &not_cancelled, &active_session_generation)
            .is_none()
    );
    assert_eq!(sink_calls.load(Ordering::Relaxed), 0);
    assert_eq!(
        settings.values.lock_config().restore_token.as_deref(),
        Some("successor")
    );

    assert!(settings.persist_restore_token_for_session(
        successor_generation,
        &not_cancelled,
        Some("current".to_owned()),
        Some(&sink),
    ));
    assert_eq!(sink_calls.load(Ordering::Relaxed), 1);

    let cancelled = AtomicBool::new(true);
    assert!(
        settings
            .snapshot_for_session(successor_generation, &cancelled)
            .is_none()
    );
    assert!(!settings.persist_restore_token_for_session(
        successor_generation,
        &cancelled,
        Some("cancelled".to_owned()),
        Some(&sink),
    ));
    assert_eq!(sink_calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        settings.values.lock_config().restore_token.as_deref(),
        Some("current")
    );
}

#[test]
fn current_worker_can_advance_its_session_exactly_once() {
    let settings = settings(41);
    let not_cancelled = AtomicBool::new(false);
    let active_session_generation = AtomicU64::new(41);

    assert_eq!(
        settings.begin_successor_session(41, &not_cancelled, &active_session_generation),
        Some(42)
    );
    assert!(
        settings
            .begin_successor_session(41, &not_cancelled, &active_session_generation)
            .is_none()
    );
    assert!(settings.session_is_current(42, &not_cancelled));
    assert_eq!(active_session_generation.load(Ordering::Acquire), 42);
}

fn assert_stale_status_publication_is_rejected(
    publish: impl FnOnce(&crate::input::SourceSessionWriter) -> bool + Send + 'static,
) {
    let settings = settings(51);
    let mut reporter = SourceStatusReporter::new(
        "wayland_screen_capture",
        SourceKind::Screen,
        "pipewire",
        true,
        true,
        true,
    );
    reporter.set_source_graph_generation(1);
    let writer = reporter
        .begin_session()
        .expect("status session starts")
        .expect("manager-bound reporter yields a writer");
    let status = reporter.handle();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_settings = Arc::clone(&settings);
    let worker_cancel = Arc::clone(&cancel);
    let (checked_tx, checked_rx) = mpsc::sync_channel(0);
    let (resume_tx, resume_rx) = mpsc::sync_channel(0);
    let retired = thread::spawn(move || {
        assert!(worker_settings.session_is_current(51, &worker_cancel));
        checked_tx
            .send(())
            .expect("test observes the retired worker pre-check");
        resume_rx
            .recv()
            .expect("test releases the retired worker after activation");
        worker_settings.publish_status_for_session(51, &worker_cancel, &writer, publish)
    });

    checked_rx
        .recv()
        .expect("retired worker reaches the vulnerable interleaving");
    assert_eq!(settings.begin_session(), 52);
    resume_tx
        .send(())
        .expect("retired worker resumes after successor activation");
    assert!(!retired.join().expect("retired worker exits cleanly"));

    let snapshot = status.snapshot();
    assert_eq!(snapshot.state, SourceState::Starting);
    assert!(snapshot.issue.is_none());
}

#[test]
fn stale_unavailable_is_rejected_after_successor_activation() {
    assert_stale_status_publication_is_rejected(|status| {
        status.unavailable(SourceIssue::new(
            "stale_wayland_unavailable",
            "retired worker",
            true,
        ))
    });
}

#[test]
fn stale_degraded_is_rejected_after_successor_activation() {
    assert_stale_status_publication_is_rejected(|status| {
        status.degraded(SourceIssue::new(
            "stale_wayland_degraded",
            "retired worker",
            true,
        ))
    });
}

#[test]
fn cancellation_after_status_validation_is_serialized_with_publication() {
    let settings = settings(61);
    let mut reporter = SourceStatusReporter::new(
        "wayland_screen_capture",
        SourceKind::Screen,
        "pipewire",
        true,
        true,
        true,
    );
    reporter.set_source_graph_generation(1);
    let writer = reporter
        .begin_session()
        .expect("status session starts")
        .expect("manager-bound reporter yields a writer");
    let status = reporter.handle();
    let cancel = Arc::new(AtomicBool::new(false));
    let active_session_generation = Arc::new(AtomicU64::new(61));
    let publisher_settings = Arc::clone(&settings);
    let publisher_cancel = Arc::clone(&cancel);
    let (validated_tx, validated_rx) = mpsc::sync_channel(0);
    let (publish_tx, publish_rx) = mpsc::sync_channel(0);
    let publisher = thread::spawn(move || {
        publisher_settings.publish_status_for_session(61, &publisher_cancel, &writer, |status| {
            validated_tx
                .send(())
                .expect("test observes validation under the session gate");
            publish_rx
                .recv()
                .expect("test releases publication after cancellation starts");
            status.degraded(SourceIssue::new(
                "pre_cancel_publication",
                "linearized before cancellation",
                true,
            ))
        })
    });

    validated_rx
        .recv()
        .expect("publisher reaches its internal validation point");
    assert!(settings.session_guard.try_lock().is_err());
    assert!(settings.publication.try_lock().is_ok());
    let cancellation_settings = Arc::clone(&settings);
    let cancellation_flag = Arc::clone(&cancel);
    let cancellation_generation = Arc::clone(&active_session_generation);
    let (cancel_started_tx, cancel_started_rx) = mpsc::sync_channel(0);
    let cancellation = thread::spawn(move || {
        cancel_started_tx
            .send(())
            .expect("test observes cancellation invocation");
        cancellation_settings.cancel_worker_session(&cancellation_flag, &cancellation_generation);
    });
    cancel_started_rx
        .recv()
        .expect("cancellation starts after publication validation");
    assert!(!cancel.load(Ordering::Acquire));
    publish_tx
        .send(())
        .expect("validated publication may finish before cancellation linearizes");
    assert!(publisher.join().expect("publisher exits cleanly"));
    cancellation.join().expect("cancellation exits cleanly");
    assert!(cancel.load(Ordering::Acquire));

    let current_writer = reporter
        .session()
        .expect("reporter retains the shared worker status session");
    assert!(
        !settings.publish_status_for_session(61, &cancel, &current_writer, |status| {
            status.unavailable(SourceIssue::new(
                "post_cancel_publication",
                "must be rejected",
                true,
            ))
        })
    );
    let snapshot = status.snapshot();
    assert_eq!(snapshot.state, SourceState::Degraded);
    assert_eq!(
        snapshot.issue.as_ref().map(|issue| issue.code.as_ref()),
        Some("pre_cancel_publication")
    );
}

#[test]
fn retired_worker_cannot_reinstall_its_exact_source_after_stop() {
    let settings = settings(61);
    let mut worker = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(61, PhysicalOrigin { x: 0, y: 0 }, extent(1920, 1080)),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");
    capture_raw(&mut worker, 4, 2, 7);
    let stale_source = settings
        .exact
        .source()
        .expect("active worker installs its exact source");
    let cancel = AtomicBool::new(false);
    let active_session_generation = AtomicU64::new(61);

    settings.cancel_worker_session(&cancel, &active_session_generation);

    assert!(cancel.load(Ordering::Acquire));
    assert_eq!(settings.exact.current_generation(), 62);
    assert!(
        !settings
            .exact
            .is_current_authority(CaptureSessionAuthority::new(61))
    );
    assert!(settings.exact.source().is_none());
    assert!(
        !settings
            .exact
            .replace_source_if_current(CaptureSessionAuthority::new(61), Some(stale_source))
    );
    assert!(settings.exact.source().is_none());
}

#[test]
fn rolled_back_session_generation_is_not_reused() {
    let settings = settings(61);

    let rolled_back = settings
        .exact
        .reserve_authority()
        .expect("first candidate reserves a generation");
    let successor = settings
        .exact
        .reserve_authority()
        .expect("successor reserves a fresh generation");
    settings
        .prepare_reserved_session_commit(&successor)
        .expect("reserved successor remains newer than current authority")
        .commit(successor);

    assert_eq!(rolled_back.authority().generation(), 62);
    let successor = settings
        .exact
        .current_authority()
        .expect("successor authority commits")
        .generation();
    assert_eq!(successor, 63);
    assert_eq!(settings.exact.current_generation(), successor);
    assert!(
        settings
            .exact
            .is_current_authority(CaptureSessionAuthority::new(successor))
    );
}

#[test]
fn successor_commit_serializes_retirement_without_a_tombstone() {
    let settings = settings(61);
    let prior_cancel = AtomicBool::new(false);
    let prior_generation = AtomicU64::new(61);
    let successor = settings
        .exact
        .reserve_authority()
        .expect("successor reserves a fresh generation");
    let commit = settings
        .prepare_reserved_session_commit(&successor)
        .expect("successor reservation remains current before retirement");
    let successor_generation = successor.authority().generation();

    prior_cancel.store(true, Ordering::SeqCst);
    commit.commit(successor);
    settings.cancel_worker_session(&prior_cancel, &prior_generation);

    assert_eq!(successor_generation, 62);
    assert_eq!(settings.exact.current_generation(), successor_generation);
    assert!(
        settings
            .exact
            .is_current_authority(CaptureSessionAuthority::new(successor_generation))
    );
    let following = settings
        .exact
        .reserve_authority()
        .expect("following authority reserves");
    assert_eq!(following.authority().generation(), 63);
}

#[test]
fn unexpected_exit_after_reconnect_uses_final_session_generation() {
    let settings = settings(71);
    let cancel = AtomicBool::new(false);
    let active_session_generation = AtomicU64::new(71);
    let mut reporter = SourceStatusReporter::new(
        "wayland_screen_capture",
        SourceKind::Screen,
        "pipewire",
        true,
        true,
        true,
    );
    reporter.set_source_graph_generation(1);
    let writer = reporter
        .begin_session()
        .expect("status session starts")
        .expect("manager-bound reporter yields a writer");
    let status = reporter.handle();

    assert_eq!(
        settings.begin_successor_session(71, &cancel, &active_session_generation,),
        Some(72)
    );
    assert!(publish_unexpected_exit_status(
        &settings,
        &active_session_generation,
        &cancel,
        &writer,
        "worker exited after reconnect".to_owned(),
    ));

    let snapshot = status.snapshot();
    assert_eq!(active_session_generation.load(Ordering::Acquire), 72);
    assert_eq!(snapshot.state, SourceState::Degraded);
    assert_eq!(
        snapshot.issue.as_ref().map(|issue| issue.code.as_ref()),
        Some("wayland_screen_worker_exited")
    );
}

#[test]
fn decode_honors_chunk_offset_size_and_row_padding() {
    let mapped = [
        90, 91, 1, 2, 3, 4, 5, 6, 7, 8, 70, 71, 9, 10, 11, 12, 13, 14, 15, 16, 72, 73,
    ];
    let mut buffers = DoubleBuffer::try_with_capacity(16).expect("test callback planes allocate");
    let stats = decode_chunk(&rgba_view(&mapped, 2, 18, 10, 2, 2), &mut buffers);

    assert_eq!(stats.bytes_copied(), 16);
    assert_eq!(stats.rows_copied(), 2);
    assert_eq!(stats.drop_reason(), None);
    assert_eq!(
        buffers.latest_bytes(),
        Some(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16][..])
    );
}

#[test]
fn tight_rows_copy_only_the_active_pixels_at_the_chunk_offset() {
    let mapped = [90, 1, 2, 3, 4, 5, 6, 7, 8, 91];
    let mut buffers = DoubleBuffer::try_with_capacity(8).expect("two callback planes");
    for stride in [0, 4] {
        let stats = decode_chunk(&rgba_view(&mapped, 1, 9, stride, 1, 2), &mut buffers);
        assert_eq!(stats.bytes_copied(), 8);
        assert_eq!(stats.rows_copied(), 2);
        assert_eq!(buffers.latest_bytes(), Some(&mapped[1..9]));
    }
}

#[test]
fn analysis_reuses_initialized_pixels_and_readmits_larger_planes() {
    let coordinator = ScreenByteAdmissionCoordinator::new(ScreenAdmissionCapacity::new(24, 24));
    let pool = super::CapturePlanePool::with_admission_coordinator(coordinator.clone());
    let first = pool
        .try_overwrite(8, |bytes| bytes.fill(0xa5))
        .expect("first plane");
    let pointer = first.as_ref().as_ptr();
    drop(first);

    let next = pool
        .try_overwrite(8, |bytes| {
            assert_eq!(bytes, &[0xa5; 8]);
            bytes.fill(0x42);
        })
        .expect("same-size plane");
    assert_eq!(next.as_ref().as_ptr(), pointer);
    assert_eq!(next.as_ref(), &[0x42; 8]);
    drop(next);
    assert!(matches!(
        pool.try_overwrite(20, |_| panic!("rejected growth must not call the writer")),
        Err(CaptureFrameError::PlaneCapacityExceeded {
            requested_bytes: 20,
            available_bytes: 16
        })
    ));
    assert_eq!(coordinator.snapshot().reserved_bytes(), 8);
    assert_eq!(pool.allocation_count(), 1);

    let larger = pool
        .try_overwrite(16, |bytes| {
            assert_eq!(bytes, &[0; 16]);
            bytes.fill(0x55);
        })
        .expect("growth fits with overlap");
    assert_eq!(larger.as_ref(), &[0x55; 16]);
    assert_eq!(coordinator.snapshot().reserved_bytes(), 16);
    assert_eq!(pool.allocation_count(), 2);
    drop(larger);
    assert!(pool.try_acquire(16).expect("public lease").is_empty());
}

#[test]
fn callback_planes_are_admitted_before_allocation_and_retained_by_inflight_frames() {
    let coordinator = ScreenByteAdmissionCoordinator::new(ScreenAdmissionCapacity::new(32, 32));
    let mut buffers = DoubleBuffer::try_with_capacity_and_admission(16, &coordinator)
        .expect("two callback planes fit the shared fence");
    let mapped = [1_u8; 16];

    assert_eq!(coordinator.snapshot().reserved_bytes(), 32);
    assert_eq!(
        decode_chunk(&rgba_view(&mapped, 0, 16, 16, 4, 1), &mut buffers).drop_reason(),
        None
    );
    let completed = buffers
        .take_completed()
        .expect("decoded frame owns one admitted callback plane");
    drop(buffers);
    assert_eq!(coordinator.snapshot().reserved_bytes(), 32);
    drop(completed);
    assert_eq!(coordinator.snapshot().reserved_bytes(), 0);
}

#[test]
fn callback_plane_capacity_rejects_before_allocation() {
    let coordinator = ScreenByteAdmissionCoordinator::new(ScreenAdmissionCapacity::new(31, 31));

    assert!(matches!(
        DoubleBuffer::try_with_capacity_and_admission(16, &coordinator),
        Err(CaptureFrameError::PlaneCapacityExceeded {
            requested_bytes: 32,
            available_bytes: 31,
        })
    ));
    assert_eq!(coordinator.snapshot().reserved_bytes(), 0);
}

#[test]
fn decode_normalizes_negative_stride_without_touching_pixels() {
    let mapped = [9, 10, 11, 12, 13, 14, 15, 16, 1, 2, 3, 4, 5, 6, 7, 8];
    let mut buffers =
        DoubleBuffer::try_with_capacity(mapped.len()).expect("test callback planes allocate");
    let stats = decode_chunk(&rgba_view(&mapped, 0, mapped.len(), -8, 2, 2), &mut buffers);

    assert_eq!(stats.drop_reason(), None);
    assert_eq!(
        buffers.latest_bytes(),
        Some(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16][..])
    );
}

#[test]
fn negotiated_format_conversion_runs_only_after_callback_copy() {
    let mapped = [30, 20, 10, 40, 70, 60, 50, 80];
    let view = SpaChunkView::new(
        &mapped,
        0,
        mapped.len(),
        8,
        2,
        1,
        PackedVideoFormat::Bgra,
        None,
        CaptureRotation::Identity,
    );
    let mut buffers =
        DoubleBuffer::try_with_capacity(mapped.len()).expect("test callback planes allocate");
    assert_eq!(decode_chunk(&view, &mut buffers).drop_reason(), None);
    assert_eq!(buffers.latest_bytes(), Some(&mapped[..]));

    let decoded = buffers
        .take_completed()
        .expect("successful callback copy retains one plane");
    let mut rgba = [0_u8; 8];
    convert_packed_to_rgba(&decoded, &mut rgba);
    assert_eq!(rgba, [10, 20, 30, 40, 50, 60, 70, 80]);
}

#[test]
fn decode_rejects_truncated_and_malformed_chunks() {
    let mapped = [0_u8; 32];
    let mut buffers =
        DoubleBuffer::try_with_capacity(mapped.len()).expect("test callback planes allocate");
    let cases = [
        (
            rgba_view(&mapped, 4, 15, 8, 2, 2),
            ChunkDropReason::TruncatedChunk,
        ),
        (
            rgba_view(&mapped, 24, 16, 8, 2, 2),
            ChunkDropReason::InvalidChunkBounds,
        ),
        (
            rgba_view(&mapped, 0, 16, 7, 2, 2),
            ChunkDropReason::InvalidStride,
        ),
        (
            rgba_view(&mapped, 0, 0, 0, 2, 2),
            ChunkDropReason::InvalidChunkBounds,
        ),
    ];

    for (view, reason) in cases {
        assert_eq!(
            decode_chunk(&view, &mut buffers).drop_reason(),
            Some(reason)
        );
    }
    assert!(buffers.latest_bytes().is_none());
}

#[test]
fn decode_retains_valid_crop_and_transform_metadata() {
    let mapped = [0_u8; 64];
    let crop = PixelRect::new(1, 0, 2, 2).expect("test crop is valid");
    let view = SpaChunkView::new(
        &mapped,
        0,
        mapped.len(),
        16,
        4,
        4,
        PackedVideoFormat::Bgra,
        Some(crop),
        CaptureRotation::Clockwise90,
    );
    let mut buffers =
        DoubleBuffer::try_with_capacity(mapped.len()).expect("test callback planes allocate");

    assert_eq!(decode_chunk(&view, &mut buffers).drop_reason(), None);
    assert_eq!(buffers.latest_crop(), Some(crop));
    assert_eq!(
        buffers.latest_transform(),
        Some(CaptureRotation::Clockwise90)
    );
    assert_eq!(buffers.latest_format(), Some(PackedVideoFormat::Bgra));

    let invalid_crop = PixelRect::new(3, 3, 2, 2).expect("test crop is non-empty");
    let invalid = SpaChunkView::new(
        &mapped,
        0,
        mapped.len(),
        16,
        4,
        4,
        PackedVideoFormat::Bgra,
        Some(invalid_crop),
        CaptureRotation::Identity,
    );
    assert_eq!(
        decode_chunk(&invalid, &mut buffers).drop_reason(),
        Some(ChunkDropReason::InvalidCrop)
    );
}

#[test]
fn analysis_envelope_reports_pending_crop_and_transform() {
    let settings = settings(13);
    let mut analysis = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(13, PhysicalOrigin { x: -100, y: 50 }, extent(1920, 1080)),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");
    let crop = PixelRect::new(1, 0, 2, 2).expect("test crop is valid");
    let mut plane = analysis
        .plane_pool()
        .try_acquire(64)
        .expect("test plane allocation succeeds");
    plane.resize(64, 0);
    let frame = analysis
        .capture_frame(
            Instant::now(),
            4,
            4,
            Some(crop),
            CaptureRotation::Clockwise270,
            super::rgba_storage(4, plane.freeze()),
            CaptureColorimetry::unknown(),
        )
        .expect("raw frame accepts pending geometry metadata");

    assert_eq!(frame.metadata().geometry.crop(), Some(crop));
    assert_eq!(
        frame.metadata().geometry.rotation(),
        CaptureRotation::Clockwise270
    );
}

#[test]
fn cadence_only_negotiation_reuses_the_admitted_callback_pool() {
    let mut callback = WaylandCaptureUserData::new(
        Arc::new(AnalysisExchange::default()),
        Arc::new(CaptureCallbackMetrics::default()),
    );
    callback.admission_coordinator =
        ScreenByteAdmissionCoordinator::new(ScreenAdmissionCapacity::new(32, 32));
    let format = NegotiatedFormat {
        width: 2,
        height: 2,
        format: PackedVideoFormat::Bgrx,
    };
    callback
        .activate_negotiated_format(format)
        .expect("admitted pool");
    let original = Arc::clone(&callback.buffers.inner);
    callback.fence_decoding();
    let prepared = callback.prepare_planes(format).expect("pool still fits");
    assert!(prepared.is_none());
    assert!(!callback.decoding_enabled.load(Ordering::Acquire));
    callback.install_prepared_format(format, prepared);
    assert!(Arc::ptr_eq(&original, &callback.buffers.inner));
    assert!(callback.decoding_enabled.load(Ordering::Acquire));
    assert_eq!(
        callback.admission_coordinator.snapshot().reserved_bytes(),
        32
    );
}

#[test]
fn negotiated_format_change_rebuilds_callback_planes_outside_decode() {
    let exchange = Arc::new(AnalysisExchange::default());
    let metrics = Arc::new(CaptureCallbackMetrics::default());
    let mut callback = WaylandCaptureUserData::new(exchange, Arc::clone(&metrics));
    callback
        .activate_negotiated_format(NegotiatedFormat {
            width: 2,
            height: 2,
            format: PackedVideoFormat::Rgb,
        })
        .expect("test RGB callback planes allocate");
    let rgb = [1_u8; 12];
    let rgb_view = SpaChunkView::new(
        &rgb,
        0,
        rgb.len(),
        6,
        2,
        2,
        PackedVideoFormat::Rgb,
        None,
        CaptureRotation::Identity,
    );
    let first = decode_chunk(&rgb_view, &mut callback.buffers);
    callback.metrics.record(first);
    assert_eq!(first.drop_reason(), None);

    callback
        .activate_negotiated_format(NegotiatedFormat {
            width: 4,
            height: 2,
            format: PackedVideoFormat::Rgba,
        })
        .expect("test RGBA callback planes allocate");
    let rgba = [2_u8; 32];
    let second = decode_chunk(
        &rgba_view(&rgba, 0, rgba.len(), 16, 4, 2),
        &mut callback.buffers,
    );
    callback.metrics.record(second);
    assert_eq!(second.drop_reason(), None);
    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.copied_frames, 2);
    assert_eq!(snapshot.copied_bytes, 44);
}

#[test]
fn first_native_format_adopts_physical_pixels_on_the_selected_stream() {
    for (logical, native) in [((2560, 1440), (3840, 2160)), ((720, 1280), (1280, 720))] {
        let current = format_offer(logical.0, logical.1, 60);
        let mut state = PipeWireFormatState {
            current,
            current_acknowledged: false,
            pending: None,
            restoring: None,
        };
        let actual = negotiated_format(native.0, native.1, 0);
        assert_eq!(
            state.acknowledge(actual),
            PipeWireFormatAcknowledgment::Resized
        );
        let expected = format_offer(native.0, native.1, 60);
        assert_eq!(state.current, expected);
        assert!(!state.can_begin_adoption(), "storage is not ready yet");
        assert_eq!(
            state.acknowledge(actual),
            PipeWireFormatAcknowledgment::Current
        );
    }
}

#[test]
fn initial_format_rejection_becomes_typed_unavailable() {
    let mut state = PipeWireFormatState {
        current: format_offer(640, 480, 30),
        current_acknowledged: false,
        pending: None,
        restoring: None,
    };

    let mut invalid = negotiated_format(1280, 720, 30);
    invalid.framerate.denominator = 0;
    for format in [invalid, negotiated_format(0, 720, 30)] {
        assert_eq!(
            state.acknowledge(format),
            PipeWireFormatAcknowledgment::Rejected
        );
        assert_eq!(state.current, format_offer(640, 480, 30));
    }
    assert!(!state.can_begin_adoption());
    assert!(matches!(
        unavailable_format_outcome(false, "rejected fixture".to_owned()),
        PipeWireLoopExit::Unavailable(reason) if reason.contains("initial exact screen format")
    ));
}

#[test]
fn live_resize_replaces_the_offer_without_a_settings_transaction() {
    let current = format_offer(1280, 720, 60);
    let mut state = PipeWireFormatState {
        current,
        current_acknowledged: true,
        pending: None,
        restoring: None,
    };
    let mut invalid = negotiated_format(1024, 768, 0);
    invalid.framerate.denominator = 0;
    for format in [invalid, negotiated_format(0, 768, 60)] {
        assert_eq!(
            state.acknowledge(format),
            PipeWireFormatAcknowledgment::Rejected
        );
        assert_eq!(state.current, current);
    }
    for (width, height) in [(1024, 768), (900, 1600), (1920, 1080)] {
        let live = negotiated_format(width, height, 0);
        assert_eq!(
            state.acknowledge(live),
            PipeWireFormatAcknowledgment::Resized
        );
        let expected = format_offer(width, height, 60);
        assert_eq!(state.current, expected);
        let settings = CaptureConfig {
            target_fps: 45,
            ..CaptureConfig::default()
        };
        let prepared = state
            .prepare_cadence(&settings)
            .expect("valid rate")
            .expect("changed");
        assert_eq!(prepared, format_offer(width, height, 45));
        assert_eq!(
            state.current, expected,
            "preparation cannot publish the new rate"
        );
        assert_eq!(
            state.acknowledge(live),
            PipeWireFormatAcknowledgment::Current
        );
        assert!(state.can_begin_adoption());
    }
}

#[test]
fn a_native_resize_keeps_the_previous_and_requested_rates_separate() {
    let current = format_offer(1280, 720, 60);
    let mut state = PipeWireFormatState {
        current,
        current_acknowledged: true,
        pending: Some(pending_adoption(7, format_offer(1280, 720, 30))),
        restoring: None,
    };

    assert_eq!(
        state.acknowledge(negotiated_format(1920, 1080, 0)),
        PipeWireFormatAcknowledgment::Pending
    );
    assert_eq!(state.current, format_offer(1920, 1080, 60));
    #[cfg(feature = "screen-gpu-import")]
    assert_eq!(state.recovery_offer(), format_offer(1920, 1080, 30));
    let pending = state
        .pending
        .as_ref()
        .expect("the cadence change still owns the reply");
    assert_eq!(pending.offer, format_offer(1920, 1080, 30));
    assert!(pending.authority.cancel());
    assert_eq!(
        state.acknowledge(negotiated_format(1440, 900, 0)),
        PipeWireFormatAcknowledgment::CancelledCurrent
    );
    #[cfg(feature = "screen-gpu-import")]
    assert_eq!(state.recovery_offer(), format_offer(1440, 900, 60));
    let cancelled = state.cancel(7).expect("cancelled transaction");
    assert_eq!(
        state.begin_restoring(cancelled, "cancelled".to_owned()),
        format_offer(1440, 900, 60)
    );
    assert_eq!(
        state.acknowledge(negotiated_format(1024, 768, 0)),
        PipeWireFormatAcknowledgment::Restored
    );
    assert_eq!(state.current, format_offer(1024, 768, 60));
    assert_eq!(state.restoring_id(), Some(7));
}

#[test]
fn delayed_current_ack_does_not_consume_pending_format_adoption() {
    let current = format_offer(640, 480, 30);
    let requested = format_offer(3840, 2160, 144);
    let mut state = PipeWireFormatState {
        current,
        current_acknowledged: true,
        pending: Some(pending_adoption(7, requested)),
        restoring: None,
    };

    assert_eq!(
        state.acknowledge(negotiated_format(640, 480, 30)),
        PipeWireFormatAcknowledgment::Current
    );
    assert_eq!(state.pending.as_ref().map(|pending| pending.id), Some(7));
    assert_eq!(
        state.acknowledge(negotiated_format(3840, 2160, 144)),
        PipeWireFormatAcknowledgment::Pending
    );
}

#[test]
fn rejected_adoption_settles_only_after_prior_format_ack() {
    let current = format_offer(640, 480, 30);
    let requested = format_offer(1920, 1080, 60);
    let (pending, done_rx) = pending_adoption_with_done(11, requested);
    let mut state = PipeWireFormatState {
        current,
        current_acknowledged: true,
        pending: Some(pending),
        restoring: None,
    };

    assert_eq!(
        state.acknowledge(negotiated_format(1280, 720, 60)),
        PipeWireFormatAcknowledgment::Rejected
    );
    assert_eq!(
        state.acknowledge(negotiated_format(1920, 1088, 60)),
        PipeWireFormatAcknowledgment::Rejected
    );
    assert_eq!(
        state.acknowledge(negotiated_format(1920, 1080, 59)),
        PipeWireFormatAcknowledgment::Pending,
        "transport rate differences are advisory, not rejections"
    );
    assert!(state.cancel(10).is_none());
    assert_eq!(state.pending.as_ref().map(|pending| pending.id), Some(11));

    let rejected = state.cancel(11).expect("matching epoch owns adoption");
    assert!(rejected.authority.cancel());
    assert_eq!(
        state.begin_restoring(rejected, "fixture rejection".to_owned()),
        current
    );
    assert!(!state.can_begin_adoption());
    assert_eq!(state.restoring_id(), Some(11));
    assert_eq!(
        state.acknowledge(negotiated_format(1920, 1080, 60)),
        PipeWireFormatAcknowledgment::Restoring
    );
    assert_eq!(
        state.acknowledge(negotiated_format(1280, 720, 60)),
        PipeWireFormatAcknowledgment::Restoring
    );
    assert!(state.cancel(12).is_none());
    assert_eq!(state.restoring_id(), Some(11));
    assert_eq!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert_eq!(
        state.acknowledge(negotiated_format(640, 480, 30)),
        PipeWireFormatAcknowledgment::Restored
    );

    let state = Mutex::new(state);
    let mut callback = WaylandCaptureUserData::new(
        Arc::new(AnalysisExchange::default()),
        Arc::new(CaptureCallbackMetrics::default()),
    );
    settle_pipewire_restoration(
        &mut callback,
        &state,
        NegotiatedFormat::from_native(negotiated_format(640, 480, 30)),
    )
    .expect("authoritative prior format settles restoration");

    assert_eq!(
        done_rx
            .recv_timeout(Duration::ZERO)
            .expect("restoration releases the failed caller"),
        Err("fixture rejection".to_owned())
    );
    assert!(
        state
            .lock()
            .expect("format state mutex is healthy")
            .can_begin_adoption()
    );
}

#[test]
fn timed_out_adoption_cannot_consume_its_late_exact_ack() {
    let requested = format_offer(1920, 1080, 60);
    let pending = pending_adoption(13, requested);
    assert!(pending.authority.cancel());
    let mut state = PipeWireFormatState {
        current: format_offer(640, 480, 30),
        current_acknowledged: true,
        pending: Some(pending),
        restoring: None,
    };

    assert_eq!(
        state.acknowledge(negotiated_format(1920, 1080, 60)),
        PipeWireFormatAcknowledgment::Cancelled
    );
    assert_eq!(
        state.acknowledge(negotiated_format(640, 480, 30)),
        PipeWireFormatAcknowledgment::CancelledCurrent
    );
}

#[test]
fn adoption_cancellation_has_a_bounded_settling_window() {
    let (_done_tx, done_rx) = mpsc::sync_channel(1);
    let cancelled = AtomicBool::new(false);
    let authority = AdoptionAuthority::default();

    let result =
        wait_for_adoption_result(&done_rx, Duration::ZERO, Duration::ZERO, &authority, || {
            cancelled.store(true, Ordering::Release);
        });

    assert!(cancelled.load(Ordering::Acquire));
    assert_eq!(
        result,
        Err(AdoptionWaitError::CancellationUnsettled(
            mpsc::RecvTimeoutError::Timeout
        ))
    );
}

#[test]
fn unavailable_parking_and_rearm_are_linearized_in_both_orders() {
    let rearm_first = Arc::new(AtomicU64::new(initial_worker_demand(true)));
    let session_epoch = worker_demand_epoch(rearm_first.load(Ordering::Acquire));
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let worker_state = Arc::clone(&rearm_first);
    let worker = thread::spawn(move || {
        release_rx.recv().expect("test releases unavailable park");
        park_unavailable_worker(&worker_state, session_epoch)
    });

    assert!(!request_active_worker_demand(&rearm_first));
    release_tx.send(()).expect("worker may attempt to park");
    assert_eq!(
        worker.join().expect("worker settles rearm-first race"),
        UnavailablePark::Rearmed
    );
    assert!(worker_demanded(&rearm_first));

    let park_first = Arc::new(AtomicU64::new(initial_worker_demand(true)));
    let session_epoch = worker_demand_epoch(park_first.load(Ordering::Acquire));
    let worker_state = Arc::clone(&park_first);
    let (parked_tx, parked_rx) = mpsc::sync_channel(0);
    let worker = thread::spawn(move || {
        let outcome = park_unavailable_worker(&worker_state, session_epoch);
        parked_tx
            .send(outcome)
            .expect("test observes unavailable park");
    });

    assert_eq!(
        parked_rx.recv().expect("worker parks before rearm"),
        UnavailablePark::Parked
    );
    assert!(request_active_worker_demand(&park_first));
    worker.join().expect("worker settles park-first race");
    assert!(worker_demanded(&park_first));
}

#[test]
fn timeout_cancels_delayed_open_adoption_before_worker_mutation() {
    let authority = Arc::new(AdoptionAuthority::default());
    let mutations = Arc::new(AtomicUsize::new(0));
    let (armed_tx, armed_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    let worker_authority = Arc::clone(&authority);
    let worker_mutations = Arc::clone(&mutations);
    let worker = thread::spawn(move || {
        armed_tx.send(()).expect("worker reaches commit boundary");
        release_rx.recv().expect("timeout releases delayed worker");
        let committed = commit_if_authorized(&worker_authority, true, || {
            worker_mutations.store(1, Ordering::Release);
        });
        done_tx
            .send(if committed {
                Ok(())
            } else {
                Err("cancelled".to_owned())
            })
            .expect("worker settles timed out adoption");
    });

    armed_rx.recv().expect("test observes delayed open worker");
    let result = wait_for_adoption_result(
        &done_rx,
        Duration::ZERO,
        Duration::from_secs(1),
        &authority,
        || release_tx.send(()).expect("cancellation releases worker"),
    );

    assert_eq!(result, Ok(Err("cancelled".to_owned())));
    worker.join().expect("cancelled worker exits");
    assert_eq!(mutations.load(Ordering::Acquire), 0);
}

#[test]
fn timeout_waits_for_claimed_format_transaction_before_success() {
    let authority = Arc::new(AdoptionAuthority::default());
    let mutations = Arc::new(AtomicUsize::new(0));
    let cancellation_called = Arc::new(AtomicBool::new(false));
    let (analysis_tx, analysis_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    let worker_authority = Arc::clone(&authority);
    let worker_mutations = Arc::clone(&mutations);
    let worker = thread::spawn(move || {
        assert!(worker_authority.claim_commit());
        worker_mutations.store(0b01, Ordering::Release);
        worker_authority.complete_analysis();
        analysis_tx
            .send(())
            .expect("test observes applied analysis stage");
        release_rx.recv().expect("test releases format install");
        worker_mutations.store(0b11, Ordering::Release);
        worker_authority.complete_commit();
        let _ = done_tx.send(Ok(()));
    });

    analysis_rx
        .recv()
        .expect("analysis stage claims commit authority");
    let (wait_started_tx, wait_started_rx) = mpsc::sync_channel(0);
    let (result_tx, result_rx) = mpsc::sync_channel(0);
    let wait_authority = Arc::clone(&authority);
    let wait_cancellation = Arc::clone(&cancellation_called);
    let waiter = thread::spawn(move || {
        wait_started_tx
            .send(())
            .expect("waiter reaches timeout path");
        let result = wait_for_adoption_result(
            &done_rx,
            Duration::ZERO,
            Duration::ZERO,
            &wait_authority,
            || wait_cancellation.store(true, Ordering::Release),
        );
        result_tx.send(result).expect("waiter reports settlement");
    });

    wait_started_rx.recv().expect("timeout waiter starts");
    assert_eq!(result_rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    assert_eq!(mutations.load(Ordering::Acquire), 0b01);
    release_tx.send(()).expect("format install may complete");
    assert_eq!(
        result_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("waiter observes complete format transaction"),
        Ok(Ok(()))
    );
    waiter.join().expect("timeout waiter exits");
    worker.join().expect("format transaction exits");
    assert!(!cancellation_called.load(Ordering::Acquire));
    assert_eq!(mutations.load(Ordering::Acquire), 0b11);
}

#[test]
fn cancellation_winner_blocks_every_late_adoption_mutation() {
    let authority = Arc::new(AdoptionAuthority::default());
    let mutations = Arc::new(AtomicUsize::new(0));
    let (armed_tx, armed_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let worker_authority = Arc::clone(&authority);
    let worker_mutations = Arc::clone(&mutations);
    let worker = thread::spawn(move || {
        armed_tx
            .send(())
            .expect("worker reaches the armed commit boundary");
        release_rx.recv().expect("test releases the retired worker");
        commit_if_authorized(&worker_authority, true, || {
            worker_mutations.store(0b1_1111, Ordering::Release);
        })
    });

    armed_rx
        .recv()
        .expect("caller observes the old worker after its final check");
    assert!(authority.cancel());
    release_tx
        .send(())
        .expect("cancelled worker resumes after retirement");

    assert!(!worker.join().expect("cancelled worker exits cleanly"));
    assert_eq!(mutations.load(Ordering::Acquire), 0);
    assert!(!authority.committed());
}

#[test]
fn commit_winner_completes_install_before_signalling_success() {
    let authority = Arc::new(AdoptionAuthority::default());
    let mutations = Arc::new(AtomicUsize::new(0));
    let (claimed_tx, claimed_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::sync_channel(0);
    let (done_tx, done_rx) = mpsc::sync_channel(0);
    let worker_authority = Arc::clone(&authority);
    let worker_mutations = Arc::clone(&mutations);
    let worker = thread::spawn(move || {
        assert!(worker_authority.claim_commit());
        worker_mutations.store(0b0_0111, Ordering::Release);
        claimed_tx
            .send(())
            .expect("analysis commit exposes its claimed authority");
        release_rx
            .recv()
            .expect("test releases the capture install");
        worker_mutations.store(0b1_1111, Ordering::Release);
        worker_authority.complete_commit();
        done_tx
            .send(())
            .expect("completed commit signals its caller");
    });

    claimed_rx
        .recv()
        .expect("caller observes commit authority ownership");
    assert!(!authority.cancel());
    assert_eq!(mutations.load(Ordering::Acquire), 0b0_0111);
    assert_eq!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    release_tx.send(()).expect("capture install may complete");
    done_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("commit completion is coherently signalled");
    worker.join().expect("commit winner exits cleanly");

    assert!(authority.committed());
    assert_eq!(mutations.load(Ordering::Acquire), 0b1_1111);
}

#[test]
fn the_original_portal_grant_tracks_visible_pixels_across_live_mode_changes() {
    use crate::input::screen::CpuSamplingView;

    let settings = settings(13);
    let mut worker = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(13, PhysicalOrigin::default(), extent(8, 4)),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("worker");
    let mut previous = None;
    for (width, height, rotation, logical) in [
        (16, 8, CaptureRotation::Identity, extent(8, 4)),
        (8, 6, CaptureRotation::Identity, extent(4, 3)),
        (8, 6, CaptureRotation::Clockwise90, extent(3, 4)),
        (9, 7, CaptureRotation::Identity, extent(9, 7)),
        (6, 10, CaptureRotation::Identity, extent(3, 5)),
    ] {
        let frame = capture_raw_with_transform(&mut worker, width, height, 7, rotation);
        let publication = settings.exact.source().expect("resolved source");
        let live = publication.resolved(ScreenSourceSelector::Configured);
        assert_eq!(publication.epoch.session_generation, 13);
        assert_eq!(publication.config.logical_extent(), logical);
        CpuSamplingView::try_new(&frame, &live).expect("both axes must agree with the scale");
        if let Some(old) = previous {
            assert!(CpuSamplingView::try_new(&old, &live).is_err());
            assert!(frame.metadata().topology_generation > old.metadata().topology_generation);
        }
        previous = Some(frame);
    }
}

#[test]
fn logical_crop_follows_the_oriented_visible_area() {
    let mut metadata = source(1, PhysicalOrigin::default(), extent(8, 4));
    let crop = PixelRect::new(1, 1, 4, 6).expect("crop");
    let (logical, scale) =
        metadata.logical_geometry(extent(8, 16), Some(crop), CaptureRotation::Clockwise90);
    assert_eq!(logical, extent(3, 2));
    assert_eq!(scale, SourceScale::new(8, 16).expect("scale"));
    let mut rounded = source(1, PhysicalOrigin::default(), extent(11, 5));
    assert_eq!(
        rounded.logical_geometry(extent(16, 8), None, CaptureRotation::Identity),
        (extent(16, 8), SourceScale::ONE)
    );
}

#[test]
fn format_acknowledgment_treats_transport_rate_as_advisory() {
    let offer = format_offer(2560, 1440, 30);

    assert!(
        format_matches(offer, negotiated_format(2560, 1440, 30)),
        "exact target rate acknowledges"
    );
    assert!(
        format_matches(offer, negotiated_format(2560, 1440, 0)),
        "variable-rate transport acknowledges"
    );
    assert!(
        format_matches(offer, negotiated_format(2560, 1440, 60)),
        "display-pinned transport acknowledges"
    );
    let malformed = NegotiatedVideoFormat {
        width: 2560,
        height: 1440,
        format: PackedVideoFormat::Rgba,
        framerate: hypercolor_pipewire_interop::VideoFraction {
            numerator: 30,
            denominator: 0,
        },
    };
    assert!(
        !format_matches(offer, malformed),
        "zero-denominator rate rejects"
    );
    assert!(
        !format_matches(offer, negotiated_format(1920, 1080, 30)),
        "extent stays exact"
    );
}

#[test]
fn inactive_wayland_reconfigure_rejects_invalid_cadence_transactionally() {
    let mut input = WaylandScreenCaptureInput::new(CaptureConfig::default());
    let baseline = input.settings.config_snapshot();
    let revision = input.settings.values.revision();
    let rejected = CaptureConfig {
        target_fps: MAX_REPRESENTABLE_CAPTURE_FPS + 1,
        ..baseline.clone()
    };

    let error = input
        .reconfigure(rejected)
        .expect_err("inactive Wayland capture must reject invalid cadence");

    assert!(error.to_string().contains("scheduler clock limit"));
    assert_eq!(input.settings.config_snapshot(), baseline);
    assert_eq!(input.settings.values.revision(), revision);
}

#[test]
fn failed_format_negotiation_retains_last_good_metadata_and_planes() {
    let exchange = Arc::new(AnalysisExchange::default());
    let metrics = Arc::new(CaptureCallbackMetrics::default());
    let mut callback = WaylandCaptureUserData::new(exchange, metrics);
    callback
        .activate_negotiated_format(NegotiatedFormat {
            width: 2,
            height: 2,
            format: PackedVideoFormat::Rgba,
        })
        .expect("test callback planes allocate");
    let rgba = [7_u8; 16];
    assert_eq!(
        decode_chunk(
            &rgba_view(&rgba, 0, rgba.len(), 8, 2, 2),
            &mut callback.buffers,
        )
        .drop_reason(),
        None
    );
    let previous_capacity = callback.buffers.inner.capacity;
    let previous_bytes = callback
        .buffers
        .latest_bytes()
        .expect("last-good callback frame exists")
        .to_vec();

    assert!(matches!(
        callback.activate_negotiated_format(NegotiatedFormat {
            width: u32::MAX,
            height: u32::MAX,
            format: PackedVideoFormat::Rgba,
        }),
        Err(crate::input::screen::CaptureFrameError::StorageSizeOverflow)
    ));
    assert_eq!(
        callback.negotiated,
        Some(NegotiatedFormat {
            width: 2,
            height: 2,
            format: PackedVideoFormat::Rgba,
        })
    );
    assert_eq!(callback.buffers.inner.capacity, previous_capacity);
    assert_eq!(
        callback.buffers.latest_bytes(),
        Some(previous_bytes.as_slice())
    );
}

#[test]
fn queued_retirement_waits_for_a_clean_analysis_shutdown() {
    use tokio::sync::oneshot::{self, error::TryRecvError};

    for (exit, panic, succeeds) in [
        (Ok(PipeWireLoopExit::Stopped), false, true),
        (Ok(PipeWireLoopExit::Stopped), true, false),
        (Ok(PipeWireLoopExit::Reselect), false, false),
        (Err(anyhow::anyhow!("disconnect failed")), false, false),
    ] {
        let exchange = AnalysisExchange::default();
        let (completion, mut receipt) = oneshot::channel();
        assert!(
            exchange
                .send_exact(CaptureExactCommand::Reap {
                    authority: CaptureSessionAuthority::new(1),
                    completion: Some(completion),
                })
                .is_ok()
        );
        let pending = exchange.stop();
        assert_eq!(
            receipt
                .try_recv()
                .expect_err("worker still owns the runtime"),
            TryRecvError::Empty
        );
        let (send, receive) = mpsc::channel();
        let worker = thread::spawn(move || {
            assert_eq!(
                receipt
                    .try_recv()
                    .expect_err("join must precede acknowledgment"),
                TryRecvError::Empty
            );
            send.send(receipt).expect("test keeps the receiver");
            assert!(!panic, "analysis worker panic");
        });
        let result = super::finish_analysis_worker(worker, pending, exit);
        assert_eq!(
            result.is_ok_and(|exit| exit == PipeWireLoopExit::Stopped),
            succeeds
        );
        let mut receipt = receive.recv().expect("worker returned receipt");
        if succeeds {
            receipt
                .try_recv()
                .expect("retirement acknowledged")
                .expect("worker released resources");
        } else {
            assert_eq!(
                receipt.try_recv().expect_err("no false acknowledgment"),
                TryRecvError::Closed
            );
        }
    }
}

#[test]
fn stopped_analysis_wait_wakes_and_discards_queued_pixels() {
    let mapped = [7_u8; 16];
    let mut buffers =
        DoubleBuffer::try_with_capacity(mapped.len()).expect("test callback planes allocate");
    assert_eq!(
        decode_chunk(&rgba_view(&mapped, 0, mapped.len(), 8, 2, 2), &mut buffers,).drop_reason(),
        None
    );
    let exchange = Arc::new(AnalysisExchange::default());
    exchange.publish(
        buffers
            .take_completed()
            .expect("successful decode owns a completed frame"),
    );
    let waiter = Arc::clone(&exchange);
    let handle = thread::spawn(move || {
        match waiter.wait_for_event(
            Instant::now() + Duration::from_secs(30),
            Instant::now() + Duration::from_secs(30),
            &AtomicBool::new(false),
        ) {
            Some(AnalysisEvent::Frame(frame)) => Some(frame),
            Some(
                AnalysisEvent::Adoption(_) | AnalysisEvent::Exact(_) | AnalysisEvent::Diagnostics,
            )
            | None => None,
        }
    });
    exchange.stop();

    assert!(
        handle
            .join()
            .expect("analysis waiter exits cleanly")
            .is_none()
    );
}

#[test]
fn delayed_analysis_resumes_on_the_capture_clock() {
    let mut worker = WaylandAnalysisState::new(
        settings(7),
        source(7, PhysicalOrigin { x: 0, y: 0 }, extent(1, 1)),
        CaptureConfig {
            target_fps: 50,
            ..CaptureConfig::default()
        },
        active_demand(),
    )
    .expect("analysis state");
    let start = worker.next_analysis_at;
    for (wake, expected) in [(14, 20), (54, 54), (60, 74), (80, 94)] {
        worker
            .advance_deadline(start + Duration::from_millis(wake))
            .expect("advance worker clock");
        assert_eq!(
            worker.next_analysis_at,
            start + Duration::from_millis(expected)
        );
    }
}

#[test]
fn analysis_exchange_keeps_the_newest_eligible_frame() {
    let exchange = AnalysisExchange::default();
    let mut buffers = DoubleBuffer::try_with_capacity(4).expect("test callback planes allocate");
    for value in [1_u8, 2, 3] {
        let mapped = [value; 4];
        assert_eq!(
            decode_chunk(&rgba_view(&mapped, 0, mapped.len(), 4, 1, 1), &mut buffers,)
                .drop_reason(),
            None
        );
        exchange.publish(
            buffers
                .take_completed()
                .expect("successful decode owns one plane"),
        );
    }

    let Some(AnalysisEvent::Frame(super::CallbackFrame::Shared(latest))) = exchange.wait_for_event(
        Instant::now(),
        Instant::now() + Duration::from_secs(30),
        &AtomicBool::new(false),
    ) else {
        panic!("latest frame is immediately eligible");
    };
    assert_eq!(latest.bytes(), &[3; 4]);
}

#[test]
fn analysis_exchange_prioritizes_exact_control_over_ready_pixels() {
    let exchange = AnalysisExchange::default();
    let mut buffers = DoubleBuffer::try_with_capacity(4).expect("test callback planes allocate");
    let mapped = [4_u8; 4];
    assert_eq!(
        decode_chunk(&rgba_view(&mapped, 0, mapped.len(), 4, 1, 1), &mut buffers).drop_reason(),
        None
    );
    exchange.publish(
        buffers
            .take_completed()
            .expect("successful decode owns one plane"),
    );
    assert!(
        exchange
            .send_exact(CaptureExactCommand::Reap {
                authority: CaptureSessionAuthority::new(1),
                completion: None,
            })
            .is_ok()
    );

    assert!(matches!(
        exchange.wait_for_event(
            Instant::now(),
            Instant::now() + Duration::from_secs(30),
            &AtomicBool::new(false)
        ),
        Some(AnalysisEvent::Exact(CaptureExactCommand::Reap { .. }))
    ));
    assert!(matches!(
        exchange.wait_for_event(
            Instant::now(),
            Instant::now() + Duration::from_secs(30),
            &AtomicBool::new(false)
        ),
        Some(AnalysisEvent::Frame(_))
    ));
}

#[test]
fn full_rate_capture_cannot_starve_diagnostics_or_lose_pending_pixels() {
    let exchange = AnalysisExchange::default();
    let mut buffers = DoubleBuffer::try_with_capacity(4).expect("test callback planes");
    let pixels = [5_u8; 4];
    decode_chunk(&rgba_view(&pixels, 0, 4, 4, 1, 1), &mut buffers);
    exchange.publish(buffers.take_completed().expect("decoded pixels"));
    let now = Instant::now();
    let cancel = AtomicBool::new(false);
    assert!(matches!(
        exchange.wait_for_event(now, now, &cancel),
        Some(AnalysisEvent::Diagnostics)
    ));
    assert!(matches!(
        exchange.wait_for_event(now, now + Duration::from_secs(1), &cancel),
        Some(AnalysisEvent::Frame(_))
    ));
}

#[test]
fn analysis_exchange_wakes_for_diagnostics_without_a_frame() {
    let exchange = AnalysisExchange::default();

    assert!(matches!(
        exchange.wait_for_event(
            Instant::now() + Duration::from_secs(30),
            Instant::now(),
            &AtomicBool::new(false)
        ),
        Some(AnalysisEvent::Diagnostics)
    ));
}

#[test]
fn elapsed_frame_deadline_waits_for_diagnostics_without_spinning() {
    let now = Instant::now();
    let elapsed_frame_deadline = now
        .checked_sub(Duration::from_secs(1))
        .expect("current instant supports a one-second lookback");

    assert_eq!(
        super::analysis_wait_timeout(
            elapsed_frame_deadline,
            now + Duration::from_millis(750),
            now,
        ),
        Duration::from_millis(750)
    );
}

#[test]
fn transitionary_format_fences_decoding_and_discards_queued_pixels() {
    let exchange = Arc::new(AnalysisExchange::default());
    let mut callback = WaylandCaptureUserData::new(
        Arc::clone(&exchange),
        Arc::new(CaptureCallbackMetrics::default()),
    );
    callback
        .activate_negotiated_format(NegotiatedFormat {
            width: 1,
            height: 1,
            format: PackedVideoFormat::Rgba,
        })
        .expect("test callback format activates");
    let mapped = [9_u8; 4];
    assert_eq!(
        decode_chunk(
            &rgba_view(&mapped, 0, mapped.len(), 4, 1, 1),
            &mut callback.buffers,
        )
        .drop_reason(),
        None
    );
    exchange.publish(
        callback
            .buffers
            .take_completed()
            .expect("successful decode owns one plane"),
    );
    assert!(
        exchange
            .state
            .lock()
            .expect("analysis exchange mutex is healthy")
            .latest
            .is_some()
    );

    callback.fence_decoding();

    assert!(!callback.decoding_enabled.load(Ordering::Acquire));
    assert!(callback.negotiated.is_none());
    assert!(
        exchange
            .state
            .lock()
            .expect("analysis exchange mutex is healthy")
            .latest
            .is_none()
    );
}

#[test]
fn terminal_session_invalidation_clears_only_its_epoch() {
    let settings = settings(21);
    let latest = Arc::clone(&settings.publication);
    let mut analysis = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(21, PhysicalOrigin::default(), extent(1920, 1080)),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");
    capture_raw(&mut analysis, 2, 1, 4);
    assert!(
        latest
            .lock()
            .expect("activity mutex is healthy")
            .active()
            .is_some()
    );
    assert!(settings.invalidate_session(21));
    assert!(
        latest
            .lock()
            .expect("activity mutex is healthy")
            .active()
            .is_none()
    );

    let successor_session = settings.begin_session();
    let mut successor = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(
            successor_session,
            PhysicalOrigin::default(),
            extent(1920, 1080),
        ),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("test analysis extent allocates");
    capture_raw(&mut successor, 2, 1, 5);
    assert!(!settings.invalidate_session(21));
    assert!(
        latest
            .lock()
            .expect("activity mutex is healthy")
            .active()
            .is_some()
    );
}

#[test]
#[cfg(feature = "screen-gpu-import")]
fn dma_buf_diagnostics_and_capture_preserve_the_frame_without_a_cpu_plane() {
    use crate::input::screen::{
        CapturePixelFormat, CaptureStorage, PlatformGpuApi, PlatformGpuSurface,
    };

    let settings = settings(1);
    let mut analysis = WaylandAnalysisState::new(
        Arc::clone(&settings),
        source(1, PhysicalOrigin { x: 0, y: 0 }, extent(8, 4)),
        CaptureConfig::default(),
        active_demand(),
    )
    .expect("analysis worker");
    drop(
        analysis
            .plane_pool()
            .try_acquire(128)
            .expect("old shared plane"),
    );
    assert_eq!(
        settings.admission_coordinator.snapshot().reserved_bytes(),
        128
    );
    let surface = PlatformGpuSurface::new(
        PlatformGpuApi::Vulkan,
        1,
        extent(8, 4),
        CapturePixelFormat::Bgra8,
        Arc::new(()),
    )
    .expect("opaque test storage");
    let captured_at = Instant::now();
    let crop = PixelRect::new(2, 0, 4, 4).expect("valid crop");
    let frame = super::CallbackFrame::Texture(super::gpu::CopiedFrame {
        storage: CaptureStorage::Gpu(surface),
        format: NegotiatedFormat {
            width: 8,
            height: 4,
            format: PackedVideoFormat::Bgrx,
        },
        crop: Some(crop),
        transform: CaptureRotation::Clockwise90,
        captured_at,
    });
    let metrics = CaptureCallbackMetrics::default();
    metrics.record_frame(&frame);
    metrics.record(CopyStats::dropped(ChunkDropReason::ProducerTimeout));
    let diagnostics = metrics.snapshot().diagnostics();
    let payload = diagnostics.payload();
    assert_eq!(payload["copied_frames"], 0);
    assert_eq!(payload["copied_bytes"], 0);
    assert_eq!(payload["dma_buf_frames"], 1);
    assert_eq!(payload["drop_reasons"]["producer_timeout"], 1);
    assert_eq!(payload["drop_reasons"]["buffer_unavailable"], 0);
    let frame = analysis.analyze(frame).expect("captured texture");
    assert_eq!(frame.metadata().captured_at, captured_at);
    assert_eq!(frame.metadata().geometry.crop(), Some(crop));
    assert_eq!(
        frame.metadata().geometry.rotation(),
        CaptureRotation::Clockwise90
    );
    assert!(matches!(frame.storage(), CaptureStorage::Gpu(_)));
    assert_eq!(
        settings.admission_coordinator.snapshot().reserved_bytes(),
        0
    );
}

#[test]
fn callback_metrics_count_copy_and_drop_outcomes() {
    let metrics = CaptureCallbackMetrics::default();
    metrics.record(CopyStats {
        bytes_copied: 16,
        rows_copied: 2,
        drop_reason: None,
    });
    metrics.record(CopyStats::dropped(ChunkDropReason::TruncatedChunk));

    assert_eq!(
        metrics.snapshot(),
        super::CaptureCallbackMetricsSnapshot {
            copied_frames: 1,
            dropped_frames: 1,
            copied_bytes: 16,
            drop_reasons: std::array::from_fn(|index| {
                u64::from(index == ChunkDropReason::TruncatedChunk.index())
            }),
            ..super::CaptureCallbackMetricsSnapshot::default()
        }
    );
}

#[test]
fn callback_predecode_failures_are_all_counted() {
    let metrics = Arc::new(CaptureCallbackMetrics::default());
    let callback =
        WaylandCaptureUserData::new(Arc::new(AnalysisExchange::default()), Arc::clone(&metrics));
    for reason in [
        ChunkDropReason::MissingBuffer,
        ChunkDropReason::MissingPlane,
        ChunkDropReason::MissingFormat,
        ChunkDropReason::UnmappedPlane,
        ChunkDropReason::InvalidChunkBounds,
    ] {
        callback.record_drop(reason);
    }

    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.dropped_frames, 5);
    for reason in [
        ChunkDropReason::MissingBuffer,
        ChunkDropReason::MissingPlane,
        ChunkDropReason::MissingFormat,
        ChunkDropReason::UnmappedPlane,
        ChunkDropReason::InvalidChunkBounds,
    ] {
        assert_eq!(snapshot.drop_reasons[reason.index()], 1);
    }
    assert_eq!(
        snapshot.drop_reasons.iter().copied().sum::<u64>(),
        snapshot.dropped_frames
    );
}

#[test]
fn callback_diagnostics_publish_exact_drop_reasons_to_source_status() {
    let metrics = CaptureCallbackMetrics::default();
    metrics.record(CopyStats::dropped(ChunkDropReason::InvalidCrop));
    metrics.record(CopyStats::dropped(ChunkDropReason::InvalidCrop));
    metrics.record(CopyStats::dropped(ChunkDropReason::InvalidTransform));

    let mut reporter = SourceStatusReporter::new(
        "wayland:diagnostics",
        SourceKind::Screen,
        "wayland_pipewire",
        true,
        true,
        true,
    );
    reporter.set_source_graph_generation(1);
    let writer = reporter
        .begin_session()
        .expect("diagnostics session should begin")
        .expect("manager generation should create a diagnostics session");
    assert!(writer.publish_status_diagnostics(Some(metrics.snapshot().diagnostics())));

    let status = reporter.handle().snapshot();
    let diagnostics = status
        .diagnostics
        .as_ref()
        .expect("Wayland callback diagnostics should be visible in source status");
    assert_eq!(diagnostics.schema(), "wayland.pipewire.capture");
    assert_eq!(diagnostics.payload()["dropped_frames"], 3);
    assert_eq!(diagnostics.payload()["drop_reasons"]["invalid_crop"], 2);
    assert_eq!(
        diagnostics.payload()["drop_reasons"]["invalid_transform"],
        1
    );
    assert_eq!(diagnostics.payload()["drop_reasons"]["missing_buffer"], 0);
}

#[test]
fn replacement_worker_reapplies_active_demand_state() {
    let demand = active_demand();
    let previous = AtomicU64::new(initial_worker_demand(false));
    set_worker_demand(&previous, demand.is_active());
    assert!(worker_demanded(&previous));

    let replacement = AtomicU64::new(initial_worker_demand(false));
    set_worker_demand(&replacement, demand.is_active());
    assert!(worker_demanded(&replacement));
    assert_eq!(worker_demand_epoch(previous.load(Ordering::Acquire)), 1);
    assert_eq!(worker_demand_epoch(replacement.load(Ordering::Acquire)), 1);
}

#[test]
fn callback_buffer_reuse_preserves_length_without_zero_filling() {
    let mut buffers = DoubleBuffer::try_with_capacity(16).expect("test callback planes allocate");
    {
        let mut available = buffers
            .inner
            .available
            .lock()
            .expect("callback buffer mutex is healthy");
        for plane in &mut *available {
            assert_eq!(plane.len(), 16);
            plane.fill(0xa5);
        }
    }

    let mapped = [1_u8, 2, 3, 4];
    assert_eq!(
        decode_chunk(&rgba_view(&mapped, 0, mapped.len(), 4, 1, 1), &mut buffers).drop_reason(),
        None
    );
    let decoded = buffers
        .take_completed()
        .expect("successful callback copy retains its plane");
    assert_eq!(decoded.bytes(), &mapped);
    let storage = decoded
        .plane
        .buffer
        .as_deref()
        .expect("decoded plane owns its storage");
    assert_eq!(storage.len(), 16);
    assert!(storage[4..].iter().all(|byte| *byte == 0xa5));
    drop(decoded);

    let available = buffers
        .inner
        .available
        .lock()
        .expect("callback buffer mutex is healthy");
    assert!(available.iter().all(|plane| plane.len() == 16));
}

#[test]
fn callback_drops_instead_of_allocating_a_third_plane() {
    let mapped = [4_u8; 4];
    let view = rgba_view(&mapped, 0, mapped.len(), 4, 1, 1);
    let mut buffers =
        DoubleBuffer::try_with_capacity(mapped.len()).expect("test callback planes allocate");
    assert_eq!(decode_chunk(&view, &mut buffers).drop_reason(), None);
    let first = buffers
        .take_completed()
        .expect("first callback plane remains externally owned");
    assert_eq!(decode_chunk(&view, &mut buffers).drop_reason(), None);
    assert_eq!(
        decode_chunk(&view, &mut buffers).drop_reason(),
        Some(ChunkDropReason::BufferUnavailable)
    );
    drop(first);
    assert_eq!(decode_chunk(&view, &mut buffers).drop_reason(), None);
}
