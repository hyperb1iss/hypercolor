//! Tray menu construction for the unified desktop app.
//!
//! The menu is represented as a pure model first so state-dependent behavior
//! can be tested without creating a native Tauri runtime.

use tauri::{
    Manager, Runtime,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
};

use crate::state::{AppState, ZoneInfo};

/// Well-known menu item IDs for dispatching click events.
pub mod ids {
    pub const SHOW_WINDOW: &str = "show_window";
    pub const OPEN_WEB_UI: &str = "open_web_ui";
    pub const OPEN_LOGS_FOLDER: &str = "open_logs_folder";
    pub const OPEN_USER_EFFECTS_FOLDER: &str = "open_user_effects_folder";
    pub const EXPORT_DIAGNOSTICS: &str = "export_diagnostics";
    pub const SETTINGS: &str = "settings";
    pub const PAUSE_OUTPUT: &str = "pause_output";
    pub const RESUME_OUTPUT: &str = "resume_output";
    pub const DEFAULT_SERVER: &str = "default_server";
    pub const REFRESH_SERVERS: &str = "refresh_servers";
    pub const STOP_EFFECT: &str = "stop_effect";
    pub const RETRY_DAEMON: &str = "retry_daemon";
    pub const QUIT: &str = "quit";

    /// Prefix for dynamically generated effect menu items.
    pub const EFFECT_PREFIX: &str = "effect:";

    /// Prefix for dynamically generated scene menu items.
    pub const SCENE_PREFIX: &str = "scene:";

    /// Prefix for dynamically generated server items.
    pub const SERVER_PREFIX: &str = "server:";

    /// Prefix for dynamically generated brightness preset items.
    /// Suffix is the target percent (0/25/50/75/100).
    pub const BRIGHTNESS_PREFIX: &str = "brightness:";

    /// Prefix for a zone's power item while the zone is off; clicking it
    /// turns the zone on. Suffix is the zone id.
    pub const ZONE_ON_PREFIX: &str = "zone_on:";

    /// Prefix for a zone's power item while the zone is on; clicking it
    /// turns the zone off. Suffix is the zone id.
    pub const ZONE_OFF_PREFIX: &str = "zone_off:";

    /// Prefix for a zone's brightness preset items. Suffix is
    /// `<zone id>:<percent>`.
    pub const ZONE_BRIGHTNESS_PREFIX: &str = "zone_brightness:";
}

/// Brightness preset percentages exposed in the tray submenu.
pub const BRIGHTNESS_PRESETS: [u8; 5] = [0, 25, 50, 75, 100];

/// Action represented by a native menu item ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    ShowWindow,
    OpenWebUi,
    OpenLogsFolder,
    OpenUserEffectsFolder,
    ExportDiagnostics,
    Settings,
    SetPaused(bool),
    UseDefaultServer,
    RefreshServers,
    StopEffect,
    RetryDaemon,
    Quit,
    ApplyEffect(String),
    ActivateScene(String),
    SwitchServer(usize),
    SetBrightness(u8),
    SetZoneEnabled { zone_id: String, enabled: bool },
    SetZoneBrightness { zone_id: String, percent: u8 },
}

/// Platform-neutral tray menu description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// A clickable or disabled menu item.
    Item(MenuItemModel),
    /// A nested submenu.
    Submenu(SubmenuModel),
    /// A visual separator.
    Separator,
}

/// Platform-neutral menu item description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItemModel {
    /// Stable ID emitted by native menu events.
    pub id: String,
    /// Visible item label.
    pub label: String,
    /// Whether the user can activate the item.
    pub enabled: bool,
    /// `Some` for a checkable item, carrying whether it is checked.
    pub checked: Option<bool>,
}

/// Platform-neutral submenu description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmenuModel {
    /// Visible submenu label.
    pub label: String,
    /// Child entries.
    pub entries: Vec<MenuEntry>,
}

impl MenuItemModel {
    fn new(id: impl Into<String>, label: impl Into<String>, enabled: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            enabled,
            checked: None,
        }
    }
}

impl SubmenuModel {
    fn new(label: impl Into<String>, entries: Vec<MenuEntry>) -> Self {
        Self {
            label: label.into(),
            entries,
        }
    }
}

/// Build the platform-neutral menu model for the current application state.
#[must_use]
pub fn menu_model(state: &AppState) -> Vec<MenuEntry> {
    menu_model_with_supervisor(state, false)
}

