use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use hypercolor_core::bus::{CanvasFrame, DisplayZoneFrame, WatchLane, ZonePreviewFrame};
use hypercolor_types::audio::AudioData;
use hypercolor_types::canvas::{Canvas, PublishedSurface, PublishedSurfaceStorageIdentity};
use hypercolor_types::event::{FrameData, FrameTiming, HypercolorEvent, SpectrumData};
use hypercolor_types::scene::{SceneId, ZoneId};

use crate::performance::FullFrameCopyMetrics;
use crate::preview_runtime::ZonePreviewSelection;

use super::pipeline_runtime::{PreviewLaneDemand, PublicationCadenceState};
use super::producer_queue::ProducerFrame;
use super::render_zones::DisplayZoneCanvasFrame;
use super::{RenderThreadState, micros_u32, u64_to_u32, usize_to_u32};

pub(crate) struct PublishFrameStats {
    pub(crate) elapsed_us: u32,
    pub(crate) publication_full_frame_copy: FullFrameCopyMetrics,
    pub(crate) frame_data_us: u32,
    pub(crate) zone_canvas_us: u32,
    pub(crate) preview_us: u32,
    pub(crate) events_us: u32,
}

pub(crate) struct FramePublicationSurfaces {
    pub(crate) canvas: Option<Canvas>,
    pub(crate) frame_surface: Option<PublishedSurface>,
    pub(crate) preview_surface: Option<PublishedSurface>,
    pub(crate) screen_preview_surface: Option<PublishedSurface>,
    pub(crate) web_viewport_preview_surface: Option<PublishedSurface>,
    pub(crate) effect_running: bool,
    pub(crate) screen_capture_active: bool,
}

impl FramePublicationSurfaces {
    fn authoritative_scene_surface(&self) -> Option<&PublishedSurface> {
        authoritative_scene_surface(self.frame_surface.as_ref(), self.preview_surface.as_ref())
    }

    fn canvas_preview_surface(&self) -> Option<&PublishedSurface> {
        self.preview_surface
            .as_ref()
            .or(self.frame_surface.as_ref())
    }

    fn screen_watch_surface(&self) -> Option<&PublishedSurface> {
        if !self.effect_running && self.screen_capture_active {
            self.preview_surface
                .as_ref()
                .or(self.frame_surface.as_ref())
        } else {
            self.screen_preview_surface.as_ref()
        }
    }

    fn active_effect_surface_pending(&self) -> bool {
        self.effect_running
            && self.canvas.is_none()
            && self.frame_surface.is_none()
            && self.preview_surface.is_none()
    }
}

pub(crate) struct FramePublicationRequest<'a> {
    pub(crate) recycled_frame: &'a mut FrameData,
    pub(crate) audio: &'a AudioData,
    pub(crate) surfaces: FramePublicationSurfaces,
    pub(crate) scene_id: Option<SceneId>,
    pub(crate) display_zone_frames: &'a [(ZoneId, DisplayZoneCanvasFrame)],
    pub(crate) zone_canvases: &'a [(ZoneId, ProducerFrame)],
    pub(crate) active_display_zone_ids: &'a [ZoneId],
    pub(crate) frame_number: u32,
    pub(crate) elapsed_ms: u64,
    pub(crate) reuse_existing_frame: bool,
    pub(crate) refresh_existing_frame_metadata: bool,
    pub(crate) timing: FrameTiming,
}

