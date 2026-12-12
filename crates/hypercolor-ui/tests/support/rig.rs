//! A rig of three zones with several scenes on, as the live document
//! describes it.

#![allow(dead_code, reason = "each test binary uses a subset of the rig")]

use hypercolor_types::api::scene::SceneDocument;
use hypercolor_types::api::scenes::SceneSummary;
use hypercolor_types::scene::{SceneMutationMode, ZoneId};

pub const DEFAULT: &str = "00000000-0000-0000-0000-000000000000";
pub const MOVIE: &str = "33333333-3333-4333-8333-333333333333";
pub const EVENING: &str = "44444444-4444-4444-8444-444444444444";

pub const DESK: &str = "aaaaaaaa-0000-4000-8000-000000000001";
pub const SHELF: &str = "aaaaaaaa-0000-4000-8000-000000000002";
pub const THEATER: &str = "aaaaaaaa-0000-4000-8000-000000000003";

pub const LCD: &str = "bbbbbbbb-0000-4000-8000-000000000001";
pub const LCD_TWO: &str = "bbbbbbbb-0000-4000-8000-000000000002";

/// The scene a zone shows, by id, and whether that scene is locked.
#[derive(Clone, Copy)]
pub enum Shows {
    Live(&'static str),
    Locked(&'static str),
}

fn scene_name(id: &str) -> &'static str {
    match id {
        MOVIE => "Movie Night",
        EVENING => "Evening",
        _ => "Default",
    }
}

impl Shows {
    fn to_json(self) -> serde_json::Value {
        let (id, mode) = match self {
            Self::Live(id) => (id, "live"),
            Self::Locked(id) => (id, "snapshot"),
        };
        serde_json::json!({ "id": id, "name": scene_name(id), "mutation_mode": mode })
    }
}

fn zone_json(id: &str, shows: Shows) -> serde_json::Value {
    let (name, role, color) = match id {
        DESK => ("Desk", "primary", "#e135ff"),
        SHELF => ("Shelf", "custom", "#80ffea"),
        THEATER => ("Theater", "custom", "#ff6ac1"),
        other => (other, "custom", "#ffffff"),
    };
    serde_json::json!({
        "id": id, "name": name, "role": role, "color": color,
        "enabled": true, "brightness": 1.0, "members": [], "layers": [],
        "scene": shows.to_json(),
    })
}

/// The live document with `top` put on last, over `zones` in rig order. Its
/// own mode is the one `top` has in the zones that show it.
pub fn live(top: &str, zones: &[(&str, Shows)]) -> SceneDocument {
    let locked = zones
        .iter()
        .any(|(_, shows)| matches!(shows, Shows::Locked(id) if *id == top));
    serde_json::from_value(serde_json::json!({
        "id": top,
        "name": scene_name(top),
        "kind": if top == DEFAULT { "ephemeral" } else { "named" },
        "is_default": top == DEFAULT,
        "mutation_mode": if locked { "snapshot" } else { "live" },
        "revision": 1,
        "zones": zones.iter().map(|(id, shows)| zone_json(id, *shows)).collect::<Vec<_>>(),
    }))
    .expect("valid scene document")
}

/// A rig whose one zone shows `shows`.
pub fn live_one_zone(shows: Shows) -> SceneDocument {
    let (Shows::Live(top) | Shows::Locked(top)) = shows;
    live(top, &[(DESK, shows)])
}

/// Every zone of the rig shows `shows`.
pub fn live_everywhere(shows: Shows) -> SceneDocument {
    let (Shows::Live(top) | Shows::Locked(top)) = shows;
    live(top, &[(DESK, shows), (SHELF, shows), (THEATER, shows)])
}

/// `scene` with a screen on the rig, as the daemon lists one: a display
/// zone that names the scene the screen shows.
pub fn with_screen(mut scene: SceneDocument, device_id: &str, shows: Shows) -> SceneDocument {
    let view = serde_json::json!({
        "id": device_id, "name": "Pump LCD", "role": "display",
        "enabled": true, "brightness": 1.0, "members": [], "layers": [],
        "display_target": { "device_id": device_id },
        "scene": shows.to_json(),
    });
    scene
        .zones
        .push(serde_json::from_value(view).expect("valid display zone"));
    scene
}

/// A saved scene as the library lists it, for the zones it covers.
pub fn summary(id: &str, mutation_mode: SceneMutationMode, covers: &[&str]) -> SceneSummary {
    SceneSummary {
        id: id.to_owned(),
        name: scene_name(id).to_owned(),
        description: None,
        enabled: true,
        priority: 0,
        mutation_mode,
        layout_id: None,
        activation_brightness: None,
        covers: covers.iter().map(|id| zone_id(id)).collect(),
        active_zones: Vec::new(),
    }
}

fn zone_id(id: &str) -> ZoneId {
    ZoneId(id.parse().expect("a uuid"))
}
