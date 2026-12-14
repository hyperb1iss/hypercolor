use std::net::{IpAddr, Ipv4Addr};

use hypercolor_app::{
    state::{AppState, EffectInfo, SceneInfo, ServerEntry, ZoneInfo},
    supervisor::SupervisorFailure,
    tray::icons::{IconState, icon_state_for, icon_state_for_with_supervisor},
    tray::menu::{
        MenuAction, MenuEntry, action_for_menu_id, ids, menu_model, menu_model_with_supervisor,
    },
    tray::tooltip_text,
};
use hypercolor_types::api::system::DaemonStartupPhase;
use hypercolor_types::server::{DiscoveredServer, ServerIdentity};

#[test]
fn icon_state_falls_back_to_disconnected_when_not_connected() {
    let state = AppState::disconnected();
    assert_eq!(icon_state_for(&state), IconState::Disconnected);
    assert_eq!(
        icon_state_for_with_supervisor(&state, false),
        IconState::Disconnected
    );
}

#[test]
fn icon_state_active_when_connected_and_running() {
    let mut state = AppState::disconnected();
    state.connected = true;
    state.paused = false;
    assert_eq!(icon_state_for(&state), IconState::Active);
}

#[test]
fn icon_state_paused_when_paused_flag_set() {
    let mut state = AppState::disconnected();
    state.connected = true;
    state.paused = true;
    assert_eq!(icon_state_for(&state), IconState::Paused);
}

#[test]
fn icon_state_error_when_supervisor_permanently_failed() {
    // The Error state overrides everything else — even a "connected,
    // running" daemon shows Error if the supervisor has given up trying
    // to keep it alive (the tooltip and panel will explain why).
    let mut state = AppState::disconnected();
    state.connected = true;
    state.paused = false;
    assert_eq!(
        icon_state_for_with_supervisor(&state, true),
        IconState::Error
    );
}

#[test]
fn disconnected_menu_contains_app_actions() {
    let entries = menu_model(&AppState::disconnected());

    assert_item(&entries, "header", "Hypercolor (Disconnected)", false);
    assert_item(
        &entries,
        "status_disconnected",
        "Hypercolor isn't responding",
        false,
    );
    assert_item(&entries, ids::SHOW_WINDOW, "Show Window", true);
    assert_item(&entries, ids::OPEN_WEB_UI, "Open Web UI", true);
    assert_item(&entries, ids::OPEN_LOGS_FOLDER, "Open Logs Folder", true);
    assert_item(
        &entries,
        ids::OPEN_USER_EFFECTS_FOLDER,
        "Open User Effects Folder",
        true,
    );
    assert_item(
        &entries,
        ids::EXPORT_DIAGNOSTICS,
        "Export Diagnostics",
        true,
    );
    assert_item(&entries, ids::SETTINGS, "Settings", true);
    assert_item(&entries, ids::QUIT, "Quit", true);
}

#[test]
fn one_peer_offers_a_way_there_and_back_even_when_disconnected() {
    let mut state = connected_state();
    state.servers.truncate(1);
    state.active_server = None;
    let entries = menu_model(&state);
    let servers = find_submenu(&entries, "Servers");
    assert_item(servers, ids::DEFAULT_SERVER, "● Default Server", true);
    assert_item(servers, "server:0", "desk-pc (127.0.0.1)", true);
    assert_eq!(
        action_for_menu_id(ids::DEFAULT_SERVER),
        Some(MenuAction::UseDefaultServer)
    );

    state.connected = false;
    let entries = menu_model(&state);
    let servers = find_submenu(&entries, "Servers");
    assert_item(servers, ids::DEFAULT_SERVER, "Default Server", true);
    assert_item(servers, ids::REFRESH_SERVERS, "Refresh Servers", true);
}

