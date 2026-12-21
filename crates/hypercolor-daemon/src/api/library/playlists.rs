//! Playlists CRUD endpoints — `/api/v1/library/playlists/*`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use tokio::sync::watch;
use tracing::warn;

use hypercolor_types::event::{HypercolorEvent, LibraryChangeKind, LibraryCollection};
use hypercolor_types::library::{
    EffectPlaylist, PlaylistId, PlaylistItem, PlaylistItemId, PlaylistItemTarget,
};

use crate::api::envelope;
use crate::api::extract::{ApiJson, ApiPath};
use crate::app_state::AppState;
use crate::domain::{DomainError, ResourceKind};
use crate::playlist_runtime::ActivePlaylistRuntime;

use super::{metadata_for_effect_id, resolve_preset_id, store_error, unix_epoch_ms};

// Wire contracts live in hypercolor-types::api::library — shared with
// the web UI and the TUI.
pub use hypercolor_types::api::library::{
    ActivatePlaylistResponse, ActivePlaylistResponse, ActivePlaylistStateResponse,
    DeactivatePlaylistResponse, DeletePlaylistResponse, PlaylistItemRequest, PlaylistListResponse,
    PlaylistTargetRequest, SavePlaylistRequest,
};

const DEFAULT_PLAYLIST_ITEM_DURATION_MS: u64 = 30_000;

// ── Handlers ────────────────────────────────────────────────────────────

/// `GET /api/v1/library/playlists` — list all playlists.
pub async fn list_playlists(State(state): State<Arc<AppState>>) -> Response {
    let items = state.library_store().list_playlists().await;
    let total = items.len();

    envelope::ok(PlaylistListResponse {
        items,
        total: u64::try_from(total).expect("playlist count fits in u64"),
        page: None,
    })
}

/// `GET /api/v1/library/playlists/{id}` — fetch one playlist.
pub async fn get_playlist(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
) -> Response {
    let Some(playlist_id) = resolve_playlist_id(&state, &id).await else {
        return DomainError::not_found(ResourceKind::Playlist, &id).into_response();
    };

    let Some(playlist) = state.library_store().get_playlist(playlist_id).await else {
        return DomainError::not_found(ResourceKind::Playlist, &id).into_response();
    };

    envelope::ok(playlist)
}

/// `POST /api/v1/library/playlists` — create a new playlist.
pub async fn create_playlist(
    State(state): State<Arc<AppState>>,
    ApiJson(body): ApiJson<SavePlaylistRequest>,
) -> Response {
    if body.name.trim().is_empty() {
        return DomainError::validation("Playlist name must not be empty").into_response();
    }

    let _admission = state.domains.effects.admit_current().await;
    let items = match build_playlist_items(&state, body.items.as_deref()).await {
        Ok(items) => items,
        Err(error) => return DomainError::validation(error).into_response(),
    };
    let now = unix_epoch_ms();
    let playlist = EffectPlaylist {
        id: PlaylistId::new(),
        name: body.name.trim().to_owned(),
        description: body.description,
        items,
        loop_enabled: body.loop_enabled.unwrap_or(true),
        created_at_ms: now,
        updated_at_ms: now,
    };

    if let Err(error) = state
        .library_store()
        .insert_playlist(playlist.clone())
        .await
    {
        return store_error(&error).into_response();
    }
    state
        .event_bus
        .publish(HypercolorEvent::LibraryStoreChanged {
            collection: LibraryCollection::Playlists,
            entry_id: playlist.id.to_string(),
            kind: LibraryChangeKind::Upserted,
        });

    envelope::created(playlist)
}

