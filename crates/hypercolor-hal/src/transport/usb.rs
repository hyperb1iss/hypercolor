//! One native request at a time on a USB transport lane. A command and its
//! entire reply hold the same lock, including any HID control transfers.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use nusb::transfer::{
    Buffer, BulkOrInterrupt, Completion, ControlIn, ControlOut, ControlType, EndpointDirection, In,
    Out, Recipient, TransferError,
};
use tokio::sync::{Mutex, Notify};
use tokio::time::timeout;
use tracing::{debug, trace};

use super::control::FeatureReportSetup;
use super::{DEFAULT_PACKET_GAP_TIMEOUT, LogicalReply, TransportError, format_hex_preview};

const IO_TIMEOUT: Duration = Duration::from_secs(1);

pub(crate) struct Session<T> {
    inner: Mutex<Option<T>>,
    closed: AtomicBool,
    closing: Notify,
}

struct ExchangeGuard<'a> {
    closed: &'a AtomicBool,
    complete: bool,
}

impl Drop for ExchangeGuard<'_> {
    fn drop(&mut self) {
        if !self.complete {
            self.closed.store(true, Ordering::Release);
        }
    }
}

pub(crate) trait Drain {
    fn drain(&mut self) -> impl Future<Output = Result<(), TransportError>> + Send;
}

impl<T: Drain> Session<T> {
    pub(crate) fn new(io: T) -> Self {
        Self {
            inner: Mutex::new(Some(io)),
            closed: AtomicBool::new(false),
            closing: Notify::new(),
        }
    }

    pub(super) async fn transaction<R>(
        &self,
        operation: impl AsyncFnOnce(&mut T) -> Result<R, TransportError>,
    ) -> Result<R, TransportError> {
        let mut guard = self.inner.lock().await;
        if self.closed.load(Ordering::Acquire) {
            return Err(TransportError::Closed);
        }
        let io = guard.as_mut().ok_or(TransportError::Closed)?;
        let result = tokio::select! {
            biased;
            () = self.closing.notified() => Err(TransportError::Closed),
            result = async {
                io.drain().await?;
                operation(io).await
            } => result,
        };
        if matches!(result, Err(TransportError::Disconnected { .. })) {
            *guard = None;
        }
        result
    }

    /// Once OUT starts, cancelling its host request cannot prove the device
    /// did not queue a reply. An interrupted IN can likewise leave an untagged
    /// tail. Retire the session before releasing the lock in either case.
    pub(super) async fn exchange<R>(
        &self,
        write: impl AsyncFnOnce(&mut T) -> Result<(), TransportError>,
        read: impl AsyncFnOnce(&mut T) -> Result<R, TransportError>,
    ) -> Result<R, TransportError> {
        self.transaction(async move |io| {
            // Arm only after acquiring the lane and reaping previous transfers.
            let mut guard = ExchangeGuard {
                closed: &self.closed,
                complete: false,
            };
            let result = match write(io).await {
                Ok(()) => read(io).await,
                // The native OUT deadline also cancels a pending request.
                Err(error @ TransportError::Timeout { .. }) => return Err(error),
                Err(error) => Err(error),
            };
            // A returned protocol timeout is a completed read.
            guard.complete = true;
            result
        })
        .await
    }

    pub(crate) async fn close(&self) -> Result<(), TransportError> {
        self.closed.store(true, Ordering::Release);
        // Only the lock holder can have a request in flight. notify_one also
        // leaves a permit if close races the first poll of its operation.
        self.closing.notify_one();
        // A pending request retains the interface claim until the backend
        // acknowledges cancellation. Finish it before allowing a reopen.
        let mut guard = self.inner.lock().await;
        if let Some(mut io) = guard.take() {
            io.drain().await?;
        }
        Ok(())
    }
}

// Keep the same submission, cancellation and recycling code in hardware-free
// tests. Native endpoints own the buffer from submit until completion.
pub(crate) trait TransferQueue: Send {
    fn allocate(&self, size: usize) -> Buffer;
    fn submit(&mut self, buffer: Buffer);
    fn pending(&self) -> usize;
    fn cancel_all(&mut self);
    fn next_complete(&mut self) -> impl Future<Output = Completion> + Send;
}

impl<T: BulkOrInterrupt, D: EndpointDirection> TransferQueue for nusb::Endpoint<T, D> {
    fn allocate(&self, size: usize) -> Buffer {
        self.allocate(size)
    }

    fn submit(&mut self, buffer: Buffer) {
        self.submit(buffer);
    }

    fn pending(&self) -> usize {
        self.pending()
    }

    fn cancel_all(&mut self) {
        self.cancel_all();
    }

    fn next_complete(&mut self) -> impl Future<Output = Completion> + Send {
        self.next_complete()
    }
}

struct Pending<'a, E: TransferQueue>(&'a mut E);

impl<E: TransferQueue> Drop for Pending<'_, E> {
    fn drop(&mut self) {
        if self.0.pending() != 0 {
            self.0.cancel_all();
        }
    }
}

