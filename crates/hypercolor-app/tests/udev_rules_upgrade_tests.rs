//! Releases up to 0.11.0 installed the lighting rules as
//! `99-hypercolor.rules`, which sorts too late to grant uaccess. These tests
//! run the install and uninstall scripts against a temporary `/etc` and hold
//! them to replacing that file, and only that file.
#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const GET_HYPERCOLOR_SH: &str = include_str!("../../../scripts/get-hypercolor.sh");
const INSTALL_SH: &str = include_str!("../../../scripts/install.sh");
const INSTALL_RELEASE_SH: &str = include_str!("../../../scripts/install-release.sh");
const UNINSTALL_SH: &str = include_str!("../../../scripts/uninstall.sh");
const JUSTFILE: &str = include_str!("../../../justfile");
const PACKAGE_DEB_SH: &str = include_str!("../../../scripts/package-deb.sh");
const AUR_INSTALL: &str = include_str!("../../../packaging/aur/hypercolor.install");

const RULES: &str = "70-hypercolor.rules";
const INPUT_RULES: &str = "70-hypercolor-input.rules";
const OLD_RULES: &str = "99-hypercolor.rules";
/// Files with similar names that belong to the user.
const BYSTANDERS: [&str; 3] = [
    "60-openrgb.rules",
    "99-hypercolor.rules.bak",
    "99-hypercolor-local.rules",
];

/// A temporary `/etc` and home, plus stand-ins for every privileged command.
struct Host {
    temp: tempfile::TempDir,
}

impl Host {
    fn new(installed_rules: &[&str]) -> Self {
        let host = Self {
            temp: tempfile::tempdir().expect("temporary host"),
        };
        for directory in ["bin", "home", "etc/udev/rules.d", "etc/modules-load.d"] {
            fs::create_dir_all(host.path(directory)).expect("create host directory");
        }
        for name in installed_rules.iter().chain(&BYSTANDERS) {
            fs::write(host.rules(name), format!("installed {name}")).expect("write installed rule");
        }
        host.stub("sudo", "exec \"$@\"");
        for command in ["modprobe", "systemctl", "udevadm"] {
            host.stub(command, "exit 0");
        }
        host
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.temp.path().join(relative)
    }

    fn rules(&self, name: &str) -> PathBuf {
        self.path("etc/udev/rules.d").join(name)
    }

    fn stub(&self, command: &str, body: &str) {
        let path = self.path("bin").join(command);
        fs::write(&path, format!("#!/usr/bin/env bash\n{body}\n")).expect("write command stub");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("make stub runnable");
    }

    /// Run a script with every `/etc/` path moved into this host.
    fn run(&self, script: &str, args: &[&str]) -> Output {
        let script = script.replace("/etc/", &format!("{}/", self.path("etc").display()));
        let path = self.path("script.sh");
        fs::write(&path, script).expect("write script under test");
        Command::new("bash")
            .arg(&path)
            .args(args)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.path("bin").display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("HOME", self.path("home"))
            .env("NO_COLOR", "1")
            .env_remove("HYPERCOLOR_INSTALL_PREFIX")
            .env_remove("HYPERCOLOR_INSTALL_DIR")
            .output()
            .expect("run script under test")
    }

    fn assert_installed(&self, expected: &[&str], context: &str) {
        let mut actual: Vec<String> = fs::read_dir(self.path("etc/udev/rules.d"))
            .expect("read rules directory")
            .map(|entry| entry.expect("rules entry").file_name())
            .map(|name| name.into_string().expect("UTF-8 rules name"))
            .collect();
        actual.sort();
        let mut expected: Vec<&str> = expected.iter().chain(&BYSTANDERS).copied().collect();
        expected.sort_unstable();
        assert_eq!(actual, expected, "{context}");
    }
}

fn function(script: &str, name: &str) -> String {
    let start = format!("\n{name}() {{");
    let (_, tail) = script
        .split_once(&start)
        .unwrap_or_else(|| panic!("missing {name} function"));
    let (body, _) = tail
        .split_once("\n}\n")
        .unwrap_or_else(|| panic!("unterminated {name} function"));
    format!("{start}{body}\n}}\n")
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "script failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn source_install_hooks() -> String {
    format!(
        "set -euo pipefail\nROOT_DIR='{}'\ninfo() {{ :; }}\nwarn() {{ :; }}\nrequire_cmd() {{ :; }}\n{}install_system_hooks\n",
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .display(),
        function(INSTALL_SH, "install_system_hooks")
    )
}