#[derive(Clone, Copy)]
struct AudioSignalSnapshot {
    level: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    beat: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CanvasExtent {
    width: u32,
    height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CanvasPublicationIdentity {
    Empty,
    StorageBacked {
        storage: PublishedSurfaceStorageIdentity,
        extent: CanvasExtent,
    },
    SlotBacked {
        generation: u64,
        storage: PublishedSurfaceStorageIdentity,
        extent: CanvasExtent,
    },
}

pub(crate) fn publish_frame_updates(
    state: &RenderThreadState,
    publication_cadence: &mut PublicationCadenceState,
    request: FramePublicationRequest<'_>,
) -> PublishFrameStats {
    let FramePublicationRequest {
        recycled_frame,
        audio,
        mut surfaces,
        scene_id,
        display_zone_frames,
        zone_canvases,
        active_display_zone_ids,
        frame_number,
        elapsed_ms,
        reuse_existing_frame,
        refresh_existing_frame_metadata,
        timing,
    } = request;
    let timestamp_ms = u64_to_u32(elapsed_ms);
    let publish_start = Instant::now();
    let event_subscribers = state.event_bus.subscriber_count();
    let spectrum_receivers = state.event_bus.spectrum_receiver_count();
    let audio_was_published = publication_cadence.audio_publication_observed();
    let publish_audio_level = audio_was_published
        && publication_cadence.should_publish_audio_level(elapsed_ms, event_subscribers > 0);
    let audio_signal = (audio_was_published && (spectrum_receivers > 0 || publish_audio_level))
        .then(|| AudioSignalSnapshot::from_audio(audio));
    let mut publication_full_frame_copy = FullFrameCopyMetrics::default();
    let frame_data_start = Instant::now();
    update_published_frame(
        state.event_bus.frame_lane(),
        recycled_frame,
        frame_number,
        timestamp_ms,
        reuse_existing_frame,
        refresh_existing_frame_metadata,
    );
    if spectrum_receivers > 0 && audio_was_published {
        let audio_signal = audio_signal.as_ref().expect("audio signal should exist");
        state
            .event_bus
            .spectrum_lane()
            .send_modify(|published_spectrum| {
                update_spectrum_from_audio(published_spectrum, audio, audio_signal, timestamp_ms);
            });
    }
    maybe_publish_audio_level_event(
        state,
        audio,
        audio_signal.as_ref(),
        elapsed_ms,
        publication_cadence,
        publish_audio_level,
    );
    let frame_data_us = micros_u32(frame_data_start.elapsed());
    let zone_canvas_start = Instant::now();
    // Scenes carry at most a handful of display zones, so a linear scan over
    // the collected Vec beats building a fresh HashMap every frame.
    let zone_canvas_senders = state
        .event_bus
        .retain_zone_canvases_and_collect_senders(active_display_zone_ids);
    for (zone_id, zone_canvas) in display_zone_frames {
        state
            .event_bus
            .upsert_display_zone_target(*zone_id, zone_canvas.display_target.clone());
        let Some(sender) = zone_canvas_senders
            .iter()
            .find_map(|(id, sender)| (id == zone_id).then_some(sender))
        else {
            continue;
        };
        let frame = zone_canvas
            .frame
            .with_frame_metadata(frame_number, timestamp_ms);
        let publish_zone_canvas = {
            let current = sender.borrow();
            should_publish_display_zone_frame(&current, &frame)
        };
        if publish_zone_canvas {
            sender.send_replace(frame);
        }
    }
    let zone_canvas_us = micros_u32(zone_canvas_start.elapsed());
    let preview_start = Instant::now();
    state
        .preview_runtime
        .note_scene_canvas_frame(frame_number, timestamp_ms);
    state
        .preview_runtime
        .note_zone_preview_frame(frame_number, timestamp_ms);
    publish_zone_previews(
        state,
        publication_cadence,
        scene_id,
        display_zone_frames,
        zone_canvases,
        frame_number,
        timestamp_ms,
        &mut publication_full_frame_copy,
    );
    let scene_canvas_receivers = state.scene_canvas_receiver_count();
    if scene_canvas_receivers > 0 {
        let tracked_scene_canvas_receivers = state.preview_runtime.scene_canvas_receiver_count();
        let publish_scene_canvas = {
            let current = state.event_bus.scene_canvas_lane().borrow();
            let changed = if let Some(surface) = surfaces.authoritative_scene_surface() {
                should_publish_surface_frame(&current, surface)
            } else if surfaces.active_effect_surface_pending() {
                false
            } else {
                should_publish_canvas_frame(&current, &CanvasFrame::empty())
            };
            changed
                && publication_cadence.scene_canvas_due(
                    scene_canvas_receivers,
                    tracked_scene_canvas_receivers,
                    state.preview_runtime.scene_canvas_demand().max_fps,
                )
        };
        if publish_scene_canvas {
            let scene_frame = if let Some(surface) = surfaces.authoritative_scene_surface() {
                CanvasFrame::from_surface(
                    surface
                        .clone()
                        .with_frame_metadata(frame_number, timestamp_ms),
                )
            } else {
                CanvasFrame::empty()
            };
            publication_cadence.record_scene_canvas_publication(
                scene_canvas_receivers,
                tracked_scene_canvas_receivers,
                state.preview_runtime.scene_canvas_demand().max_fps,
            );
            state
                .event_bus
                .scene_canvas_lane()
                .send_replace(scene_frame);
        }
    }
    let screen_canvas_receivers = state.event_bus.screen_canvas_receiver_count();
    let screen_preview_surface = if screen_canvas_receivers > 0 {
        surfaces.screen_watch_surface().cloned()
    } else {
        None
    };
    state
        .preview_runtime
        .note_canvas_frame(frame_number, timestamp_ms);
    let canvas_receivers = state.preview_canvas_receiver_count();
    if canvas_receivers > 0 {
        let tracked_canvas_receivers = state.preview_runtime.tracked_canvas_receiver_count();
        let publish_canvas = {
            let current = state.event_bus.canvas_lane().borrow();
            let changed = if let Some(surface) = surfaces.canvas_preview_surface() {
                should_publish_surface_frame(&current, surface)
            } else if let Some(canvas) = surfaces.canvas.as_ref() {
                should_publish_canvas_storage(&current, canvas)
            } else if surfaces.active_effect_surface_pending() {
                false
            } else {
                should_publish_canvas_frame(&current, &CanvasFrame::empty())
            };
            changed
                && publication_cadence.canvas_preview_publishes(PreviewLaneDemand {
                    total_receivers: canvas_receivers,
                    tracked_receivers: tracked_canvas_receivers,
                    max_fps: state.preview_runtime.tracked_canvas_demand().max_fps,
                })
        };
        if publish_canvas {
            let canvas_frame = if let Some(surface) = surfaces
                .preview_surface
                .take()
                .or_else(|| surfaces.frame_surface.take())
            {
                CanvasFrame::from_surface(surface.with_frame_metadata(frame_number, timestamp_ms))
            } else if let Some(canvas) = surfaces.canvas.take() {
                let canvas_rgba_len = usize_to_u32(canvas.rgba_len());
                let (frame, copied) = CanvasFrame::from_owned_canvas_with_copy_info(
                    canvas,
                    frame_number,
                    timestamp_ms,
                );
                if copied {
                    publication_full_frame_copy.record(canvas_rgba_len, "owned_canvas_publication");
                }
                frame
            } else {
                CanvasFrame::empty()
            };
            // A preview that landed late was counted when it was composed.
            if publication_cadence.canvas_preview_due(
                canvas_receivers,
                tracked_canvas_receivers,
                state.preview_runtime.tracked_canvas_demand().max_fps,
            ) {
                publication_cadence.record_canvas_publication(
                    canvas_receivers,
                    tracked_canvas_receivers,
                    state.preview_runtime.tracked_canvas_demand().max_fps,
                );
            }
            state.event_bus.canvas_lane().send_replace(
                canvas_frame
                    .with_canvas_extent(state.canvas_dims.width(), state.canvas_dims.height()),
            );
        }
    }
    state
        .preview_runtime
        .note_screen_canvas_frame(frame_number, timestamp_ms);
    if screen_canvas_receivers > 0 {
        let (tracked_screen_canvas_receivers, demand) =
            state.preview_runtime.shared_screen_canvas_demand();
        let publish_screen = {
            let current = state.event_bus.screen_canvas_lane().borrow();
            let changed = if let Some(surface) = screen_preview_surface.as_ref() {
                should_publish_surface_frame(&current, surface)
            } else {
                should_publish_canvas_frame(&current, &CanvasFrame::empty())
            };
            changed
                && publication_cadence.screen_canvas_preview_publishes(PreviewLaneDemand {
                    total_receivers: screen_canvas_receivers,
                    tracked_receivers: tracked_screen_canvas_receivers,
                    max_fps: demand.max_fps,
                })
        };
        if publish_screen {
            let screen_frame = if let Some(surface) = screen_preview_surface {
                CanvasFrame::from_surface(surface.with_frame_metadata(frame_number, timestamp_ms))
            } else {
                CanvasFrame::empty()
            };
            // A preview that landed late was counted when it was composed.
            if publication_cadence.screen_canvas_preview_due(
                screen_canvas_receivers,
                tracked_screen_canvas_receivers,
                demand.max_fps,
            ) {
                publication_cadence.record_screen_canvas_publication(
                    screen_canvas_receivers,
                    tracked_screen_canvas_receivers,
                    demand.max_fps,
                );
            }
            state
                .preview_runtime
                .publish_shared_screen(publication_cadence.screen_preview_plan, screen_frame);
        }
    }
    state
        .preview_runtime
        .note_web_viewport_canvas_frame(frame_number, timestamp_ms);
    let web_viewport_canvas_receivers = state.event_bus.web_viewport_canvas_receiver_count();
    if web_viewport_canvas_receivers > 0 {
        let tracked_receivers = state.preview_runtime.web_viewport_canvas_receiver_count();
        let publish_web_viewport = {
            let current = state.event_bus.web_viewport_canvas_lane().borrow();
            let changed = if let Some(surface) = surfaces.web_viewport_preview_surface.as_ref() {
                should_publish_surface_frame(&current, surface)
            } else {
                should_publish_canvas_frame(&current, &CanvasFrame::empty())
            };
            changed
                && publication_cadence.web_viewport_preview_due(
                    web_viewport_canvas_receivers,
                    tracked_receivers,
                    state.preview_runtime.web_viewport_canvas_demand().max_fps,
                )
        };
        if publish_web_viewport {
            let preview_frame = if let Some(surface) = surfaces.web_viewport_preview_surface {
                CanvasFrame::from_surface(surface.with_frame_metadata(frame_number, timestamp_ms))
            } else {
                CanvasFrame::empty()
            };
            publication_cadence.record_web_viewport_publication(
                web_viewport_canvas_receivers,
                tracked_receivers,
                state.preview_runtime.web_viewport_canvas_demand().max_fps,
            );
            let _ = state
                .event_bus
                .web_viewport_canvas_lane()
                .send_replace(preview_frame);
        }
    }
    let preview_us = micros_u32(preview_start.elapsed());
    let events_start = Instant::now();
    if event_subscribers > 0 {
        state.event_bus.publish(HypercolorEvent::FrameRendered {
            frame_number,
            timing,
        });
    }
    let events_us = micros_u32(events_start.elapsed());
    PublishFrameStats {
        elapsed_us: micros_u32(publish_start.elapsed()),
        publication_full_frame_copy,
        frame_data_us,
        zone_canvas_us,
        preview_us,
        events_us,
    }
}

fn publish_zone_previews(
    state: &RenderThreadState,
    publication_cadence: &mut PublicationCadenceState,
    scene_id: Option<SceneId>,
    display_zone_frames: &[(ZoneId, DisplayZoneCanvasFrame)],
    zone_canvases: &[(ZoneId, ProducerFrame)],
    frame_number: u32,
    timestamp_ms: u32,
    publication_full_frame_copy: &mut FullFrameCopyMetrics,
) {
    let zone_preview_receivers = state.event_bus.zone_preview_receiver_count();
    let Some(scene_id) = scene_id else {
        clear_zone_previews(state, publication_cadence);
        return;
    };
    if zone_preview_receivers == 0 {
        clear_zone_previews(state, publication_cadence);
        return;
    }
    if !publication_cadence.zone_preview_due(
        zone_preview_receivers,
        state.preview_runtime.zone_preview_receiver_count(),
        state.preview_runtime.zone_preview_demand().max_fps,
    ) {
        return;
    }

    let zone_previews = collect_zone_previews(
        scene_id,
        &super::zone_previews::zone_preview_selection(state),
        display_zone_frames,
        zone_canvases,
        frame_number,
        timestamp_ms,
        publication_full_frame_copy,
    );
    if zone_previews.is_empty() {
        clear_zone_previews(state, publication_cadence);
        return;
    }

    let should_publish = {
        let current = state.event_bus.zone_preview_lane().borrow();
        should_publish_zone_preview_frames(&current, &zone_previews)
    };
    if !should_publish {
        return;
    }

    publication_cadence.record_zone_preview_publication(
        zone_preview_receivers,
        state.preview_runtime.zone_preview_receiver_count(),
        state.preview_runtime.zone_preview_demand().max_fps,
    );
    let published = u64::try_from(zone_previews.len()).unwrap_or(u64::MAX);
    state
        .event_bus
        .zone_preview_lane()
        .send_replace_weighted(zone_previews.into(), published);
}

fn clear_zone_previews(
    state: &RenderThreadState,
    publication_cadence: &mut PublicationCadenceState,
) {
    if state.event_bus.zone_preview_lane().borrow().is_empty() {
        return;
    }
    publication_cadence.record_zone_preview_publication(0, 0, 1);
    state
        .event_bus
        .zone_preview_lane()
        .send_replace_weighted(Arc::from([]), 0);
}

/// The previews of every selected zone. Unselected zones are skipped
/// before any frame is copied, so a CPU zone nobody previews costs nothing.
fn collect_zone_previews(
    scene_id: SceneId,
    selection: &ZonePreviewSelection,
    display_zone_frames: &[(ZoneId, DisplayZoneCanvasFrame)],
    zone_canvases: &[(ZoneId, ProducerFrame)],
    frame_number: u32,
    timestamp_ms: u32,
    publication_full_frame_copy: &mut FullFrameCopyMetrics,
) -> Vec<ZonePreviewFrame> {
    let display_zone_ids = display_zone_frames
        .iter()
        .map(|(zone_id, _)| *zone_id)
        .collect::<HashSet<_>>();
    let mut previews = Vec::new();
    for (zone_id, frame) in zone_canvases {
        if display_zone_ids.contains(zone_id) || !selection.includes(zone_id) {
            continue;
        }
        if let Some(frame) = zone_preview_frame_from_producer(
            frame,
            frame_number,
            timestamp_ms,
            publication_full_frame_copy,
        ) {
            previews.push(ZonePreviewFrame {
                scene_id,
                zone_id: *zone_id,
                frame,
            });
        }
    }
    for (zone_id, zone_canvas) in display_zone_frames {
        if !selection.includes(zone_id) {
            continue;
        }
        if let Some(frame) =
            zone_preview_frame_from_display(&zone_canvas.frame, frame_number, timestamp_ms)
        {
            previews.push(ZonePreviewFrame {
                scene_id,
                zone_id: *zone_id,
                frame,
            });
        }
    }
    previews
}

fn zone_preview_frame_from_producer(
    frame: &ProducerFrame,
    frame_number: u32,
    timestamp_ms: u32,
    publication_full_frame_copy: &mut FullFrameCopyMetrics,
) -> Option<CanvasFrame> {
    match frame {
        ProducerFrame::Canvas(canvas) => {
            publication_full_frame_copy.record(
                usize_to_u32(canvas.rgba_len()),
                "zone_preview_canvas_snapshot",
            );
            Some(CanvasFrame::from_canvas(canvas, frame_number, timestamp_ms))
        }
        ProducerFrame::Surface(surface) => Some(CanvasFrame::from_surface(
            surface
                .clone()
                .with_frame_metadata(frame_number, timestamp_ms),
        )),
        ProducerFrame::ScreenPublication(_) => {
            let (canvas, _) = frame.clone().into_cpu_render_frame()?;
            publication_full_frame_copy.record(
                usize_to_u32(canvas.rgba_len()),
                "zone_preview_screen_publication_snapshot",
            );
            Some(CanvasFrame::from_owned_canvas(
                canvas,
                frame_number,
                timestamp_ms,
            ))
        }
        #[cfg(feature = "servo-gpu-import")]
        ProducerFrame::Gpu(_) => {
            frame.record_cpu_materialization_blocked();
            None
        }
        #[cfg(feature = "wgpu")]
        ProducerFrame::GpuTexture(_) => {
            frame.record_cpu_materialization_blocked();
            None
        }
    }
}

fn zone_preview_frame_from_display(
    frame: &DisplayZoneFrame,
    frame_number: u32,
    timestamp_ms: u32,
) -> Option<CanvasFrame> {
    match frame {
        DisplayZoneFrame::Canvas(frame) => Some(CanvasFrame::from_surface(
            frame
                .surface()
                .clone()
                .with_frame_metadata(frame_number, timestamp_ms),
        )),
        // A finalized panel frame, a canvas still to be cropped and a
        // screen with nothing to show are not pictures of the zone.
        DisplayZoneFrame::Yuv420(_) | DisplayZoneFrame::Backdrop(_) | DisplayZoneFrame::Dark(_) => {
            None
        }
    }
}

fn should_publish_zone_preview_frames(
    current: &[ZonePreviewFrame],
    next: &[ZonePreviewFrame],
) -> bool {
    if current.len() != next.len() {
        return true;
    }

    current.iter().zip(next).any(|(current, next)| {
        current.scene_id != next.scene_id
            || current.zone_id != next.zone_id
            || canvas_frame_publication_identity(&current.frame)
                != canvas_frame_publication_identity(&next.frame)
    })
}

fn update_published_frame(
    frame_sender: &WatchLane<FrameData>,
    recycled_frame: &mut FrameData,
    frame_number: u32,
    timestamp_ms: u32,
    reuse_existing_frame: bool,
    refresh_existing_frame_metadata: bool,
) {
    if !reuse_existing_frame {
        frame_sender.send_modify(|published_frame| {
            std::mem::swap(published_frame, recycled_frame);
            published_frame.frame_number = frame_number;
            published_frame.timestamp_ms = timestamp_ms;
        });
        return;
    }

    if refresh_existing_frame_metadata {
        frame_sender.send_modify(|published_frame| {
            published_frame.frame_number = frame_number;
            published_frame.timestamp_ms = timestamp_ms;
        });
    }
}

fn should_publish_canvas_frame(current: &CanvasFrame, next: &CanvasFrame) -> bool {
    canvas_frame_publication_identity(current) != canvas_frame_publication_identity(next)
}

fn should_publish_surface_frame(current: &CanvasFrame, next: &PublishedSurface) -> bool {
    canvas_frame_publication_identity(current) != published_surface_publication_identity(next)
}

fn should_publish_display_zone_frame(
    current: &hypercolor_core::bus::DisplayZoneFrame,
    next: &hypercolor_core::bus::DisplayZoneFrame,
) -> bool {
    use hypercolor_core::bus::DisplayZoneFrame;

    match (current, next) {
        (DisplayZoneFrame::Canvas(current), DisplayZoneFrame::Canvas(next))
        | (DisplayZoneFrame::Dark(current), DisplayZoneFrame::Dark(next)) => {
            should_publish_canvas_frame(current, next)
        }
        (DisplayZoneFrame::Yuv420(current), DisplayZoneFrame::Yuv420(next)) => {
            current.storage_identity() != next.storage_identity()
                || current.width != next.width
                || current.height != next.height
        }
        (DisplayZoneFrame::Backdrop(current), DisplayZoneFrame::Backdrop(next)) => {
            current.viewport != next.viewport
                || should_publish_canvas_frame(&current.frame, &next.frame)
        }
        _ => true,
    }
}

fn should_publish_canvas_storage(current: &CanvasFrame, next: &Canvas) -> bool {
    canvas_frame_publication_identity(current) != canvas_storage_publication_identity(next)
}

fn authoritative_scene_surface<'a>(
    frame_surface: Option<&'a PublishedSurface>,
    preview_surface: Option<&'a PublishedSurface>,
) -> Option<&'a PublishedSurface> {
    // The GPU compositor can satisfy authoritative scene-canvas consumers
    // from the composed preview surface without forcing a CPU sampling readback.
    frame_surface.or(preview_surface)
}

