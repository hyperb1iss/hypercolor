//! Transport-sized Studio zone previews for GPU-resident zone frames
//! (Spec 86 §5.2). The CPU compositor has no GPU frames to preview.

use hypercolor_types::canvas::PublishedSurface;
use hypercolor_types::scene::ZoneId;

use super::{SparkleFlinger, SparkleFlingerBackend};
use crate::render_thread::producer_queue::ProducerFrame;

impl SparkleFlinger {
    /// Scale selected zones in one submission. Each lane keeps its own readback.
    pub(crate) fn stage_zone_previews<'a>(
        &mut self,
        requests: impl Iterator<Item = (ZoneId, &'a ProducerFrame, u32, u32)> + Clone,
    ) {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => {
                let _ = requests;
            }
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.stage_zone_previews(requests),
        }
    }

    /// The newest finished previews in selection order, without waiting on the GPU.
    pub(crate) fn collect_zone_previews(
        &mut self,
        zones: impl Iterator<Item = ZoneId>,
    ) -> Vec<(ZoneId, PublishedSurface)> {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => {
                let _ = zones;
                Vec::new()
            }
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.collect_zone_previews(zones),
        }
    }

    /// Release the preview resources of every zone `keep` rejects.
    pub(crate) fn retain_zone_previews(&mut self, keep: impl FnMut(ZoneId) -> bool) {
        match &mut self.backend {
            SparkleFlingerBackend::Cpu(_) => {
                let _ = keep;
            }
            #[cfg(feature = "wgpu")]
            SparkleFlingerBackend::Gpu { gpu, .. } => gpu.retain_zone_previews(keep),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn zone_preview_lane_count_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.zone_preview_lane_count()),
        }
    }

    #[cfg(all(test, feature = "wgpu"))]
    pub(crate) fn zone_preview_stage_count_for_test(&self) -> Option<usize> {
        match &self.backend {
            SparkleFlingerBackend::Cpu(_) => None,
            SparkleFlingerBackend::Gpu { gpu, .. } => Some(gpu.zone_preview_stage_count()),
        }
    }
}
