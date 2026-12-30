use std::sync::Arc;
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;

use hypercolor_core::device::DeviceOutputStatistics;
use hypercolor_daemon::device_metrics::{DeviceMetricsCollector, DeviceMetricsSnapshot};
use hypercolor_types::device::DeviceId;

fn sample_stats(
    device_id: DeviceId,
    frames_sent: u64,
    bytes_sent: u64,
    errors_total: u64,
    last_error: Option<&str>,
) -> DeviceOutputStatistics {
    sample_stats_with_received(
        device_id,
        frames_sent,
        frames_sent,
        bytes_sent,
        errors_total,
        last_error,
    )
}

fn sample_stats_with_received(
    device_id: DeviceId,
    frames_received: u64,
    frames_sent: u64,
    bytes_sent: u64,
    errors_total: u64,
    last_error: Option<&str>,
) -> DeviceOutputStatistics {
    DeviceOutputStatistics {
        backend_id: "wled".to_owned(),
        device_id,
        mapped_layout_ids: vec!["device:test".to_owned()],
        target_fps: 60,
        target_interval_ms: Some(17),
        max_frame_silence_ms: Some(2_000),
        uses_frame_sink: false,
        worker_finished: false,
        worker_recoveries: 2,
        frames_received,
        accepted: frames_received,
        frames_sent,
        transport_started: frames_sent.saturating_add(errors_total),
        transport_completed: frames_sent,
        transport_failed: errors_total,
        transport_declined: 0,
        frames_suppressed: 0,
        backend_suppressed: 0,
        cached_payload_reassertions: 0,
        bytes_sent,
        completed_payload_bytes: bytes_sent,
        frames_dropped: 2,
        coalesced: 2,
        coalesced_target_cadence: 1,
        coalesced_backend_overrun: 1,
        avg_latency_ms: 14,
        avg_queue_wait_ms: 3,
        avg_write_ms: 5,
        avg_transport_latency_ms: 5,
        last_error: last_error.map(str::to_owned),
        errors_total,
        write_failure_warnings_total: errors_total,
        last_sent_ago_ms: Some(25),
        last_sequence: frames_sent,
        queue_generation: 1,
        last_transport_started_sequence: frames_sent.saturating_add(errors_total),
        last_transport_completed_sequence: frames_sent,
        last_transport_failed_sequence: errors_total,
        display_queue_generation: None,
        display_transport_started: 0,
        display_transport_completed: 0,
        display_transport_failed: 0,
    }
}

#[test]
fn collector_reports_zero_rates_without_a_baseline() {
    let device_id = DeviceId::new();
    let snapshot = Arc::new(ArcSwap::from_pointee(DeviceMetricsSnapshot::default()));
    let mut collector = DeviceMetricsCollector::new(Arc::clone(&snapshot));
    let now = Instant::now();

    let collected = collector.update_from_statistics_at(
        vec![sample_stats(device_id, 10, 120, 0, None)],
        now,
        1_000,
    );

    assert_eq!(collected.taken_at_ms, 1_000);
    assert_eq!(collected.items.len(), 1);
    assert_eq!(collected.items[0].id, device_id);
    assert_eq!(collected.items[0].fps_sent, 0.0);
    assert_eq!(collected.items[0].delivered_fps, 0.0);
    assert_eq!(collected.items[0].accepted_fps, 0.0);
    assert_eq!(collected.items[0].fps_queued, 0.0);
    assert_eq!(collected.items[0].fps_actual, 0.0);
    assert_eq!(collected.items[0].payload_bps_estimate, 0);
    assert_eq!(collected.items[0].worker_recoveries, 2);
}