#[test]
fn source_install_replaces_the_old_rules_file() {
    for installed in [&[][..], &[OLD_RULES], &[RULES], &[RULES, OLD_RULES]] {
        let host = Host::new(installed);
        assert_success(&host.run(&source_install_hooks(), &[]));
        host.assert_installed(&[RULES], &format!("source install over {installed:?}"));
        assert_eq!(
            fs::read(host.rules(RULES)).expect("installed rules"),
            include_bytes!("../../../udev/70-hypercolor.rules")
        );
    }
}

#[test]
fn failed_source_install_keeps_the_old_rules_file() {
    let host = Host::new(&[OLD_RULES]);
    host.stub("install", "exit 1");
    assert!(!host.run(&source_install_hooks(), &[]).status.success());
    host.assert_installed(&[OLD_RULES], "failed source install");
}

#[test]
fn udev_install_recipe_replaces_the_old_rules_file_last() {
    let (_, recipe) = JUSTFILE
        .split_once("\nudev-install:\n")
        .expect("udev-install recipe");
    let copy = recipe
        .find("sudo cp udev/70-hypercolor.rules /etc/udev/rules.d/")
        .expect("recipe copies the lighting rules");
    let remove = recipe
        .find("sudo rm -f /etc/udev/rules.d/99-hypercolor.rules\n")
        .expect("recipe removes the old lighting rules");
    let reload = recipe
        .find("sudo udevadm control --reload-rules")
        .expect("recipe reloads udev");
    assert!(copy < remove && remove < reload);
}

/// Rules apply to a node when it appears, so an upgrade has to replay the
/// event for every subsystem they cover or a serial or `SMBus` light keeps its
/// old permissions until it is replugged.
#[test]
fn every_installer_applies_new_rules_to_devices_already_present() {
    for (name, script) in [
        ("install.sh", INSTALL_SH),
        ("package-deb.sh", PACKAGE_DEB_SH),
        ("hypercolor.install", AUR_INSTALL),
    ] {
        for subsystem in ["hidraw", "usb", "tty", "i2c-dev"] {
            assert!(
                script.contains(&format!(
                    "udevadm trigger --action=add --subsystem-match={subsystem}"
                )),
                "{name} does not reapply the {subsystem} rules"
            );
        }
    }
}

#[test]
fn source_uninstall_keeps_what_the_user_made() {
    let user_files = [
        ".local/share/hypercolor/scenes.json",
        ".local/share/hypercolor/layouts.json",
        ".local/share/hypercolor/credentials/store.json",
        ".local/share/hypercolor/effects/user/mine.html",
        ".config/hypercolor/hypercolor.toml",
    ];
    let installed = [
        ".local/bin/hypercolor-daemon",
        ".local/share/hypercolor/ui/index.html",
        ".local/share/hypercolor/effects/bundled/aurora.html",
    ];
    for (args, keeps_user_files) in [
        (&[][..], true),
        (&["--system"], true),
        (&["--purge"], false),
    ] {
        let host = Host::new(&[]);
        for file in user_files.iter().chain(&installed) {
            let path = host.path("home").join(file);
            fs::create_dir_all(path.parent().expect("file parent")).expect("create parent");
            fs::write(&path, file).expect("write file");
        }
        assert_success(&host.run(UNINSTALL_SH, args));
        for file in installed {
            assert!(
                !host.path("home").join(file).exists(),
                "{args:?} left {file}"
            );
        }
        for file in user_files {
            assert_eq!(
                host.path("home").join(file).exists(),
                keeps_user_files,
                "{args:?} and {file}"
            );
        }
    }

    let host = Host::new(&[]);
    let ui = host.path("home/.local/share/hypercolor/ui");
    fs::create_dir_all(&ui).expect("create installed UI");
    assert_success(&host.run(UNINSTALL_SH, &[]));
    assert!(
        !host.path("home/.local/share/hypercolor").exists(),
        "an install with no user files leaves nothing behind"
    );
}

#[test]
fn uninstallers_remove_the_rules_under_both_names() {
    for installed in [
        &[RULES][..],
        &[OLD_RULES],
        &[RULES, OLD_RULES],
        &[RULES, INPUT_RULES],
        &[OLD_RULES, INPUT_RULES],
    ] {
        for (name, script, args) in [
            ("uninstall.sh", UNINSTALL_SH, &["--system"][..]),
            (
                "install-release.sh",
                INSTALL_RELEASE_SH,
                &["--uninstall", "--yes"],
            ),
        ] {
            let host = Host::new(installed);
            assert_success(&host.run(script, args));
            host.assert_installed(&[], &format!("{name} over {installed:?}"));
        }
    }
}