/// `PUT /api/v1/library/playlists/{id}` — update an existing playlist.
pub async fn update_playlist(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
    ApiJson(body): ApiJson<SavePlaylistRequest>,
) -> Response {
    let Some(playlist_id) = resolve_playlist_id(&state, &id).await else {
        return DomainError::not_found(ResourceKind::Playlist, &id).into_response();
    };
    if body.name.trim().is_empty() {
        return DomainError::validation("Playlist name must not be empty").into_response();
    }

    let Some(existing) = state.library_store().get_playlist(playlist_id).await else {
        return DomainError::not_found(ResourceKind::Playlist, &id).into_response();
    };
    let _admission = state.domains.effects.admit_current().await;
    let items = match build_playlist_items(&state, body.items.as_deref()).await {
        Ok(items) => items,
        Err(error) => return DomainError::validation(error).into_response(),
    };

    let playlist = EffectPlaylist {
        id: playlist_id,
        name: body.name.trim().to_owned(),
        description: body.description,
        items,
        loop_enabled: body.loop_enabled.unwrap_or(existing.loop_enabled),
        created_at_ms: existing.created_at_ms,
        updated_at_ms: unix_epoch_ms(),
    };

    if let Err(error) = state
        .library_store()
        .update_playlist(playlist.clone())
        .await
    {
        return store_error(&error).into_response();
    }
    state
        .event_bus
        .publish(HypercolorEvent::LibraryStoreChanged {
            collection: LibraryCollection::Playlists,
            entry_id: playlist.id.to_string(),
            kind: LibraryChangeKind::Upserted,
        });

    let active = {
        let mut runtime = state.playlist_runtime.lock().await;
        let should_stop = runtime
            .active
            .as_ref()
            .is_some_and(|active| active.playlist_id == playlist_id);
        if should_stop {
            runtime.active.take()
        } else {
            None
        }
    };
    stop_runtime(active);

    envelope::ok(playlist)
}

/// `DELETE /api/v1/library/playlists/{id}` — remove a playlist.
pub async fn delete_playlist(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
) -> Response {
    let Some(playlist_id) = resolve_playlist_id(&state, &id).await else {
        return DomainError::not_found(ResourceKind::Playlist, &id).into_response();
    };

    let removed = match state.library_store().remove_playlist(playlist_id).await {
        Ok(removed) => removed,
        Err(error) => return store_error(&error).into_response(),
    };
    if !removed {
        return DomainError::not_found(ResourceKind::Playlist, &id).into_response();
    }
    state
        .event_bus
        .publish(HypercolorEvent::LibraryStoreChanged {
            collection: LibraryCollection::Playlists,
            entry_id: playlist_id.to_string(),
            kind: LibraryChangeKind::Removed,
        });

    let active = {
        let mut runtime = state.playlist_runtime.lock().await;
        let should_stop = runtime
            .active
            .as_ref()
            .is_some_and(|active| active.playlist_id == playlist_id);
        if should_stop {
            runtime.active.take()
        } else {
            None
        }
    };
    stop_runtime(active);

    envelope::ok(DeletePlaylistResponse {
        id: playlist_id.to_string(),
        deleted: true,
    })
}

/// `POST /api/v1/library/playlists/{id}/activate` — start playlist playback.
pub async fn activate_playlist(
    State(state): State<Arc<AppState>>,
    ApiPath(id): ApiPath<String>,
) -> Response {
    let Some(playlist_id) = resolve_playlist_id(&state, &id).await else {
        return DomainError::not_found(ResourceKind::Playlist, &id).into_response();
    };
    let Some(mut playlist) = state.library_store().get_playlist(playlist_id).await else {
        return DomainError::not_found(ResourceKind::Playlist, &id).into_response();
    };
    if playlist.items.is_empty() {
        return DomainError::validation("Playlist must contain at least one item").into_response();
    }

    let previous = {
        let mut runtime = state.playlist_runtime.lock().await;
        runtime.active.take()
    };
    stop_runtime(previous);

    if let Some(first_item) = playlist.items.first()
        && let Err(error) = activate_playlist_item(&state, first_item).await
    {
        return DomainError::Internal(anyhow::anyhow!(
            "Failed to activate first playlist item for '{}': {error}",
            playlist.name
        ))
        .into_response();
    }

    let _admission = state.domains.effects.admit_current().await;
    let Some(current_playlist) = state.library_store().get_playlist(playlist_id).await else {
        return DomainError::not_found(ResourceKind::Playlist, &id).into_response();
    };
    playlist = current_playlist;

    let generation;
    let started_at_ms = unix_epoch_ms();
    let (stop_tx, stop_rx) = watch::channel(false);
    {
        let mut runtime = state.playlist_runtime.lock().await;
        generation = runtime.allocate_generation();
    }

    let state_for_task = Arc::clone(&state);
    let playlist_for_task = Arc::new(tokio::sync::RwLock::new(playlist.clone()));
    let worker_playlist = Arc::clone(&playlist_for_task);
    let task = tokio::spawn(async move {
        run_playlist_task(state_for_task, worker_playlist, generation, stop_rx, true).await;
    });

    let response_payload;
    {
        let mut runtime = state.playlist_runtime.lock().await;
        let active = ActivePlaylistRuntime {
            generation,
            playlist_id: playlist.id,
            playlist_name: playlist.name,
            loop_enabled: playlist.loop_enabled,
            item_count: playlist.items.len(),
            started_at_ms,
            stop_tx,
            playlist: playlist_for_task,
            task,
        };
        response_payload = active_playlist_payload(&active);
        runtime.active = Some(active);
    }

    envelope::ok(ActivatePlaylistResponse {
        playlist: response_payload,
        active: true,
    })
}