#[test]
fn collector_distinguishes_cadence_and_backend_skips_from_real_lag() {
    let id = DeviceId::new();
    let mut collector = DeviceMetricsCollector::new(Arc::new(ArcSwap::from_pointee(
        DeviceMetricsSnapshot::default(),
    )));
    let start = Instant::now();
    let mut sample = sample_stats(id, 0, 0, 0, None);
    sample.target_fps = 30;
    sample.coalesced_target_cadence = 0;
    collector.update_from_statistics_at(vec![sample.clone()], start, 0);

    let mut read = |sample: &DeviceOutputStatistics, seconds| {
        collector
            .update_from_statistics_at(
                vec![sample.clone()],
                start + Duration::from_secs(seconds),
                0,
            )
            .items
            .remove(0)
    };
    sample.frames_received = 60;
    sample.transport_completed = 10;
    sample.coalesced_target_cadence = 30;
    sample.backend_suppressed = 20;
    sample.frames_suppressed = 28;
    sample.cached_payload_reassertions = 2;
    let paced = read(&sample, 1);
    assert!(!paced.lagging);
    assert_eq!(paced.backend_suppressed, 20);
    assert_eq!(paced.frames_suppressed, 28);
    assert_eq!(paced.cached_payload_reassertions, 2);

    sample.frames_received += 60;
    sample.transport_completed += 10;
    sample.coalesced_target_cadence += 30;
    sample.coalesced_backend_overrun += 20;
    sample.frames_suppressed += 20; // exact duplicates before admission
    assert!(read(&sample, 2).lagging);

    sample.frames_received += 60;
    sample.transport_completed += 30;
    assert!(!read(&sample, 3).lagging);
    sample.queue_generation += 1;
    sample.frames_received += 60;
    assert!(!read(&sample, 4).lagging);
}

#[test]
fn collector_preserves_display_lane_telemetry() {
    let device_id = DeviceId::new();
    let snapshot = Arc::new(ArcSwap::from_pointee(DeviceMetricsSnapshot::default()));
    let mut collector = DeviceMetricsCollector::new(Arc::clone(&snapshot));
    let mut statistics = sample_stats(device_id, 4, 128, 0, None);
    statistics.display_queue_generation = Some(9);
    statistics.display_transport_started = 7;
    statistics.display_transport_completed = 6;
    statistics.display_transport_failed = 1;

    let published = collector.update_from_statistics_at(vec![statistics], Instant::now(), 42);

    assert_eq!(published.items.len(), 1);
    assert_eq!(published.items[0].display_queue_generation, Some(9));
    assert_eq!(published.items[0].display_transport_started, 7);
    assert_eq!(published.items[0].display_transport_completed, 6);
    assert_eq!(published.items[0].display_transport_failed, 1);
}

#[test]
fn collector_preserves_declined_deliveries() {
    let device_id = DeviceId::new();
    let snapshot = Arc::new(ArcSwap::from_pointee(DeviceMetricsSnapshot::default()));
    let mut collector = DeviceMetricsCollector::new(Arc::clone(&snapshot));
    let mut statistics = sample_stats(device_id, 3, 36, 0, None);
    statistics.transport_declined = 2;
    statistics.transport_started = 5;

    let published = collector.update_from_statistics_at(vec![statistics], Instant::now(), 42);

    assert_eq!(published.items.len(), 1);
    assert_eq!(published.items[0].transport_declined, 2);
    assert_eq!(published.items[0].transport_started, 5);
    assert_eq!(published.items[0].frames_sent, 3);
    assert_eq!(published.items[0].errors_total, 0);
}

#[test]
fn collector_derives_rates_from_counter_deltas_and_sanitizes_errors() {
    let device_id = DeviceId::new();
    let snapshot = Arc::new(ArcSwap::from_pointee(DeviceMetricsSnapshot::default()));
    let mut collector = DeviceMetricsCollector::new(snapshot);
    let started_at = Instant::now();

    let _ = collector.update_from_statistics_at(
        vec![sample_stats(device_id, 10, 120, 0, None)],
        started_at,
        1_000,
    );
    let collected = collector.update_from_statistics_at(
        vec![sample_stats(
            device_id,
            40,
            420,
            2,
            Some("socket timeout\n192.168.1.20"),
        )],
        started_at + Duration::from_millis(500),
        1_500,
    );

    assert_eq!(collected.items.len(), 1);
    assert_eq!(collected.items[0].fps_target, 60);
    assert!((collected.items[0].fps_sent - 60.0).abs() < f32::EPSILON);
    assert!((collected.items[0].fps_queued - 60.0).abs() < f32::EPSILON);
    assert!((collected.items[0].fps_actual - 60.0).abs() < f32::EPSILON);
    assert_eq!(collected.items[0].frames_received, 40);
    assert_eq!(collected.items[0].payload_bps_estimate, 600);
    assert_eq!(collected.items[0].errors_total, 2);
    assert_eq!(
        collected.items[0].last_error.as_deref(),
        Some("socket timeout 192.168.1.20")
    );
}