#[test]
fn connected_menu_contains_dynamic_entries() {
    let entries = menu_model(&connected_state());

    assert_item(&entries, "header", "Hypercolor", false);
    assert_item(&entries, "active_effect", "\u{25b6} Aurora Borealis", false);
    assert_item(&entries, "active_scene", "Scene: Movie Night [snap]", false);
    let brightness = find_submenu(&entries, "Brightness (80%)");
    // The current preset (matches state.brightness=80) is the disabled marker.
    assert_item(brightness, "brightness:75", "  75%", true);
    // 100% is enabled (it's not the current value).
    assert_item(brightness, "brightness:100", "  100%", true);
    assert_no_item(&entries, ids::PAUSE_OUTPUT);
    assert_item(&entries, ids::RESUME_OUTPUT, "Resume", true);
    assert_item(&entries, ids::STOP_EFFECT, "Stop Effect", true);

    let effects = find_submenu(&entries, "Effects");
    assert_item(effects, "effect:aurora", "Aurora Borealis", true);
    assert_item(effects, "effect:wave", "Color Wave", true);

    let scenes = find_submenu(&entries, "Scenes");
    assert_item(scenes, "scene:movie", "Movie Night", true);

    let servers = find_submenu(&entries, "Servers");
    assert_item(servers, "server:0", "\u{25cf} desk-pc (127.0.0.1)", true);
    assert_item(
        servers,
        "server:1",
        "laptop (127.0.0.2) (Key required)",
        true,
    );
    assert_item(servers, ids::REFRESH_SERVERS, "Refresh Servers", true);
}

#[test]
fn connected_menu_hides_stop_effect_without_active_effect() {
    let mut state = connected_state();
    state.active_effect = None;

    let entries = menu_model(&state);

    assert_item(&entries, "active_effect", "No effect active", false);
    assert_no_item(&entries, ids::STOP_EFFECT);
}

#[test]
fn running_connected_menu_offers_reversible_pause() {
    let mut state = connected_state();
    state.paused = false;

    let entries = menu_model(&state);

    assert_item(&entries, ids::PAUSE_OUTPUT, "Pause", true);
    assert_no_item(&entries, ids::RESUME_OUTPUT);
}

#[test]
fn menu_ids_map_to_app_actions() {
    assert_eq!(
        action_for_menu_id(ids::SHOW_WINDOW),
        Some(MenuAction::ShowWindow)
    );
    assert_eq!(
        action_for_menu_id(ids::OPEN_WEB_UI),
        Some(MenuAction::OpenWebUi)
    );
    assert_eq!(
        action_for_menu_id(ids::OPEN_LOGS_FOLDER),
        Some(MenuAction::OpenLogsFolder)
    );
    assert_eq!(
        action_for_menu_id(ids::OPEN_USER_EFFECTS_FOLDER),
        Some(MenuAction::OpenUserEffectsFolder)
    );
    assert_eq!(
        action_for_menu_id(ids::SETTINGS),
        Some(MenuAction::Settings)
    );
    assert_eq!(action_for_menu_id(ids::QUIT), Some(MenuAction::Quit));
    assert_eq!(
        action_for_menu_id(ids::RETRY_DAEMON),
        Some(MenuAction::RetryDaemon)
    );
    assert_eq!(
        action_for_menu_id(ids::PAUSE_OUTPUT),
        Some(MenuAction::SetPaused(true))
    );
    assert_eq!(
        action_for_menu_id(ids::RESUME_OUTPUT),
        Some(MenuAction::SetPaused(false))
    );
    assert_eq!(
        action_for_menu_id("effect:aurora"),
        Some(MenuAction::ApplyEffect("aurora".to_owned()))
    );
    assert_eq!(
        action_for_menu_id("scene:movie"),
        Some(MenuAction::ActivateScene("movie".to_owned()))
    );
    assert_eq!(
        action_for_menu_id("server:2"),
        Some(MenuAction::SwitchServer(2))
    );
    assert_eq!(action_for_menu_id("server:not-a-number"), None);
    assert_eq!(action_for_menu_id("active_effect"), None);
}

fn connected_state() -> AppState {
    AppState {
        connected: true,
        running: true,
        paused: true,
        brightness: 80,
        active_effect: Some(EffectInfo {
            id: "aurora".to_owned(),
            name: "Aurora Borealis".to_owned(),
        }),
        zones: Vec::new(),
        active_scene_name: Some("Movie Night".to_owned()),
        scene_snapshot_locked: true,
        device_count: 2,
        effects: vec![
            EffectInfo {
                id: "aurora".to_owned(),
                name: "Aurora Borealis".to_owned(),
            },
            EffectInfo {
                id: "wave".to_owned(),
                name: "Color Wave".to_owned(),
            },
        ],
        scenes: vec![SceneInfo {
            id: "movie".to_owned(),
            name: "Movie Night".to_owned(),
        }],
        server_identity: None,
        servers: vec![
            server_entry(0, "desk-pc", false, true),
            server_entry(1, "laptop", true, false),
        ],
        active_server: Some(0),
    }
}

