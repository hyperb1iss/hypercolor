use std::sync::mpsc::{self, TryRecvError};
use std::time::Duration;

use anyhow::{Context, Result};
use hypercolor_types::canvas::PublishedSurface;

use super::super::GpuSparkleFlinger;
use super::super::readback::CachedReadbackKey;
use super::super::submission::FrameInFlight;
use super::{PendingPreviewMap, PendingPreviewReadback};
use crate::render_thread::sparkleflinger::{
    CompositionPlan, PreviewSurfaceRequest, ScenePreviewLanes,
};

impl GpuSparkleFlinger {
    pub(crate) fn resolve_preview_surface(&mut self) -> Result<Option<PublishedSurface>> {
        self.submit_pending_preview_work()?;

        if self.pending_preview_map.is_some() {
            if let Some(surface) = self.try_finish_pending_preview_map()? {
                // Map the preview queued behind this one right away, so it is
                // already in flight, and survives, when the next frame's zone
                // and face compositions run.
                if let Err(error) = self.submit_pending_preview_work() {
                    tracing::debug!(%error, "GPU queued preview map could not begin early");
                }
                return Ok(Some(surface));
            }
            return Ok(None);
        }

        if self.pending_preview_readback().is_some() {
            let Some(submission_index) = self.pending_preview_submission() else {
                return Ok(None);
            };
            if !self.preview_submission_ready(submission_index.clone())? {
                return Ok(None);
            }
            let mut frame = self
                .frame_in_flight
                .take()
                .expect("submitted preview frame should remain staged until mapping begins");
            let Some(pending_preview_readback) = frame.take_preview_readback() else {
                return Ok(None);
            };
            if self.pending_preview_map.is_some() {
                self.discard_pending_preview_map();
            }
            self.begin_pending_preview_map(pending_preview_readback, Some(submission_index))?;
            return self.try_finish_pending_preview_map();
        }

        if let Some(surface) = self.ready_preview_surface.take() {
            return Ok(Some(surface));
        }
        self.try_finish_pending_preview_map()
    }

    pub(crate) fn submit_pending_preview_work(&mut self) -> Result<()> {
        if self.pending_preview_readback().is_none() {
            return Ok(());
        }
        let mut native_screen_leases = Vec::new();
        let submission_index = {
            let frame_in_flight = &mut self.frame_in_flight;
            let submission_index = frame_in_flight
                .as_mut()
                .and_then(|frame| frame.submit(&self.queue));
            if submission_index.is_some()
                && let Some(frame) = frame_in_flight.as_mut()
            {
                native_screen_leases = frame.take_native_screen_leases();
            }
            submission_index
        };
        if let Some(submission_index) = submission_index {
            self.finish_pending_uploads(submission_index.clone());
            self.retire_native_screen_leases(submission_index, native_screen_leases);
            self.release_retired_uniform_slots();
        }
        if self.pending_preview_map.is_some() {
            return Ok(());
        }
        let mut frame = self
            .frame_in_flight
            .take()
            .expect("pending preview readback should have a frame owner");
        let submission_index = frame
            .submission_index()
            .context("pending preview frame should be submitted before mapping")?;
        let pending_preview_readback = frame
            .take_preview_readback()
            .expect("pending preview readback should exist before GPU preview submit");
        self.begin_pending_preview_map(pending_preview_readback, Some(submission_index))?;
        Ok(())
    }

    pub(in crate::render_thread::sparkleflinger::gpu) fn clear_superseded_preview_outputs(
        &mut self,
    ) {
        drop(self.supersede_frame_in_flight("preview outputs superseded"));
        self.ready_preview_surface = None;
        self.discard_pending_uploads();
    }

    pub(in crate::render_thread::sparkleflinger::gpu) fn discard_superseded_preview_work(
        &mut self,
    ) {
        self.clear_superseded_preview_outputs();
        self.discard_pending_preview_map();
    }

