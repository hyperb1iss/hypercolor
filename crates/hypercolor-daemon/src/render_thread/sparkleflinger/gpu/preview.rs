use hypercolor_types::canvas::{PublishedSurface, RenderSurfacePool};

use super::super::{PreviewSurfaceRequest, ScenePreviewLanes};
use super::readback::CachedReadbackKey;
use super::{
    GpuSparkleFlinger, MAX_CACHED_PREVIEW_SURFACES, PREVIEW_SCALE_PARAM_BYTES, UniformRingSlot,
};

mod preparation;
mod readback_runtime;
pub(super) use readback_runtime::PreviewStagingFailed;
mod runtime;
mod surfaces;

pub(super) use surfaces::{
    bypass_preview_surface, preview_request_matches_plan, preview_requires_scale,
};
pub(super) use surfaces::{create_preview_scale_bind_group, encode_preview_scale_params};

const MAX_CACHED_PREVIEW_READBACK_POOLS: usize = 3;
const PREVIEW_READBACK_SLOT_COUNT: usize = 2;
/// Scale bind groups kept for compositor surface sets other than the
/// current one. A multi-zone frame moves the shared compositor through one
/// surface set per zone and display-face extent, and the scene preview's
/// bind groups wait here for the scene's set to come back.
const MAX_PARKED_PREVIEW_SCALE_OUTPUTS: usize = 8;

pub(super) struct GpuPreviewSurfaceSet {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) capacity_width: u32,
    pub(super) capacity_height: u32,
    pub(super) padded_bytes_per_row: u32,
    /// Scale bind groups over the current compositor surface set's views.
    scale_output: Option<GpuPreviewScaleOutput>,
    parked_scale_outputs: Vec<ParkedPreviewScaleOutput>,
    readbacks: [wgpu::Buffer; PREVIEW_READBACK_SLOT_COUNT],
    next_readback_slot: usize,
    pub(super) readback_surfaces: RenderSurfacePool,
    cached_readback_surfaces: Vec<CachedPreviewReadbackSurfaces>,
    pub(super) cached_scale_params: Option<[u8; PREVIEW_SCALE_PARAM_BYTES]>,
    cached_scale_params_slot: Option<UniformRingSlot>,
    #[cfg(test)]
    pub(super) scale_param_write_count: usize,
    #[cfg(test)]
    pub(super) preview_bind_group_count: usize,
    #[cfg(test)]
    pub(super) last_readback_bytes: u64,
    #[cfg(test)]
    pub(super) readback_surface_pool_allocation_count: usize,
}

pub(super) struct GpuPreviewScaleBindGroups {
    pub(super) front_to_preview: wgpu::BindGroup,
    pub(super) back_to_preview: wgpu::BindGroup,
}

struct GpuPreviewScaleOutput {
    buffer: wgpu::Buffer,
    bind_groups: GpuPreviewScaleBindGroups,
}

/// A scale output bound to the views of the compositor surface set with
/// this generation, waiting for that set to become current again.
struct ParkedPreviewScaleOutput {
    surface_set_generation: u64,
    output: GpuPreviewScaleOutput,
}

pub(super) struct PreparedPreviewSurfaceChange(PreparedPreviewSurfaceChangeKind);

enum PreparedPreviewSurfaceChangeKind {
    Unchanged {
        scale_output: Option<GpuPreviewScaleOutput>,
    },
    Reconfigure {
        width: u32,
        height: u32,
        readback_surfaces: PreparedPreviewReadbackSurfaces,
        scale_output: Option<GpuPreviewScaleOutput>,
    },
    Replace(GpuPreviewSurfaceSet),
}

enum PreparedPreviewReadbackSurfaces {
    Cached(usize),
    Fresh(RenderSurfacePool),
}

#[derive(Debug, Clone)]
pub(super) struct CachedPreviewSurface {
    pub(super) key: CachedPreviewSurfaceKey,
    pub(super) surface: PublishedSurface,
}

struct CachedPreviewReadbackSurfaces {
    request: PreviewSurfaceRequest,
    surfaces: RenderSurfacePool,
}

#[derive(Debug, Clone)]
pub(super) enum PendingPreviewReadback {
    PreviewBuffer {
        request: PreviewSurfaceRequest,
        readback_key: Option<CachedReadbackKey>,
        cache_as_full_size: bool,
        slot: usize,
        lanes: ScenePreviewLanes,
    },
}

pub(super) struct PendingPreviewMap {
    pub(super) readback: PendingPreviewReadback,
    pub(super) submission_index: Option<wgpu::SubmissionIndex>,
    pub(super) used_bytes: u64,
    pub(super) receiver: std::sync::mpsc::Receiver<std::result::Result<(), wgpu::BufferAsyncError>>,
}

impl PendingPreviewReadback {
    /// The lanes that count on this readback.
    pub(super) const fn lanes(&self) -> ScenePreviewLanes {
        let Self::PreviewBuffer { lanes, .. } = self;
        *lanes
    }

    fn shows(&self, composition: &CachedReadbackKey, request: PreviewSurfaceRequest) -> bool {
        let Self::PreviewBuffer {
            request: pending_request,
            readback_key,
            ..
        } = self;
        *pending_request == request && readback_key.as_ref() == Some(composition)
    }

    #[cfg(test)]
    pub(super) fn matches_request(&self, request: PreviewSurfaceRequest) -> bool {
        matches!(
            self,
            Self::PreviewBuffer {
                request: pending_request,
                ..
            } if *pending_request == request
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CachedPreviewSurfaceKey {
    pub(super) composition: CachedReadbackKey,
    pub(super) request: PreviewSurfaceRequest,
}

impl GpuSparkleFlinger {
    pub(in crate::render_thread::sparkleflinger::gpu) fn discard_pending_preview_map(&mut self) {
        let Some(pending_preview_map) = self.pending_preview_map.take() else {
            return;
        };

        let PendingPreviewReadback::PreviewBuffer { slot, .. } = pending_preview_map.readback;
        if let Some(preview_surfaces) = self.preview_surfaces.as_ref() {
            preview_surfaces.readback(slot).unmap();
        }
    }
}
