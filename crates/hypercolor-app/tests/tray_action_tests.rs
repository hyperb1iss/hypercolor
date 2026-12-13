use hypercolor_app::{
    logging,
    state::TrayCommand,
    tray::{
        actions::{self, ActionTarget},
        menu::MenuAction,
    },
};

#[test]
fn local_app_actions_resolve_to_native_targets() {
    assert_eq!(
        actions::target_for_action(&MenuAction::ShowWindow),
        ActionTarget::ShowWindow
    );
    assert!(matches!(
        actions::target_for_action(&MenuAction::OpenWebUi),
        ActionTarget::OpenWebUi(_)
    ));
    assert_eq!(
        actions::target_for_action(&MenuAction::Settings),
        ActionTarget::ShowSettings
    );
    assert_eq!(
        actions::target_for_action(&MenuAction::Quit),
        ActionTarget::Quit
    );
}

#[test]
fn folder_actions_resolve_to_owned_local_directories() {
    assert_eq!(
        actions::target_for_action(&MenuAction::OpenLogsFolder),
        ActionTarget::OpenDirectory(logging::log_dir())
    );
    assert_eq!(
        actions::target_for_action(&MenuAction::OpenUserEffectsFolder),
        ActionTarget::OpenDirectory(actions::user_effects_dir())
    );
}

#[test]
fn user_effects_dir_matches_core_layout() {
    let dir = actions::user_effects_dir();

    assert_eq!(dir.file_name().and_then(|name| name.to_str()), Some("user"));
    assert_eq!(
        dir.parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str()),
        Some("effects")
    );
}

#[test]
fn retry_resolves_to_the_supervisor_not_the_daemon_client() {
    assert_eq!(
        actions::target_for_action(&MenuAction::RetryDaemon),
        ActionTarget::RetryDaemon
    );
}

#[test]
fn daemon_actions_resolve_to_daemon_client_commands() {
    assert_eq!(
        actions::target_for_action(&MenuAction::ApplyEffect("aurora".to_owned())),
        ActionTarget::DaemonCommand(TrayCommand::ApplyEffect("aurora".to_owned()))
    );
    assert_eq!(
        actions::target_for_action(&MenuAction::ActivateScene("movie".to_owned())),
        ActionTarget::DaemonCommand(TrayCommand::ActivateScene("movie".to_owned()))
    );
    assert_eq!(
        actions::target_for_action(&MenuAction::UseDefaultServer),
        ActionTarget::DaemonCommand(TrayCommand::UseDefaultServer)
    );
    assert_eq!(
        actions::target_for_action(&MenuAction::SwitchServer(1)),
        ActionTarget::DaemonCommand(TrayCommand::SwitchServer(1))
    );
    assert_eq!(
        actions::target_for_action(&MenuAction::SetPaused(true)),
        ActionTarget::DaemonCommand(TrayCommand::SetPaused(true))
    );
    assert_eq!(
        actions::target_for_action(&MenuAction::SetPaused(false)),
        ActionTarget::DaemonCommand(TrayCommand::SetPaused(false))
    );
    assert_eq!(
        actions::target_for_action(&MenuAction::RefreshServers),
        ActionTarget::DaemonCommand(TrayCommand::RefreshServers)
    );
    assert_eq!(
        actions::target_for_action(&MenuAction::StopEffect),
        ActionTarget::DaemonCommand(TrayCommand::StopEffect)
    );
    assert_eq!(
        actions::target_for_action(&MenuAction::SetZoneEnabled {
            zone_id: "theater".to_owned(),
            enabled: false,
        }),
        ActionTarget::DaemonCommand(TrayCommand::SetZoneEnabled {
            zone_id: "theater".to_owned(),
            enabled: false,
        })
    );
    assert_eq!(
        actions::target_for_action(&MenuAction::SetZoneBrightness {
            zone_id: "theater".to_owned(),
            percent: 50,
        }),
        ActionTarget::DaemonCommand(TrayCommand::SetZoneBrightness {
            zone_id: "theater".to_owned(),
            percent: 50,
        })
    );
}