/// The release installer never writes to `/etc`, so it can only say what to
/// run. An older release has no replacement to offer.
#[test]
fn release_install_explains_how_to_replace_the_old_rules_file() {
    for (shipped, installed, explains) in [
        (RULES, &[OLD_RULES][..], true),
        (RULES, &[RULES, OLD_RULES], true),
        (RULES, &[RULES], false),
        (RULES, &[], false),
        (OLD_RULES, &[OLD_RULES], false),
    ] {
        let host = Host::new(installed);
        let release = host.path("home/.local/lib/hypercolor/units/example");
        fs::create_dir_all(release.join("bin")).expect("create release bin");
        fs::create_dir_all(release.join("lib/udev/rules.d")).expect("create release rules");
        fs::create_dir_all(host.path("home/.local/bin")).expect("create command directory");
        fs::write(release.join("bin/hypercolor"), "cli").expect("write release CLI");
        fs::write(release.join("lib/udev/rules.d").join(shipped), "rules")
            .expect("write release rules");
        std::os::unix::fs::symlink(
            release.join("bin/hypercolor"),
            host.path("home/.local/bin/hypercolor"),
        )
        .expect("link release CLI");

        let (definitions, _) = INSTALL_RELEASE_SH
            .rsplit_once("\nmain \"$@\"")
            .expect("installer entry point");
        let output = host.run(
            &format!("{definitions}\nsetup_colors\nOS=Linux\ncheck_udev_rules\n"),
            &[],
        );
        assert_success(&output);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let context = format!("{shipped} release over {installed:?}: {stdout}");
        let replace = format!(
            "sudo install -Dm644 {} {}",
            release.join("lib/udev/rules.d").join(RULES).display(),
            host.rules(RULES).display()
        );
        let remove = format!("sudo rm -f {}\n", host.rules(OLD_RULES).display());
        assert_eq!(stdout.contains(&replace), explains, "{context}");
        assert_eq!(stdout.contains(&remove), explains, "{context}");
        host.assert_installed(installed, "the release installer must not touch /etc");
    }
}

/// `--version` can still install a release that ships the old name.
#[test]
fn bootstrap_installer_offers_the_rules_its_release_ships() {
    let script = format!(
        "set -euo pipefail\nCYAN='' RESET=''\nPREFIX=\"$HOME/.local\"\ninfo() {{ :; }}\n{}do_install \"$1\"\n",
        function(GET_HYPERCOLOR_SH, "do_install")
    );
    for (shipped, installed, removes_old) in [
        (RULES, &[][..], false),
        (RULES, &[OLD_RULES], true),
        (OLD_RULES, &[], false),
        (OLD_RULES, &[OLD_RULES], false),
    ] {
        let host = Host::new(installed);
        let copies = host.path("home/.local/share/hypercolor/udev");
        fs::create_dir_all(&copies).expect("create earlier copy directory");
        fs::write(copies.join(OLD_RULES), "copy from an earlier release")
            .expect("write earlier copy");
        let release = host.path("release");
        fs::create_dir_all(release.join("lib/udev/rules.d")).expect("create release rules");
        fs::write(release.join("lib/udev/rules.d").join(shipped), "shipped")
            .expect("write release rules");

        let output = host.run(&script, &[release.to_str().expect("UTF-8 release path")]);
        assert_success(&output);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let context = format!("{shipped} release over {installed:?}: {stdout}");
        assert!(
            stdout.contains(&format!(
                "sudo install -m644 {} ",
                copies.join(shipped).display()
            )),
            "{context}"
        );
        let remove = format!("sudo rm -f {}\n", host.rules(OLD_RULES).display());
        assert_eq!(stdout.contains(&remove), removes_old, "{context}");
        let copied: Vec<_> = fs::read_dir(&copies)
            .expect("read copied rules")
            .map(|entry| entry.expect("copied rules entry").file_name())
            .collect();
        assert_eq!(copied, [shipped], "{context}");
        assert_eq!(
            fs::read(copies.join(shipped)).expect("copied rules"),
            b"shipped"
        );
        host.assert_installed(installed, "the bootstrap installer must not touch /etc");
    }
}
