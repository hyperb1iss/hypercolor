use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use super::*;

enum Outcome {
    Success,
    Input(&'static [u8]),
    Error(TransferError),
    Short,
    Hold,
}

#[derive(Default)]
struct Queue {
    script: VecDeque<Outcome>,
    buffer: Option<Buffer>,
    allocations: AtomicUsize,
    submissions: usize,
    cancellations: Arc<AtomicUsize>,
}

impl Queue {
    fn scripted(outcomes: impl IntoIterator<Item = Outcome>) -> Self {
        Self {
            script: outcomes.into_iter().collect(),
            ..Self::default()
        }
    }
}

impl TransferQueue for Queue {
    fn allocate(&self, size: usize) -> Buffer {
        self.allocations.fetch_add(1, Ordering::Relaxed);
        Buffer::new(size)
    }

    fn submit(&mut self, buffer: Buffer) {
        assert!(self.buffer.is_none(), "previous transfer still pending");
        self.buffer = Some(buffer);
        self.submissions += 1;
    }

    fn pending(&self) -> usize {
        usize::from(self.buffer.is_some())
    }

    fn cancel_all(&mut self) {
        assert!(self.buffer.is_some());
        self.cancellations.fetch_add(1, Ordering::Relaxed);
    }

    async fn next_complete(&mut self) -> Completion {
        let mut status = Ok(());
        let mut actual_len = self.buffer.as_ref().expect("submitted buffer").len();
        match self.script.pop_front().unwrap_or(Outcome::Success) {
            Outcome::Success => {}
            Outcome::Input(bytes) => {
                let buffer = self.buffer.as_mut().expect("read buffer");
                assert!(buffer.is_empty());
                assert!(buffer.requested_len() >= bytes.len());
                buffer.extend_from_slice(bytes);
                actual_len = bytes.len();
            }
            Outcome::Error(error) => status = Err(error),
            Outcome::Short => actual_len -= 1,
            Outcome::Hold => std::future::pending().await,
        }
        Completion {
            status,
            buffer: self.buffer.take().expect("submitted buffer"),
            actual_len,
        }
    }
}

#[tokio::test]
async fn repeated_output_reuses_one_buffer_then_grows_once_for_display_data() {
    let mut pipe = Pipe::new(Queue::default());
    for id in 0_u8..=255 {
        pipe.write(&[id; 64], 64).await.expect("interrupt packet");
        pipe.write(&[id; 3], 64)
            .await
            .expect("short interrupt packet");
        let packet = pipe.scratch.as_deref().expect("recycled packet");
        assert_eq!(&packet[..3], &[id; 3]);
        assert_eq!(&packet[3..], &[0; 61]);
    }
    assert_eq!(pipe.endpoint.allocations.load(Ordering::Relaxed), 1);
    let display = vec![0xE7; 16_384];
    for _ in 0..256 {
        pipe.write(&display, display.len())
            .await
            .expect("display chunk");
        pipe.write(&[0; 16], 16).await.expect("display header");
        assert_eq!(pipe.scratch.as_deref(), Some(&[0; 16][..]));
    }
    assert_eq!(pipe.endpoint.submissions, 1024);
    assert_eq!(pipe.endpoint.allocations.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn owned_data_moves_through_the_queue_and_failed_writes_return_the_buffer() {
    let mut pipe = Pipe::new(Queue::scripted([
        Outcome::Error(TransferError::Stall),
        Outcome::Short,
    ]));
    let bytes = vec![9; 128];
    let original = bytes.as_ptr();
    assert!(matches!(
        pipe.write_buffer(bytes.into()).await,
        Err(TransportError::IoError { .. })
    ));
    assert!(matches!(
        pipe.write(&[8; 128], 128).await,
        Err(TransportError::IoError { .. })
    ));
    pipe.write(&[7; 128], 128).await.expect("recovery");
    assert_eq!(
        pipe.scratch.as_ref().expect("recycled packet").as_ptr(),
        original
    );
    assert_eq!(pipe.endpoint.allocations.load(Ordering::Relaxed), 0);
    assert_eq!(pipe.endpoint.cancellations.load(Ordering::Relaxed), 0);
}

#[tokio::test(start_paused = true)]
async fn timeout_reaps_a_late_success_before_reusing_the_input_buffer() {
    let mut pipe = Pipe::new(Queue::scripted([
        Outcome::Input(b"ABCD"),
        Outcome::Hold,
        Outcome::Input(b"old"),
        Outcome::Input(b"new"),
    ]));
    assert_eq!(pipe.read(4, IO_TIMEOUT).await.expect("packet"), b"ABCD");
    let limit = Duration::from_millis(20);
    let start = tokio::time::Instant::now();
    assert!(matches!(
        pipe.read(4, limit).await,
        Err(TransportError::Timeout { timeout_ms: 20 })
    ));
    assert_eq!(start.elapsed(), limit);
    assert_eq!(pipe.endpoint.cancellations.load(Ordering::Relaxed), 1);
    pipe.drain().await.expect("discard stale bytes");
    assert_eq!(pipe.read(4, IO_TIMEOUT).await.expect("new packet"), b"new");
    assert_eq!(pipe.endpoint.allocations.load(Ordering::Relaxed), 1);
}

#[tokio::test(start_paused = true)]
async fn dropped_send_cancels_and_a_slow_cancellation_blocks_resubmission() {
    let queue = Queue::scripted([
        Outcome::Hold,
        Outcome::Hold,
        Outcome::Error(TransferError::Cancelled),
        Outcome::Success,
    ]);
    let cancels = Arc::clone(&queue.cancellations);
    let session = Session::new(Pipe::new(queue));
    assert!(
        timeout(Duration::from_millis(1), session.send(&[1]))
            .await
            .is_err()
    );
    assert_eq!(cancels.load(Ordering::Relaxed), 1);
    assert!(matches!(
        session.send(&[2]).await,
        Err(TransportError::Timeout { .. })
    ));
    session.send(&[3]).await.expect("recovered transfer");
    let guard = session.inner.lock().await;
    let pipe = guard.as_ref().expect("still open");
    assert_eq!(pipe.endpoint.submissions, 2);
    assert_eq!(pipe.endpoint.allocations.load(Ordering::Relaxed), 1);
    assert_eq!(pipe.scratch.as_deref(), Some(&[3][..]));
}

#[tokio::test]
async fn a_command_owns_the_lane_until_its_whole_reply_is_read() {
    let session = Session::new(Pipe::new(Queue::scripted([
        Outcome::Success,
        Outcome::Input(b"abc"),
        Outcome::Input(b"de"),
        Outcome::Success,
    ])));
    let (first, second) = tokio::join!(
        biased;
        session.transaction(async |pipe| {
            pipe.write(&[1], 1).await?;
            tokio::task::yield_now().await;
            assert_eq!(pipe.read(3, IO_TIMEOUT).await?, b"abc");
            tokio::task::yield_now().await;
            assert_eq!(pipe.read(3, IO_TIMEOUT).await?, b"de");
            Ok(())
        }),
        session.send(&[2])
    );
    first.expect("complete reply");
    second.expect("second command");
}

#[tokio::test(start_paused = true)]
async fn close_interrupts_the_in_flight_transfer_and_refuses_queued_writes() {
    let queue = Queue::scripted([Outcome::Hold]);
    let cancels = Arc::clone(&queue.cancellations);
    let session = Session::new(Pipe::new(queue));
    let (active, queued, close) =
        tokio::join!(biased; session.send(&[1]), session.send(&[2]), session.close());
    close.expect("drain and release the endpoint");
    assert!(matches!(active, Err(TransportError::Closed)));
    assert!(matches!(queued, Err(TransportError::Closed)));
    assert_eq!(cancels.load(Ordering::Relaxed), 1);
    assert!(session.inner.lock().await.is_none());
    session.close().await.expect("idempotent close");
    assert!(matches!(
        session.send(&[3]).await,
        Err(TransportError::Closed)
    ));
}

#[tokio::test]
async fn disconnected_device_accepts_no_more_traffic() {
    let queue = Queue::scripted([Outcome::Error(TransferError::Disconnected)]);
    let session = Session::new(Pipe::new(queue));
    assert!(matches!(
        session.send(&[0]).await,
        Err(TransportError::Disconnected { .. })
    ));
    assert!(matches!(
        session.send(&[1]).await,
        Err(TransportError::Closed)
    ));
}

#[tokio::test(start_paused = true)]
async fn an_abandoned_control_transfer_keeps_its_completion() {
    let mut control: Option<ControlTransfer> = Some(Box::pin(async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        Ok(vec![42])
    }));
    assert!(
        timeout(
            Duration::from_millis(1),
            finish_control(&mut control, IO_TIMEOUT)
        )
        .await
        .is_err()
    );
    assert_eq!(
        finish_control(&mut control, IO_TIMEOUT)
            .await
            .expect("old reply"),
        [42]
    );
    assert!(control.is_none());
}

#[tokio::test(start_paused = true)]
async fn close_reports_a_stuck_cancellation_and_releases_the_endpoint() {
    let queue = Queue::scripted([Outcome::Hold, Outcome::Hold]);
    let session = Session::new(Pipe::new(queue));
    let (active, close) = tokio::join!(biased; session.send(&[1]), session.close());
    assert!(matches!(active, Err(TransportError::Closed)));
    assert!(matches!(
        close,
        Err(TransportError::Timeout { timeout_ms: 1000 })
    ));
    assert!(session.inner.lock().await.is_none());
}

async fn exchange(session: &Session<Pipe<Queue>>) -> Result<Vec<u8>, TransportError> {
    session
        .exchange(
            async |pipe| pipe.write(&[1], 1).await,
            async |pipe| pipe.read_logical(4, IO_TIMEOUT, Some(12)).await,
        )
        .await
}

#[tokio::test(start_paused = true)]
async fn dropped_exchange_never_delivers_an_old_reply_to_a_queued_command() {
    for mut script in [
        // OUT won the cancellation race. Its reply is still on the device.
        vec![Outcome::Hold, Outcome::Success],
        // One IN packet arrived. Cancelling the next leaves the tail unread.
        vec![
            Outcome::Success,
            Outcome::Input(b"head"),
            Outcome::Hold,
            Outcome::Error(TransferError::Cancelled),
        ],
    ] {
        // Reusing the lane would write a new command and read the old reply.
        script.extend([Outcome::Success, Outcome::Input(b"old")]);
        let queue = Queue::scripted(script);
        let cancels = Arc::clone(&queue.cancellations);
        let session = Session::new(Pipe::new(queue));
        let (abandoned, queued) = tokio::join!(
            biased;
            timeout(Duration::from_millis(1), exchange(&session)),
            exchange(&session)
        );
        assert!(abandoned.is_err());
        assert!(matches!(queued, Err(TransportError::Closed)), "{queued:?}");
        assert_eq!(cancels.load(Ordering::Relaxed), 1);
        session.close().await.expect("reap the pending request");
        assert!(session.inner.lock().await.is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn cancelled_out_at_the_native_deadline_also_retires_the_session() {
    let session = Session::new(Pipe::new(Queue::scripted([
        Outcome::Hold,
        Outcome::Success,
        Outcome::Success,
        Outcome::Input(b"old"),
    ])));
    assert!(matches!(
        exchange(&session).await,
        Err(TransportError::Timeout { timeout_ms: 1000 })
    ));
    assert!(matches!(
        exchange(&session).await,
        Err(TransportError::Closed)
    ));
    session.close().await.expect("reap the late OUT completion");
}

#[tokio::test(start_paused = true)]
async fn queued_cancellation_and_normal_read_deadlines_keep_the_lane_usable() {
    let session = Session::new(Pipe::new(Queue::scripted([
        Outcome::Success,
        Outcome::Hold,
        Outcome::Error(TransferError::Cancelled),
        Outcome::Success,
        Outcome::Input(b"full"),
        Outcome::Hold,
        Outcome::Error(TransferError::Cancelled),
        Outcome::Success,
        Outcome::Input(b"new"),
    ])));
    let (first, queued) = tokio::join!(
        biased;
        exchange(&session),
        timeout(Duration::from_millis(1), exchange(&session))
    );
    assert!(queued.is_err());
    assert!(matches!(
        first,
        Err(TransportError::Timeout { timeout_ms: 1000 })
    ));
    assert_eq!(
        exchange(&session).await.expect("normal packet gap"),
        b"full"
    );
    assert_eq!(exchange(&session).await.expect("next command"), b"new");
}
