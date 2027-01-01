use axum::body::Bytes;
use hypercolor_leptos_ext::ws::registry::TopicId;
use hypercolor_leptos_ext::ws::{
    PreviewFrame, PreviewFrameChannel, PreviewPixelFormat, PreviewStreamId, PreviewTransportLimits,
    ZonePreviewFrame,
};

use super::{
    PreviewCursorQueue, PreviewOutboundError, PreviewOutboundItem, PreviewOutboundLimits,
    PreviewPublication, PreviewPublishOutcome, PreviewSendCursor,
    preview_outbound_channel_with_limits,
};
use crate::interactive_preview::{PreviewCapacityLedger, PreviewResourceLedger};

fn next_publication(receiver: &super::PreviewOutboundReceiver) -> PreviewPublication {
    loop {
        match receiver.try_recv().expect("preview outbound item") {
            PreviewOutboundItem::Publication(publication) => return publication,
            PreviewOutboundItem::Cancellation(_) => {}
        }
    }
}

fn passive_frame(channel: PreviewFrameChannel, frame_number: u32, payload_len: usize) -> Bytes {
    PreviewFrame {
        channel,
        frame_number,
        timestamp_ms: frame_number,
        width: u32::try_from(payload_len / 4).expect("fixture width fits u32"),
        height: 1,
        format: PreviewPixelFormat::Rgba,
        payload: Bytes::from(vec![
            u8::try_from(frame_number).unwrap_or(u8::MAX);
            payload_len
        ]),
    }
    .try_encode()
    .expect("fixture frame encodes")
}

fn zone_frame(index: u64) -> (PreviewStreamId, Bytes) {
    let mut scene_id = [0_u8; 16];
    scene_id[..8].copy_from_slice(&index.to_le_bytes());
    let zone_id = [7_u8; 16];
    let encoded = ZonePreviewFrame {
        scene_id,
        zone_id,
        frame_number: 1,
        timestamp_ms: u32::try_from(index).expect("fixture index fits u32"),
        width: 1,
        height: 1,
        format: PreviewPixelFormat::Rgba,
        payload: Bytes::from_static(&[1, 2, 3, 4]),
    }
    .try_encode()
    .expect("zone fixture encodes");
    (PreviewStreamId::Zone { scene_id, zone_id }, encoded)
}

#[test]
fn queued_replacement_holds_each_resource_generation_until_transport_releases_it() {
    let capacity = PreviewCapacityLedger::new(30);
    let old_lane = capacity
        .try_reserve(PreviewResourceLedger {
            metadata_bytes: 10,
            ..PreviewResourceLedger::default()
        })
        .expect("old generation should fit");
    let old_frame = passive_frame(PreviewFrameChannel::Canvas, 1, 4);
    let max_publication_bytes = old_frame.len();
    let (sender, _receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes,
        max_connection_bytes: max_publication_bytes,
    });
    let stream = PreviewStreamId::Passive(PreviewFrameChannel::Canvas);
    sender
        .publish_with_resource_guard(stream.clone(), old_frame, None, old_lane.clone())
        .expect("old generation should queue");
    drop(old_lane);
    assert_eq!(
        capacity
            .snapshot()
            .used
            .total_bytes()
            .expect("old generation ledger should remain representable"),
        10
    );

    let new_lane = capacity
        .try_reserve(PreviewResourceLedger {
            metadata_bytes: 20,
            ..PreviewResourceLedger::default()
        })
        .expect("resize should admit old and new generations transactionally");
    assert_eq!(
        capacity
            .snapshot()
            .used
            .total_bytes()
            .expect("overlap ledger should remain representable"),
        30
    );
    let new_frame = passive_frame(PreviewFrameChannel::Canvas, 2, 4);
    assert_eq!(
        sender
            .publish_with_resource_guard(stream.clone(), new_frame, None, new_lane.clone())
            .expect("new generation should replace the queued old generation"),
        PreviewPublishOutcome::Replaced
    );
    assert_eq!(
        capacity
            .snapshot()
            .used
            .total_bytes()
            .expect("new generation ledger should remain representable"),
        20
    );

    drop(new_lane);
    assert_eq!(
        capacity
            .snapshot()
            .used
            .total_bytes()
            .expect("queued new generation should retain its reservation"),
        20
    );
    assert!(sender.cancel(&stream).expect("queued generation cancels"));
    assert_eq!(
        capacity
            .snapshot()
            .used
            .total_bytes()
            .expect("cancelled generation ledger should remain representable"),
        0
    );
}

