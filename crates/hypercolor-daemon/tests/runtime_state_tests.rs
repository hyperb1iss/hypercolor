//! The runtime session file: what each schema decodes to, and that reading
//! never writes.

use std::path::PathBuf;
use std::sync::{Arc, Barrier};

use hypercolor_core::scene::SceneManager;
use hypercolor_daemon::runtime_state::{
    RuntimeSessionError, RuntimeSessionSnapshot, StoredSession, ZonedSession, load, read, save,
    snapshot_from_scene_manager,
};
use hypercolor_types::scene::SceneId;
use serde_json::{Value, json};
use tempfile::TempDir;

/// `runtime-state.json` as the real v0.9.0 daemon wrote it, with a named
/// scene active and a Default scene that holds a primary zone and two
/// display zones. It has no version field. Captured by running the v0.9.0
/// scene manager and `runtime_state::save`. Frozen: never edit it to make a
/// test pass.
const V0_9_0_SESSION: &str = include_str!("fixtures/storage_v0_9_0/runtime-state.json");

struct Session {
    _directory: TempDir,
    path: PathBuf,
}

impl Session {
    fn missing() -> Self {
        let directory = TempDir::new().expect("tempdir");
        let path = directory.path().join("runtime-state.json");
        Self {
            _directory: directory,
            path,
        }
    }

    fn holding(content: &str) -> Self {
        let session = Self::missing();
        std::fs::write(&session.path, content).expect("session should write");
        session
    }

    fn content(&self) -> String {
        std::fs::read_to_string(&self.path).expect("session should read")
    }
}

#[test]
fn there_is_no_session_before_the_first_save() {
    let session = Session::missing();

    assert_eq!(load(&session.path).expect("load should succeed"), None);
    assert_eq!(read(&session.path).expect("read should succeed"), None);
}

#[test]
fn a_saved_session_declares_its_schema_first_and_reads_back() {
    let session = Session::missing();
    let snapshot = RuntimeSessionSnapshot {
        active_layout_id: Some("layout_abc123".to_owned()),
        manual_paused: true,
        ..snapshot_from_scene_manager(&SceneManager::with_default())
    };

    save(&session.path, &snapshot).expect("save snapshot");

    let content = session.content();
    assert!(
        content.starts_with("{\n  \"schema_version\": 2,"),
        "{content}"
    );
    assert_eq!(snapshot.active_scene_id(), Some(SceneId::DEFAULT));
    assert_eq!(load(&session.path).expect("load snapshot"), Some(snapshot));
    assert_eq!(session.content(), content, "reading writes nothing");
}

#[test]
fn a_field_added_later_defaults_when_it_is_absent() {
    for document in [
        json!({"schema_version": 2}),
        json!({"schema_version": 2, "stack": [], "default_looks": {}}),
    ] {
        let session = Session::holding(&document.to_string());
        assert_eq!(
            load(&session.path).expect("session should load"),
            Some(RuntimeSessionSnapshot::default())
        );
    }
    let session = Session::holding(r#"{"active_scene_id": null, "global_brightness": 1.0}"#);
    assert_eq!(
        read(&session.path).expect("session should read"),
        Some(StoredSession::Zoned(ZonedSession::default())),
        "the brightness that moved to the device settings is left behind"
    );
}

#[test]
fn a_field_that_was_retired_refuses_the_session() {
    for retired in [
        "default_scene_groups",
        "driver_runtime_cache",
        "active_effect_id",
    ] {
        for schema in [None, Some(1), Some(2)] {
            let mut document = json!({ retired: {} });
            if let Some(schema) = schema {
                document["schema_version"] = json!(schema);
            }
            let session = Session::holding(&document.to_string());
            let error = read(&session.path).expect_err("a retired field must be refused");
            assert!(
                matches!(error, RuntimeSessionError::Parse { .. }),
                "{retired} at {schema:?}: {error:?}"
            );
        }
    }
}

#[test]
fn an_old_session_reads_as_it_is_and_only_startup_may_load_it() {
    let captured: ZonedSession =
        serde_json::from_str(V0_9_0_SESSION).expect("the captured session decodes as it is");
    let mut versioned: Value = serde_json::from_str(V0_9_0_SESSION).expect("valid JSON");
    versioned["schema_version"] = json!(1);

    for content in [V0_9_0_SESSION.to_owned(), versioned.to_string()] {
        let session = Session::holding(&content);

        assert_eq!(
            read(&session.path).expect("session should read"),
            Some(StoredSession::Zoned(captured.clone()))
        );
        assert!(matches!(
            load(&session.path).expect_err("its zones are not the rig's yet"),
            RuntimeSessionError::NotAdopted { .. }
        ));
        assert_eq!(session.content(), content, "reading writes nothing");
    }
}

#[test]
fn a_session_from_a_newer_release_is_refused_by_name_and_left_alone() {
    let content = json!({"schema_version": 3, "a_field_from_the_future": true}).to_string();
    let session = Session::holding(&content);

    let error = load(&session.path).expect_err("a newer schema must be refused");

    assert!(
        matches!(
            error,
            RuntimeSessionError::UnsupportedSchema {
                found: 3,
                newest: 2,
                ..
            }
        ),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(message.contains("newer Hypercolor"), "{message}");
    assert!(message.contains("schemas 0 through 2"), "{message}");
    assert_eq!(session.content(), content);
}

#[test]
fn a_version_that_is_not_a_count_is_damage_not_a_newer_release() {
    for declared in [json!("1"), json!(-1), json!(1.5), json!(null)] {
        let session = Session::holding(&json!({"schema_version": declared}).to_string());

        let error = read(&session.path).expect_err("a malformed version must be refused");

        assert!(
            matches!(error, RuntimeSessionError::Parse { .. }),
            "{declared}: {error:?}"
        );
        assert!(
            error.to_string().contains("non-negative integer"),
            "{error}"
        );
    }
}

/// A restore journal keeps sessions with no version beside them.
#[test]
fn the_shape_alone_tells_an_old_session_from_a_current_one() {
    let current = snapshot_from_scene_manager(&SceneManager::with_default());
    let old: ZonedSession = serde_json::from_str(V0_9_0_SESSION).expect("valid session");
    for session in [
        StoredSession::Current(RuntimeSessionSnapshot::default()),
        StoredSession::Current(current),
        StoredSession::Zoned(ZonedSession::default()),
        StoredSession::Zoned(old),
    ] {
        let journaled = serde_json::to_string(&session).expect("session should serialize");
        assert_eq!(
            serde_json::from_str::<StoredSession>(&journaled).expect("session should decode"),
            session
        );
    }
}

#[test]
fn concurrent_saves_share_path_without_colliding_temp_files() {
    let session = Session::missing();
    let path = Arc::new(session.path.clone());
    let worker_count = 8;
    let barrier = Arc::new(Barrier::new(worker_count));
    let workers = (0..worker_count)
        .map(|_| {
            let path = Arc::clone(&path);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..64 {
                    save(&path, &RuntimeSessionSnapshot::default())
                        .expect("concurrent save should succeed");
                }
            })
        })
        .collect::<Vec<_>>();
    for worker in workers {
        worker.join().expect("worker thread should not panic");
    }

    assert_eq!(
        load(&session.path).expect("load should succeed"),
        Some(RuntimeSessionSnapshot::default())
    );
}
