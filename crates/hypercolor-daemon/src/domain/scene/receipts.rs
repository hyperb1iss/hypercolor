//! Who made a scene, and whether anybody else has changed it since.
//!
//! An agent may delete a scene it made, but not one its owner has made their
//! own. So each commit is credited to whoever ran it, while the scene write
//! lock is held: a creator's own changes move their receipt along, and
//! anybody else's leave it behind for good.
//!
//! Receipts live in memory. They stay out of scene metadata, catalog reads
//! and backups, and end with the daemon run.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hypercolor_core::scene::SceneManager;
use hypercolor_types::scene::{Scene, SceneId, ZoneId, ZoneLook, ZoneRole};
use uuid::Uuid;

use super::{SceneRevision, SceneService};
use crate::domain::effect::guest::EffectAuthor;

tokio::task_local! {
    static WRITER: EffectAuthor;
}

/// Run `work` with every scene commit it makes credited to `author`.
///
/// `EffectAuthor` tells the owner's agents from guests, not one agent from
/// another, so two agents of the same kind share the credit.
/// Work that moves to a task of its own is credited to nobody, which keeps a
/// scene from being deleted rather than the reverse.
pub(crate) async fn written_by<F: Future>(author: EffectAuthor, work: F) -> F::Output {
    WRITER.scope(author, work).await
}

/// What somebody authored in a scene.
///
/// Its LED zones also carry the rig's names, members and layout, and those
/// change in every scene at once whenever the rig does, so only their looks
/// count. A screen's stored zone has no rig record: all of it is the scene's.
#[derive(PartialEq)]
struct Authored {
    /// The scene, with no zones but its screens'.
    scene: Scene,
    looks: HashMap<ZoneId, ZoneLook>,
}

impl Authored {
    fn of(scene: &Scene) -> Self {
        let mut authored = Self {
            scene: Scene {
                zones_revision: 0,
                ..scene.clone()
            },
            looks: HashMap::new(),
        };
        authored.scene.zones.retain(|zone| {
            let screen = zone.role == ZoneRole::Display;
            if !screen {
                authored.looks.insert(zone.id, zone.look());
            }
            screen
        });
        authored
    }
}

struct SceneReceipt {
    author: EffectAuthor,
    token: Uuid,
    left: Authored,
}

#[derive(Default)]
pub(super) struct SceneReceipts(Mutex<HashMap<SceneId, SceneReceipt>>);

impl SceneReceipts {
    fn lock(&self) -> MutexGuard<'_, HashMap<SceneId, SceneReceipt>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Credit one commit. The caller holds the scene write lock and is about
    /// to replace `before` with `after`.
    pub(super) fn follow(&self, before: &SceneManager, after: &SceneManager) {
        let mut receipts = self.lock();
        receipts.retain(|id, _| after.get(id).is_some());
        let Ok(writer) = WRITER.try_with(|writer| *writer) else {
            return;
        };
        for scene in after.list() {
            let Some(previous) = before.get(&scene.id) else {
                receipts.insert(
                    scene.id,
                    SceneReceipt {
                        author: writer,
                        token: Uuid::new_v4(),
                        left: Authored::of(scene),
                    },
                );
                continue;
            };
            if let Some(receipt) = receipts.get_mut(&scene.id)
                && receipt.author == writer
                && previous != scene
                && receipt.left == Authored::of(previous)
            {
                receipt.left = Authored::of(scene);
            }
        }
    }
}

/// A scene somebody holds a token for.
pub(crate) struct MadeScene {
    pub(crate) id: SceneId,
    /// Nobody but its creator has changed it.
    pub(crate) untouched: bool,
    pub(crate) active: bool,
    /// The revision all of this was read at.
    pub(crate) revision: SceneRevision,
}

impl SceneService {
    /// The private token that proves `author` made this scene.
    pub(crate) fn creation_token(&self, author: EffectAuthor, id: SceneId) -> Option<Uuid> {
        self.0
            .receipts
            .lock()
            .get(&id)
            .filter(|receipt| receipt.author == author)
            .map(|receipt| receipt.token)
    }

    /// The scene of `author` that `token` proves, as it is now.
    pub(crate) async fn made_scene(&self, author: EffectAuthor, token: Uuid) -> Option<MadeScene> {
        self.read_with_revision(|manager, revision| {
            let receipts = self.0.receipts.lock();
            let (id, receipt) = receipts
                .iter()
                .find(|(_, receipt)| receipt.token == token && receipt.author == author)?;
            let scene = manager.get(id)?;
            Some(MadeScene {
                id: *id,
                untouched: receipt.left == Authored::of(scene),
                active: manager.priority_stack().contains(id),
                revision,
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hypercolor_core::bus::HypercolorBus;
    use hypercolor_core::scene::{SceneManager, make_scene};
    use hypercolor_types::scene::{Scene, SceneId};

    use super::{EffectAuthor, SceneService, written_by};

    async fn describe(service: &SceneService, id: SceneId, description: &str) {
        let mut mutation = service.begin_mutation().await;
        let scene = Scene {
            description: Some(description.to_owned()),
            ..mutation.scenes().get(&id).expect("scene").clone()
        };
        mutation.update_scene(scene).expect("edit");
        service.commit_mutation(mutation).await.expect("commit");
    }

    async fn untouched(service: &SceneService, author: EffectAuthor, id: SceneId) -> bool {
        let token = service.creation_token(author, id).expect("receipt");
        let made = service.made_scene(author, token).await.expect("scene");
        made.untouched
    }

    #[tokio::test]
    async fn only_the_creators_own_commits_move_a_receipt() {
        let service =
            SceneService::with_temporary_store(SceneManager::new(), Arc::new(HypercolorBus::new()))
                .expect("scene store");
        let mut scene = make_scene("Draft");
        let id = scene.id;
        written_by(EffectAuthor::Owner, async {
            let mut mutation = service.begin_mutation().await;
            scene.zones = crate::test_rig::blank_looks(mutation.scenes().zone_records());
            mutation.create_scene(scene).expect("create");
            service.commit_mutation(mutation).await.expect("commit");
            describe(&service, id, "The agent's next draft").await;
        })
        .await;
        assert!(untouched(&service, EffectAuthor::Owner, id).await);
        assert!(service.creation_token(EffectAuthor::Guest, id).is_none());

        // Somebody edits the scene while one of the agent's calls is still
        // running, and that call commits afterwards.
        written_by(EffectAuthor::Owner, async {
            let person = service.clone();
            tokio::spawn(async move { describe(&person, id, "Mine now").await })
                .await
                .expect("join");
            describe(&service, id, "The agent's last word").await;
        })
        .await;
        assert!(!untouched(&service, EffectAuthor::Owner, id).await);
    }
}