fn canvas_frame_publication_identity(frame: &CanvasFrame) -> CanvasPublicationIdentity {
    surface_publication_identity(
        frame.surface().generation(),
        frame.surface().storage_identity(),
        frame.width,
        frame.height,
    )
}

fn published_surface_publication_identity(surface: &PublishedSurface) -> CanvasPublicationIdentity {
    surface_publication_identity(
        surface.generation(),
        surface.storage_identity(),
        surface.width(),
        surface.height(),
    )
}

fn canvas_storage_publication_identity(canvas: &Canvas) -> CanvasPublicationIdentity {
    storage_publication_identity(canvas.storage_identity(), canvas.width(), canvas.height())
}

fn surface_publication_identity(
    generation: u64,
    storage: PublishedSurfaceStorageIdentity,
    width: u32,
    height: u32,
) -> CanvasPublicationIdentity {
    if width == 0 || height == 0 {
        return CanvasPublicationIdentity::Empty;
    }

    if generation == 0 {
        return storage_publication_identity(storage, width, height);
    }

    CanvasPublicationIdentity::SlotBacked {
        generation,
        storage,
        extent: CanvasExtent { width, height },
    }
}

fn storage_publication_identity(
    storage: PublishedSurfaceStorageIdentity,
    width: u32,
    height: u32,
) -> CanvasPublicationIdentity {
    if width == 0 || height == 0 {
        return CanvasPublicationIdentity::Empty;
    }

    CanvasPublicationIdentity::StorageBacked {
        storage,
        extent: CanvasExtent { width, height },
    }
}