/// Build the menu model with supervisor visibility.
///
/// `supervisor_failed` is sourced from
/// `SupervisorState::permanent_failure()`; when true the menu offers a
/// Restart Hypercolor action that restarts supervision.
#[must_use]
pub fn menu_model_with_supervisor(state: &AppState, supervisor_failed: bool) -> Vec<MenuEntry> {
    let mut entries = Vec::new();

    let header_text = if state.connected {
        "Hypercolor"
    } else {
        "Hypercolor (Disconnected)"
    };
    entries.push(item("header", header_text, false));
    entries.push(MenuEntry::Separator);

    if supervisor_failed {
        entries.push(item(ids::RETRY_DAEMON, "Restart Hypercolor", true));
        entries.push(MenuEntry::Separator);
    }

    if state.connected {
        build_connected_entries(&mut entries, state);
    } else {
        build_disconnected_entries(&mut entries, state);
    }

    entries.push(MenuEntry::Separator);
    entries.push(item(ids::QUIT, "Quit", true));

    entries
}

/// Build the complete Tauri tray menu for the current application state.
///
/// # Errors
///
/// Returns a Tauri error if native menu construction fails.
pub fn build_menu<R, M>(
    manager: &M,
    state: &AppState,
    supervisor_failed: bool,
) -> tauri::Result<Menu<R>>
where
    R: Runtime,
    M: Manager<R>,
{
    let menu = Menu::new(manager)?;

    for entry in menu_model_with_supervisor(state, supervisor_failed) {
        append_entry(manager, &menu, &entry)?;
    }

    Ok(menu)
}

/// Resolve a native menu item ID into an app action.
#[must_use]
pub fn action_for_menu_id(id: &str) -> Option<MenuAction> {
    match id {
        ids::SHOW_WINDOW => Some(MenuAction::ShowWindow),
        ids::OPEN_WEB_UI => Some(MenuAction::OpenWebUi),
        ids::OPEN_LOGS_FOLDER => Some(MenuAction::OpenLogsFolder),
        ids::OPEN_USER_EFFECTS_FOLDER => Some(MenuAction::OpenUserEffectsFolder),
        ids::EXPORT_DIAGNOSTICS => Some(MenuAction::ExportDiagnostics),
        ids::SETTINGS => Some(MenuAction::Settings),
        ids::PAUSE_OUTPUT => Some(MenuAction::SetPaused(true)),
        ids::RESUME_OUTPUT => Some(MenuAction::SetPaused(false)),
        ids::DEFAULT_SERVER => Some(MenuAction::UseDefaultServer),
        ids::REFRESH_SERVERS => Some(MenuAction::RefreshServers),
        ids::STOP_EFFECT => Some(MenuAction::StopEffect),
        ids::RETRY_DAEMON => Some(MenuAction::RetryDaemon),
        ids::QUIT => Some(MenuAction::Quit),
        other => dynamic_action_for_menu_id(other),
    }
}

fn dynamic_action_for_menu_id(id: &str) -> Option<MenuAction> {
    if let Some(percent) = id.strip_prefix(ids::BRIGHTNESS_PREFIX) {
        return percent.parse::<u8>().ok().map(MenuAction::SetBrightness);
    }
    if let Some(zone_id) = id.strip_prefix(ids::ZONE_ON_PREFIX) {
        return zone_action(zone_id, |zone_id| MenuAction::SetZoneEnabled {
            zone_id,
            enabled: true,
        });
    }
    if let Some(zone_id) = id.strip_prefix(ids::ZONE_OFF_PREFIX) {
        return zone_action(zone_id, |zone_id| MenuAction::SetZoneEnabled {
            zone_id,
            enabled: false,
        });
    }
    if let Some(rest) = id.strip_prefix(ids::ZONE_BRIGHTNESS_PREFIX) {
        let (zone_id, percent) = rest.rsplit_once(':')?;
        let percent = percent
            .parse::<u8>()
            .ok()
            .filter(|percent| *percent <= 100)?;
        return zone_action(zone_id, |zone_id| MenuAction::SetZoneBrightness {
            zone_id,
            percent,
        });
    }
    if let Some(effect_id) = id.strip_prefix(ids::EFFECT_PREFIX) {
        return Some(MenuAction::ApplyEffect(effect_id.to_owned()));
    }
    if let Some(scene_id) = id.strip_prefix(ids::SCENE_PREFIX) {
        return Some(MenuAction::ActivateScene(scene_id.to_owned()));
    }
    id.strip_prefix(ids::SERVER_PREFIX)
        .and_then(|index| index.parse::<usize>().ok())
        .map(MenuAction::SwitchServer)
}

