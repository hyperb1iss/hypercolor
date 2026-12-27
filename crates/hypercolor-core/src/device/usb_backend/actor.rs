use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use hypercolor_driver_api::{Frame, SkipReason};
use hypercolor_hal::protocol::{
    FrameBatch, Protocol, ProtocolCommand, ProtocolError, ResponseStatus, ResponseTolerance,
};
use hypercolor_hal::transport::{Transport, TransportError};
use hypercolor_types::device::{DeviceError, DeviceId, USB_OUTPUT_BACKEND_ID};
use tokio::sync::{Mutex, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tracing::{debug, trace, warn};

use crate::device::held_frame_skip;

use super::backlight::{BacklightLane, retry_due};
use super::{
    AbortTaskOnDrop, DRAIN_REPORT_TIMEOUT, DeviceTransportOperation, MAX_RETRIES, PendingFrame,
    RETRY_BACKOFF, UsbBackend, UsbDeviceCommand, UsbDisplayPayload, describe_packet,
    format_error_chain, format_hex_preview, map_hal_transport_error, map_transport_error,
    record_usb_display_lane,
};

/// Unsolicited reports one responding command reads past before it fails.
///
/// Devices that push status packets on their own schedule (fan and pump
/// telemetry) can queue a few ahead of a reply; a device that only ever
/// streams status and never answers must still end the command.
const MAX_UNSOLICITED_REPORTS: u8 = 16;

/// What one parsed response report means for the command awaiting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReportOutcome {
    /// The report is (part of) the reply.
    Accepted,
    /// Resend the command from the top.
    Retry,
    /// Not a reply; read the next report without resending.
    Unsolicited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameWriteDisposition {
    Transient,
    Fatal,
}

/// What became of a picture taken off the display lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisplayWrite {
    Sent,
    /// Its sender gave up on it before a byte went out.
    Revoked,
}

/// The backlight level to send once a picture was `written`.
///
/// A picture that never arrived does not get its light, except for off: a
/// screen that should show nothing is better dark on the wrong picture, and
/// a lit level still being retried must not outlive it.
fn level_after(written: &Result<DisplayWrite>, level: Option<u8>) -> Option<u8> {
    match written {
        Ok(DisplayWrite::Sent) => level,
        Ok(DisplayWrite::Revoked) => None,
        Err(_) => level.filter(|level| *level == 0),
    }
}

