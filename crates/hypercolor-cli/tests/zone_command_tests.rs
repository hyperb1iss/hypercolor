//! Zones addressed by name: `hypercolor zones`, and `--zone` on the effect,
//! brightness, and scene commands, against a recording stand-in daemon.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use hypercolor_cli::commands::zones::resolve_zone;
use hypercolor_types::api::scene::ZoneSummary;
use serde_json::{Value, json};
use tokio::sync::{Mutex, oneshot};

const DEFAULT_ZONE: &str = "019efd66-8967-7cc3-9a61-2c13f8450945";
const THEATER: &str = "01a24a7f-e67b-778b-823e-ac90c0dbb442";
const PUSH_SCREEN: &str = "3956516b-d8c6-5b6f-8825-90aac884dccd";
const LAYER: &str = "01a24a7f-0000-7000-8000-000000000011";
const SCENE: &str = "0198c5b6-3333-7000-8000-000000000002";
const EFFECT: &str = "98709fad-bb33-4567-8954-f760b85316c2";

/// `GET /scene/zones` as a rig with a desk zone, a theater zone, and two
/// screens answers it: display zones included, two sharing a name.
fn zone_list() -> Value {
    json!({
        "items": [
            {
                "id": DEFAULT_ZONE,
                "name": "Default zone",
                "color": null,
                "role": "primary",
                "enabled": true,
                "brightness": 0.7333,
                "member_count": 59,
                "effect": { "id": EFFECT, "name": "Bubble Garden" }
            },
            {
                "id": THEATER,
                "name": "Theater",
                "color": null,
                "role": "custom",
                "enabled": true,
                "brightness": 0.6039,
                "member_count": 23,
                "effect": { "id": EFFECT, "name": "Bubble Garden" },
                "scene": {
                    "id": SCENE,
                    "name": "Movie Night",
                    "mutation_mode": "snapshot"
                }
            },
            {
                "id": PUSH_SCREEN,
                "name": "Ableton Push 2",
                "color": null,
                "role": "display",
                "enabled": true,
                "brightness": 1.0,
                "member_count": 0,
                "effect": null
            },
            {
                "id": "77b58a13-6355-5ba7-b351-0ea5b8669cb0",
                "name": "Lian Li Uni Fan TL Wireless LCD",
                "color": null,
                "role": "display",
                "enabled": true,
                "brightness": 1.0,
                "member_count": 0,
                "effect": null
            }
        ],
        "total": 4
    })
}

fn zone_resource(id: &str, name: &str, role: &str, enabled: bool) -> Value {
    json!({
        "id": id,
        "name": name,
        "description": null,
        "role": role,
        "enabled": enabled,
        "brightness": 0.6,
        "color": null,
        "display_target": null,
        "members": [],
        "layout": null,
        "layers": [{
            "id": LAYER,
            "source": { "type": "effect", "effect_id": EFFECT, "controls": {} },
            "blend": "replace",
            "opacity": 1.0
        }]
    })
}

fn scene_document() -> Value {
    json!({
        "id": "0198c5b6-3333-7000-8000-000000000001",
        "name": "Default",
        "kind": "named",
        "is_default": true,
        "unassigned_behavior": "off",
        "layout_id": null,
        "revision": 7,
        "zones": [
            zone_resource(DEFAULT_ZONE, "Default zone", "primary", true),
            zone_resource(THEATER, "Theater", "custom", true)
        ]
    })
}

fn scene_summary() -> Value {
    json!({
        "id": SCENE,
        "name": "Movie Night",
        "description": null,
        "enabled": true,
        "priority": 50,
        "mutation_mode": "snapshot",
        "covers": [THEATER],
        "active_zones": []
    })
}

#[derive(Debug, Clone)]
struct Recorded {
    method: Method,
    path: String,
    body: Option<Value>,
}

type Log = Arc<Mutex<Vec<Recorded>>>;

