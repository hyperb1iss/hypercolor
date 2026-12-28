use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Weak;
use std::sync::mpsc::TryRecvError;
use std::time::Instant;

use anyhow::{Context, Result};
use hypercolor_types::canvas::Canvas;
use hypercolor_types::control::ControlValue;
use hypercolor_types::display::DisplayDescriptor;
use hypercolor_types::effect_network::EffectNetwork;

use crate::effect::console::EffectConsoleSource;
use crate::effect::home_access::Answers;
use crate::effect::traits::EffectRenderOutput;

use super::page_access::PageAccess;
use super::worker::{
    acquire_servo_worker, cleanup_runtime_html_path, poison_shared_servo_worker_if_fatal,
    prepare_runtime_html_source,
};
use super::worker_client::{
    PendingServoFrame, ServoFramePayload, ServoPendingRenderTiming, ServoProducerRole,
    ServoRenderEnqueue, ServoRenderMode, ServoRenderReservation, ServoWorkerClient,
    ServoWorkerLost,
};

pub(crate) enum ServoRenderStatus {
    Submitted,
    Pending,
    Saturated,
}

pub(super) enum ServoRenderAdmission {
    Pending,
    Saturated,
    Reserved(ServoRenderReservation),
}

#[derive(Debug, Clone, Copy)]
pub struct SessionConfig {
    pub render_width: u32,
    pub render_height: u32,
    pub inject_engine_globals: bool,
    pub producer_role: ServoProducerRole,
}

pub struct ServoSessionHandle {
    worker: ServoWorkerClient,
    session_id: super::worker_client::ServoSessionId,
    render_width: u32,
    render_height: u32,
    pending_render: Option<PendingServoFrame>,
    inject_engine_globals: bool,
}

pub(crate) struct PageBusyCheck {
    worker: ServoWorkerClient,
    session_id: super::worker_client::ServoSessionId,
}

impl PageBusyCheck {
    /// # Errors
    ///
    /// Returns [`PageBusy`](super::PageBusy) while a script on the page does
    /// not pause.
    pub(crate) fn run(&self) -> Result<()> {
        self.worker.check_page_busy(self.session_id)
    }
}

impl ServoSessionHandle {
    pub fn new_shared(config: SessionConfig) -> Result<Self> {
        let worker = acquire_servo_worker()?;
        Self::new(worker, config)
    }

    pub(super) fn new(worker: ServoWorkerClient, config: SessionConfig) -> Result<Self> {
        let render_width = config.render_width.max(1);
        let render_height = config.render_height.max(1);
        let session_id = worker.create_session_only_with_role(
            render_width,
            render_height,
            config.producer_role,
        )?;
        Ok(Self {
            worker,
            session_id,
            render_width,
            render_height,
            pending_render: None,
            inject_engine_globals: config.inject_engine_globals,
        })
    }

    /// Load a web page, unless `wanted` is gone by the time its turn comes. It
    /// may use the owner's `answers` about addresses at home. Servo keeps
    /// running a page it navigates away from, so every page needs a session of
    /// its own.
    pub fn load_url(&mut self, url: &str, answers: Answers, wanted: Weak<()>) -> Result<()> {
        self.worker.load_url(
            self.session_id,
            url,
            answers,
            wanted,
            self.render_width,
            self.render_height,
        )
    }

    /// A way to ask this page from another thread whether it is busy.
    pub(crate) fn busy_check(&self) -> PageBusyCheck {
        PageBusyCheck {
            worker: self.worker.clone(),
            session_id: self.session_id,
        }
    }

    /// Load an HTML file, journaling its console output under `console`.
    pub(crate) fn load_html_with_console(
        &mut self,
        path: &Path,
        network: EffectNetwork,
        console: EffectConsoleSource,
    ) -> Result<()> {
        self.worker.load_effect(
            self.session_id,
            path,
            PageAccess::effect(&console.source_path, path, network),
            Some(console),
            self.render_width,
            self.render_height,
        )
    }

    /// Load an effect page, injecting the runtime preamble when this session
    /// asked for engine globals.
    ///
    /// Returns the path actually loaded and the temporary runtime file to
    /// clean up once the page is done with, if one was written.
    pub(crate) fn load_effect_html(
        &mut self,
        effect_name: &str,
        source: &Path,
        controls: &HashMap<String, ControlValue>,
        host_driven_animation: bool,
        display_descriptor: Option<&DisplayDescriptor>,
        network: EffectNetwork,
    ) -> Result<(PathBuf, Option<PathBuf>)> {
        let prepared = prepare_runtime_html_source(
            source,
            controls,
            host_driven_animation,
            display_descriptor,
            self.inject_engine_globals,
        )
        .with_context(|| {
            format!(
                "failed to prepare runtime HTML source for '{}'",
                source.display()
            )
        })?;

        let console = EffectConsoleSource {
            effect_name: effect_name.to_owned(),
            source_path: source.to_path_buf(),
            runtime_path: prepared.path.clone(),
            line_shift: prepared.line_shift,
        };
        match self.load_html_with_console(&prepared.path, network, console) {
            Ok(()) => Ok((prepared.path, prepared.cleanup_path)),
            Err(error) => {
                if let Some(path) = prepared.cleanup_path.as_ref() {
                    cleanup_runtime_html_path(path);
                }
                Err(error)
            }
        }
    }