fn server_entry(index: u8, name: &str, auth_required: bool, has_api_key: bool) -> ServerEntry {
    ServerEntry {
        server: DiscoveredServer {
            identity: ServerIdentity {
                instance_id: format!("server-{index}"),
                instance_name: name.to_owned(),
                version: "0.1.0".to_owned(),
            },
            host: IpAddr::V4(Ipv4Addr::new(127, 0, 0, index + 1)),
            port: 9420,
            device_count: Some(1),
            auth_required,
        },
        has_api_key,
    }
}

fn find_submenu<'a>(entries: &'a [MenuEntry], label: &str) -> &'a [MenuEntry] {
    entries
        .iter()
        .find_map(|entry| match entry {
            MenuEntry::Submenu(submenu) if submenu.label == label => {
                Some(submenu.entries.as_slice())
            }
            _ => None,
        })
        .expect("submenu should exist")
}

fn assert_item(entries: &[MenuEntry], id: &str, label: &str, enabled: bool) {
    let item = entries
        .iter()
        .find_map(|entry| match entry {
            MenuEntry::Item(item) if item.id == id => Some(item),
            _ => None,
        })
        .expect("item should exist");

    assert_eq!(item.label, label);
    assert_eq!(item.enabled, enabled);
}

fn assert_check(entries: &[MenuEntry], id: &str, label: &str, checked: bool) {
    let item = entries
        .iter()
        .find_map(|entry| match entry {
            MenuEntry::Item(item) if item.id == id => Some(item),
            _ => None,
        })
        .expect("check item should exist");

    assert_eq!(item.label, label);
    assert!(item.enabled);
    assert_eq!(item.checked, Some(checked));
}

fn has_submenu(entries: &[MenuEntry], label: &str) -> bool {
    entries
        .iter()
        .any(|entry| matches!(entry, MenuEntry::Submenu(submenu) if submenu.label == label))
}

fn assert_no_item(entries: &[MenuEntry], id: &str) {
    let has_item = entries.iter().any(|entry| match entry {
        MenuEntry::Item(item) => item.id == id,
        MenuEntry::Submenu(submenu) => submenu.entries.iter().any(|entry| match entry {
            MenuEntry::Item(item) => item.id == id,
            MenuEntry::Submenu(_) | MenuEntry::Separator => false,
        }),
        MenuEntry::Separator => false,
    });

    assert!(!has_item);
}

#[test]
fn a_failed_supervisor_offers_retry_whether_or_not_a_daemon_answers() {
    assert_no_item(&menu_model(&AppState::disconnected()), ids::RETRY_DAEMON);
    assert_no_item(
        &menu_model_with_supervisor(&connected_state(), false),
        ids::RETRY_DAEMON,
    );

    for state in [AppState::disconnected(), connected_state()] {
        let entries = menu_model_with_supervisor(&state, true);
        assert_item(&entries, ids::RETRY_DAEMON, "Restart Hypercolor", true);
        assert_item(&entries, ids::QUIT, "Quit", true);
    }
}

#[test]
fn the_tooltip_names_the_phase_a_failed_startup_reached() {
    let failure = SupervisorFailure {
        restarts: 5,
        startup_phase: Some(DaemonStartupPhase::StartingRenderThread),
    };
    let tooltip = tooltip_text(&connected_state(), Some(&failure));
    assert!(
        tooltip.contains("stopped at: starting render thread"),
        "{tooltip}"
    );
    assert!(tooltip.contains("Restart Hypercolor"), "{tooltip}");
    // Windows truncates tray tooltips past 127 UTF-16 units.
    assert!(tooltip.encode_utf16().count() <= 127, "{tooltip}");

    let phaseless = tooltip_text(
        &AppState::disconnected(),
        Some(&SupervisorFailure {
            restarts: 5,
            startup_phase: None,
        }),
    );
    assert!(phaseless.contains("Restart Hypercolor"), "{phaseless}");
    assert!(phaseless.encode_utf16().count() <= 127, "{phaseless}");

    assert_eq!(
        tooltip_text(&AppState::disconnected(), None),
        "Hypercolor - Disconnected"
    );
}