    /// Retire the preview work `plan`'s composition supersedes when it
    /// stages no GPU preview of its own. A scene composition that wants no
    /// preview this frame cancels a scene preview map in flight as well; a
    /// composition for another consumer of the shared compositor, such as a
    /// zone or display-face frame, leaves that map to land.
    pub(in crate::render_thread::sparkleflinger::gpu) fn retire_superseded_preview_work(
        &mut self,
        plan: &CompositionPlan,
    ) {
        if plan.preserves_scene_preview {
            self.clear_superseded_preview_outputs();
        } else {
            self.discard_superseded_preview_work();
        }
    }

    pub(crate) fn discard_preview_work(&mut self) {
        self.discard_superseded_preview_work();
        self.superseded_preview_lanes = ScenePreviewLanes::default();
        self.landed_scene_previews = ScenePreviewLanes::default();
    }

    pub(crate) fn assign_scene_preview(&mut self, lanes: ScenePreviewLanes) -> bool {
        let staged = self
            .frame_in_flight
            .as_mut()
            .and_then(FrameInFlight::preview_readback_mut);
        let mapping = self
            .pending_preview_map
            .as_mut()
            .map(|pending| &mut pending.readback);
        let Some(PendingPreviewReadback::PreviewBuffer {
            lanes: assigned, ..
        }) = staged.or(mapping)
        else {
            return false;
        };
        *assigned = assigned.union(lanes);
        true
    }

    pub(crate) fn scene_previews_in_flight(&self) -> ScenePreviewLanes {
        let staged = self
            .pending_preview_readback()
            .map_or_else(ScenePreviewLanes::default, PendingPreviewReadback::lanes);
        let mapping = self
            .pending_preview_map
            .as_ref()
            .map_or_else(ScenePreviewLanes::default, |pending| {
                pending.readback.lanes()
            });
        staged.union(mapping)
    }

    pub(crate) fn take_landed_scene_previews(&mut self) -> ScenePreviewLanes {
        self.superseded_preview_lanes = ScenePreviewLanes::default();
        std::mem::take(&mut self.landed_scene_previews)
    }