#[test]
fn router_counts_in_flight_publications_against_connection_budget() {
    let canvas = passive_frame(PreviewFrameChannel::Canvas, 1, 64);
    let screen = passive_frame(PreviewFrameChannel::ScreenCanvas, 2, 64);
    let max_publication_bytes = canvas.len().max(screen.len());
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes,
        max_connection_bytes: max_publication_bytes,
    });
    sender
        .publish(
            PreviewStreamId::Passive(PreviewFrameChannel::Canvas),
            canvas,
            None,
        )
        .expect("canvas queues");
    let in_flight = next_publication(&receiver);

    assert!(matches!(
        sender.publish(
            PreviewStreamId::Passive(PreviewFrameChannel::ScreenCanvas),
            screen.clone(),
            None,
        ),
        Err(PreviewOutboundError::ConnectionBusy { .. })
    ));

    receiver.complete(&in_flight);
    assert!(matches!(
        sender.publish(
            PreviewStreamId::Passive(PreviewFrameChannel::ScreenCanvas),
            screen,
            None,
        ),
        Ok(PreviewPublishOutcome::Queued)
    ));
}

/// A picture on its way out survives the ones rendered meanwhile. Only the
/// newest of those is kept, and it is not offered before the first is done.
#[test]
fn a_started_picture_finishes_and_the_newest_one_follows_it() {
    let bytes = passive_frame(PreviewFrameChannel::Canvas, 1, 512).len();
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: bytes,
        max_connection_bytes: bytes * 2,
    });
    let stream = PreviewStreamId::Passive(PreviewFrameChannel::Canvas);
    let publish = |frame_number| {
        sender
            .publish(
                stream.clone(),
                passive_frame(PreviewFrameChannel::Canvas, frame_number, 512),
                None,
            )
            .expect("picture queues")
    };

    publish(1);
    let mut started =
        PreviewSendCursor::new(next_publication(&receiver), 128).expect("cursor builds");
    assert!(started.next_message().expect("chunk encodes").is_some());
    assert_eq!(publish(2), PreviewPublishOutcome::Queued);
    assert_eq!(publish(3), PreviewPublishOutcome::Replaced);
    assert!(
        receiver.try_recv().is_none(),
        "nothing cancels or overtakes"
    );
    assert!(receiver.is_current(started.publication()));

    while started.next_message().expect("chunk encodes").is_some() {}
    receiver.complete(started.publication());
    let newest = next_publication(&receiver);
    assert_eq!(newest.metadata.frame_number, 3);
    receiver.complete(&newest);
    assert!(receiver.try_recv().is_none());
}

/// Unsubscribing reaches the started picture through the newer one waiting
/// behind it, which goes too.
#[test]
fn unsubscribing_cancels_the_started_picture_and_the_one_behind_it() {
    let bytes = passive_frame(PreviewFrameChannel::Canvas, 1, 64).len();
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: bytes,
        max_connection_bytes: bytes * 2,
    });
    let stream = PreviewStreamId::Passive(PreviewFrameChannel::Canvas);
    let publish = |frame_number| {
        sender
            .publish(
                stream.clone(),
                passive_frame(PreviewFrameChannel::Canvas, frame_number, 64),
                None,
            )
            .expect("picture queues")
    };
    publish(1);
    let started = next_publication(&receiver);
    publish(2);

    assert!(matches!(
        sender.cancel_subscription(TopicId::Canvas, None),
        Ok(1)
    ));

    assert!(!receiver.is_current(&started));
    let Some(PreviewOutboundItem::Cancellation(cancellation)) = receiver.try_recv() else {
        panic!("expected a cancellation");
    };
    assert_eq!(cancellation.stream, stream);
    assert!(cancellation.publication_id >= started.publication_id());
    receiver.complete(&started);
    assert!(receiver.try_recv().is_none());
}