fn maybe_publish_audio_level_event(
    state: &RenderThreadState,
    audio: &AudioData,
    signal: Option<&AudioSignalSnapshot>,
    elapsed_ms: u64,
    publication_cadence: &mut PublicationCadenceState,
    should_publish: bool,
) {
    if !should_publish {
        return;
    }

    publication_cadence.record_audio_level_update(elapsed_ms);
    let signal = signal
        .copied()
        .unwrap_or_else(|| AudioSignalSnapshot::from_audio(audio));
    state.event_bus.publish(HypercolorEvent::AudioLevelUpdate {
        level: signal.level,
        bass: signal.bass,
        mid: signal.mid,
        treble: signal.treble,
        beat: signal.beat,
    });
}

fn update_spectrum_from_audio(
    spectrum: &mut SpectrumData,
    audio: &AudioData,
    signal: &AudioSignalSnapshot,
    timestamp_ms: u32,
) {
    spectrum.timestamp_ms = timestamp_ms;
    spectrum.level = signal.level;
    spectrum.bass = signal.bass;
    spectrum.mid = signal.mid;
    spectrum.treble = signal.treble;
    spectrum.beat = signal.beat;
    spectrum.beat_confidence = audio.beat_confidence;
    spectrum.bpm = (audio.bpm > 0.0).then_some(audio.bpm);
    spectrum.bins.clone_from(&audio.spectrum);
}