    fn preview_submission_ready(
        &mut self,
        submission_index: wgpu::SubmissionIndex,
    ) -> Result<bool> {
        #[cfg(test)]
        if std::mem::take(&mut self.defer_preview_resolve_once) {
            return Ok(false);
        }

        match self.device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission_index),
            timeout: Some(Duration::ZERO),
        }) {
            Ok(_) => Ok(true),
            Err(wgpu::PollError::Timeout) => Ok(false),
            Err(error) => Err(error).context("GPU preview readiness poll failed"),
        }
    }

    #[cfg(test)]
    pub(in crate::render_thread::sparkleflinger) fn defer_next_preview_map_resolve(&mut self) {
        self.defer_preview_map_resolve_once = true;
    }

    #[cfg(test)]
    pub(in crate::render_thread::sparkleflinger) fn withhold_preview_map_polls(
        &mut self,
        polls: u32,
    ) {
        self.withheld_preview_map_polls = (polls, polls);
    }

    #[cfg(test)]
    pub(in crate::render_thread::sparkleflinger) fn has_pending_preview_map(&self) -> bool {
        self.pending_preview_map.is_some()
    }

    /// Preview readback sets allocated so far, and scale bind groups built
    /// for the current set.
    #[cfg(test)]
    pub(in crate::render_thread::sparkleflinger) fn preview_resource_allocations(
        &self,
    ) -> (usize, usize) {
        (
            self.preview_surface_allocation_count,
            self.preview_surfaces
                .as_ref()
                .map_or(0, |surfaces| surfaces.preview_bind_group_count),
        )
    }

    pub(in crate::render_thread::sparkleflinger::gpu) fn begin_pending_preview_map(
        &mut self,
        pending_preview_readback: PendingPreviewReadback,
        submission_index: Option<wgpu::SubmissionIndex>,
    ) -> Result<()> {
        let PendingPreviewReadback::PreviewBuffer { request, slot, .. } = &pending_preview_readback;
        let preview_surfaces = self
            .preview_surfaces
            .as_ref()
            .context("GPU scaled preview map requested before preview surfaces existed")?;
        let used_bytes =
            u64::from(preview_surfaces.padded_bytes_per_row) * u64::from(request.height);
        let slice = preview_surfaces.readback(*slot).slice(..used_bytes);
        let (sender, receiver) = mpsc::channel::<std::result::Result<(), wgpu::BufferAsyncError>>();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.pending_preview_map = Some(PendingPreviewMap {
            readback: pending_preview_readback,
            submission_index,
            used_bytes,
            receiver,
        });
        #[cfg(test)]
        {
            self.withheld_preview_map_polls.1 = self.withheld_preview_map_polls.0;
        }
        Ok(())
    }

    fn try_finish_pending_preview_map(&mut self) -> Result<Option<PublishedSurface>> {
        let Some(pending_preview_map) = self.pending_preview_map.as_ref() else {
            return Ok(None);
        };

        #[cfg(not(test))]
        let timeout = Some(Duration::ZERO);
        // A withheld map lands on the poll after its last withheld one, however
        // slow the GPU is, so a test's readbacks are late by an exact count.
        #[cfg(test)]
        let timeout = (self.withheld_preview_map_polls.0 == 0
            || self.withheld_preview_map_polls.1 > 0)
            .then_some(Duration::ZERO);
        let poll_result =
            if let Some(submission_index) = pending_preview_map.submission_index.clone() {
                self.device.poll(wgpu::PollType::Wait {
                    submission_index: Some(submission_index),
                    timeout,
                })
            } else {
                self.device.poll(wgpu::PollType::Poll)
            };
        match poll_result {
            Ok(_) | Err(wgpu::PollError::Timeout) => {}
            Err(error) => return Err(error).context("GPU preview map poll failed"),
        }

        #[cfg(test)]
        if std::mem::take(&mut self.defer_preview_map_resolve_once) {
            return Ok(None);
        }
        #[cfg(test)]
        if let Some(remaining) = self.withheld_preview_map_polls.1.checked_sub(1) {
            self.withheld_preview_map_polls.1 = remaining;
            return Ok(None);
        }

        match pending_preview_map.receiver.try_recv() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                self.discard_pending_preview_map();
                return Err(error).context("GPU preview buffer mapping failed");
            }
            Err(TryRecvError::Empty) => return Ok(None),
            Err(TryRecvError::Disconnected) => {
                self.discard_pending_preview_map();
                anyhow::bail!("GPU preview channel closed before map completion");
            }
        }

        let pending_preview_map = self
            .pending_preview_map
            .take()
            .expect("GPU preview map should remain pending until completion");
        let lanes = pending_preview_map.readback.lanes();
        let surface = self.finish_mapped_preview_surface(
            pending_preview_map.readback,
            pending_preview_map.used_bytes,
        )?;
        self.landed_scene_previews = self.landed_scene_previews.union(lanes);
        Ok(Some(surface))
    }

    /// Whether a preview of `composition` at `request`'s size is ready or on
    /// its way. A readback kept while later compositions ran shows an older
    /// one.
    pub(in crate::render_thread::sparkleflinger::gpu) fn has_pending_or_ready_preview_for(
        &self,
        composition: &CachedReadbackKey,
        request: PreviewSurfaceRequest,
    ) -> bool {
        self.ready_preview_surface.as_ref().is_some_and(|surface| {
            surface.width() == request.width && surface.height() == request.height
        }) || self
            .pending_preview_readback()
            .is_some_and(|pending| pending.shows(composition, request))
            || self
                .pending_preview_map
                .as_ref()
                .is_some_and(|pending| pending.readback.shows(composition, request))
    }
}