/// `GET /api/v1/library/playlists/active` — inspect the active playlist runtime.
pub async fn get_active_playlist(State(state): State<Arc<AppState>>) -> Response {
    let runtime = state.playlist_runtime.lock().await;
    let Some(active) = runtime.active.as_ref() else {
        return DomainError::not_found(ResourceKind::Playlist, "active").into_response();
    };

    envelope::ok(ActivePlaylistStateResponse {
        playlist: active_playlist_payload(active),
        state: "running".to_owned(),
    })
}

/// `POST /api/v1/library/playlists/deactivate` — end playlist playback if active.
pub async fn deactivate_playlist(State(state): State<Arc<AppState>>) -> Response {
    let active = {
        let mut runtime = state.playlist_runtime.lock().await;
        runtime.active.take()
    };
    let Some(active) = active else {
        return DomainError::not_found(ResourceKind::Playlist, "active").into_response();
    };

    let payload = active_playlist_payload(&active);
    stop_runtime(Some(active));

    envelope::ok(DeactivatePlaylistResponse {
        playlist: payload,
        deactivated: true,
    })
}

// ── Helpers ─────────────────────────────────────────────────────────────

fn active_playlist_payload(active: &ActivePlaylistRuntime) -> ActivePlaylistResponse {
    ActivePlaylistResponse {
        id: active.playlist_id.to_string(),
        name: active.playlist_name.clone(),
        loop_enabled: active.loop_enabled,
        item_count: active.item_count,
        started_at_ms: active.started_at_ms,
    }
}

async fn resolve_playlist_id(state: &Arc<AppState>, id_or_name: &str) -> Option<PlaylistId> {
    if let Ok(id) = id_or_name.parse::<PlaylistId>() {
        return Some(id);
    }

    state
        .library_store()
        .list_playlists()
        .await
        .iter()
        .find(|playlist| playlist.name.eq_ignore_ascii_case(id_or_name))
        .map(|playlist| playlist.id)
}

fn stop_runtime(active: Option<ActivePlaylistRuntime>) {
    let Some(active) = active else {
        return;
    };
    let _ = active.stop_tx.send(true);
    active.task.abort();
}

async fn run_playlist_task(
    state: Arc<AppState>,
    playlist: Arc<tokio::sync::RwLock<EffectPlaylist>>,
    generation: u64,
    mut stop_rx: watch::Receiver<bool>,
    first_item_already_applied: bool,
) {
    let mut index = 0usize;
    if first_item_already_applied {
        let playlist_snapshot = playlist.read().await;
        let first_duration = playlist_snapshot
            .items
            .first()
            .and_then(|item| item.duration_ms)
            .unwrap_or(DEFAULT_PLAYLIST_ITEM_DURATION_MS)
            .max(1);
        drop(playlist_snapshot);
        if wait_for_item_window(first_duration, &mut stop_rx).await {
            clear_runtime_if_generation_matches(&state, generation).await;
            return;
        }
        index = 1;
        let playlist_snapshot = playlist.read().await;
        if index >= playlist_snapshot.items.len() {
            if playlist_snapshot.loop_enabled {
                index = 0;
            } else {
                drop(playlist_snapshot);
                clear_runtime_if_generation_matches(&state, generation).await;
                return;
            }
        }
        drop(playlist_snapshot);
    }

    loop {
        if *stop_rx.borrow() {
            break;
        }

        let (playlist_id, playlist_name, item, item_count, loop_enabled) = {
            let playlist = playlist.read().await;
            (
                playlist.id,
                playlist.name.clone(),
                playlist.items.get(index).cloned(),
                playlist.items.len(),
                playlist.loop_enabled,
            )
        };
        let Some(item) = item else {
            break;
        };
        // Starting a playlist takes the zone it fills. Moving on is nobody's
        // request, so a locked scene put on since then keeps the zone, and
        // the playlist goes on once it is given back.
        if let Err(error) = play_item(&state, &item, true).await {
            warn!(
                playlist_id = %playlist_id,
                playlist = %playlist_name,
                item_index = index,
                %error,
                "Playlist item activation failed"
            );
        }

        let duration_ms = item
            .duration_ms
            .unwrap_or(DEFAULT_PLAYLIST_ITEM_DURATION_MS)
            .max(1);
        if wait_for_item_window(duration_ms, &mut stop_rx).await {
            break;
        }

        index += 1;
        if index >= item_count {
            if loop_enabled {
                index = 0;
            } else {
                break;
            }
        }
    }

    clear_runtime_if_generation_matches(&state, generation).await;
}