pub(crate) struct Pipe<E> {
    endpoint: E,
    scratch: Option<Buffer>,
}

impl<E: TransferQueue> Pipe<E> {
    pub(crate) fn new(endpoint: E) -> Self {
        Self {
            endpoint,
            scratch: None,
        }
    }
}

impl<E: TransferQueue> Drain for Pipe<E> {
    // Dropping next_complete only stops the waiter. Reap the cancelled
    // request before any new submission, even if cancellation raced success.
    async fn drain(&mut self) -> Result<(), TransportError> {
        if self.endpoint.pending() != 0 {
            let completion = timeout(IO_TIMEOUT, self.endpoint.next_complete())
                .await
                .map_err(|_| timeout_error(IO_TIMEOUT))?;
            self.scratch = Some(completion.buffer);
            if let Err(error) = completion.status
                && error != TransferError::Cancelled
            {
                return Err(map_transfer_error(error, IO_TIMEOUT));
            }
        }
        Ok(())
    }
}

impl<E: TransferQueue> Pipe<E> {
    fn buffer(&mut self, len: usize) -> Buffer {
        let mut buffer = self
            .scratch
            .take()
            .filter(|b| b.capacity() >= len)
            .unwrap_or_else(|| {
                if len == 0 {
                    Buffer::new(0)
                } else {
                    self.endpoint.allocate(len)
                }
            });
        buffer.clear();
        buffer.set_requested_len(len);
        buffer
    }

    async fn transfer(&mut self, buffer: Buffer, limit: Duration) -> Result<usize, TransportError> {
        debug_assert_eq!(self.endpoint.pending(), 0);
        self.endpoint.submit(buffer);
        let pending = Pending(&mut self.endpoint);
        let completion = timeout(limit, pending.0.next_complete())
            .await
            .map_err(|_| timeout_error(limit))?;
        self.scratch = Some(completion.buffer);
        completion
            .status
            .map_err(|error| map_transfer_error(error, limit))?;
        Ok(completion.actual_len)
    }

    pub(super) async fn write(&mut self, data: &[u8], len: usize) -> Result<(), TransportError> {
        let mut buffer = self.buffer(len);
        buffer.extend_from_slice(data);
        buffer.extend_fill(len - data.len(), 0);
        self.write_buffer(buffer).await
    }

    pub(super) async fn write_buffer(&mut self, buffer: Buffer) -> Result<(), TransportError> {
        let len = buffer.len();
        trace!(packet_len = len, packet_hex = %format_hex_preview(&buffer, 32), "USB endpoint send");
        let actual = self.transfer(buffer, IO_TIMEOUT).await?;
        if actual != len {
            return Err(TransportError::IoError {
                detail: format!("short USB write: {actual} of {len} bytes"),
            });
        }
        Ok(())
    }

    pub(super) async fn read(
        &mut self,
        len: usize,
        limit: Duration,
    ) -> Result<&[u8], TransportError> {
        let buffer = self.buffer(len);
        self.transfer(buffer, limit).await?;
        let data = self
            .scratch
            .as_deref()
            .expect("a completed transfer returned its buffer");
        trace!(packet_len = data.len(), packet_hex = %format_hex_preview(data, 32), "USB endpoint receive");
        Ok(data)
    }

    pub(super) async fn read_logical(
        &mut self,
        size: usize,
        timeout: Duration,
        capacity: Option<usize>,
    ) -> Result<Vec<u8>, TransportError> {
        let mut reply = LogicalReply::new(
            size,
            capacity.unwrap_or(size),
            timeout,
            DEFAULT_PACKET_GAP_TIMEOUT,
        );
        while let Some(limit) = reply.next_timeout() {
            reply.append(self.read(size, limit).await)?;
        }
        Ok(reply.bytes)
    }
}

impl<E: TransferQueue> Session<Pipe<E>> {
    pub(crate) async fn send(&self, data: &[u8]) -> Result<(), TransportError> {
        self.transaction(async |pipe| pipe.write(data, data.len()).await)
            .await
    }
}

type ControlTransfer = Pin<Box<dyn Future<Output = Result<Vec<u8>, TransferError>> + Send>>;

pub(super) struct Endpoints<T> {
    interface: nusb::Interface,
    pub(super) output: Pipe<nusb::Endpoint<T, Out>>,
    pub(super) input: Pipe<nusb::Endpoint<T, In>>,
    control: Option<ControlTransfer>,
}