    pub(crate) fn request_render_cpu(&mut self, scripts: Vec<String>) -> Result<ServoRenderStatus> {
        if self.pending_render.is_some() {
            return Ok(ServoRenderStatus::Pending);
        }
        match self.worker.submit_render_with_payloads_and_mode(
            self.session_id,
            scripts,
            Vec::new(),
            self.render_width,
            self.render_height,
            ServoRenderMode::Cpu,
        )? {
            ServoRenderEnqueue::Submitted(pending) => {
                self.pending_render = Some(pending);
                Ok(ServoRenderStatus::Submitted)
            }
            ServoRenderEnqueue::Saturated => Ok(ServoRenderStatus::Saturated),
        }
    }

    pub(super) fn reserve_render(&self) -> Result<ServoRenderAdmission> {
        if self.pending_render.is_some() {
            return Ok(ServoRenderAdmission::Pending);
        }
        Ok(match self.worker.try_reserve_render(self.session_id)? {
            Some(reservation) => ServoRenderAdmission::Reserved(reservation),
            None => ServoRenderAdmission::Saturated,
        })
    }

    #[cfg(test)]
    pub(super) fn reserve_all_render_capacity(&self) -> Result<Vec<ServoRenderReservation>> {
        (0..super::worker_client::SERVO_RENDER_COMMAND_CAPACITY)
            .map(|_| {
                self.worker
                    .try_reserve_render(self.session_id)?
                    .ok_or_else(|| {
                        anyhow::anyhow!("Servo render capacity exhausted before test setup")
                    })
            })
            .collect()
    }

    pub(super) fn request_reserved_render_cpu_with_frame_payloads(
        &mut self,
        reservation: ServoRenderReservation,
        scripts: Vec<String>,
        frame_payloads: Vec<ServoFramePayload>,
    ) -> Result<()> {
        self.request_reserved_render_with_mode(
            reservation,
            scripts,
            frame_payloads,
            ServoRenderMode::Cpu,
        )
    }

    #[cfg(feature = "servo-gpu-import")]
    pub(super) fn request_reserved_render_gpu(
        &mut self,
        reservation: ServoRenderReservation,
        scripts: Vec<String>,
        frame_payloads: Vec<ServoFramePayload>,
        reuse_cached_on_no_ready: bool,
    ) -> Result<()> {
        self.request_reserved_render_with_mode(
            reservation,
            scripts,
            frame_payloads,
            ServoRenderMode::GpuPreferred {
                reuse_cached_on_no_ready,
            },
        )
    }

    fn request_reserved_render_with_mode(
        &mut self,
        reservation: ServoRenderReservation,
        scripts: Vec<String>,
        frame_payloads: Vec<ServoFramePayload>,
        mode: ServoRenderMode,
    ) -> Result<()> {
        if self.pending_render.is_some() {
            anyhow::bail!("Servo render became pending after queue admission");
        }
        let pending = self.worker.submit_reserved_render_with_payloads_and_mode(
            reservation,
            self.session_id,
            scripts,
            frame_payloads,
            self.render_width,
            self.render_height,
            mode,
        )?;
        self.pending_render = Some(pending);
        Ok(())
    }

    pub fn poll_frame(&mut self) -> Result<Option<Canvas>> {
        let Some(output) = self.poll_output()? else {
            return Ok(None);
        };
        match output {
            EffectRenderOutput::Cpu(canvas) => Ok(Some(canvas)),
            #[cfg(feature = "servo-gpu-import")]
            EffectRenderOutput::Gpu(_) => Err(anyhow::anyhow!(
                "Servo worker returned a GPU frame to a CPU-only poller"
            )),
            EffectRenderOutput::Pending => Ok(None),
        }
    }

    pub fn poll_output(&mut self) -> Result<Option<EffectRenderOutput>> {
        let Some(render) = self.pending_render.as_mut() else {
            return Ok(None);
        };

        match render.response_rx.try_recv() {
            Ok(result) => {
                self.pending_render = None;
                result.map(Some)
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                self.pending_render = None;
                Err(
                    ServoWorkerLost::new("Servo worker disconnected before returning a frame")
                        .into(),
                )
            }
        }
    }

    /// Throttle this session's page while the render loop requests no
    /// frames, so its requestAnimationFrame loop stops scheduling itself
    /// unobserved. The next render request unthrottles it.
    ///
    /// # Errors
    ///
    /// Returns an error when the worker's control queue cannot accept the
    /// command.
    pub fn park(&self) -> Result<()> {
        self.worker.set_session_throttled(self.session_id, true)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.render_width = width.max(1);
        self.render_height = height.max(1);
    }

    #[must_use]
    pub fn has_pending_render(&self) -> bool {
        self.pending_render.is_some()
    }

    /// How long the in-flight render has queued and, once the worker
    /// picked it up, how long it has been executing.
    #[must_use]
    pub(super) fn pending_render_timing(&self) -> Option<ServoPendingRenderTiming> {
        let now = Instant::now();
        self.pending_render
            .as_ref()
            .map(|render| render.timing(now))
    }

    pub fn close_detached(mut self) -> Result<()> {
        self.pending_render = None;
        self.worker.destroy_session_detached(self.session_id)
    }
}

pub fn note_servo_session_error(context: &str, error: &anyhow::Error) {
    poison_shared_servo_worker_if_fatal(context, error);
}