const DESK: &str = "0198c5b6-4444-7000-8000-00000000000a";
const THEATER: &str = "0198c5b6-4444-7000-8000-00000000000b";

fn zone(id: &str, name: &str, primary: bool, enabled: bool, brightness: u8) -> ZoneInfo {
    ZoneInfo {
        id: id.to_owned(),
        name: name.to_owned(),
        primary,
        enabled,
        brightness,
        effect: None,
    }
}

#[test]
fn one_led_zone_has_no_zones_menu() {
    let mut state = connected_state();
    assert!(!has_submenu(&menu_model(&state), "Zones"));

    state.zones = vec![zone(DESK, "Default zone", true, true, 100)];
    assert!(!has_submenu(&menu_model(&state), "Zones"));
}

#[test]
fn two_led_zones_get_power_checks_and_brightness_presets() {
    let mut state = connected_state();
    state.zones = vec![
        zone(DESK, "Default zone", true, true, 73),
        zone(THEATER, "Theater", false, false, 75),
    ];

    let entries = menu_model(&state);
    // The global brightness and pause stay where they were.
    assert!(has_submenu(&entries, "Brightness (80%)"));
    assert_item(&entries, ids::RESUME_OUTPUT, "Resume", true);

    let zones = find_submenu(&entries, "Zones");
    assert_check(zones, &format!("zone_off:{DESK}"), "Default zone", true);
    assert_check(zones, &format!("zone_on:{THEATER}"), "Theater", false);

    let desk = find_submenu(zones, "Default zone Brightness (73%)");
    assert_eq!(desk.len(), 5);
    assert_item(desk, &format!("zone_brightness:{DESK}:75"), "  75%", true);
    assert_item(desk, &format!("zone_brightness:{DESK}:0"), "  0%", true);

    let theater = find_submenu(zones, "Theater Brightness (75%)");
    assert_item(
        theater,
        &format!("zone_brightness:{THEATER}:75"),
        "\u{25cf} 75%",
        false,
    );
    assert_item(
        theater,
        &format!("zone_brightness:{THEATER}:100"),
        "  100%",
        true,
    );
}

#[test]
fn the_zones_menu_follows_zone_changes() {
    let mut state = connected_state();
    state.zones = vec![
        zone(DESK, "Default zone", true, true, 100),
        zone(THEATER, "Theater", false, true, 100),
    ];
    let before = menu_model(&state);
    assert_check(
        find_submenu(&before, "Zones"),
        &format!("zone_off:{THEATER}"),
        "Theater",
        true,
    );

    state.zones[1].name = "Cinema".to_owned();
    state.zones[1].enabled = false;
    state.zones[1].brightness = 50;
    let after = menu_model(&state);
    let zones = find_submenu(&after, "Zones");
    assert_check(zones, &format!("zone_on:{THEATER}"), "Cinema", false);
    assert!(has_submenu(zones, "Cinema Brightness (50%)"));
    assert_no_item(zones, &format!("zone_off:{THEATER}"));

    state.zones.pop();
    assert!(!has_submenu(&menu_model(&state), "Zones"));
}

#[test]
fn zone_menu_ids_map_to_zone_actions() {
    assert_eq!(
        action_for_menu_id(&format!("zone_on:{THEATER}")),
        Some(MenuAction::SetZoneEnabled {
            zone_id: THEATER.to_owned(),
            enabled: true,
        })
    );
    assert_eq!(
        action_for_menu_id(&format!("zone_off:{DESK}")),
        Some(MenuAction::SetZoneEnabled {
            zone_id: DESK.to_owned(),
            enabled: false,
        })
    );
    assert_eq!(
        action_for_menu_id(&format!("zone_brightness:{THEATER}:25")),
        Some(MenuAction::SetZoneBrightness {
            zone_id: THEATER.to_owned(),
            percent: 25,
        })
    );
    assert_eq!(
        action_for_menu_id(&format!("zone_brightness:{THEATER}:101")),
        None
    );
    assert_eq!(action_for_menu_id("zone_brightness:50"), None);
    assert_eq!(action_for_menu_id("zone_on:"), None);
}