impl<T: BulkOrInterrupt> Session<Endpoints<T>> {
    pub(super) async fn open(device: nusb::Device, number: u8) -> Result<Self, TransportError> {
        #[cfg(target_os = "linux")]
        let interface = device
            .detach_and_claim_interface(number)
            .await
            .map_err(|e| map_nusb_error(&e))?;
        #[cfg(not(target_os = "linux"))]
        let interface = device
            .claim_interface(number)
            .await
            .map_err(|e| map_nusb_error(&e))?;

        let descriptor = interface
            .descriptor()
            .ok_or_else(|| TransportError::NotFound {
                detail: format!("interface {number} has no active descriptor"),
            })?;
        let address = |input: bool| {
            descriptor
                .endpoints()
                .filter(|ep| ep.transfer_type() == T::TYPE && (ep.address() & 0x80 != 0) == input)
                .map(|ep| ep.address())
                .last()
                .ok_or_else(|| TransportError::NotFound {
                    detail: format!(
                        "no {:?} {} endpoint found on interface {number}",
                        T::TYPE,
                        if input { "IN" } else { "OUT" }
                    ),
                })
        };
        let output = interface
            .endpoint::<T, Out>(address(false)?)
            .map_err(|e| map_nusb_error(&e))?;
        let input = interface
            .endpoint::<T, In>(address(true)?)
            .map_err(|e| map_nusb_error(&e))?;
        debug!(
            interface_number = number,
            transfer_type = ?T::TYPE,
            out_endpoint = output.endpoint_address(),
            in_endpoint = input.endpoint_address(),
            out_max_packet_size = output.max_packet_size(),
            in_max_packet_size = input.max_packet_size(),
            "opened USB endpoint pair"
        );
        Ok(Self::new(Endpoints {
            interface,
            output: Pipe::new(output),
            input: Pipe::new(input),
            control: None,
        }))
    }
}

impl<T: BulkOrInterrupt> Drain for Endpoints<T> {
    async fn drain(&mut self) -> Result<(), TransportError> {
        self.output.drain().await?;
        self.input.drain().await?;
        if self.control.is_some() {
            match finish_control(&mut self.control, IO_TIMEOUT).await {
                Err(TransportError::Timeout { .. }) if self.control.is_none() => {}
                result => {
                    result?;
                }
            }
        }
        Ok(())
    }
}

impl<T: BulkOrInterrupt> Endpoints<T> {
    pub(super) fn in_size(&self) -> usize {
        self.input.endpoint.max_packet_size()
    }

    pub(super) fn out_size(&self) -> usize {
        self.output.endpoint.max_packet_size()
    }

    pub(super) async fn send_report(&mut self, id: u8, data: &[u8]) -> Result<(), TransportError> {
        let setup = FeatureReportSetup::set_report(id, self.interface.interface_number());
        trace!(report_id = id, packet_hex = %format_hex_preview(data, 32), "USB feature report send");
        let transfer = self.interface.control_out(
            ControlOut {
                control_type: ControlType::Class,
                recipient: Recipient::Interface,
                request: setup.request,
                value: setup.value,
                index: setup.index,
                data,
            },
            IO_TIMEOUT,
        );
        self.control = Some(Box::pin(async move { transfer.await.map(|()| Vec::new()) }));
        finish_control(&mut self.control, IO_TIMEOUT)
            .await
            .map(|_| ())
    }

    pub(super) async fn receive_report(
        &mut self,
        id: u8,
        len: usize,
        limit: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        let setup = FeatureReportSetup::get_report(id, self.interface.interface_number());
        let length = u16::try_from(len).map_err(|_| TransportError::IoError {
            detail: "feature report length exceeds u16".to_owned(),
        })?;
        let transfer = self.interface.control_in(
            ControlIn {
                control_type: ControlType::Class,
                recipient: Recipient::Interface,
                request: setup.request,
                value: setup.value,
                index: setup.index,
                length,
            },
            limit,
        );
        self.control = Some(Box::pin(transfer.into_future()));
        let response = finish_control(&mut self.control, limit).await?;
        trace!(report_id = id, response_hex = %format_hex_preview(&response, 32), "USB feature report receive");
        Ok(response)
    }
}

// An abandoned SET_REPORT or GET_REPORT keeps running on the control pipe.
// Keep its waiter until the native transfer finishes, even if the caller left.
async fn finish_control(
    pending: &mut Option<ControlTransfer>,
    limit: Duration,
) -> Result<Vec<u8>, TransportError> {
    let control = pending.as_mut().expect("submitted control transfer");
    let result = timeout(limit, control)
        .await
        .map_err(|_| timeout_error(limit))?;
    *pending = None;
    result.map_err(|e| map_transfer_error(e, limit))
}

fn timeout_error(limit: Duration) -> TransportError {
    TransportError::Timeout {
        timeout_ms: u64::try_from(limit.as_millis()).unwrap_or(u64::MAX),
    }
}

fn map_transfer_error(error: TransferError, limit: Duration) -> TransportError {
    match error {
        TransferError::Cancelled => timeout_error(limit),
        TransferError::Disconnected => TransportError::Disconnected {
            detail: error.to_string(),
        },
        _ => TransportError::IoError {
            detail: error.to_string(),
        },
    }
}

pub(crate) fn map_nusb_error(error: &nusb::Error) -> TransportError {
    match error.kind() {
        nusb::ErrorKind::NotFound => TransportError::NotFound {
            detail: error.to_string(),
        },
        nusb::ErrorKind::PermissionDenied => TransportError::PermissionDenied {
            detail: error.to_string(),
        },
        _ => TransportError::IoError {
            detail: error.to_string(),
        },
    }
}

#[cfg(test)]
mod tests;