async fn wait_for_item_window(duration_ms: u64, stop_rx: &mut watch::Receiver<bool>) -> bool {
    let sleep = tokio::time::sleep(Duration::from_millis(duration_ms));
    tokio::pin!(sleep);
    tokio::select! {
        () = &mut sleep => false,
        changed = stop_rx.changed() => changed.is_err() || *stop_rx.borrow(),
    }
}

async fn clear_runtime_if_generation_matches(state: &Arc<AppState>, generation: u64) {
    let mut runtime = state.playlist_runtime.lock().await;
    let should_clear = runtime
        .active
        .as_ref()
        .is_some_and(|active| active.generation == generation);
    if should_clear {
        runtime.active = None;
    }
}

pub(crate) async fn activate_playlist_item(
    state: &Arc<AppState>,
    item: &PlaylistItem,
) -> Result<(), String> {
    play_item(state, item, false).await
}

async fn play_item(
    state: &Arc<AppState>,
    item: &PlaylistItem,
    unattended: bool,
) -> Result<(), String> {
    let (metadata, requested_controls, preset_id) = match &item.target {
        PlaylistItemTarget::Effect { effect_id } => {
            let metadata = metadata_for_effect_id(state, *effect_id).await?;
            (metadata, HashMap::new(), None)
        }
        PlaylistItemTarget::Preset { preset_id } => {
            let Some(preset) = state.library_store().get_preset(*preset_id).await else {
                return Err(format!("playlist references missing preset: {preset_id}"));
            };
            let metadata = metadata_for_effect_id(state, preset.effect_id).await?;
            (metadata, preset.controls, Some(preset.id))
        }
    };

    crate::domain::effect::apply_effect(
        &state.domains.effects,
        crate::domain::effect::ApplyEffect {
            effect: metadata,
            controls: requested_controls,
            preset_id,
            target_zone: None,
            fence: None,
            transition: crate::domain::effect::RequestedTransition::cut(),
            brightness: None,
            enabled: None,
            wake_output: false,
            unattended,
        },
        crate::domain::MutationContext::api(),
    )
    .await
    .map_err(|error| error.to_string())?;

    Ok(())
}

async fn build_playlist_items(
    state: &Arc<AppState>,
    items_payload: Option<&[PlaylistItemRequest]>,
) -> Result<Vec<PlaylistItem>, String> {
    let Some(items_payload) = items_payload else {
        return Ok(Vec::new());
    };

    let mut items = Vec::with_capacity(items_payload.len());
    for item in items_payload {
        let target = match &item.target {
            PlaylistTargetRequest::Effect { effect } => {
                let resolved = state.domains.effects.resolve_metadata(effect).await;
                let Some(resolved) = resolved else {
                    return Err(format!("Playlist references unknown effect: {effect}"));
                };
                PlaylistItemTarget::Effect {
                    effect_id: resolved.id,
                }
            }
            PlaylistTargetRequest::Preset { preset_id } => {
                let Some(parsed) = resolve_preset_id(state, preset_id).await else {
                    return Err(format!("Playlist references unknown preset: {preset_id}"));
                };
                if state.library_store().get_preset(parsed).await.is_none() {
                    return Err(format!("Playlist references unknown preset: {preset_id}"));
                }
                PlaylistItemTarget::Preset { preset_id: parsed }
            }
        };

        items.push(PlaylistItem {
            id: PlaylistItemId::new(),
            target,
            duration_ms: item.duration_ms,
            transition_ms: item.transition_ms,
        });
    }

    Ok(items)
}
