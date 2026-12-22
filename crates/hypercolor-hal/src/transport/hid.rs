//! USB HID interrupt transport used by PrismRGB-class devices.

use std::time::Duration;

use async_trait::async_trait;
use nusb::transfer::Interrupt;

use super::usb::{Endpoints, Session};
use super::{Transport, TransportError};
use crate::protocol::TransferType;

const HID_REPORT_SIZE: usize = 65;

/// USB HID interrupt transport.
///
/// This path claims a HID interface directly and streams reports through its
/// interrupt IN/OUT endpoints.
pub struct UsbHidTransport {
    session: Session<Endpoints<Interrupt>>,
}

impl UsbHidTransport {
    /// Open and claim a USB HID interrupt interface.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError`] when the interface cannot be claimed or no
    /// interrupt endpoints can be opened.
    pub async fn new(device: nusb::Device, interface_number: u8) -> Result<Self, TransportError> {
        Ok(Self {
            session: Session::open(device, interface_number).await?,
        })
    }

    fn unsupported(&self, transfer_type: TransferType) -> TransportError {
        TransportError::UnsupportedTransfer {
            transport: self.name().to_owned(),
            transfer_type,
        }
    }

    async fn write(
        &self,
        io: &mut Endpoints<Interrupt>,
        data: &[u8],
        transfer_type: TransferType,
    ) -> Result<(), TransportError> {
        match transfer_type {
            TransferType::Primary | TransferType::Bulk => {
                let (bytes, len) = outgoing_packet(data, io.out_size());
                io.output.write(bytes, len).await
            }
            TransferType::HidReport => io.send_report(report_id(data)?, data).await,
            TransferType::Companion => Err(self.unsupported(transfer_type)),
        }
    }
}

#[async_trait]
impl Transport for UsbHidTransport {
    fn name(&self) -> &'static str {
        "USB HID Interrupt"
    }

    async fn send(&self, data: &[u8]) -> Result<(), TransportError> {
        self.send_with_type(data, TransferType::Primary).await
    }

    async fn receive(&self, timeout: Duration) -> Result<Vec<u8>, TransportError> {
        self.receive_with_type(timeout, TransferType::Primary).await
    }

    async fn send_receive(
        &self,
        data: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        self.send_receive_with_type(data, timeout, TransferType::Primary)
            .await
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

    async fn receive_with_type(
        &self,
        timeout: Duration,
        transfer_type: TransferType,
    ) -> Result<Vec<u8>, TransportError> {
        self.session
            .transaction(async |io| match transfer_type {
                TransferType::Primary | TransferType::Bulk => receive_interrupt(io, timeout).await,
                _ => Err(self.unsupported(transfer_type)),
            })
            .await
    }

    async fn send_receive_with_type(
        &self,
        data: &[u8],
        timeout: Duration,
        transfer_type: TransferType,
    ) -> Result<Vec<u8>, TransportError> {
        self.session
            .exchange(
                async |io| self.write(io, data, transfer_type).await,
                async |io| {
                    if transfer_type == TransferType::HidReport {
                        io.receive_report(report_id(data)?, data.len(), timeout)
                            .await
                    } else {
                        receive_interrupt(io, timeout).await
                    }
                },
            )
            .await
    }

    async fn close(&self) -> Result<(), TransportError> {
        self.session.close().await
    }
}

fn report_id(data: &[u8]) -> Result<u8, TransportError> {
    data.first()
        .copied()
        .ok_or_else(|| TransportError::IoError {
            detail: "feature report payload must include a report ID byte".to_owned(),
        })
}

fn outgoing_packet(data: &[u8], size: usize) -> (&[u8], usize) {
    if data.len() == size + 1 && data[0] == 0 {
        (&data[1..], size)
    } else if !data.is_empty() && data.len() <= HID_REPORT_SIZE && data.len() < size {
        (data, size)
    } else {
        (data, data.len())
    }
}

#[doc(hidden)]
#[must_use]
pub fn normalize_outgoing_packet_for_testing(data: &[u8], endpoint_packet_size: usize) -> Vec<u8> {
    let (bytes, len) = outgoing_packet(data, endpoint_packet_size);
    let mut packet = Vec::with_capacity(len);
    packet.extend_from_slice(bytes);
    packet.resize(len, 0);
    packet
}

async fn receive_interrupt(
    io: &mut Endpoints<Interrupt>,
    timeout: Duration,
) -> Result<Vec<u8>, TransportError> {
    let size = io.in_size();
    let data = io.input.read(size, timeout).await?;
    Ok(incoming_packet(data, size))
}

fn incoming_packet(data: &[u8], size: usize) -> Vec<u8> {
    if data.len() == size && size + 1 == HID_REPORT_SIZE {
        let mut report = Vec::with_capacity(HID_REPORT_SIZE);
        report.push(0x00);
        report.extend_from_slice(data);
        return report;
    }
    data.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupt_reports_strip_only_the_zero_id_and_preserve_large_payloads() {
        let mut packet = [7; 65];
        assert_eq!(outgoing_packet(&packet, 64), (&packet[..], 65));
        packet[0] = 0;
        assert_eq!(outgoing_packet(&packet, 64), (&packet[1..], 64));
        assert_eq!(incoming_packet(&packet[1..], 64), packet);
        assert_eq!(incoming_packet(&packet[..16], 64), &packet[..16]);
        assert_eq!(outgoing_packet(&packet[..16], 64), (&packet[..16], 64));
        assert_eq!(outgoing_packet(&[], 64), (&[][..], 0));
        let large = [0xAB; 513];
        assert_eq!(outgoing_packet(&large, 1024), (&large[..], 513));
        assert!(report_id(&[]).is_err());
    }
}