impl AudioSignalSnapshot {
    fn from_audio(audio: &AudioData) -> Self {
        Self {
            level: audio.rms_level,
            bass: audio.bass(),
            mid: audio.mid(),
            treble: audio.treble(),
            beat: audio.beat_detected,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hypercolor_core::asset::AssetLibrary;
    use hypercolor_core::bus::{
        CanvasFrame, DisplayZoneFrame, HypercolorBus, PreviewKind, WatchLane,
    };
    use hypercolor_core::device::{BackendManager, DeviceRegistry};
    use hypercolor_core::effect::EffectRegistry;
    use hypercolor_core::engine::{FpsTier, RenderLoop};
    use hypercolor_core::input::InputManager;
    use hypercolor_core::scene::SceneManager;
    use hypercolor_core::spatial::SpatialEngine;
    use hypercolor_types::audio::AudioData;
    use hypercolor_types::canvas::PublishedSurfaceStorageIdentity;
    use hypercolor_types::canvas::{Canvas, PublishedSurface};
    use hypercolor_types::config::RenderAccelerationMode;
    use hypercolor_types::event::{FrameData, FrameTiming, ZoneColors};
    use hypercolor_types::scene::{SceneId, ZoneId};
    use hypercolor_types::spatial::{EdgeBehavior, SamplingMode, SpatialLayout};
    use tokio::sync::{Mutex, RwLock, watch};

    use super::super::pipeline_runtime::PublicationCadenceState;
    use super::{
        FramePublicationRequest, FramePublicationSurfaces, authoritative_scene_surface,
        canvas_frame_publication_identity, canvas_storage_publication_identity,
        publish_frame_updates, published_surface_publication_identity, update_published_frame,
        zone_preview_frame_from_display,
    };
    use crate::domain::scene::SceneService;
    use crate::output_power::OutputPowerState;
    use crate::performance::PerformanceTracker;
    use crate::preview_runtime::{PreviewPixelFormat, PreviewRuntime, PreviewStreamDemand};
    use crate::render_thread::producer_queue::ProducerFrame;
    use crate::render_thread::{CanvasDims, RenderThreadState};
    use crate::scene_transactions::SceneTransactionQueue;

    #[test]
    fn a_dark_screen_is_not_a_preview_of_its_zone() {
        let black = CanvasFrame::from_owned_canvas(Canvas::new(2, 2), 1, 1);
        assert!(
            zone_preview_frame_from_display(&DisplayZoneFrame::Canvas(black.clone()), 2, 2)
                .is_some()
        );
        assert!(zone_preview_frame_from_display(&DisplayZoneFrame::Dark(black), 2, 2).is_none());
    }

    fn sample_frame(
        zone_id: &str,
        color: [u8; 3],
        frame_number: u32,
        timestamp_ms: u32,
    ) -> FrameData {
        FrameData::new(
            vec![ZoneColors {
                zone_id: zone_id.to_owned(),
                colors: vec![color],
            }],
            frame_number,
            timestamp_ms,
        )
    }

    fn empty_layout() -> SpatialLayout {
        SpatialLayout {
            id: "test".into(),
            name: "Test Layout".into(),
            description: None,
            canvas_width: 4,
            canvas_height: 4,
            zones: Vec::new(),
            default_sampling_mode: SamplingMode::Bilinear,
            default_edge_behavior: EdgeBehavior::Clamp,
            version: 1,
        }
    }

    fn zero_timing() -> FrameTiming {
        FrameTiming {
            producer_us: 0,
            composition_us: 0,
            render_us: 0,
            sample_us: 0,
            push_us: 0,
            total_us: 0,
            budget_us: 0,
        }
    }

    fn minimal_render_thread_state() -> RenderThreadState {
        let event_bus = Arc::new(HypercolorBus::new());
        let scene_manager = SceneService::in_memory(SceneManager::new(), Arc::clone(&event_bus));
        let scene_plan = scene_manager.plan_reader();
        let (_, power_state) = watch::channel(OutputPowerState::default());
        let asset_tempdir = tempfile::tempdir().expect("test asset tempdir should be created");
        let asset_dir = asset_tempdir.path().join("assets");

        RenderThreadState {
            effect_registry: Arc::new(RwLock::new(EffectRegistry::new(Vec::new()))),
            asset_library: Arc::new(RwLock::new(
                AssetLibrary::open(asset_dir).expect("test asset library should open"),
            )),
            spatial_engine: crate::domain::spatial::SpatialService::new(SpatialEngine::new(
                empty_layout(),
            )),
            backend_manager: Arc::new(Mutex::new(BackendManager::new())),
            device_registry: DeviceRegistry::new(),
            performance: Arc::new(RwLock::new(PerformanceTracker::default())),
            discovery_runtime: None,
            event_bus: Arc::clone(&event_bus),
            preview_runtime: Arc::new(PreviewRuntime::new(event_bus)),
            zone_layout_previews: Arc::new(
                crate::zone_layout_preview::ZoneLayoutPreviewStore::default(),
            ),
            render_loop: Arc::new(RwLock::new(RenderLoop::new(60))),
            scene_manager,
            scene_plan,
            input_manager: InputManager::new(),
            interaction_routing: crate::interaction_routing::InteractionRoutingControl::default(),
            power_state,
            scene_transactions: SceneTransactionQueue::default(),
            screen_capture_configured: false,
            canvas_dims: CanvasDims::new(4, 4),
            render_acceleration_mode: RenderAccelerationMode::Cpu,
            #[cfg(feature = "wgpu")]
            render_gpu_device: None,
            configured_max_fps_tier: FpsTier::Full.into(),
            face_fps_cap: 30,
        }
    }

    #[test]
    fn audio_events_wait_for_a_real_source_publication() {
        let state = minimal_render_thread_state();
        let mut events = state.event_bus.subscribe_all();
        let mut recycled_frame = FrameData::empty();
        let mut cadence = PublicationCadenceState::default();

        publish_frame_updates(
            &state,
            &mut cadence,
            FramePublicationRequest {
                recycled_frame: &mut recycled_frame,
                audio: &AudioData::silence(),
                surfaces: FramePublicationSurfaces {
                    canvas: None,
                    frame_surface: None,
                    preview_surface: None,
                    screen_preview_surface: None,
                    web_viewport_preview_surface: None,
                    effect_running: true,
                    screen_capture_active: false,
                },
                scene_id: None,
                display_zone_frames: &[],
                zone_canvases: &[],
                active_display_zone_ids: &[],
                frame_number: 1,
                elapsed_ms: 100,
                reuse_existing_frame: false,
                refresh_existing_frame_metadata: false,
                timing: zero_timing(),
            },
        );
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(
                event.event,
                hypercolor_types::event::HypercolorEvent::AudioLevelUpdate { .. }
            ));
        }

        cadence.observe_audio_publication(true);
        publish_frame_updates(
            &state,
            &mut cadence,
            FramePublicationRequest {
                recycled_frame: &mut recycled_frame,
                audio: &AudioData::silence(),
                surfaces: FramePublicationSurfaces {
                    canvas: None,
                    frame_surface: None,
                    preview_surface: None,
                    screen_preview_surface: None,
                    web_viewport_preview_surface: None,
                    effect_running: true,
                    screen_capture_active: false,
                },
                scene_id: None,
                display_zone_frames: &[],
                zone_canvases: &[],
                active_display_zone_ids: &[],
                frame_number: 2,
                elapsed_ms: 200,
                reuse_existing_frame: false,
                refresh_existing_frame_metadata: false,
                timing: zero_timing(),
            },
        );
        let mut observed_audio = false;
        while let Ok(event) = events.try_recv() {
            if let hypercolor_types::event::HypercolorEvent::AudioLevelUpdate { level, .. } =
                event.event
            {
                assert!(level.abs() <= f32::EPSILON);
                observed_audio = true;
            }
        }
        assert!(
            observed_audio,
            "a real silent audio publication may emit zero levels"
        );
    }