#[test]
fn collector_reports_queued_and_sent_rates_separately() {
    let device_id = DeviceId::new();
    let snapshot = Arc::new(ArcSwap::from_pointee(DeviceMetricsSnapshot::default()));
    let mut collector = DeviceMetricsCollector::new(snapshot);
    let started_at = Instant::now();

    let mut initial = sample_stats_with_received(device_id, 10, 10, 120, 0, None);
    initial.accepted = 12;
    let _ = collector.update_from_statistics_at(vec![initial], started_at, 1_000);
    let mut next = sample_stats_with_received(device_id, 40, 25, 270, 0, None);
    next.accepted = 45;
    let collected = collector.update_from_statistics_at(
        vec![next],
        started_at + Duration::from_millis(500),
        1_500,
    );

    let item = &collected.items[0];
    assert!((item.fps_queued - 60.0).abs() < f32::EPSILON);
    assert!((item.fps_sent - 30.0).abs() < f32::EPSILON);
    assert!((item.delivered_fps - 30.0).abs() < f32::EPSILON);
    assert!((item.accepted_fps - 66.0).abs() < f32::EPSILON);
    assert!((item.fps_actual - item.fps_sent).abs() < f32::EPSILON);
    assert_eq!(item.coalesced_target_cadence, 1);
    assert_eq!(item.coalesced_backend_overrun, 1);
}

#[test]
fn collector_smooths_fps_after_initial_rate_sample() {
    let device_id = DeviceId::new();
    let snapshot = Arc::new(ArcSwap::from_pointee(DeviceMetricsSnapshot::default()));
    let mut collector = DeviceMetricsCollector::new(snapshot);
    let started_at = Instant::now();

    let _ = collector.update_from_statistics_at(
        vec![sample_stats(device_id, 10, 120, 0, None)],
        started_at,
        1_000,
    );
    let _ = collector.update_from_statistics_at(
        vec![sample_stats(device_id, 40, 420, 0, None)],
        started_at + Duration::from_millis(500),
        1_500,
    );
    let collected = collector.update_from_statistics_at(
        vec![sample_stats(device_id, 40, 420, 0, None)],
        started_at + Duration::from_secs(1),
        2_000,
    );

    let fps = collected.items[0].fps_sent;
    assert!(fps > 0.0, "smoothed fps should decay instead of snapping");
    assert!(fps < 60.0, "smoothed fps should still reflect the slowdown");
}

#[test]
fn collector_holds_smoothed_fps_when_elapsed_time_is_zero() {
    let device_id = DeviceId::new();
    let snapshot = Arc::new(ArcSwap::from_pointee(DeviceMetricsSnapshot::default()));
    let mut collector = DeviceMetricsCollector::new(snapshot);
    let started_at = Instant::now();

    let _ = collector.update_from_statistics_at(
        vec![sample_stats(device_id, 10, 120, 0, None)],
        started_at,
        1_000,
    );
    let _ = collector.update_from_statistics_at(
        vec![sample_stats(device_id, 40, 420, 0, None)],
        started_at + Duration::from_millis(500),
        1_500,
    );
    let collected = collector.update_from_statistics_at(
        vec![sample_stats(device_id, 70, 720, 0, None)],
        started_at + Duration::from_millis(500),
        1_500,
    );

    assert!((collected.items[0].fps_sent - 60.0).abs() < f32::EPSILON);
}

#[tokio::test]
async fn snapshot_store_returns_identical_values_to_concurrent_readers() {
    let device_id = DeviceId::new();
    let snapshot = Arc::new(ArcSwap::from_pointee(DeviceMetricsSnapshot::default()));
    let mut collector = DeviceMetricsCollector::new(Arc::clone(&snapshot));

    let _ = collector.update_from_statistics_at(
        vec![sample_stats(device_id, 15, 180, 1, Some("temporary error"))],
        Instant::now(),
        2_000,
    );

    let left_store = Arc::clone(&snapshot);
    let right_store = Arc::clone(&snapshot);
    let left = tokio::spawn(async move { left_store.load_full().as_ref().clone() });
    let right = tokio::spawn(async move { right_store.load_full().as_ref().clone() });

    let left_snapshot = left.await.expect("left reader should complete");
    let right_snapshot = right.await.expect("right reader should complete");
    assert_eq!(left_snapshot, right_snapshot);
}