/// A stream that publishes while it waits for its turn sends its newest
/// picture in that turn. It never goes back behind the streams it waited for.
#[test]
fn a_picture_that_never_started_yields_its_turn_to_the_newest() {
    let bytes = passive_frame(PreviewFrameChannel::Canvas, 1, 64).len();
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: bytes,
        max_connection_bytes: bytes * 2,
    });
    for frame_number in 1..=2 {
        let publish = |frame_number| {
            sender
                .publish(
                    PreviewStreamId::Passive(PreviewFrameChannel::Canvas),
                    passive_frame(PreviewFrameChannel::Canvas, frame_number, 64),
                    None,
                )
                .expect("picture queues")
        };
        publish(frame_number * 10);
        let unsent = next_publication(&receiver);
        assert!(receiver.take_newer(&unsent).is_none());
        publish(frame_number * 10 + 1);

        let newest = receiver.take_newer(&unsent).expect("newer picture waits");

        assert_eq!(newest.metadata.frame_number, frame_number * 10 + 1);
        assert!(!receiver.is_current(&unsent));
        assert!(receiver.is_current(&newest));
        assert!(receiver.try_recv().is_none());
        receiver.complete(&newest);
    }
    let state = sender
        .shared
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(state.retained_bytes(), 0);
    assert_eq!(state.sender_state_bytes(), 0);
}

#[test]
fn a_picture_of_another_shape_cancels_the_one_in_flight() {
    let first = passive_frame(PreviewFrameChannel::Canvas, 1, 64);
    let second = passive_frame(PreviewFrameChannel::Canvas, 2, 128);
    let publication_bytes = first.len().max(second.len());
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: publication_bytes,
        max_connection_bytes: publication_bytes * 2,
    });
    let stream = PreviewStreamId::Passive(PreviewFrameChannel::Canvas);
    sender
        .publish(stream.clone(), first, None)
        .expect("first frame queues");
    let old = next_publication(&receiver);
    sender
        .publish(stream, second, None)
        .expect("new frame queues while old is in flight");
    assert!(!receiver.is_current(&old));
    receiver.complete(&old);
    let cancellation = receiver.try_recv().expect("supersession cancellation");
    assert!(matches!(cancellation, PreviewOutboundItem::Cancellation(_)));
    let new = next_publication(&receiver);
    assert!(receiver.is_current(&new));
    receiver.complete(&new);
}

#[test]
fn cancellation_aborts_cursor_after_its_first_chunk() {
    let frame = passive_frame(PreviewFrameChannel::Canvas, 1, 512);
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: frame.len(),
        max_connection_bytes: frame.len(),
    });
    let stream = PreviewStreamId::Passive(PreviewFrameChannel::Canvas);
    sender
        .publish(stream.clone(), frame, None)
        .expect("publication queues");
    let publication = next_publication(&receiver);
    let publication_id = publication.publication_id();
    let mut cursors = PreviewCursorQueue::with_limits(PreviewTransportLimits::default());
    let mut cursor = PreviewSendCursor::new(publication, 128).expect("cursor builds");
    assert!(
        cursor
            .next_message()
            .expect("first chunk encodes")
            .is_some()
    );
    assert!(!cursor.is_complete());
    cursors.try_insert(cursor).expect("cursor queues");

    assert!(matches!(sender.cancel(&stream), Ok(true)));
    let PreviewOutboundItem::Cancellation(cancellation) = receiver
        .try_recv()
        .expect("publication-specific cancellation")
    else {
        panic!("expected cancellation before more chunks");
    };
    assert_eq!(cancellation.stream, stream);
    assert_eq!(cancellation.publication_id, publication_id);
    let cancelled = cursors
        .remove_cancelled(&cancellation)
        .expect("partial cursor is removed");
    receiver.complete(cancelled.publication());
    assert!(cursors.is_empty());
}

#[test]
fn router_never_evicts_a_sibling_stream_to_admit_new_work() {
    let canvas = passive_frame(PreviewFrameChannel::Canvas, 1, 64);
    let screen = passive_frame(PreviewFrameChannel::ScreenCanvas, 2, 64);
    let publication_bytes = canvas.len().max(screen.len());
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: publication_bytes,
        max_connection_bytes: publication_bytes,
    });
    let canvas_stream = PreviewStreamId::Passive(PreviewFrameChannel::Canvas);
    sender
        .publish(canvas_stream.clone(), canvas, None)
        .expect("canvas queues");
    assert!(matches!(
        sender.publish(
            PreviewStreamId::Passive(PreviewFrameChannel::ScreenCanvas),
            screen.clone(),
            None,
        ),
        Err(PreviewOutboundError::ConnectionBusy { .. })
    ));
    let canvas_publication = next_publication(&receiver);
    assert_eq!(
        canvas_publication.stream(),
        &canvas_stream,
        "capacity pressure must not evict another stream's latest value"
    );
    receiver.complete(&canvas_publication);
    sender
        .publish(
            PreviewStreamId::Passive(PreviewFrameChannel::ScreenCanvas),
            screen,
            None,
        )
        .expect("screen queues after capacity is released");
}