fn zone_action(zone_id: &str, action: impl FnOnce(String) -> MenuAction) -> Option<MenuAction> {
    (!zone_id.is_empty()).then(|| action(zone_id.to_owned()))
}

fn build_connected_entries(entries: &mut Vec<MenuEntry>, state: &AppState) {
    let effect_label = match &state.active_effect {
        Some(effect) => format!("\u{25b6} {}", effect.name),
        None => "No effect active".to_owned(),
    };
    entries.push(item("active_effect", effect_label, false));

    if let Some(scene_name) = &state.active_scene_name {
        let scene_suffix = if state.scene_snapshot_locked {
            " [snap]"
        } else {
            ""
        };
        entries.push(item(
            "active_scene",
            format!("Scene: {scene_name}{scene_suffix}"),
            false,
        ));
    }

    entries.push(MenuEntry::Separator);

    if !state.effects.is_empty() {
        entries.push(MenuEntry::Submenu(SubmenuModel::new(
            "Effects",
            state
                .effects
                .iter()
                .map(|effect| {
                    item(
                        format!("{}{}", ids::EFFECT_PREFIX, effect.id),
                        effect.name.clone(),
                        true,
                    )
                })
                .collect(),
        )));
    }

    if !state.scenes.is_empty() {
        entries.push(MenuEntry::Submenu(SubmenuModel::new(
            "Scenes",
            state
                .scenes
                .iter()
                .map(|scene| {
                    item(
                        format!("{}{}", ids::SCENE_PREFIX, scene.id),
                        scene.name.clone(),
                        true,
                    )
                })
                .collect(),
        )));
    }

    if should_show_servers_menu(state) {
        entries.push(servers_submenu(state));
    }

    entries.push(MenuEntry::Separator);
    entries.push(brightness_submenu(state));
    if state.has_multiple_zones() {
        entries.push(zones_submenu(&state.zones));
    }

    if state.paused {
        entries.push(item(ids::RESUME_OUTPUT, "Resume", true));
    } else {
        entries.push(item(ids::PAUSE_OUTPUT, "Pause", true));
    }

    if state.active_effect.is_some() {
        entries.push(item(ids::STOP_EFFECT, "Stop Effect", true));
    }

    entries.push(MenuEntry::Separator);
    build_app_entries(entries);
}

fn build_disconnected_entries(entries: &mut Vec<MenuEntry>, state: &AppState) {
    entries.push(item(
        "status_disconnected",
        "Hypercolor isn't responding",
        false,
    ));
    entries.push(MenuEntry::Separator);

    if should_show_servers_menu(state) {
        entries.push(servers_submenu(state));
        entries.push(MenuEntry::Separator);
    }

    build_app_entries(entries);
}

fn build_app_entries(entries: &mut Vec<MenuEntry>) {
    entries.push(item(ids::SHOW_WINDOW, "Show Window", true));
    entries.push(item(ids::OPEN_WEB_UI, "Open Web UI", true));
    entries.push(item(ids::OPEN_LOGS_FOLDER, "Open Logs Folder", true));
    entries.push(item(
        ids::OPEN_USER_EFFECTS_FOLDER,
        "Open User Effects Folder",
        true,
    ));
    entries.push(item(ids::EXPORT_DIAGNOSTICS, "Export Diagnostics", true));
    entries.push(item(ids::SETTINGS, "Settings", true));
}

fn brightness_submenu(state: &AppState) -> MenuEntry {
    let current = state.brightness;
    let label = format!("Brightness ({current}%)");
    MenuEntry::Submenu(SubmenuModel::new(
        label,
        brightness_presets(current, |percent| {
            format!("{}{percent}", ids::BRIGHTNESS_PREFIX)
        }),
    ))
}

/// The preset list every brightness submenu shares: one item per preset,
/// the current value marked and disabled.
fn brightness_presets(current: u8, id_for: impl Fn(u8) -> String) -> Vec<MenuEntry> {
    BRIGHTNESS_PRESETS
        .iter()
        .map(|&percent| {
            let active = percent == current;
            let prefix = if active { "\u{25cf} " } else { "  " };
            item(id_for(percent), format!("{prefix}{percent}%"), !active)
        })
        .collect()
}

