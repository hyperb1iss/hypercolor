use std::num::{NonZeroU32, NonZeroU64};
use std::sync::Arc;

use hypercolor_core::bus::{CanvasFrame, ScreenZonesFrame};
use hypercolor_core::input::ScreenBranchPublication;
use hypercolor_core::input::screen::ScreenBranchObserver;
use hypercolor_core::input::screen::consumer::{
    PixelExtent, PixelRect, ScreenBranchLease, ScreenBranchPayload, SectorGrid,
};
use hypercolor_core::input::screen::planner::{
    InputPublicationDemandRevision, RegisteredScreenBranchDemand, ScreenExtentRequest,
    ScreenPublicationHub,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::RenderThreadState;
use super::input_publication::InputPublicationDemandHandle;
use super::pipeline_runtime::FrameInputs;
use crate::preview_runtime::{PreviewRuntime, ScreenPreviewFrame, ScreenPreviewWatch};

/// Matching viewers share one conversion and one latest frame. Keep the watch
/// across demand revisions even when the planner assigns a new consumer ID.
#[derive(Debug)]
pub(super) struct ScreenCanvasRoute {
    branch: RegisteredScreenBranchDemand,
    frames: watch::Sender<Option<ScreenPreviewFrame>>,
}

impl ScreenCanvasRoute {
    pub(super) fn register(
        routes: &mut Vec<Self>,
        previous: &[Self],
        branch: &RegisteredScreenBranchDemand,
    ) {
        if let Some(route) = routes
            .iter_mut()
            .find(|r| r.branch.request() == branch.request())
        {
            if branch.requested_hz() > route.branch.requested_hz() {
                route.branch = branch.clone();
            }
            return;
        }
        let frames = previous
            .iter()
            .find(|r| r.branch.request() == branch.request())
            .map_or_else(|| watch::channel(None).0, |r| r.frames.clone());
        routes.push(Self {
            branch: branch.clone(),
            frames,
        });
    }

    pub(super) fn extent(&self) -> ScreenExtentRequest {
        self.branch.request().extent()
    }

    pub(super) fn subscribe(&self) -> ScreenPreviewWatch {
        self.frames.subscribe()
    }

    fn clear(&self) {
        self.frames.send_if_modified(|frame| frame.take().is_some());
    }
}

struct ScreenCanvasObserver {
    observer: ScreenBranchObserver,
    stamp: Option<(NonZeroU64, NonZeroU64)>,
}

/// Capture and rendering have independent clocks. Sampling a 60 Hz capture
/// on 60 Hz render ticks can skip a surface whenever their phases cross.
#[derive(Default)]
struct ScreenCanvasPublisher {
    revision: InputPublicationDemandRevision,
    routes: Arc<[ScreenCanvasRoute]>,
    observers: Vec<ScreenCanvasObserver>,
}

impl Drop for ScreenCanvasPublisher {
    fn drop(&mut self) {
        // The demand registry and its watches survive pump restarts.
        for route in &*self.routes {
            route.clear();
        }
    }
}

pub(super) async fn run_screen_previews(
    hub: Arc<ScreenPublicationHub>,
    demands: InputPublicationDemandHandle,
    previews: Arc<PreviewRuntime>,
    cancel: CancellationToken,
) {
    let mut publisher = ScreenCanvasPublisher::default();
    let mut revisions = demands.subscribe_revision();
    while !cancel.is_cancelled() {
        // Arm before reading so a frame completed during conversion wakes
        // us immediately. The hub retains only the latest surface.
        let changed = hub.publication_changed();
        let (revision, routes) = demands.screen_previews();
        let subscribed = !routes.is_empty();
        publisher.publish(&hub, revision, routes, &previews);
        tokio::select! {
            () = cancel.cancelled() => break,
            result = revisions.changed() => if result.is_err() { break },
            () = changed, if subscribed => {}
        }
    }
}

impl ScreenCanvasPublisher {
    fn publish(
        &mut self,
        hub: &ScreenPublicationHub,
        revision: InputPublicationDemandRevision,
        routes: Arc<[ScreenCanvasRoute]>,
        previews: &PreviewRuntime,
    ) {
        // Keep reading the committed plan while the pump prepares a resize.
        // An unrelated registration must not clear a viewer's current frame.
        if !Arc::ptr_eq(&self.routes, &routes)
            && (routes.is_empty() || hub.demand_revision() == revision)
        {
            self.observers = routes
                .iter()
                .map(|route| {
                    let previous = self
                        .routes
                        .iter()
                        .zip(&self.observers)
                        .find(|(old, _)| old.frames.same_channel(&route.frames))
                        .map(|(_, observer)| observer);
                    ScreenCanvasObserver {
                        observer: route.branch.observer(hub),
                        stamp: previous.and_then(|o| o.stamp),
                    }
                })
                .collect();
            self.routes = routes;
            self.revision = revision;
        }
        let mut batch = None;
        for (route, active) in self.routes.iter().zip(&mut self.observers) {
            let snapshot = active.observer.snapshot();
            let Some(publication) = snapshot.lease().and_then(ScreenBranchLease::read) else {
                // A replacement may be waiting for the next revision. An
                // empty recovery plan already invalidates every old route.
                let committed = hub.committed_state();
                if committed.branch_count() == 0
                    || committed.plan().demand_revision() == self.revision
                {
                    active.stamp = None;
                    route.clear();
                }
                continue;
            };
            let stamp = (
                publication.descriptor_identity(),
                publication.branch_sequence(),
            );
            if active.stamp == Some(stamp) {
                continue;
            }
            let fresh_until = publication.freshness_deadline();
            let plan = publication.plan_generation();
            if std::time::Instant::now() > fresh_until {
                route.clear();
                continue;
            }
            let Some(canvas) = publication.surface_canvas() else {
                continue;
            };
            drop(publication);
            if hub.generation() != snapshot.plan_generation()
                || std::time::Instant::now() > fresh_until
            {
                continue;
            }
            // The worker enforces the descriptor's requested rate. Slower
            // viewers sharing that descriptor are paced by their relay.
            let (number, timestamp) = *batch.get_or_insert_with(|| previews.screen_branch_stamp());
            previews.record_screen_preview();
            route.frames.send_replace(Some(ScreenPreviewFrame {
                canvas: CanvasFrame::from_owned_canvas(canvas, number, timestamp),
                fresh_until,
                plan,
            }));
            active.stamp = Some(stamp);
        }
    }
}

/// Latest exact zones publication with the source geometry of its branch.
#[derive(Clone, Debug)]
pub(crate) struct ScreenZonesSnapshot {
    pub(crate) publication: Arc<ScreenBranchPublication>,
    pub(crate) source_extent: PixelExtent,
}

/// Publish the latest exact zones publication to the bus when anyone is
/// watching.
///
/// Redundant frames (identical zone content) are skipped so relays only wake
/// when colors actually change.
pub(crate) fn publish_screen_zones(
    state: &RenderThreadState,
    inputs: &FrameInputs,
    demands: &InputPublicationDemandHandle,
    frame_number: u32,
    timestamp_ms: u32,
) {
    if state.event_bus.screen_zones_receiver_count() == 0 {
        return;
    }

    let frame = if let Some(grid) = demands.native_zone_grid() {
        inputs
            .screen_publication
            .as_ref()
            .zip(inputs.screen_descriptor.as_ref())
            .and_then(|(publication, descriptor)| {
                let geometry = descriptor.geometry();
                let content = geometry.content_extent();
                let region = PixelRect::new(
                    geometry.content_x(),
                    geometry.content_y(),
                    content.width(),
                    content.height(),
                )
                .ok()?;
                reduced_screen_zones(
                    publication,
                    descriptor.source_extent(),
                    region,
                    grid,
                    frame_number,
                    timestamp_ms,
                )
            })
    } else {
        inputs
            .screen_zones
            .as_ref()
            .and_then(|snapshot| screen_zones_frame(snapshot, frame_number, timestamp_ms))
    }
    .unwrap_or_default();

    state
        .event_bus
        .screen_zones_lane()
        .send_if_modified(|current| {
            if current.same_content(&frame) {
                false
            } else {
                *current = frame;
                true
            }
        });
}

/// The native executor returns one tone-mapped surface shared by the effect
/// and its watchers. Sample that reduction, keeping the source dimensions
/// in the transport header.
fn reduced_screen_zones(
    publication: &ScreenBranchPublication,
    source_extent: PixelExtent,
    region: PixelRect,
    (columns, rows): (NonZeroU32, NonZeroU32),
    frame_number: u32,
    timestamp_ms: u32,
) -> Option<ScreenZonesFrame> {
    let canvas = publication.surface_canvas()?;
    let grid = SectorGrid::try_compute_region(
        canvas.as_rgba_bytes(),
        PixelExtent::new(canvas.width(), canvas.height()).ok()?,
        region,
        columns.get(),
        rows.get(),
    )?;
    Some(ScreenZonesFrame {
        frame_number,
        timestamp_ms,
        source_width: source_extent.width(),
        source_height: source_extent.height(),
        grid_cols: columns.get(),
        grid_rows: rows.get(),
        letterbox: [0; 4],
        colors: Arc::new(grid.colors().to_vec()),
    })
}

/// Project one exact zones publication onto the wire frame.
///
/// The exact pipeline already applied the branch's content-bars policy
/// before publishing, so the grid is the effective grid and the letterbox
/// field stays zero. Source geometry comes from the committed descriptor.
pub(crate) fn screen_zones_frame(
    snapshot: &ScreenZonesSnapshot,
    frame_number: u32,
    timestamp_ms: u32,
) -> Option<ScreenZonesFrame> {
    let ScreenBranchPayload::Zones(zones) = snapshot.publication.payload() else {
        return None;
    };
    let cols = zones.columns().get();
    let rows = zones.rows().get();
    let row_count = usize::try_from(rows).ok()?;
    let col_count = usize::try_from(cols).ok()?;
    let cell_count = checked_cell_count(row_count, col_count)?;
    if zones.colors().len() != cell_count {
        return None;
    }
    let mut colors = try_zone_color_buffer(cell_count)?;
    colors.extend_from_slice(zones.colors());
    let source_width = snapshot.source_extent.width();
    let source_height = snapshot.source_extent.height();

    Some(ScreenZonesFrame {
        frame_number,
        timestamp_ms,
        source_width,
        source_height,
        grid_cols: cols,
        grid_rows: rows,
        letterbox: [0; 4],
        colors: Arc::new(colors),
    })
}

fn checked_cell_count(rows: usize, cols: usize) -> Option<usize> {
    rows.checked_mul(cols)
}

fn try_zone_color_buffer(cell_count: usize) -> Option<Vec<[u8; 3]>> {
    let mut colors = Vec::new();
    colors.try_reserve_exact(cell_count).ok()?;
    Some(colors)
}

#[cfg(test)]
mod tests;