#[test]
fn replacement_moves_stream_to_fifo_tail() {
    let canvas = passive_frame(PreviewFrameChannel::Canvas, 1, 64);
    let screen = passive_frame(PreviewFrameChannel::ScreenCanvas, 2, 64);
    let canvas_next = passive_frame(PreviewFrameChannel::Canvas, 3, 64);
    let publication_bytes = canvas.len().max(screen.len()).max(canvas_next.len());
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: publication_bytes,
        max_connection_bytes: publication_bytes * 2,
    });
    let canvas_stream = PreviewStreamId::Passive(PreviewFrameChannel::Canvas);
    sender
        .publish(canvas_stream.clone(), canvas, None)
        .expect("canvas queues");
    sender
        .publish(
            PreviewStreamId::Passive(PreviewFrameChannel::ScreenCanvas),
            screen,
            None,
        )
        .expect("screen queues");
    sender
        .publish(canvas_stream, canvas_next, None)
        .expect("canvas replacement queues");

    assert!(matches!(
        receiver.try_recv(),
        Some(PreviewOutboundItem::Cancellation(_))
    ));
    assert_eq!(
        next_publication(&receiver).stream(),
        &PreviewStreamId::Passive(PreviewFrameChannel::ScreenCanvas)
    );
    assert_eq!(
        next_publication(&receiver).stream(),
        &PreviewStreamId::Passive(PreviewFrameChannel::Canvas)
    );
}

#[test]
fn replacement_churn_coalesces_cancellation_state() {
    let frame = passive_frame(PreviewFrameChannel::Canvas, 1, 64);
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: frame.len(),
        max_connection_bytes: frame.len(),
    });
    let stream = PreviewStreamId::Passive(PreviewFrameChannel::Canvas);
    for frame_number in 1..=100 {
        sender
            .publish(
                stream.clone(),
                passive_frame(PreviewFrameChannel::Canvas, frame_number, 64),
                None,
            )
            .expect("latest publication replaces cleanly");
    }

    let PreviewOutboundItem::Cancellation(cancellation) =
        receiver.try_recv().expect("coalesced cancellation")
    else {
        panic!("expected cancellation before latest publication");
    };
    assert_eq!(cancellation.publication_id, 99);
    assert_eq!(next_publication(&receiver).publication_id(), 100);
    assert!(receiver.try_recv().is_none());
}

#[test]
fn sender_admits_streams_by_state_bytes() {
    let limits = PreviewTransportLimits::default();
    let (sender, _receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: 1_024,
        max_connection_bytes: 1_024 * 1_024,
    });
    for index in 0..257_u64 {
        let (stream, encoded) = zone_frame(index);
        sender
            .publish(stream, encoded, None)
            .expect("byte budget admits stream metadata");
    }

    let state = sender
        .shared
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(state.current.len(), 257);
    assert!(state.sender_state_bytes() <= limits.max_sender_state_bytes);
}

#[test]
fn cancellation_delivery_releases_sender_state_bytes() {
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: 1_024,
        max_connection_bytes: 1_024,
    });
    let (stream, encoded) = zone_frame(1);
    sender
        .publish(stream.clone(), encoded, None)
        .expect("publication queues");
    assert!(sender.cancel(&stream).expect("publication cancels"));
    {
        let state = sender
            .shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(state.sender_state_bytes() > 0);
    }

    assert!(matches!(
        receiver.try_recv(),
        Some(PreviewOutboundItem::Cancellation(_))
    ));
    let state = sender
        .shared
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(state.sender_state_bytes(), 0);
}

#[test]
fn router_allocation_failure_is_reported_without_panicking() {
    let frame = passive_frame(PreviewFrameChannel::Canvas, 1, 64);
    let (sender, _receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: frame.len(),
        max_connection_bytes: frame.len(),
    });
    let mut state = sender
        .shared
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    state.transport_limits.max_sender_state_bytes = usize::MAX;

    assert!(matches!(
        state.try_reserve_cancellations(usize::MAX, usize::MAX),
        Err(PreviewOutboundError::RouterAllocationFailed { .. })
    ));
    assert!(state.pending_cancellations.is_empty());
}