/// Per-zone power and brightness, for a scene with two or more LED zones:
/// one check item per zone (checked means on, a click flips it), then
/// each zone's brightness presets in the global brightness menu's style.
fn zones_submenu(zones: &[ZoneInfo]) -> MenuEntry {
    let mut entries: Vec<MenuEntry> = zones
        .iter()
        .map(|zone| {
            let prefix = if zone.enabled {
                ids::ZONE_OFF_PREFIX
            } else {
                ids::ZONE_ON_PREFIX
            };
            MenuEntry::Item(MenuItemModel {
                checked: Some(zone.enabled),
                ..MenuItemModel::new(format!("{prefix}{}", zone.id), zone.name.clone(), true)
            })
        })
        .collect();
    entries.push(MenuEntry::Separator);
    entries.extend(zones.iter().map(|zone| {
        MenuEntry::Submenu(SubmenuModel::new(
            format!("{} Brightness ({}%)", zone.name, zone.brightness),
            brightness_presets(zone.brightness, |percent| {
                format!("{}{}:{percent}", ids::ZONE_BRIGHTNESS_PREFIX, zone.id)
            }),
        ))
    }));
    MenuEntry::Submenu(SubmenuModel::new("Zones", entries))
}

fn servers_submenu(state: &AppState) -> MenuEntry {
    let mut entries = state
        .servers
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let active_prefix = if state.active_server == Some(index) {
                "\u{25cf} "
            } else {
                ""
            };
            let key_suffix = if entry.server.auth_required && !entry.has_api_key {
                " (Key required)"
            } else {
                ""
            };
            let label = format!(
                "{active_prefix}{} ({}){key_suffix}",
                entry.server.identity.instance_name, entry.server.host
            );
            item(format!("{}{}", ids::SERVER_PREFIX, index), label, true)
        })
        .collect::<Vec<_>>();

    let label = if state.connected && state.active_server.is_none() {
        "● Default Server"
    } else {
        "Default Server"
    };
    entries.insert(0, item(ids::DEFAULT_SERVER, label, true));
    entries.push(MenuEntry::Separator);
    entries.push(item(ids::REFRESH_SERVERS, "Refresh Servers", true));

    MenuEntry::Submenu(SubmenuModel::new("Servers", entries))
}

fn append_entry<R, M>(manager: &M, menu: &Menu<R>, entry: &MenuEntry) -> tauri::Result<()>
where
    R: Runtime,
    M: Manager<R>,
{
    match entry {
        MenuEntry::Item(item) => match item.checked {
            Some(checked) => menu.append(&check_item(manager, item, checked)?)?,
            None => menu.append(&plain_item(manager, item)?)?,
        },
        MenuEntry::Submenu(submenu) => menu.append(&build_submenu(manager, submenu)?)?,
        MenuEntry::Separator => menu.append(&PredefinedMenuItem::separator(manager)?)?,
    }
    Ok(())
}

fn append_submenu_entry<R, M>(
    manager: &M,
    submenu: &Submenu<R>,
    entry: &MenuEntry,
) -> tauri::Result<()>
where
    R: Runtime,
    M: Manager<R>,
{
    match entry {
        MenuEntry::Item(item) => match item.checked {
            Some(checked) => submenu.append(&check_item(manager, item, checked)?)?,
            None => submenu.append(&plain_item(manager, item)?)?,
        },
        MenuEntry::Submenu(child) => submenu.append(&build_submenu(manager, child)?)?,
        MenuEntry::Separator => submenu.append(&PredefinedMenuItem::separator(manager)?)?,
    }
    Ok(())
}

fn plain_item<R, M>(manager: &M, item: &MenuItemModel) -> tauri::Result<MenuItem<R>>
where
    R: Runtime,
    M: Manager<R>,
{
    MenuItem::with_id(
        manager,
        item.id.as_str(),
        item.label.as_str(),
        item.enabled,
        None::<&str>,
    )
}

fn check_item<R, M>(
    manager: &M,
    item: &MenuItemModel,
    checked: bool,
) -> tauri::Result<CheckMenuItem<R>>
where
    R: Runtime,
    M: Manager<R>,
{
    CheckMenuItem::with_id(
        manager,
        item.id.as_str(),
        item.label.as_str(),
        item.enabled,
        checked,
        None::<&str>,
    )
}

fn build_submenu<R, M>(manager: &M, model: &SubmenuModel) -> tauri::Result<Submenu<R>>
where
    R: Runtime,
    M: Manager<R>,
{
    let submenu = Submenu::new(manager, model.label.as_str(), true)?;

    for entry in &model.entries {
        append_submenu_entry(manager, &submenu, entry)?;
    }

    Ok(submenu)
}

fn item(id: impl Into<String>, label: impl Into<String>, enabled: bool) -> MenuEntry {
    MenuEntry::Item(MenuItemModel::new(id, label, enabled))
}

fn should_show_servers_menu(state: &AppState) -> bool {
    !state.servers.is_empty()
}