    #[test]
    fn reused_frame_metadata_refresh_notifies_without_replacing_zones() {
        let sender = WatchLane::new(sample_frame("zone", [1, 2, 3], 1, 10));
        let mut receiver = sender.subscribe();
        let mut recycled_frame = sample_frame("new-zone", [9, 9, 9], 99, 99);

        update_published_frame(&sender, &mut recycled_frame, 2, 20, true, true);

        assert!(
            receiver
                .has_changed()
                .expect("receiver should remain connected")
        );
        let frame = receiver.borrow_and_update().clone();
        assert_eq!(frame.frame_number, 2);
        assert_eq!(frame.timestamp_ms, 20);
        assert_eq!(frame.zones[0].zone_id, "zone");
        assert_eq!(frame.zones[0].colors, vec![[1, 2, 3]]);
        assert_eq!(recycled_frame.frame_number, 99);
        assert_eq!(recycled_frame.zones[0].zone_id, "new-zone");
    }

    #[test]
    fn reused_frame_without_metadata_refresh_stays_quiet() {
        let sender = WatchLane::new(sample_frame("zone", [1, 2, 3], 1, 10));
        let receiver = sender.subscribe();
        let mut recycled_frame = sample_frame("new-zone", [9, 9, 9], 99, 99);

        update_published_frame(&sender, &mut recycled_frame, 2, 20, true, false);

        assert!(
            !receiver
                .has_changed()
                .expect("receiver should remain connected")
        );
        let frame = receiver.borrow().clone();
        assert_eq!(frame.frame_number, 1);
        assert_eq!(frame.timestamp_ms, 10);
        assert_eq!(frame.zones[0].zone_id, "zone");
    }

    #[test]
    fn authoritative_scene_surface_prefers_frame_surface() {
        let frame_surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 1, 16);
        let frame_surface_option = Some(frame_surface.clone());

        let selected = authoritative_scene_surface(frame_surface_option.as_ref(), None)
            .expect("frame surface should be authoritative");

