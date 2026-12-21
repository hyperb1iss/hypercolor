//! USB bulk transport with optional HID feature-report sideband support.

use std::time::Duration;

use async_trait::async_trait;
use nusb::transfer::Bulk;

use super::usb::{Endpoints, Session};
use super::{DEFAULT_PACKET_GAP_TIMEOUT, LogicalReply, Transport, TransportError};
use crate::protocol::TransferType;

const DEFAULT_REPORT_LEN: usize = 32;

/// USB bulk transport for high-bandwidth devices with HID sideband control.
pub struct UsbBulkTransport {
    session: Session<Endpoints<Bulk>>,
    report_id: u8,
}

impl UsbBulkTransport {
    /// Open and claim a USB bulk interface.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError`] when the interface cannot be claimed or bulk
    /// endpoints cannot be opened.
    pub async fn new(
        device: nusb::Device,
        interface_number: u8,
        report_id: u8,
    ) -> Result<Self, TransportError> {
        Ok(Self {
            session: Session::open(device, interface_number).await?,
            report_id,
        })
    }

    async fn write(
        &self,
        io: &mut Endpoints<Bulk>,
        data: &[u8],
        transfer_type: TransferType,
    ) -> Result<(), TransportError> {
        match transfer_type {
            TransferType::Primary | TransferType::Bulk => io.output.write(data, data.len()).await,
            TransferType::HidReport => io.send_report(self.report_id, data).await,
            TransferType::Companion => Err(TransportError::UnsupportedTransfer {
                transport: self.name().to_owned(),
                transfer_type,
            }),
        }
    }

    async fn read(
        &self,
        io: &mut Endpoints<Bulk>,
        timeout: Duration,
        transfer_type: TransferType,
        capacity: Option<usize>,
    ) -> Result<Vec<u8>, TransportError> {
        match transfer_type {
            TransferType::Primary | TransferType::Bulk => {
                let size = io.in_size();
                let mut reply = LogicalReply::new(
                    size,
                    capacity.unwrap_or(size),
                    timeout,
                    DEFAULT_PACKET_GAP_TIMEOUT,
                );
                while let Some(limit) = reply.next_timeout() {
                    reply.append(io.input.read(size, limit).await)?;
                }
                Ok(reply.bytes)
            }
            TransferType::HidReport => {
                io.receive_report(self.report_id, DEFAULT_REPORT_LEN, timeout)
                    .await
            }
            TransferType::Companion => Err(TransportError::UnsupportedTransfer {
                transport: self.name().to_owned(),
                transfer_type,
            }),
        }
    }
}

#[async_trait]
impl Transport for UsbBulkTransport {
    fn name(&self) -> &'static str {
        "USB Bulk"
    }

    async fn send(&self, data: &[u8]) -> Result<(), TransportError> {
        self.send_with_type(data, TransferType::Primary).await
    }

    async fn send_with_type(
        &self,
        data: &[u8],
        transfer_type: TransferType,
    ) -> Result<(), TransportError> {
        self.session
            .transaction(async |io| self.write(io, data, transfer_type).await)
            .await
    }

    async fn send_owned_with_type(
        &self,
        data: Vec<u8>,
        transfer_type: TransferType,
    ) -> Result<(), TransportError> {
        self.session
            .transaction(async move |io| match transfer_type {
                TransferType::Primary | TransferType::Bulk => {
                    io.output.write_buffer(data.into()).await
                }
                _ => self.write(io, &data, transfer_type).await,
            })
            .await
    }

    async fn receive(&self, timeout: Duration) -> Result<Vec<u8>, TransportError> {
        self.receive_with_type(timeout, TransferType::Primary).await
    }

    async fn receive_with_type(
        &self,
        timeout: Duration,
        transfer_type: TransferType,
    ) -> Result<Vec<u8>, TransportError> {
        self.receive_logical(timeout, transfer_type, None).await
    }

    async fn send_receive(
        &self,
        data: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        self.send_receive_with_type(data, timeout, TransferType::Primary)
            .await
    }

    async fn send_receive_with_type(
        &self,
        data: &[u8],
        timeout: Duration,
        transfer_type: TransferType,
    ) -> Result<Vec<u8>, TransportError> {
        self.send_receive_logical(data, timeout, transfer_type, None)
            .await
    }

    async fn receive_logical(
        &self,
        timeout: Duration,
        transfer_type: TransferType,
        capacity: Option<usize>,
    ) -> Result<Vec<u8>, TransportError> {
        self.session
            .transaction(async |io| self.read(io, timeout, transfer_type, capacity).await)
            .await
    }

    async fn send_receive_logical(
        &self,
        data: &[u8],
        timeout: Duration,
        transfer_type: TransferType,
        capacity: Option<usize>,
    ) -> Result<Vec<u8>, TransportError> {
        self.session
            .transaction(async |io| {
                self.write(io, data, transfer_type).await?;
                self.read(io, timeout, transfer_type, capacity).await
            })
            .await
    }

    async fn close(&self) -> Result<(), TransportError> {
        self.session.close().await
    }
}