#[test]
fn cursor_queue_rotates_chunked_streams_round_robin() {
    let canvas = passive_frame(PreviewFrameChannel::Canvas, 1, 512);
    let screen = passive_frame(PreviewFrameChannel::ScreenCanvas, 2, 512);
    let publication_bytes = canvas.len().max(screen.len());
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: publication_bytes,
        max_connection_bytes: publication_bytes * 2,
    });
    sender
        .publish(
            PreviewStreamId::Passive(PreviewFrameChannel::Canvas),
            canvas,
            None,
        )
        .expect("canvas queues");
    sender
        .publish(
            PreviewStreamId::Passive(PreviewFrameChannel::ScreenCanvas),
            screen,
            None,
        )
        .expect("screen queues");

    let mut cursors = PreviewCursorQueue::with_limits(PreviewTransportLimits::default());
    for publication in [next_publication(&receiver), next_publication(&receiver)] {
        cursors
            .try_insert(PreviewSendCursor::new(publication, 128).expect("cursor builds"))
            .expect("cursor queues");
    }

    let mut turns = Vec::new();
    for _ in 0..4 {
        let mut cursor = cursors.pop_next().expect("cursor turn available");
        turns.push(cursor.publication().stream().clone());
        assert!(cursor.next_message().expect("chunk encodes").is_some());
        cursors.requeue(cursor);
    }
    assert_eq!(
        turns,
        [
            PreviewStreamId::Passive(PreviewFrameChannel::Canvas),
            PreviewStreamId::Passive(PreviewFrameChannel::ScreenCanvas),
            PreviewStreamId::Passive(PreviewFrameChannel::Canvas),
            PreviewStreamId::Passive(PreviewFrameChannel::ScreenCanvas),
        ]
    );
}

#[test]
fn cursor_queue_enforces_exact_byte_budget_and_releases_on_remove() {
    let limits = PreviewTransportLimits::default();
    let (sender, receiver) = preview_outbound_channel_with_limits(PreviewOutboundLimits {
        max_publication_bytes: 1_024,
        max_connection_bytes: 2_048,
    });
    for index in 1..=2 {
        let (stream, encoded) = zone_frame(index);
        sender
            .publish(stream, encoded, None)
            .expect("cursor fixture queues");
    }
    let first = PreviewSendCursor::with_limits(next_publication(&receiver), limits)
        .expect("first cursor builds");
    let second = PreviewSendCursor::with_limits(next_publication(&receiver), limits)
        .expect("second cursor builds");

    let mut probe = PreviewCursorQueue::with_limits(limits);
    probe.try_insert(first).expect("probe cursor queues");
    let exact_state_bytes = probe.state_bytes;
    let first_stream = probe.head.clone().expect("probe cursor has a head");
    assert!(probe.remove(&first_stream).is_some());
    assert_eq!(probe.state_bytes, 0);

    let exact_limits = PreviewTransportLimits {
        max_cursor_state_bytes: exact_state_bytes,
        ..limits
    };
    let mut exact = PreviewCursorQueue::with_limits(exact_limits);
    exact
        .try_insert(second)
        .expect("exact byte budget admits cursor");
    assert_eq!(exact.state_bytes, exact_state_bytes);

    let (third_stream, third_encoded) = zone_frame(3);
    sender
        .publish(third_stream, third_encoded, None)
        .expect("third cursor fixture queues");
    let third = PreviewSendCursor::with_limits(next_publication(&receiver), exact_limits)
        .expect("third cursor builds");
    assert!(matches!(
        exact.try_insert(third),
        Err(PreviewOutboundError::CursorStateBudgetExceeded {
            maximum,
            actual,
        }) if maximum == exact_state_bytes && actual > maximum
    ));
}

#[test]
fn hello_capabilities_do_not_negotiate_the_lockstep_preview_transport() {
    let capabilities = super::super::protocol::ws_capabilities();
    assert!(
        capabilities
            .iter()
            .all(|capability| !capability.starts_with("preview_transport_"))
    );

    let transport = PreviewTransportLimits::default();
    let (sender, _receiver) = super::preview_outbound_channel();
    let state = sender
        .shared
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(state.transport_limits, transport);
}