        assert_eq!(
            selected.storage_identity(),
            frame_surface.storage_identity()
        );
    }

    #[test]
    fn authoritative_scene_surface_falls_back_to_preview_surface() {
        let preview_surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 2, 32);

        let selected = authoritative_scene_surface(None, Some(&preview_surface))
            .expect("preview surface should back authoritative consumers");

        assert_eq!(
            selected.storage_identity(),
            preview_surface.storage_identity()
        );
    }

    #[test]
    fn authoritative_scene_surface_requires_any_surface() {
        let selected = authoritative_scene_surface(None, None);

        assert!(selected.is_none());
    }

    #[test]
    fn canvas_frame_publication_key_is_empty_for_empty_frame() {
        assert_eq!(
            canvas_frame_publication_identity(&CanvasFrame::empty()),
            super::CanvasPublicationIdentity::Empty
        );
    }

    #[test]
    fn published_surface_publication_identity_matches_canvas_frame_surface_identity() {
        let surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 7, 42);
        let frame = CanvasFrame::from_surface(surface.clone());

        assert_eq!(
            canvas_frame_publication_identity(&frame),
            published_surface_publication_identity(&surface)
        );
    }

    #[test]
    fn owned_canvas_publication_identity_matches_owned_canvas_frame_surface_identity() {
        let canvas = Canvas::new(4, 4);
        let expected_identity = canvas_storage_publication_identity(&canvas);
        let frame = CanvasFrame::from_owned_canvas(canvas, 7, 42);

        assert_eq!(canvas_frame_publication_identity(&frame), expected_identity);
    }

    #[test]
    fn publish_frame_updates_streams_zone_preview_frames() {
        let state = minimal_render_thread_state();
        let mut zone_rx = state.preview_runtime.zone_preview_receiver();
        let scene_id = SceneId::new();
        let zone_id = ZoneId::new();
        let zone_canvas = Canvas::from_rgba(&[10, 20, 30, 255], 1, 1);
        let zone_canvases = vec![(zone_id, ProducerFrame::Canvas(zone_canvas))];
        let mut recycled_frame = FrameData::empty();
        let mut cadence = PublicationCadenceState::default();

        let stats = publish_frame_updates(
            &state,
            &mut cadence,
            FramePublicationRequest {
                recycled_frame: &mut recycled_frame,
                audio: &AudioData::silence(),
                surfaces: FramePublicationSurfaces {
                    canvas: None,
                    frame_surface: None,
                    preview_surface: None,
                    screen_preview_surface: None,
                    web_viewport_preview_surface: None,
                    effect_running: true,
                    screen_capture_active: false,
                },
                scene_id: Some(scene_id),
                display_zone_frames: &[],
                zone_canvases: &zone_canvases,
                active_display_zone_ids: &[],
                frame_number: 7,
                elapsed_ms: 42,
                reuse_existing_frame: false,
                refresh_existing_frame_metadata: false,
                timing: zero_timing(),
            },
        );

        let previews = zone_rx.borrow_and_update().clone();
        assert_eq!(previews.len(), 1);
        assert_eq!(previews[0].scene_id, scene_id);
        assert_eq!(previews[0].zone_id, zone_id);
        assert_eq!(previews[0].frame.frame_number, 7);
        assert_eq!(previews[0].frame.timestamp_ms, 42);
        assert_eq!(previews[0].frame.rgba_bytes(), &[10, 20, 30, 255]);
        assert_eq!(stats.publication_full_frame_copy.count, 1);
        assert_eq!(stats.publication_full_frame_copy.bytes, 4);
        assert_eq!(
            stats.publication_full_frame_copy.reason,
            Some("zone_preview_canvas_snapshot")
        );
    }

    #[test]
    fn surface_backed_preview_publication_reports_zero_full_frame_copies() {
        let state = minimal_render_thread_state();
        let mut canvas_rx = state.event_bus.canvas_receiver();
        let surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 7, 42);
        let expected_identity = surface.storage_identity();
        let mut recycled_frame = FrameData::empty();
        let mut cadence = PublicationCadenceState::default();

        let stats = publish_frame_updates(
            &state,
            &mut cadence,
            FramePublicationRequest {
                recycled_frame: &mut recycled_frame,
                audio: &AudioData::silence(),
                surfaces: FramePublicationSurfaces {
                    canvas: None,
                    frame_surface: Some(surface),
                    preview_surface: None,
                    screen_preview_surface: None,
                    web_viewport_preview_surface: None,
                    effect_running: true,
                    screen_capture_active: false,
                },
                scene_id: None,
                display_zone_frames: &[],
                zone_canvases: &[],
                active_display_zone_ids: &[],
                frame_number: 7,
                elapsed_ms: 42,
                reuse_existing_frame: false,
                refresh_existing_frame_metadata: false,
                timing: zero_timing(),
            },
        );

        assert_eq!(stats.publication_full_frame_copy.count, 0);
        assert_eq!(stats.publication_full_frame_copy.bytes, 0);
        assert!(
            canvas_rx
                .has_changed()
                .expect("canvas receiver should stay connected")
        );
        let published = canvas_rx.borrow_and_update().clone();
        assert_eq!(published.surface().storage_identity(), expected_identity);
    }

    #[test]
    fn pending_active_effect_surface_keeps_previous_canvas_preview() {
        let state = minimal_render_thread_state();
        let mut canvas_rx = state.event_bus.canvas_receiver();
        let surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 7, 42);
        let expected_identity = surface.storage_identity();
        let mut recycled_frame = FrameData::empty();
        let mut cadence = PublicationCadenceState::default();

        publish_frame_updates(
            &state,
            &mut cadence,
            FramePublicationRequest {
                recycled_frame: &mut recycled_frame,
                audio: &AudioData::silence(),
                surfaces: FramePublicationSurfaces {
                    canvas: None,
                    frame_surface: Some(surface),
                    preview_surface: None,
                    screen_preview_surface: None,
                    web_viewport_preview_surface: None,
                    effect_running: true,
                    screen_capture_active: false,
                },
                scene_id: None,
                display_zone_frames: &[],
                zone_canvases: &[],
                active_display_zone_ids: &[],
                frame_number: 7,
                elapsed_ms: 42,
                reuse_existing_frame: false,
                refresh_existing_frame_metadata: false,
                timing: zero_timing(),
            },
        );
        let _ = canvas_rx.borrow_and_update().clone();

        publish_frame_updates(
            &state,
            &mut cadence,
            FramePublicationRequest {
                recycled_frame: &mut recycled_frame,
                audio: &AudioData::silence(),
                surfaces: FramePublicationSurfaces {
                    canvas: None,
                    frame_surface: None,
                    preview_surface: None,
                    screen_preview_surface: None,
                    web_viewport_preview_surface: None,
                    effect_running: true,
                    screen_capture_active: false,
                },
                scene_id: None,
                display_zone_frames: &[],
                zone_canvases: &[],
                active_display_zone_ids: &[],
                frame_number: 8,
                elapsed_ms: 50,
                reuse_existing_frame: false,
                refresh_existing_frame_metadata: false,
                timing: zero_timing(),
            },
        );

        assert!(
            !canvas_rx
                .has_changed()
                .expect("canvas receiver should stay connected")
        );
        assert_eq!(
            canvas_rx.borrow().surface().storage_identity(),
            expected_identity
        );
    }

    #[test]
    fn pending_active_effect_surface_keeps_previous_scene_canvas() {
        let state = minimal_render_thread_state();
        let mut scene_rx = state.event_bus.scene_canvas_receiver();
        let surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 7, 42);
        let expected_identity = surface.storage_identity();
        let mut recycled_frame = FrameData::empty();
        let mut cadence = PublicationCadenceState::default();

        publish_frame_updates(
            &state,
            &mut cadence,
            FramePublicationRequest {
                recycled_frame: &mut recycled_frame,
                audio: &AudioData::silence(),
                surfaces: FramePublicationSurfaces {
                    canvas: None,
                    frame_surface: Some(surface),
                    preview_surface: None,
                    screen_preview_surface: None,
                    web_viewport_preview_surface: None,
                    effect_running: true,
                    screen_capture_active: false,
                },
                scene_id: None,
                display_zone_frames: &[],
                zone_canvases: &[],
                active_display_zone_ids: &[],
                frame_number: 7,
                elapsed_ms: 42,
                reuse_existing_frame: false,
                refresh_existing_frame_metadata: false,
                timing: zero_timing(),
            },
        );
        let _ = scene_rx.borrow_and_update().clone();

        publish_frame_updates(
            &state,
            &mut cadence,
            FramePublicationRequest {
                recycled_frame: &mut recycled_frame,
                audio: &AudioData::silence(),
                surfaces: FramePublicationSurfaces {
                    canvas: None,
                    frame_surface: None,
                    preview_surface: None,
                    screen_preview_surface: None,
                    web_viewport_preview_surface: None,
                    effect_running: true,
                    screen_capture_active: false,
                },
                scene_id: None,
                display_zone_frames: &[],
                zone_canvases: &[],
                active_display_zone_ids: &[],
                frame_number: 8,
                elapsed_ms: 50,
                reuse_existing_frame: false,
                refresh_existing_frame_metadata: false,
                timing: zero_timing(),
            },
        );

        assert!(
            !scene_rx
                .has_changed()
                .expect("scene canvas receiver should stay connected")
        );
        assert_eq!(
            scene_rx.borrow().surface().storage_identity(),
            expected_identity
        );
    }

    #[test]
    fn scene_canvas_publication_respects_tracked_fps() {
        let state = minimal_render_thread_state();
        let mut scene_rx = state.preview_runtime.scene_canvas_receiver();
        scene_rx.update_demand(PreviewStreamDemand {
            fps: 1,
            format: PreviewPixelFormat::Rgb,
            width: 4,
            height: 4,
        });
        let first_surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 7, 0);
        let first_identity = first_surface.storage_identity();
        let mut recycled_frame = FrameData::empty();
        let mut cadence = PublicationCadenceState::default();

        cadence.begin_render_frame(0);
        publish_frame_updates(
            &state,
            &mut cadence,
            FramePublicationRequest {
                recycled_frame: &mut recycled_frame,
                audio: &AudioData::silence(),
                surfaces: FramePublicationSurfaces {
                    canvas: None,
                    frame_surface: Some(first_surface),
                    preview_surface: None,
                    screen_preview_surface: None,
                    web_viewport_preview_surface: None,
                    effect_running: true,
                    screen_capture_active: false,
                },
                scene_id: None,
                display_zone_frames: &[],
                zone_canvases: &[],
                active_display_zone_ids: &[],
                frame_number: 7,
                elapsed_ms: 0,
                reuse_existing_frame: false,
                refresh_existing_frame_metadata: false,
                timing: zero_timing(),
            },
        );

        assert!(
            scene_rx
                .has_changed()
                .expect("scene canvas receiver should stay connected")
        );
        let _ = scene_rx.borrow_and_update();

        cadence.begin_render_frame(16_667);
        publish_frame_updates(
            &state,
            &mut cadence,
            FramePublicationRequest {
                recycled_frame: &mut recycled_frame,
                audio: &AudioData::silence(),
                surfaces: FramePublicationSurfaces {
                    canvas: None,
                    frame_surface: Some(PublishedSurface::from_owned_canvas(
                        Canvas::new(4, 4),
                        8,
                        100,
                    )),
                    preview_surface: None,
                    screen_preview_surface: None,
                    web_viewport_preview_surface: None,
                    effect_running: true,
                    screen_capture_active: false,
                },
                scene_id: None,
                display_zone_frames: &[],
                zone_canvases: &[],
                active_display_zone_ids: &[],
                frame_number: 8,
                elapsed_ms: 100,
                reuse_existing_frame: false,
                refresh_existing_frame_metadata: false,
                timing: zero_timing(),
            },
        );

        assert!(
            !scene_rx
                .has_changed()
                .expect("scene canvas receiver should stay connected")
        );
        assert_eq!(
            scene_rx.borrow().surface().storage_identity(),
            first_identity
        );

        let third_surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 9, 1_000);
        let third_identity = third_surface.storage_identity();
        // A second of 60 fps frames later, the 1 fps lane is due again.
        for frame in 2..=60 {
            cadence.begin_render_frame(frame * 16_667);
        }
        publish_frame_updates(
            &state,
            &mut cadence,
            FramePublicationRequest {
                recycled_frame: &mut recycled_frame,
                audio: &AudioData::silence(),
                surfaces: FramePublicationSurfaces {
                    canvas: None,
                    frame_surface: Some(third_surface),
                    preview_surface: None,
                    screen_preview_surface: None,
                    web_viewport_preview_surface: None,
                    effect_running: true,
                    screen_capture_active: false,
                },
                scene_id: None,
                display_zone_frames: &[],
                zone_canvases: &[],
                active_display_zone_ids: &[],
                frame_number: 9,
                elapsed_ms: 1_000,
                reuse_existing_frame: false,
                refresh_existing_frame_metadata: false,
                timing: zero_timing(),
            },
        );

        assert!(
            scene_rx
                .has_changed()
                .expect("scene canvas receiver should stay connected")
        );
        assert_eq!(
            scene_rx.borrow_and_update().surface().storage_identity(),
            third_identity
        );
        assert_eq!(
            state
                .preview_runtime
                .snapshot()
                .preview(PreviewKind::SceneCanvas)
                .frames_published,
            2
        );
    }

    #[test]
    fn slot_backed_publication_identity_distinguishes_generation_changes() {
        let storage = PublishedSurfaceStorageIdentity::CpuRgba { id: 7 };

        assert_ne!(
            super::surface_publication_identity(1, storage, 2, 1),
            super::surface_publication_identity(2, storage, 2, 1)
        );
    }

    #[test]
    fn screen_watch_surface_prefers_preview_for_passthrough_capture() {
        let preview_surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 1, 16);
        let frame_surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 2, 32);
        let surfaces = FramePublicationSurfaces {
            canvas: None,
            frame_surface: Some(frame_surface),
            preview_surface: Some(preview_surface.clone()),
            screen_preview_surface: None,
            web_viewport_preview_surface: None,
            effect_running: false,
            screen_capture_active: true,
        };

        let selected = surfaces
            .screen_watch_surface()
            .expect("preview surface should win");

        assert_eq!(
            selected.storage_identity(),
            preview_surface.storage_identity()
        );
    }

    #[test]
    fn screen_watch_surface_uses_frame_surface_for_passthrough_capture_without_preview() {
        let frame_surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 2, 32);
        let surfaces = FramePublicationSurfaces {
            canvas: None,
            frame_surface: Some(frame_surface.clone()),
            preview_surface: None,
            screen_preview_surface: None,
            web_viewport_preview_surface: None,
            effect_running: false,
            screen_capture_active: true,
        };

        let selected = surfaces
            .screen_watch_surface()
            .expect("frame surface should back passthrough capture");

        assert_eq!(
            selected.storage_identity(),
            frame_surface.storage_identity()
        );
    }

    #[test]
    fn screen_watch_never_publishes_a_composed_preview_as_capture() {
        let frame_surface = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 2, 32);
        let surfaces = FramePublicationSurfaces {
            canvas: None,
            frame_surface: Some(frame_surface),
            preview_surface: Some(PublishedSurface::from_owned_canvas(
                Canvas::new(4, 4),
                3,
                48,
            )),
            screen_preview_surface: None,
            web_viewport_preview_surface: None,
            effect_running: true,
            screen_capture_active: true,
        };

        assert!(surfaces.screen_watch_surface().is_none());
        let capture = PublishedSurface::from_owned_canvas(Canvas::new(4, 4), 4, 64);
        let active = FramePublicationSurfaces {
            screen_preview_surface: Some(capture.clone()),
            ..surfaces
        };
        assert_eq!(
            active
                .screen_watch_surface()
                .expect("capture has a surface")
                .storage_identity(),
            capture.storage_identity()
        );
    }
}