/// Answer the routes the zone commands use, recording every request.
async fn daemon(State(log): State<Log>, method: Method, uri: Uri, body: Bytes) -> Response {
    let body = serde_json::from_slice::<Value>(&body).ok();
    let path = uri.path().to_owned();
    log.lock().await.push(Recorded {
        method: method.clone(),
        path: path.clone(),
        body: body.clone(),
    });

    let segments = path
        .trim_start_matches("/api/v1/")
        .split('/')
        .collect::<Vec<_>>();
    let data = match (method.as_str(), segments.as_slice()) {
        ("GET", ["scene", "zones"]) => zone_list(),
        ("GET", ["scene"]) | ("POST", ["scene", "clear" | "deactivate"]) => scene_document(),
        ("POST", ["scenes"] | ["scenes", "snapshot"]) => scene_summary(),
        ("POST", ["scenes", _, "activate"]) => json!({
            "scene": { "id": SCENE, "name": "Movie Night" },
            "activated": true,
            "layout": { "layout_id": null, "applied": true },
            "brightness": { "applied": true }
        }),
        ("PATCH", ["scene", "zones", id]) => {
            let summary = zone_list()["items"]
                .as_array()
                .and_then(|zones| zones.iter().find(|zone| zone["id"] == *id).cloned())
                .unwrap_or_default();
            let patch = body.unwrap_or_default();
            let mut zone = zone_resource(
                id,
                patch["name"]
                    .as_str()
                    .or_else(|| summary["name"].as_str())
                    .unwrap_or_default(),
                summary["role"].as_str().unwrap_or("custom"),
                patch["enabled"].as_bool().unwrap_or(true),
            );
            if let Some(brightness) = patch.get("brightness") {
                zone["brightness"] = brightness.clone();
            }
            zone
        }
        ("PATCH", ["scene", "zones", id, "layers", _, "controls"])
        | ("PUT", ["scene", "zones", id, "layers", _]) => {
            zone_resource(id, "Theater", "custom", true)
        }
        ("POST", ["effects", _, "apply"]) => json!({
            "zone": zone_resource(THEATER, "Theater", "custom", true),
            "transition": { "type": "cut" },
            "output": { "applied": true }
        }),
        ("GET", ["effects", id]) => json!({
            "id": id,
            "name": "Bubble Garden",
            "description": "test",
            "author": "test",
            "category": "ambient",
            "source": "native",
            "runnable": true,
            "tags": [],
            "version": "1",
            "audio_reactive": false,
            "controls": [{
                "id": "speed",
                "name": "Speed",
                "kind": "number",
                "control_type": "slider",
                "default_value": { "kind": "float", "value": 5.0 }
            }]
        }),
        ("GET" | "PATCH", ["output"]) => json!({ "power": "running", "brightness": 0.45 }),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    Json(json!({ "data": data })).into_response()
}

struct StandIn {
    port: u16,
    log: Log,
    shutdown: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

impl StandIn {
    async fn start() -> Result<Self> {
        let log: Log = Arc::default();
        let router = Router::new().fallback(daemon).with_state(Arc::clone(&log));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .context("failed to bind test listener")?;
        let port = listener
            .local_addr()
            .context("failed to inspect test listener address")?
            .port();
        let (shutdown, shutdown_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await;
        });
        Ok(Self {
            port,
            log,
            shutdown,
            task,
        })
    }

    async fn run(&self, format: &str, args: &[&str]) -> Result<std::process::Output> {
        let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_hypercolor"));
        cmd.arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(self.port.to_string())
            .arg("--format")
            .arg(format)
            .args(args);
        tokio::time::timeout(Duration::from_secs(10), cmd.output())
            .await
            .context("timed out waiting for hyper CLI process")?
            .context("failed to execute hyper CLI")
    }

    /// Run with `--json` and require success.
    async fn json(&self, args: &[&str]) -> Result<Value> {
        let output = self.run("json", args).await?;
        anyhow::ensure!(
            output.status.success(),
            "hyper CLI failed (status={}):\nstderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).context("CLI --json output was not valid JSON")
    }

    /// The requests that changed something, in order.
    async fn writes(&self) -> Vec<Recorded> {
        self.log
            .lock()
            .await
            .iter()
            .filter(|request| request.method != Method::GET)
            .cloned()
            .collect()
    }

    async fn stop(self) -> Result<()> {
        let _ = self.shutdown.send(());
        self.task.await.context("test server task join failed")
    }
}

fn summaries() -> Vec<ZoneSummary> {
    serde_json::from_value(zone_list()["items"].clone()).expect("zone fixture should decode")
}

#[test]
fn a_zone_resolves_by_id_or_by_its_exact_name_in_any_case() {
    let zones = summaries();
    for query in [THEATER, "Theater", "  theater ", "THEATER"] {
        let zone = resolve_zone(query, &zones).expect("the theater zone should resolve");
        assert_eq!(zone.id.to_string(), THEATER, "query {query:?}");
    }
    assert_eq!(
        resolve_zone("default ZONE", &zones)
            .expect("the desk zone should resolve")
            .id
            .to_string(),
        DEFAULT_ZONE
    );
}

#[test]
fn an_id_in_capitals_is_that_zones_id_whatever_another_zone_is_called() {
    let mut zones = summaries();
    let shouted = THEATER.to_uppercase();
    assert_ne!(shouted, THEATER, "the fixture's id has a letter in it");
    zones[0].name.clone_from(&shouted);
    let zone = resolve_zone(&shouted, &zones).expect("the theater zone should resolve");
    assert_eq!(zone.id.to_string(), THEATER);
}

#[test]
fn a_zone_that_matches_nothing_lists_the_lighting_zones_in_scene_order() {
    let error = resolve_zone("attic", &summaries())
        .expect_err("an unknown zone should be refused")
        .to_string();
    assert_eq!(
        error, "No zone matches 'attic'; zones: Default zone, Theater",
        "screens are not lighting zones"
    );
}

#[test]
fn a_part_of_a_name_is_refused_and_a_unique_one_is_suggested() {
    let zones = summaries();
    let error = resolve_zone("thea", &zones)
        .expect_err("a part of a name never selects a zone")
        .to_string();
    assert_eq!(
        error,
        "No zone matches 'thea' (did you mean 'Theater'?); zones: Default zone, Theater"
    );
    let error = resolve_zone("e", &zones)
        .expect_err("a part of both names selects nothing")
        .to_string();
    assert_eq!(error, "No zone matches 'e'; zones: Default zone, Theater");
}

fn summary(id: &str, name: &str) -> ZoneSummary {
    serde_json::from_value(json!({
        "id": id,
        "name": name,
        "role": "custom",
        "enabled": true,
        "brightness": 1.0,
        "member_count": 1,
        "effect": null
    }))
    .expect("zone fixture should decode")
}

#[test]
fn an_exact_name_wins_over_a_longer_name_that_contains_it() {
    let bed = "019a0000-0000-7000-8000-0000000000b1";
    let bedroom = "019a0000-0000-7000-8000-0000000000b2";
    let zones = [summary(bedroom, "Bedroom"), summary(bed, "Bed")];

    let picked = |query: &str| {
        resolve_zone(query, &zones)
            .map(|zone| zone.id.to_string())
            .map_err(|error| error.to_string())
    };
    assert_eq!(picked("bed").as_deref(), Ok(bed));
    assert_eq!(picked("BEDROOM").as_deref(), Ok(bedroom));
    assert_eq!(
        picked("bedr"),
        Err("No zone matches 'bedr' (did you mean 'Bedroom'?); zones: Bedroom, Bed".to_owned())
    );
    assert!(
        picked("room").is_err(),
        "with Bed gone, 'room' must not switch off the bedroom"
    );
}

#[test]
fn a_stored_name_with_stray_spaces_still_matches_exactly() {
    let desk = "019a0000-0000-7000-8000-0000000000d1";
    let zones = [
        summary("019a0000-0000-7000-8000-0000000000d2", "Desk Shelf"),
        summary(desk, "Desk "),
    ];
    assert_eq!(
        resolve_zone("Desk", &zones)
            .expect("'Desk ' is the zone named Desk")
            .id
            .to_string(),
        desk
    );
}

#[test]
fn a_screens_display_zone_is_refused_by_name_and_by_id() {
    let zones = summaries();
    for query in ["Ableton Push 2", "ableton push 2", PUSH_SCREEN] {
        let error = resolve_zone(query, &zones)
            .expect_err("a display zone is not a lighting zone")
            .to_string();
        assert!(error.contains("display zone"), "{query}: {error}");
    }
    assert!(
        resolve_zone("Lian Li", &zones).is_err(),
        "a part of a screen's name selects nothing"
    );
}

#[tokio::test]
async fn zones_list_json_gives_the_lighting_zones_of_the_list_route() -> Result<()> {
    let daemon = StandIn::start().await?;
    let rendered = daemon.json(&["zones", "list"]).await;
    daemon.stop().await?;

    let mut expected = zone_list();
    expected["items"] = json!([expected["items"][0], expected["items"][1]]);
    expected["total"] = json!(2);
    assert_eq!(rendered?, expected);
    Ok(())
}

#[tokio::test]
async fn zones_list_table_shows_what_each_zone_is_doing() -> Result<()> {
    let daemon = StandIn::start().await?;
    let output = daemon
        .run("table", &["--no-color", "zones", "list"])
        .await?;
    daemon.stop().await?;

    assert!(output.status.success());
    let table = String::from_utf8_lossy(&output.stdout);
    for cell in [
        "Theater",
        "on",
        "60%",
        "Bubble Garden",
        "Movie Night",
        "23",
        "73%",
        "59",
    ] {
        assert!(table.contains(cell), "missing {cell:?} in:\n{table}");
    }
    assert!(!table.contains("Push"), "screens stay out of the table");
    Ok(())
}

#[tokio::test]
async fn zones_show_prints_the_zone_summary() -> Result<()> {
    let daemon = StandIn::start().await?;
    let shown = daemon.json(&["zones", "show", "theater"]).await;
    daemon.stop().await?;

    assert_eq!(shown?, zone_list()["items"][1]);
    Ok(())
}

#[tokio::test]
async fn zones_on_off_and_set_patch_the_resolved_zone() -> Result<()> {
    let daemon = StandIn::start().await?;
    let off = daemon.json(&["zones", "off", "Theater"]).await?;
    daemon.json(&["zones", "on", THEATER]).await?;
    daemon
        .json(&[
            "zones",
            "set",
            "theater",
            "--brightness",
            "40",
            "--name",
            "Den",
        ])
        .await?;
    let writes = daemon.writes().await;
    daemon.stop().await?;

    assert_eq!(off["enabled"], false);
    let path = format!("/api/v1/scene/zones/{THEATER}");
    assert!(
        writes
            .iter()
            .all(|write| write.method == Method::PATCH && write.path == path)
    );
    assert_eq!(
        writes
            .iter()
            .map(|write| write.body.clone().unwrap_or_default())
            .collect::<Vec<_>>(),
        [
            json!({ "enabled": false }),
            json!({ "enabled": true }),
            json!({ "name": "Den", "brightness": 0.4 })
        ]
    );
    Ok(())
}

#[tokio::test]
async fn zones_set_needs_something_to_change() -> Result<()> {
    let daemon = StandIn::start().await?;
    let output = daemon.run("json", &["zones", "set", "theater"]).await?;
    let writes = daemon.writes().await;
    daemon.stop().await?;

    assert_eq!(output.status.code(), Some(2), "a usage error");
    assert!(writes.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_part_of_a_zone_name_changes_nothing() -> Result<()> {
    let daemon = StandIn::start().await?;
    let mut failures = Vec::new();
    for args in [
        &["zones", "off", "thea"][..],
        &["zones", "set", "thea", "--brightness", "10"],
        &["brightness", "set", "10", "--zone", "thea"],
        &["effects", "activate", "aurora", "--zone", "thea"],
        &["effects", "stop", "--zone", "thea"],
        &["effects", "reset", "--zone", "thea"],
    ] {
        let output = daemon.run("json", args).await?;
        failures.push((
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    let writes = daemon.writes().await;
    daemon.stop().await?;

    for (code, stderr) in failures {
        assert_eq!(code, Some(1), "{stderr}");
        assert!(stderr.contains("did you mean 'Theater'?"), "{stderr}");
    }
    assert!(writes.is_empty(), "nothing was sent: {writes:?}");
    Ok(())
}

#[tokio::test]
async fn an_unknown_or_display_zone_fails_before_anything_changes() -> Result<()> {
    let daemon = StandIn::start().await?;
    let unknown = daemon.run("json", &["zones", "off", "attic"]).await?;
    let screen = daemon
        .run(
            "json",
            &["effects", "activate", "aurora", "--zone", "Ableton Push 2"],
        )
        .await?;
    let writes = daemon.writes().await;
    daemon.stop().await?;

    assert_eq!(unknown.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&unknown.stderr);
    assert!(stderr.contains("No zone matches 'attic'"), "{stderr}");
    assert!(stderr.contains("Default zone, Theater"), "{stderr}");
    assert_eq!(screen.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&screen.stderr).contains("display zone"));
    assert!(writes.is_empty(), "nothing was sent: {writes:?}");
    Ok(())
}

#[tokio::test]
async fn brightness_with_a_zone_reads_and_sets_that_zone_only() -> Result<()> {
    let daemon = StandIn::start().await?;
    let read = daemon
        .json(&["brightness", "get", "--zone", "theater"])
        .await?;
    let plain = daemon
        .run("plain", &["brightness", "get", "--zone", "theater"])
        .await?;
    daemon
        .json(&["brightness", "set", "45", "--zone", "theater"])
        .await?;
    daemon.json(&["brightness", "set", "45"]).await?;
    let global = daemon.json(&["brightness", "get"]).await?;
    let writes = daemon.writes().await;
    daemon.stop().await?;

    assert_eq!(read, zone_list()["items"][1]);
    assert_eq!(String::from_utf8_lossy(&plain.stdout).trim(), "60");
    assert_eq!(global, json!({ "power": "running", "brightness": 0.45 }));
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0].path, format!("/api/v1/scene/zones/{THEATER}"));
    assert_eq!(writes[0].body, Some(json!({ "brightness": 0.45 })));
    assert_eq!(writes[1].path, "/api/v1/output");
    assert_eq!(writes[1].body, Some(json!({ "brightness": 0.45 })));
    Ok(())
}

#[tokio::test]
async fn effects_activate_and_stop_take_a_zone() -> Result<()> {
    let daemon = StandIn::start().await?;
    daemon
        .json(&["effects", "activate", "aurora", "--zone", "theater"])
        .await?;
    daemon.json(&["effects", "activate", "aurora"]).await?;
    daemon
        .json(&["effects", "stop", "--zone", "THEATER"])
        .await?;
    daemon.json(&["effects", "stop"]).await?;
    let writes = daemon.writes().await;
    daemon.stop().await?;

    let sent = writes
        .iter()
        .map(|write| (write.path.as_str(), write.body.clone().unwrap_or_default()))
        .collect::<Vec<_>>();
    assert_eq!(
        sent,
        [
            ("/api/v1/effects/aurora/apply", json!({ "zone": THEATER })),
            ("/api/v1/effects/aurora/apply", json!({})),
            ("/api/v1/scene/clear", json!({ "zone": THEATER })),
            ("/api/v1/scene/clear", json!({})),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn scene_commands_take_zones() -> Result<()> {
    let daemon = StandIn::start().await?;
    for args in [
        &["scenes", "create", "Movie Night", "--zone", "Theater"][..],
        &["scenes", "snapshot", "Movie Night", "--zone", "Theater"],
        &[
            "scenes",
            "activate",
            "Movie Night",
            "--zone",
            "Theater",
            "--zone",
            DEFAULT_ZONE,
        ],
        &["scenes", "deactivate", "--zone", "Theater"],
        &["scenes", "snapshot", "Movie Night"],
        &["scenes", "activate", "Movie Night"],
        &["scenes", "deactivate"],
    ] {
        daemon.json(args).await?;
    }
    let writes = daemon.writes().await;
    daemon.stop().await?;

    let zones = writes
        .iter()
        .map(|write| {
            let body = write.body.clone().unwrap_or_default();
            (write.path.as_str(), body.get("zones").cloned())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        zones,
        [
            ("/api/v1/scenes", Some(json!(["Theater"]))),
            ("/api/v1/scenes/snapshot", Some(json!(["Theater"]))),
            (
                "/api/v1/scenes/Movie%20Night/activate",
                Some(json!(["Theater", DEFAULT_ZONE]))
            ),
            ("/api/v1/scene/deactivate", Some(json!(["Theater"]))),
            ("/api/v1/scenes/snapshot", None),
            ("/api/v1/scenes/Movie%20Night/activate", None),
            ("/api/v1/scene/deactivate", None),
        ],
        "without --zone the request names none, which means every zone"
    );
    Ok(())
}

#[tokio::test]
async fn scenes_deactivate_takes_a_scene() -> Result<()> {
    let daemon = StandIn::start().await?;
    for args in [
        &["scenes", "deactivate"][..],
        &["scenes", "deactivate", "Movie Night"],
        &["scenes", "deactivate", "Movie Night", "--zone", "Theater"],
    ] {
        daemon.json(args).await?;
    }
    let plain = daemon
        .run("plain", &["scenes", "deactivate", "Movie Night"])
        .await?;
    let writes = daemon.writes().await;
    daemon.stop().await?;

    let bodies = writes[..3]
        .iter()
        .map(|write| write.body.clone().unwrap_or_default())
        .collect::<Vec<_>>();
    assert_eq!(
        bodies,
        [
            json!({}),
            json!({ "scene": "Movie Night" }),
            json!({ "scene": "Movie Night", "zones": ["Theater"] }),
        ]
    );
    let said = String::from_utf8_lossy(&plain.stdout);
    assert!(said.contains("Movie Night off"), "{said}");
    Ok(())
}

#[tokio::test]
async fn effects_patch_and_reset_edit_the_named_zones_effect() -> Result<()> {
    let daemon = StandIn::start().await?;
    daemon
        .json(&[
            "effects",
            "patch",
            "--zone",
            "theater",
            "--param",
            "speed=8.5",
        ])
        .await?;
    daemon
        .json(&["effects", "reset", "--zone", "theater"])
        .await?;
    daemon.json(&["effects", "reset"]).await?;
    let writes = daemon.writes().await;
    daemon.stop().await?;

    assert_eq!(
        writes
            .iter()
            .map(|write| (write.method.as_str(), write.path.as_str()))
            .collect::<Vec<_>>(),
        [
            (
                "PATCH",
                format!("/api/v1/scene/zones/{THEATER}/layers/{LAYER}/controls").as_str()
            ),
            (
                "PUT",
                format!("/api/v1/scene/zones/{THEATER}/layers/{LAYER}").as_str()
            ),
            (
                "PUT",
                format!("/api/v1/scene/zones/{DEFAULT_ZONE}/layers/{LAYER}").as_str()
            ),
        ]
    );
    assert_eq!(
        writes[0]
            .body
            .as_ref()
            .map(|body| body["values"]["speed"].clone()),
        Some(json!({ "kind": "float", "value": 8.5 }))
    );
    Ok(())
}