impl UsbBackend {
    fn command_response(
        device_id: DeviceId,
        result: &Result<()>,
    ) -> std::result::Result<(), DeviceError> {
        result
            .as_ref()
            .map_err(|error| {
                map_hal_transport_error(
                    device_id,
                    USB_OUTPUT_BACKEND_ID,
                    DeviceTransportOperation::Write,
                    error,
                )
            })
            .copied()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "actor bootstrap needs the transport, channels, ids, and shared error sink together"
    )]
    pub(super) fn spawn_device_actor(
        device_id: DeviceId,
        device_name: &'static str,
        protocol: Arc<dyn Protocol>,
        transport: Arc<dyn Transport>,
        active: Arc<AtomicBool>,
        lifecycle_gate: Arc<StdMutex<()>>,
        frame_tx: watch::Sender<Option<PendingFrame>>,
        frame_rx: watch::Receiver<Option<PendingFrame>>,
        display_tx: watch::Sender<Option<Arc<UsbDisplayPayload>>>,
        display_rx: watch::Receiver<Option<Arc<UsbDisplayPayload>>>,
        command_rx: mpsc::UnboundedReceiver<UsbDeviceCommand>,
        last_async_error: Arc<StdMutex<Option<DeviceError>>>,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            let transport_name = transport.name();
            let parallel_transfer_lanes = transport.supports_parallel_transfer_lanes();
            let actor_protocol = Arc::clone(&protocol);
            let actor_transport = Arc::clone(&transport);
            let actor_task = tokio::spawn(async move {
                if parallel_transfer_lanes {
                    Self::run_parallel_device_actor(
                        device_id,
                        device_name,
                        actor_protocol,
                        actor_transport,
                        frame_rx,
                        display_rx,
                        command_rx,
                    )
                    .await
                } else {
                    Self::run_device_actor(
                        device_id,
                        device_name,
                        actor_protocol,
                        actor_transport,
                        frame_rx,
                        display_rx,
                        command_rx,
                    )
                    .await
                }
            });
            let _actor_abort = AbortTaskOnDrop(actor_task.abort_handle());
            let actor_result = actor_task
                .await
                .unwrap_or_else(|error| Err(anyhow!("USB device actor task failed: {error}")));

            let actor_error = actor_result.as_ref().err().map(|error| {
                map_hal_transport_error(
                    device_id,
                    USB_OUTPUT_BACKEND_ID,
                    DeviceTransportOperation::Write,
                    error,
                )
            });
            let rejection = actor_error
                .clone()
                .unwrap_or_else(|| DeviceError::Disconnected {
                    device: device_id.to_string(),
                });
            let (pending_frame, pending_display) = {
                let _gate = super::lock_lifecycle_gate(&lifecycle_gate);
                active.store(false, Ordering::Release);
                (frame_tx.send_replace(None), display_tx.send_replace(None))
            };
            if let Some(pending) = pending_frame {
                pending.reject(rejection.clone());
            }
            if let Some(pending) = pending_display {
                pending.reject_unacknowledged(rejection);
            }

            if let Err(error) = actor_result {
                Self::store_actor_error(
                    &last_async_error,
                    actor_error.expect("failed actor result should have a typed error"),
                );
                warn!(
                    device_id = %device_id,
                    device = device_name,
                    protocol = protocol.name(),
                    transport = transport_name,
                    parallel_transfer_lanes,
                    error = %error,
                    error_chain = %format_error_chain(&error),
                    "USB device actor failed"
                );
            }

            if let Err(error) = transport.close().await.map_err(map_transport_error) {
                let typed_error = map_hal_transport_error(
                    device_id,
                    USB_OUTPUT_BACKEND_ID,
                    DeviceTransportOperation::Disconnect,
                    &error,
                );
                Self::store_actor_error(&last_async_error, typed_error);
                warn!(
                    device_id = %device_id,
                    device = device_name,
                    protocol = protocol.name(),
                    transport = transport_name,
                    error = %error,
                    "failed to close USB transport after actor shutdown"
                );
            }
        })
    }

    async fn run_parallel_device_actor(
        device_id: DeviceId,
        device_name: &'static str,
        protocol: Arc<dyn Protocol>,
        transport: Arc<dyn Transport>,
        frame_rx: watch::Receiver<Option<PendingFrame>>,
        display_rx: watch::Receiver<Option<Arc<UsbDisplayPayload>>>,
        command_rx: mpsc::UnboundedReceiver<UsbDeviceCommand>,
    ) -> Result<()> {
        let backlight = Arc::new(Mutex::new(BacklightLane::default()));
        let mut control_task = tokio::spawn(Self::run_device_control_actor(
            device_id,
            device_name,
            Arc::clone(&protocol),
            Arc::clone(&transport),
            frame_rx,
            command_rx,
            Arc::clone(&backlight),
        ));
        let mut display_task = tokio::spawn(Self::run_device_display_actor(
            device_id, protocol, transport, display_rx, backlight,
        ));
        let _control_abort = AbortTaskOnDrop(control_task.abort_handle());
        let _display_abort = AbortTaskOnDrop(display_task.abort_handle());

        tokio::select! {
            result = &mut control_task => {
                display_task.abort();
                let _ = display_task.await;
                Self::flatten_actor_result(result, "USB control actor")
            }
            result = &mut display_task => {
                control_task.abort();
                let _ = control_task.await;
                Self::flatten_actor_result(result, "USB display actor")
            }
        }
    }

    #[cfg(test)]
    pub(super) async fn test_run_parallel_device_actor(
        device_id: DeviceId,
        device_name: &'static str,
        protocol: Arc<dyn Protocol>,
        transport: Arc<dyn Transport>,
        frame_rx: watch::Receiver<Option<PendingFrame>>,
        display_rx: watch::Receiver<Option<Arc<UsbDisplayPayload>>>,
        command_rx: mpsc::UnboundedReceiver<UsbDeviceCommand>,
    ) -> Result<()> {
        Self::run_parallel_device_actor(
            device_id,
            device_name,
            protocol,
            transport,
            frame_rx,
            display_rx,
            command_rx,
        )
        .await
    }

    fn flatten_actor_result(
        result: std::result::Result<Result<()>, tokio::task::JoinError>,
        lane_name: &'static str,
    ) -> Result<()> {
        result.unwrap_or_else(|error| Err(anyhow!("{lane_name} task failed: {error}")))
    }

    async fn run_device_control_actor(
        device_id: DeviceId,
        device_name: &'static str,
        protocol: Arc<dyn Protocol>,
        transport: Arc<dyn Transport>,
        mut frame_rx: watch::Receiver<Option<PendingFrame>>,
        mut command_rx: mpsc::UnboundedReceiver<UsbDeviceCommand>,
        backlight: Arc<Mutex<BacklightLane>>,
    ) -> Result<()> {
        let mut keepalive_interval = protocol.keepalive().map(|keepalive| {
            let mut interval = tokio::time::interval_at(
                tokio::time::Instant::now() + keepalive.interval,
                keepalive.interval,
            );
            interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
            interval
        });
        let mut frame_pump = Self::frame_pump_timer(protocol.as_ref());
        let mut frame_commands = Vec::new();
        let mut pump_commands = Vec::new();

        loop {
            tokio::select! {
                biased;
                Some(command) = command_rx.recv() => {
                    match command {
                        UsbDeviceCommand::SetBrightness {
                            brightness,
                            response_tx,
                        } => {
                            let result = Self::run_brightness_command(
                                device_id,
                                device_name,
                                protocol.as_ref(),
                                transport.as_ref(),
                                brightness,
                            )
                            .await;

                            let response = Self::command_response(device_id, &result);
                            let _ = response_tx.send(response);
                            result?;
                        }
                        UsbDeviceCommand::Shutdown {
                            led_count,
                            response_tx,
                        } => {
                            // The display lane runs beside this one. A level
                            // it is sending finishes first, and no other
                            // follows what the sequence sets.
                            backlight.lock().await.close();
                            let result = Self::run_shutdown_sequence(
                                device_id,
                                device_name,
                                led_count,
                                protocol.as_ref(),
                                transport.as_ref(),
                            )
                            .await;
                            let response = Self::command_response(device_id, &result);
                            let _ = response_tx.send(response);
                            return result;
                        }
                    }
                }
                () = async {
                    if let Some(interval) = keepalive_interval.as_mut() {
                        interval.tick().await;
                    }
                }, if keepalive_interval.is_some() => {
                    Self::run_keepalive_commands(
                        device_id,
                        device_name,
                        protocol.as_ref(),
                        transport.as_ref(),
                    )
                    .await?;
                }
                changed = frame_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }

                    let Some(frame) = frame_rx.borrow_and_update().as_ref().and_then(PendingFrame::claim) else {
                        continue;
                    };

                    Self::run_resilient_device_frame(
                        device_id,
                        protocol.as_ref(),
                        transport.as_ref(),
                        frame,
                        &frame_rx,
                        &mut frame_commands,
                    )
                    .await?;
                }
                () = async {
                    if let Some(interval) = frame_pump.as_mut() {
                        interval.tick().await;
                    }
                }, if frame_pump.is_some() => {
                    Self::run_frame_pump(
                        device_id,
                        protocol.as_ref(),
                        transport.as_ref(),
                        &mut pump_commands,
                    )
                    .await?;
                }
                else => break,
            }
        }

        Ok(())
    }

    /// The protocol's between-frame pump interval as a ticking timer.
    fn frame_pump_timer(protocol: &dyn Protocol) -> Option<tokio::time::Interval> {
        protocol.frame_pump_interval().map(|period| {
            let mut interval =
                tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
            interval
        })
    }

    /// Run the frame lane's due work between frames. Its writes are frame
    /// traffic, so a transient failure is logged and the lane continues,
    /// exactly as for a frame; anything fatal ends the actor.
    async fn run_frame_pump(
        device_id: DeviceId,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        commands: &mut Vec<ProtocolCommand>,
    ) -> Result<()> {
        protocol.pump_frame_into(commands);
        Self::check_session_restart(device_id, protocol)?;
        if commands.is_empty() {
            return Ok(());
        }
        match Self::run_commands(protocol, transport, commands.as_slice())
            .await
            .with_context(|| format!("USB frame pump write failed for device {device_id}"))
        {
            Ok(()) => Ok(()),
            Err(error)
                if Self::classify_frame_write_error(&error) == FrameWriteDisposition::Transient =>
            {
                warn!(
                    device_id = %device_id,
                    protocol = protocol.name(),
                    transport = transport.name(),
                    error = %error,
                    error_chain = %format_error_chain(&error),
                    "transient USB frame pump write failed; actor will continue"
                );
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    async fn run_device_display_actor(
        device_id: DeviceId,
        protocol: Arc<dyn Protocol>,
        transport: Arc<dyn Transport>,
        mut display_rx: watch::Receiver<Option<Arc<UsbDisplayPayload>>>,
        backlight: Arc<Mutex<BacklightLane>>,
    ) -> Result<()> {
        let mut display_commands = Vec::new();

        loop {
            let retry_at = backlight.lock().await.retry_at();
            tokio::select! {
                biased;
                changed = display_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
                () = retry_due(retry_at) => {
                    backlight
                        .lock()
                        .await
                        .send(device_id, protocol.as_ref(), transport.as_ref())
                        .await;
                    continue;
                }
            }

            let Some(frame) = display_rx.borrow_and_update().clone() else {
                continue;
            };

            record_usb_display_lane(Duration::ZERO, false);
            let written = Self::run_device_display_frame(
                device_id,
                protocol.as_ref(),
                transport.as_ref(),
                &frame,
                &mut display_commands,
            )
            .await;
            backlight
                .lock()
                .await
                .follow(
                    device_id,
                    protocol.as_ref(),
                    transport.as_ref(),
                    level_after(&written, frame.payload.backlight),
                )
                .await;
            match written {
                Ok(DisplayWrite::Sent | DisplayWrite::Revoked) => {}
                Err(error) => {
                    warn!(
                        device_id = %device_id,
                        protocol = protocol.name(),
                        transport = transport.name(),
                        error = %error,
                        error_chain = %format_error_chain(&error),
                        "USB display frame write failed; display lane will continue"
                    );
                }
            }
        }

        Ok(())
    }

    async fn run_brightness_command(
        device_id: DeviceId,
        device_name: &'static str,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        brightness: u8,
    ) -> Result<()> {
        if let Some(commands) = protocol.encode_brightness(brightness) {
            let first_packet = commands.first().map_or_else(
                || "<none>".to_owned(),
                |command| describe_packet(&command.data),
            );
            debug!(
                device_id = %device_id,
                device = device_name,
                protocol = protocol.name(),
                transport = transport.name(),
                brightness,
                command_count = commands.len(),
                first_packet = %first_packet,
                "usb brightness write requested"
            );

            Self::run_commands(protocol, transport, commands.as_slice())
                .await
                .with_context(|| format!("USB brightness write failed for device {device_id}"))
        } else {
            Err(anyhow!(
                "USB protocol does not support brightness for device {device_id}"
            ))
        }
    }

    /// End the session, writing nothing more, when the protocol asks for a
    /// fresh connect. It ends as a disconnect, so the lifecycle reconnects
    /// the device and its whole connect sequence runs again.
    fn check_session_restart(device_id: DeviceId, protocol: &dyn Protocol) -> Result<()> {
        match protocol.session_restart() {
            Some(reason) => {
                Err(
                    anyhow::Error::new(TransportError::Disconnected { detail: reason }).context(
                        format!("USB device {device_id} asked to be connected afresh"),
                    ),
                )
            }
            None => Ok(()),
        }
    }

    async fn run_keepalive_commands(
        device_id: DeviceId,
        device_name: &'static str,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
    ) -> Result<()> {
        let commands = protocol.keepalive_commands();
        Self::check_session_restart(device_id, protocol)?;
        if commands.is_empty() {
            return Ok(());
        }

        trace!(
            device_id = %device_id,
            device = device_name,
            protocol = protocol.name(),
            transport = transport.name(),
            command_count = commands.len(),
            "usb keepalive tick"
        );

        Self::run_commands(protocol, transport, commands.as_slice())
            .await
            .with_context(|| format!("USB keepalive failed for device {device_id}"))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "device actor loop coordinates command, keepalive, frame, and display streams in one place"
    )]
    async fn run_device_actor(
        device_id: DeviceId,
        device_name: &'static str,
        protocol: Arc<dyn Protocol>,
        transport: Arc<dyn Transport>,
        mut frame_rx: watch::Receiver<Option<PendingFrame>>,
        mut display_rx: watch::Receiver<Option<Arc<UsbDisplayPayload>>>,
        mut command_rx: mpsc::UnboundedReceiver<UsbDeviceCommand>,
    ) -> Result<()> {
        let mut keepalive_interval = protocol.keepalive().map(|keepalive| {
            let mut interval = tokio::time::interval_at(
                tokio::time::Instant::now() + keepalive.interval,
                keepalive.interval,
            );
            interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
            interval
        });
        let mut frame_pump = Self::frame_pump_timer(protocol.as_ref());
        let mut frame_commands = Vec::new();
        let mut display_commands = Vec::new();
        let mut backlight = BacklightLane::default();
        let mut pump_commands = Vec::new();

        loop {
            tokio::select! {
                biased;
                Some(command) = command_rx.recv() => {
                    match command {
                        UsbDeviceCommand::SetBrightness {
                            brightness,
                            response_tx,
                        } => {
                            let result = if let Some(commands) = protocol.encode_brightness(brightness) {
                                let first_packet = commands.first().map_or_else(
                                    || "<none>".to_owned(),
                                    |command| describe_packet(&command.data),
                                );
                                debug!(
                                    device_id = %device_id,
                                    device = device_name,
                                    protocol = protocol.name(),
                                    transport = transport.name(),
                                    brightness,
                                    command_count = commands.len(),
                                    first_packet = %first_packet,
                                    "usb brightness write requested"
                                );

                                Self::run_commands(
                                    protocol.as_ref(),
                                    transport.as_ref(),
                                    commands.as_slice(),
                                )
                                    .await
                                    .with_context(|| format!("USB brightness write failed for device {device_id}"))
                            } else {
                                Err(anyhow!(
                                    "USB protocol does not support brightness for device {device_id}"
                                ))
                            };

                            let response = Self::command_response(device_id, &result);
                            let _ = response_tx.send(response);
                            result?;
                        }
                        UsbDeviceCommand::Shutdown {
                            led_count,
                            response_tx,
                        } => {
                            let result = Self::run_shutdown_sequence(
                                device_id,
                                device_name,
                                led_count,
                                protocol.as_ref(),
                                transport.as_ref(),
                            )
                            .await;
                            let response = Self::command_response(device_id, &result);
                            let _ = response_tx.send(response);
                            return result;
                        }
                    }
                }
                () = async {
                    if let Some(interval) = keepalive_interval.as_mut() {
                        interval.tick().await;
                    }
                }, if keepalive_interval.is_some() => {
                    let commands = protocol.keepalive_commands();
                    if commands.is_empty() {
                        continue;
                    }

                    trace!(
                        device_id = %device_id,
                        device = device_name,
                        protocol = protocol.name(),
                        transport = transport.name(),
                        command_count = commands.len(),
                        "usb keepalive tick"
                    );

                    Self::run_commands(
                        protocol.as_ref(),
                        transport.as_ref(),
                        commands.as_slice(),
                    )
                        .await
                        .with_context(|| format!("USB keepalive failed for device {device_id}"))?;
                }
                changed = display_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }

                    let Some(frame) = display_rx.borrow_and_update().clone() else {
                        continue;
                    };

                    let wait_for_led_started = Instant::now();
                    let delayed_for_led = Self::run_overdue_device_frame(
                        device_id,
                        protocol.as_ref(),
                        transport.as_ref(),
                        &mut frame_rx,
                        &mut frame_commands,
                    )
                    .await?;
                    record_usb_display_lane(wait_for_led_started.elapsed(), delayed_for_led);

                    let written = Self::run_device_display_frame(
                        device_id,
                        protocol.as_ref(),
                        transport.as_ref(),
                        &frame,
                        &mut display_commands,
                    )
                    .await;
                    backlight
                        .follow(
                            device_id,
                            protocol.as_ref(),
                            transport.as_ref(),
                            level_after(&written, frame.payload.backlight),
                        )
                        .await;
                    match written {
                        Ok(DisplayWrite::Sent | DisplayWrite::Revoked) => {}
                        Err(error) => {
                            warn!(
                                device_id = %device_id,
                                device = device_name,
                                protocol = protocol.name(),
                                transport = transport.name(),
                                error = %error,
                                error_chain = %format_error_chain(&error),
                                "USB display frame write failed; LED lane will continue"
                            );
                        }
                    }
                }
                // Ahead of the frames, which may never leave a gap.
                () = retry_due(backlight.retry_at()) => {
                    backlight
                        .send(device_id, protocol.as_ref(), transport.as_ref())
                        .await;
                }
                changed = frame_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }

                    let Some(frame) = frame_rx.borrow_and_update().as_ref().and_then(PendingFrame::claim) else {
                        continue;
                    };

                    Self::run_resilient_device_frame(
                        device_id,
                        protocol.as_ref(),
                        transport.as_ref(),
                        frame,
                        &frame_rx,
                        &mut frame_commands,
                    )
                    .await?;
                }
                () = async {
                    if let Some(interval) = frame_pump.as_mut() {
                        interval.tick().await;
                    }
                }, if frame_pump.is_some() => {
                    Self::run_frame_pump(
                        device_id,
                        protocol.as_ref(),
                        transport.as_ref(),
                        &mut pump_commands,
                    )
                    .await?;
                }
                else => break,
            }
        }

        Ok(())
    }

    #[cfg(test)]
    pub(super) async fn test_run_device_actor(
        device_id: DeviceId,
        device_name: &'static str,
        protocol: Arc<dyn Protocol>,
        transport: Arc<dyn Transport>,
        frame_rx: watch::Receiver<Option<PendingFrame>>,
        display_rx: watch::Receiver<Option<Arc<UsbDisplayPayload>>>,
        command_rx: mpsc::UnboundedReceiver<UsbDeviceCommand>,
    ) -> Result<()> {
        Self::run_device_actor(
            device_id,
            device_name,
            protocol,
            transport,
            frame_rx,
            display_rx,
            command_rx,
        )
        .await
    }

    async fn run_overdue_device_frame(
        device_id: DeviceId,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        frame_rx: &mut watch::Receiver<Option<PendingFrame>>,
        commands: &mut Vec<ProtocolCommand>,
    ) -> Result<bool> {
        if !frame_rx.has_changed().unwrap_or(false) {
            return Ok(false);
        }

        let Some(frame) = frame_rx
            .borrow_and_update()
            .as_ref()
            .and_then(PendingFrame::claim)
        else {
            return Ok(false);
        };

        Self::run_resilient_device_frame(device_id, protocol, transport, frame, frame_rx, commands)
            .await
            .map(|()| true)
    }

    async fn run_resilient_device_frame(
        device_id: DeviceId,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        frame: Frame,
        frame_rx: &watch::Receiver<Option<PendingFrame>>,
        commands: &mut Vec<ProtocolCommand>,
    ) -> Result<()> {
        let (colors, attempt) = frame.into_parts();
        let (pixel_bytes, completion) = match protocol.encode_frame_into(&colors, commands) {
            FrameBatch::Write {
                pixel_bytes,
                completion,
            } => (pixel_bytes, completion),
            FrameBatch::Unchanged => {
                attempt.skip(SkipReason::Unchanged);
                return Ok(());
            }
            FrameBatch::Held => {
                attempt.skip(held_frame_skip(protocol));
                return Self::run_held_commands(device_id, protocol, transport, &colors, commands)
                    .await;
            }
        };
        let transmission = attempt.start();
        let written = Self::run_encoded_frame(
            device_id,
            protocol,
            transport,
            &colors,
            commands,
            Some(frame_rx),
        )
        .await;
        drop(colors);
        if let Some(token) = completion {
            protocol.frame_write_finished(token, matches!(written, Ok(ControlFlow::Continue(()))));
        }
        match written {
            Ok(ControlFlow::Break(())) => {
                transmission.failed(DeviceError::Disconnected {
                    device: device_id.to_string(),
                });
                Ok(())
            }
            Ok(ControlFlow::Continue(())) => {
                match pixel_bytes {
                    Some(bytes) => transmission.written_part(bytes),
                    None => transmission.written(),
                };
                Ok(())
            }
            Err(error)
                if Self::classify_frame_write_error(&error) == FrameWriteDisposition::Transient =>
            {
                transmission.failed_transient(map_hal_transport_error(
                    device_id,
                    USB_OUTPUT_BACKEND_ID,
                    DeviceTransportOperation::Write,
                    &error,
                ));
                warn!(
                    device_id = %device_id,
                    protocol = protocol.name(),
                    transport = transport.name(),
                    error = %error,
                    error_chain = %format_error_chain(&error),
                    "transient USB frame write failed; actor will continue"
                );
                Ok(())
            }
            Err(error) => {
                transmission.failed(map_hal_transport_error(
                    device_id,
                    USB_OUTPUT_BACKEND_ID,
                    DeviceTransportOperation::Write,
                    &error,
                ));
                Err(error)
            }
        }
    }

    /// Send what a held batch carries. It is not the frame, but a protocol
    /// waiting on a confirmation needs its probe out to ever get one.
    async fn run_held_commands(
        device_id: DeviceId,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        colors: &[[u8; 3]],
        commands: &mut Vec<ProtocolCommand>,
    ) -> Result<()> {
        if commands.is_empty() {
            return Ok(());
        }
        match Self::run_encoded_frame(device_id, protocol, transport, colors, commands, None).await
        {
            Ok(_) => Ok(()),
            Err(error)
                if Self::classify_frame_write_error(&error) == FrameWriteDisposition::Transient =>
            {
                warn!(
                    device_id = %device_id,
                    protocol = protocol.name(),
                    transport = transport.name(),
                    error = %error,
                    error_chain = %format_error_chain(&error),
                    "transient USB held batch write failed; actor will continue"
                );
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn classify_frame_write_error(error: &anyhow::Error) -> FrameWriteDisposition {
        match error
            .chain()
            .find_map(|cause| cause.downcast_ref::<TransportError>())
        {
            Some(
                TransportError::Timeout { .. }
                | TransportError::NotReady { .. }
                | TransportError::IoError { .. },
            ) => FrameWriteDisposition::Transient,
            Some(
                TransportError::NotFound { .. }
                | TransportError::Disconnected { .. }
                | TransportError::Closed
                | TransportError::PermissionDenied { .. }
                | TransportError::UnsupportedPlatform { .. }
                | TransportError::UnsupportedTransfer { .. },
            )
            | None => FrameWriteDisposition::Fatal,
        }
    }

    async fn run_device_frame(
        device_id: DeviceId,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        colors: &[[u8; 3]],
        commands: &mut Vec<ProtocolCommand>,
    ) -> Result<()> {
        protocol.encode_frame_into(colors, commands);
        Self::run_encoded_frame(device_id, protocol, transport, colors, commands, None)
            .await
            .map(drop)
    }

    /// Write a frame the protocol has already encoded into `commands`.
    async fn run_encoded_frame(
        device_id: DeviceId,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        colors: &[[u8; 3]],
        commands: &mut Vec<ProtocolCommand>,
        frame_rx: Option<&watch::Receiver<Option<PendingFrame>>>,
    ) -> Result<ControlFlow<()>> {
        if tracing::enabled!(tracing::Level::TRACE) {
            let first_packet = commands.first().map_or_else(
                || "<none>".to_owned(),
                |command| describe_packet(&command.data),
            );

            trace!(
                device_id = %device_id,
                protocol = protocol.name(),
                transport = transport.name(),
                led_count = colors.len(),
                command_count = commands.len(),
                first_packet = %first_packet,
                "usb frame write requested"
            );
        }

        Self::run_batch(protocol, transport, commands.as_slice(), frame_rx)
            .await
            .with_context(|| format!("USB frame write failed for device {device_id}"))
    }

    async fn run_device_display_frame(
        device_id: DeviceId,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        frame: &UsbDisplayPayload,
        commands: &mut Vec<ProtocolCommand>,
    ) -> Result<DisplayWrite> {
        if let Err(error) = protocol
            .encode_display_payload_into(frame.payload.as_borrowed(), commands)
            .with_context(|| format!("USB display encode failed for device {device_id}"))
        {
            if let Some(id) = frame.delivery_id {
                frame.acknowledge(super::DeviceDeliveryAck::failed(
                    id,
                    false,
                    Duration::ZERO,
                    map_hal_transport_error(
                        device_id,
                        USB_OUTPUT_BACKEND_ID,
                        DeviceTransportOperation::Write,
                        &error,
                    ),
                ));
            }
            return Err(error);
        }
        if !frame.mark_transport_started() {
            return Ok(DisplayWrite::Revoked);
        }
        if tracing::enabled!(tracing::Level::TRACE) {
            let first_packet = commands.first().map_or_else(
                || "<none>".to_owned(),
                |command| describe_packet(&command.data),
            );

            trace!(
                device_id = %device_id,
                protocol = protocol.name(),
                transport = transport.name(),
                display_format = %frame.payload.format,
                display_bytes = frame.payload.data.len(),
                command_count = commands.len(),
                first_packet = %first_packet,
                "usb display write requested"
            );
        }

        let transport_started_at = Instant::now();
        let result = Self::run_commands(protocol, transport, commands.as_slice())
            .await
            .with_context(|| format!("USB display write failed for device {device_id}"));
        match &result {
            Ok(()) => {
                if let Some(id) = frame.delivery_id {
                    frame.acknowledge(super::DeviceDeliveryAck::completed(
                        id,
                        frame.payload.data.len(),
                        transport_started_at.elapsed(),
                    ));
                }
            }
            Err(error) => {
                if let Some(id) = frame.delivery_id {
                    frame.acknowledge(super::DeviceDeliveryAck::failed(
                        id,
                        true,
                        transport_started_at.elapsed(),
                        map_hal_transport_error(
                            device_id,
                            USB_OUTPUT_BACKEND_ID,
                            DeviceTransportOperation::Write,
                            error,
                        ),
                    ));
                }
            }
        }
        result.map(|()| DisplayWrite::Sent)
    }

    async fn run_shutdown_sequence(
        device_id: DeviceId,
        device_name: &'static str,
        led_count: usize,
        protocol: &dyn Protocol,
        transport: &dyn Transport,
    ) -> Result<()> {
        if led_count > 0 && protocol.clear_on_shutdown() {
            let black_frame = vec![[0, 0, 0]; led_count];
            let mut commands = Vec::new();
            if let Err(error) =
                Self::run_device_frame(device_id, protocol, transport, &black_frame, &mut commands)
                    .await
            {
                warn!(
                    device_id = %device_id,
                    device = device_name,
                    protocol = protocol.name(),
                    transport = transport.name(),
                    error = %error,
                    "USB final clear frame failed during shutdown"
                );
            }
        }

        let shutdown = protocol.shutdown_sequence();
        if shutdown.is_empty() {
            return Ok(());
        }

        if let Err(error) = Self::run_commands(protocol, transport, shutdown.as_slice()).await {
            warn!(
                device_id = %device_id,
                device = device_name,
                protocol = protocol.name(),
                transport = transport.name(),
                error = %error,
                "USB shutdown sequence failed"
            );
        }

        Ok(())
    }

    fn store_actor_error(
        last_async_error: &Arc<StdMutex<Option<DeviceError>>>,
        error: DeviceError,
    ) {
        if let Ok(mut slot) = last_async_error.lock() {
            *slot = Some(error);
        }
    }

    pub(super) async fn run_commands(
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        commands: &[ProtocolCommand],
    ) -> Result<()> {
        Self::run_batch(protocol, transport, commands, None)
            .await
            .map(drop)
    }

    async fn run_batch(
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        commands: &[ProtocolCommand],
        frame_rx: Option<&watch::Receiver<Option<PendingFrame>>>,
    ) -> Result<ControlFlow<()>> {
        let total_commands = commands.len();

        for (index, command) in commands.iter().enumerate() {
            let command_position = index + 1;
            Self::trace_queued_command(
                protocol,
                transport,
                command,
                command_position,
                total_commands,
            );
            Self::run_command(
                protocol,
                transport,
                command,
                command_position,
                total_commands,
            )
            .await?;
            if !command.post_delay.is_zero() {
                // Shutdown clears the mailbox. Interrupt lazy setup waits
                // only when no final clear needs this delay. A separate
                // cursor keeps newer frames pending for the actor.
                if let Some(rx) = frame_rx.filter(|_| !protocol.clear_on_shutdown()) {
                    let mut close = (*rx).clone();
                    tokio::select! {
                        biased;
                        _ = close.wait_for(Option::is_none) => return Ok(ControlFlow::Break(())),
                        () = tokio::time::sleep(command.post_delay) => {}
                    }
                } else {
                    tokio::time::sleep(command.post_delay).await;
                }
            }
        }

        Ok(ControlFlow::Continue(()))
    }

    fn trace_queued_command(
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        command: &ProtocolCommand,
        command_position: usize,
        total_commands: usize,
    ) {
        trace!(
            protocol = protocol.name(),
            transport = transport.name(),
            command_index = command_position,
            total_commands,
            expects_response = command.expects_response,
            post_delay_ms = command.post_delay.as_millis(),
            transfer_type = ?command.transfer_type,
            packet = %describe_packet(&command.data),
            "usb command queued"
        );
        trace!(
            protocol = protocol.name(),
            transport = transport.name(),
            command_index = command_position,
            total_commands,
            packet_hex = %format_hex_preview(&command.data, 32),
            "usb command bytes"
        );
    }

    async fn run_command(
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        command: &ProtocolCommand,
        command_position: usize,
        total_commands: usize,
    ) -> Result<()> {
        let mut attempt = 0_u8;

        loop {
            if command.expects_response {
                if Self::run_response_command(
                    protocol,
                    transport,
                    command,
                    command_position,
                    total_commands,
                    &mut attempt,
                )
                .await?
                {
                    continue;
                }
            } else {
                trace!(
                    protocol = protocol.name(),
                    transport = transport.name(),
                    command_index = command_position,
                    total_commands,
                    attempt = attempt + 1,
                    transfer_type = ?command.transfer_type,
                    "usb send starting"
                );
                transport
                    .send_with_type(&command.data, command.transfer_type)
                    .await
                    .map_err(map_transport_error)?;
            }

            return Ok(());
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "response handling keeps retry, delayed reads, parsing, and tracing in one place"
    )]
    async fn run_response_command(
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        command: &ProtocolCommand,
        command_position: usize,
        total_commands: usize,
        attempt: &mut u8,
    ) -> Result<bool> {
        // Per-command budget when the protocol set one; init reads and steady
        // reads on the same device routinely want different budgets.
        let plan = command.response;
        let response_timeout = plan.timeout.unwrap_or_else(|| protocol.response_timeout());
        // A responding command always reads at least once, so a protocol that
        // leaves the count at zero still gets its reply.
        let report_count = u16::from(plan.count.max(1));
        let mut report_index = 0_u16;
        let mut unsolicited = 0_u8;

        while report_index < report_count {
            // Only the very first read sends the command; a report read in
            // place of an unsolicited one is a plain receive.
            let read = if report_index > 0 || unsolicited > 0 {
                trace!(
                    protocol = protocol.name(),
                    transport = transport.name(),
                    command_index = command_position,
                    total_commands,
                    report_index,
                    report_count,
                    unsolicited,
                    "usb reading additional response report"
                );
                transport
                    .receive_logical(response_timeout, command.transfer_type, plan.capacity)
                    .await
            } else if command.is_listen() {
                // Nothing is written: the device may speak first, and what
                // it says decides whether the rest of the batch is sent.
                trace!(
                    protocol = protocol.name(),
                    transport = transport.name(),
                    command_index = command_position,
                    total_commands,
                    settle_us = command.response_delay.as_micros(),
                    transfer_type = ?command.transfer_type,
                    "usb listening without sending"
                );
                if !command.response_delay.is_zero() {
                    tokio::time::sleep(command.response_delay).await;
                }
                transport
                    .receive_logical(response_timeout, command.transfer_type, plan.capacity)
                    .await
            } else if command.response_delay.is_zero()
                && plan.tolerance == ResponseTolerance::Required
            {
                trace!(
                    protocol = protocol.name(),
                    transport = transport.name(),
                    command_index = command_position,
                    total_commands,
                    attempt = *attempt + 1,
                    transfer_type = ?command.transfer_type,
                    "usb send_receive starting"
                );
                transport
                    .send_receive_logical(
                        &command.data,
                        response_timeout,
                        command.transfer_type,
                        plan.capacity,
                    )
                    .await
            } else if command.response_delay.is_zero() {
                // An optional reply forgives a quiet device, never a failed
                // send: the combined send-and-receive folds an OUT timeout
                // into the same error as an absent reply, so the two steps
                // stay separate here and only the read is forgiven.
                trace!(
                    protocol = protocol.name(),
                    transport = transport.name(),
                    command_index = command_position,
                    total_commands,
                    attempt = *attempt + 1,
                    transfer_type = ?command.transfer_type,
                    "usb send starting with optional response read"
                );
                transport
                    .send_with_type(&command.data, command.transfer_type)
                    .await
                    .map_err(map_transport_error)?;
                transport
                    .receive_logical(response_timeout, command.transfer_type, plan.capacity)
                    .await
            } else {
                trace!(
                    protocol = protocol.name(),
                    transport = transport.name(),
                    command_index = command_position,
                    total_commands,
                    attempt = *attempt + 1,
                    transfer_type = ?command.transfer_type,
                    response_delay_us = command.response_delay.as_micros(),
                    "usb send starting with delayed response read"
                );
                transport
                    .send_with_type(&command.data, command.transfer_type)
                    .await
                    .map_err(map_transport_error)?;
                tokio::time::sleep(command.response_delay).await;
                transport
                    .receive_logical(response_timeout, command.transfer_type, plan.capacity)
                    .await
            };

            let response = match read {
                // A report is never empty. hidapi hands back zero bytes for
                // a read that timed out, so for a reply the device may skip,
                // an empty read is the same silence a timeout is.
                Ok(response)
                    if response.is_empty() && plan.tolerance == ResponseTolerance::Optional =>
                {
                    debug!(
                        protocol = protocol.name(),
                        transport = transport.name(),
                        command_index = command_position,
                        total_commands,
                        report_index,
                        report_count,
                        "optional response read came back empty; command complete"
                    );
                    return Ok(false);
                }
                Ok(response) => response,
                // An optional reply that never came is the command completing
                // normally: the device is allowed to stay quiet, and the
                // reports it did send were already parsed.
                Err(TransportError::Timeout { .. })
                    if plan.tolerance == ResponseTolerance::Optional =>
                {
                    debug!(
                        protocol = protocol.name(),
                        transport = transport.name(),
                        command_index = command_position,
                        total_commands,
                        report_index,
                        report_count,
                        "optional response report did not arrive; command complete"
                    );
                    return Ok(false);
                }
                Err(error) => return Err(map_transport_error(error)),
            };

            let remaining_reports = report_count.saturating_sub(report_index).saturating_sub(1);
            let outcome = match Self::parse_response_report(
                protocol,
                transport,
                command,
                command_position,
                total_commands,
                attempt,
                &response,
            )
            .await
            {
                Ok(outcome) => outcome,
                // A parse failure aborts the batch, but the reports still
                // queued for this command would otherwise answer whatever the
                // next session asks first.
                Err(error) => {
                    Self::discard_queued_reports(transport, command, remaining_reports).await;
                    return Err(error);
                }
            };

            match outcome {
                ReportOutcome::Accepted => report_index += 1,
                ReportOutcome::Retry => {
                    // The retry resends the whole command, so any report this
                    // attempt left queued would be read as a reply to the
                    // resend and desync every read after it.
                    Self::discard_queued_reports(transport, command, remaining_reports).await;
                    return Ok(true);
                }
                ReportOutcome::Unsolicited => {
                    unsolicited = unsolicited.saturating_add(1);
                    if unsolicited > MAX_UNSOLICITED_REPORTS {
                        return Err(anyhow!(
                            "{} sent {unsolicited} unsolicited reports and no reply to {}",
                            protocol.name(),
                            describe_packet(&command.data)
                        ));
                    }
                    debug!(
                        protocol = protocol.name(),
                        transport = transport.name(),
                        command_index = command_position,
                        total_commands,
                        unsolicited,
                        report = %describe_packet(&response),
                        "unsolicited report; reading the next one without resending"
                    );
                }
            }
        }

        Ok(false)
    }

    /// Drop reports still queued for an attempt that is about to be resent.
    ///
    /// Best effort and deliberately impatient: the device may have sent
    /// nothing further, and a resend is what recovers the exchange either
    /// way, so this must not spend the command's full response budget per
    /// report. The reports are discarded rather than parsed because they
    /// belong to an attempt whose result was rejected.
    async fn discard_queued_reports(
        transport: &dyn Transport,
        command: &ProtocolCommand,
        remaining: u16,
    ) {
        for index in 0..remaining {
            match transport
                .receive_logical(
                    DRAIN_REPORT_TIMEOUT,
                    command.transfer_type,
                    command.response.capacity,
                )
                .await
            {
                Ok(report) => trace!(
                    transport = transport.name(),
                    report_index = index,
                    remaining,
                    report = %describe_packet(&report),
                    "discarding queued report from a retried attempt"
                ),
                Err(error) => {
                    debug!(
                        transport = transport.name(),
                        report_index = index,
                        remaining,
                        error = %error,
                        "queued-report drain stopped early; device had nothing more to send"
                    );
                    break;
                }
            }
        }
    }

    /// Parse one response report, answering whether it was the reply, a
    /// reason to retry the command from the top, or a report that answers
    /// nothing and is read past.
    async fn parse_response_report(
        protocol: &dyn Protocol,
        transport: &dyn Transport,
        command: &ProtocolCommand,
        command_position: usize,
        total_commands: usize,
        attempt: &mut u8,
        response: &[u8],
    ) -> Result<ReportOutcome> {
        trace!(
            protocol = protocol.name(),
            transport = transport.name(),
            command_index = command_position,
            total_commands,
            response = %describe_packet(response),
            "usb response received"
        );
        trace!(
            protocol = protocol.name(),
            transport = transport.name(),
            command_index = command_position,
            total_commands,
            response_hex = %format_hex_preview(response, 32),
            "usb response bytes"
        );

        match protocol.parse_response(response) {
            Ok(parsed) => {
                trace!(
                    protocol = protocol.name(),
                    transport = transport.name(),
                    command_index = command_position,
                    total_commands,
                    status = ?parsed.status,
                    parsed_data_len = parsed.data.len(),
                    parsed_data = %format_hex_preview(&parsed.data, 24),
                    "usb response parsed"
                );
                if parsed.status == ResponseStatus::Unsolicited {
                    return Ok(ReportOutcome::Unsolicited);
                }

                if matches!(
                    parsed.status,
                    ResponseStatus::Busy | ResponseStatus::Timeout
                ) && *attempt < MAX_RETRIES
                {
                    *attempt = attempt.saturating_add(1);
                    tokio::time::sleep(RETRY_BACKOFF).await;
                    return Ok(ReportOutcome::Retry);
                }

                if parsed.status == ResponseStatus::Unsupported {
                    warn!(
                        protocol = protocol.name(),
                        "command not supported by device; continuing"
                    );
                }

                Ok(ReportOutcome::Accepted)
            }
            Err(ProtocolError::DeviceError {
                status: ResponseStatus::Busy | ResponseStatus::Timeout,
            }) if *attempt < MAX_RETRIES => {
                *attempt = attempt.saturating_add(1);
                tokio::time::sleep(RETRY_BACKOFF).await;
                Ok(ReportOutcome::Retry)
            }
            Err(error) => {
                warn!(
                    protocol = protocol.name(),
                    transport = transport.name(),
                    command_index = command_position,
                    total_commands,
                    attempt = *attempt + 1,
                    transfer_type = ?command.transfer_type,
                    expects_response = command.expects_response,
                    command = %describe_packet(&command.data),
                    command_hex = %format_hex_preview(&command.data, 32),
                    response_len = response.len(),
                    error = %error,
                    response = %describe_packet(response),
                    response_hex = %format_hex_preview(response, 32),
                    "protocol response parse failed"
                );
                // The protocol's own error stays in the chain so a refusal of
                // the device can be told apart from a garbled reply.
                Err(anyhow::Error::new(error).context("protocol response parse failed"))
            }
        }
    }
}
