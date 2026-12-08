//! Layouts a client is trying out, before it saves them.
//!
//! A zone's layout is the rig's, so a preview is of the zone and not of a
//! scene: it stays through a scene switch, until its client drops it or the
//! layout it was made for changes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::RwLock;

use hypercolor_types::scene::ZoneId;
use hypercolor_types::spatial::SpatialLayout;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneLayoutPreviewOwner(uuid::Uuid);

impl ZoneLayoutPreviewOwner {
    #[must_use]
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4())
    }
}

impl Default for ZoneLayoutPreviewOwner {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
struct OwnedLayoutPreview {
    owner: ZoneLayoutPreviewOwner,
    layout: SpatialLayout,
}

#[derive(Debug, Default)]
pub struct ZoneLayoutPreviewStore {
    layouts: RwLock<HashMap<ZoneId, OwnedLayoutPreview>>,
    generation: AtomicU64,
}

impl ZoneLayoutPreviewStore {
    #[cfg(test)]
    pub(crate) async fn block_writes_for_test(
        &self,
        entered: tokio::sync::oneshot::Sender<()>,
        release: tokio::sync::oneshot::Receiver<()>,
    ) {
        let _guard = self.layouts.write().await;
        let _ = entered.send(());
        let _ = release.await;
    }

    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub async fn set(&self, owner: ZoneLayoutPreviewOwner, zone_id: ZoneId, layout: SpatialLayout) {
        let mut layouts = self.layouts.write().await;
        self.bump_generation();
        layouts.insert(zone_id, OwnedLayoutPreview { owner, layout });
    }

    /// Drop the previews of some zones that are still this client's.
    pub async fn clear_owned_many<I>(&self, owner: ZoneLayoutPreviewOwner, zones: I) -> bool
    where
        I: IntoIterator<Item = ZoneId>,
    {
        let zones = zones.into_iter().collect::<Vec<_>>();
        self.retain(|zone_id, preview| preview.owner != owner || !zones.contains(&zone_id))
            .await
    }

    /// The zones that have a preview.
    pub(crate) async fn zones(&self) -> Vec<ZoneId> {
        self.layouts.read().await.keys().copied().collect()
    }

    /// Keep the previews of the zones `keep` answers for, as a scene commit
    /// does for the zones whose layout it leaves alone.
    pub(crate) async fn retain_zones(&self, keep: impl Fn(ZoneId) -> bool) -> bool {
        self.retain(|zone_id, _| keep(zone_id)).await
    }

    async fn retain(&self, keep: impl Fn(ZoneId, &OwnedLayoutPreview) -> bool) -> bool {
        let mut layouts = self.layouts.write().await;
        let previous_len = layouts.len();
        layouts.retain(|zone_id, preview| keep(*zone_id, preview));
        let removed = layouts.len() != previous_len;
        if removed {
            self.bump_generation();
        }
        removed
    }

    /// Every previewed layout by its zone, with the generation they are.
    pub async fn overrides_with_generation(&self) -> (u64, HashMap<ZoneId, SpatialLayout>) {
        let layouts = self.layouts.read().await;
        let overrides = layouts
            .iter()
            .map(|(zone_id, preview)| (*zone_id, preview.layout.clone()))
            .collect();
        (self.generation(), overrides)
    }

    pub async fn overrides(&self) -> HashMap<ZoneId, SpatialLayout> {
        self.overrides_with_generation().await.1
    }

    fn bump_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hypercolor_types::spatial::{EdgeBehavior, SamplingMode};

    fn layout(id: &str) -> SpatialLayout {
        SpatialLayout {
            id: id.to_owned(),
            name: id.to_owned(),
            description: None,
            canvas_width: 320,
            canvas_height: 200,
            zones: Vec::new(),
            default_sampling_mode: SamplingMode::Bilinear,
            default_edge_behavior: EdgeBehavior::Clamp,
            version: 1,
        }
    }

    #[tokio::test]
    async fn every_change_moves_the_generation_once() {
        let store = ZoneLayoutPreviewStore::default();
        let (first, second) = (ZoneId::new(), ZoneId::new());
        let owner = ZoneLayoutPreviewOwner::new();

        assert_eq!(store.generation(), 0);
        store.set(owner, first, layout("first")).await;
        store.set(owner, second, layout("second")).await;
        let (generation, overrides) = store.overrides_with_generation().await;
        assert_eq!(generation, 2);
        assert_eq!(overrides.len(), 2);
        assert_eq!(overrides[&first].id, "first");

        assert!(store.clear_owned_many(owner, [first, second]).await);
        assert_eq!(store.generation(), 3, "however many previews went");
        assert!(store.overrides().await.is_empty());
        assert!(!store.clear_owned_many(owner, [first]).await);
        assert_eq!(store.generation(), 3);
    }

    #[tokio::test]
    async fn owner_conditional_clear_preserves_a_newer_clients_preview() {
        let store = ZoneLayoutPreviewStore::default();
        let first_owner = ZoneLayoutPreviewOwner::new();
        let second_owner = ZoneLayoutPreviewOwner::new();
        let zone_id = ZoneId::new();

        store.set(first_owner, zone_id, layout("first")).await;
        store.set(second_owner, zone_id, layout("second")).await;

        assert!(!store.clear_owned_many(first_owner, [zone_id]).await);
        assert_eq!(store.overrides().await[&zone_id].id, "second");
        assert!(store.clear_owned_many(second_owner, [zone_id]).await);
    }

    #[tokio::test]
    async fn retaining_zones_drops_the_previews_of_the_others() {
        let store = ZoneLayoutPreviewStore::default();
        let (kept, dropped) = (ZoneId::new(), ZoneId::new());
        let owner = ZoneLayoutPreviewOwner::new();
        store.set(owner, kept, layout("kept")).await;
        store.set(owner, dropped, layout("dropped")).await;

        assert!(store.retain_zones(|zone_id| zone_id == kept).await);
        assert_eq!(
            store.overrides().await.into_keys().collect::<Vec<_>>(),
            [kept]
        );
        assert!(!store.retain_zones(|_| true).await);
    }
}
