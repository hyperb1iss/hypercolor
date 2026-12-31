use hypercolor_app::cli::AppArgs;
use hypercolor_app::macos_update::hold_for;
use hypercolor_macos_owner::{MACOS_APP_BESIDE_UPDATE_ARGUMENT, MacosAppStartupHold};

#[test]
fn parse_empty_args_uses_defaults() {
    assert_eq!(
        AppArgs::parse(std::iter::empty::<&str>()),
        AppArgs::default()
    );
}

#[test]
fn parse_lifecycle_flags() {
    let args = AppArgs::parse(["hypercolor-app", "--minimized", "--show", "--quit"]);

    assert!(args.start_minimized);
    assert!(args.show);
    assert!(args.quit);
}

#[test]
fn parse_hidden_alias_as_minimized() {
    let args = AppArgs::parse(["--hidden"]);

    assert!(args.start_minimized);
}

#[test]
fn parse_ignores_unknown_forwarded_args() {
    let args = AppArgs::parse(["--tauri-runtime-flag", "--show"]);

    assert_eq!(
        args,
        AppArgs {
            start_minimized: false,
            show: true,
            quit: false,
            beside_update: false,
        }
    );
}

#[test]
fn only_its_updater_lets_an_app_in_while_an_update_is_open() {
    let update = Some(MacosAppStartupHold::UpdateInProgress);
    let translocated = Some(MacosAppStartupHold::MoveToApplications);
    let opened_by_hand = AppArgs::parse(["--minimized"]);
    let let_in = AppArgs::parse([MACOS_APP_BESIDE_UPDATE_ARGUMENT]);

    assert_eq!(hold_for(update, opened_by_hand), update);
    assert_eq!(hold_for(update, let_in), None);
    assert_eq!(hold_for(translocated, let_in), translocated);
    assert_eq!(hold_for(None, opened_by_hand), None);
}
