//! `hypercolor skill`, run as the real program against temporary folders.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use hypercolor_skills::{CONTROL, MANIFEST, SKILLS, Skill};
use serde_json::Value;

/// The CLI with nothing configured, and a profile that would fail to resolve.
fn skill(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hypercolor"))
        .arg("skill")
        .args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("HYPERCOLOR_PROFILE", "does-not-exist")
        .env("NO_COLOR", "1")
        .env_remove("CLAUDE_CONFIG_DIR")
        .output()
        .expect("run hypercolor skill")
}

fn stdout(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone()).expect("UTF-8 output")
}

fn outcomes(output: &Output) -> Vec<String> {
    let listed: Value = serde_json::from_slice(&output.stdout).expect("JSON output");
    listed["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["outcome"].as_str().expect("outcome").to_owned())
        .collect()
}

#[test]
fn the_guide_prints_without_a_working_connection() {
    let home = tempfile::tempdir().expect("temporary home");
    let printed = stdout(&skill(home.path(), &[]));
    assert!(printed.starts_with(&format!("Hypercolor {}. ", env!("CARGO_PKG_VERSION"))));
    assert!(printed.ends_with(CONTROL.guide()));
    assert_eq!(
        printed,
        stdout(&skill(home.path(), &["get", "hypercolor-control"]))
    );
}

/// The line above a guide is all an agent has to find the other files.
#[test]
fn the_line_above_each_guide_names_a_command_that_works() {
    let home = tempfile::tempdir().expect("temporary home");
    for guide in SKILLS {
        let printed = stdout(&skill(home.path(), &["get", guide.name]));
        let line = printed.lines().next().expect("first line");
        let command = line.split('`').nth(1).expect("a command in the first line");
        let command = command.replace("<folder>", "out");
        let args: Vec<_> = command
            .strip_prefix("hypercolor skill ")
            .expect("a skill command")
            .split(' ')
            .collect();
        assert!(!stdout(&skill(home.path(), &args)).is_empty(), "{command}");
        assert_eq!(
            home.path().join("out").join(guide.name).is_dir(),
            guide.has_scripts()
        );
    }
}

#[test]
fn files_print_verbatim_and_unknown_ones_are_listed() {
    let home = tempfile::tempdir().expect("temporary home");
    for guide in SKILLS {
        for file in guide.files() {
            assert_eq!(
                stdout(&skill(home.path(), &["get", guide.name, file.name()])),
                file.text
            );
        }
    }

    let unknown = skill(
        home.path(),
        &["get", "hypercolor-control", "references/nope.md"],
    );
    assert_eq!(unknown.status.code(), Some(1));
    assert!(unknown.stdout.is_empty());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("references/surfaces.md"));
    assert_eq!(
        skill(home.path(), &["get", "nope"]).status.code(),
        Some(2),
        "an unknown guide is a usage error"
    );
}

#[test]
fn list_names_every_guide_and_its_files() {
    let home = tempfile::tempdir().expect("temporary home");
    let listed: Value =
        serde_json::from_str(&stdout(&skill(home.path(), &["list", "-j"]))).expect("JSON output");
    assert_eq!(listed["total"], SKILLS.len());
    for (item, guide) in listed["items"]
        .as_array()
        .expect("items")
        .iter()
        .zip(SKILLS)
    {
        assert_eq!(item["name"], guide.name);
        assert_eq!(
            item["files"].as_array().expect("files").len(),
            guide.files().count()
        );
    }
    assert_eq!(
        stdout(&skill(home.path(), &["list", "--format", "plain"]))
            .lines()
            .collect::<Vec<_>>(),
        SKILLS.iter().map(|guide| guide.name).collect::<Vec<_>>()
    );
}

#[test]
fn a_written_folder_keeps_edits_unless_forced() {
    let home = tempfile::tempdir().expect("temporary home");
    let get = |extra: &[&str]| {
        let mut args = vec!["get", "rig-setup", "--output", "work"];
        args.extend(extra);
        skill(home.path(), &args)
    };
    let folder = home.path().join("work/rig-setup");
    let rig = Skill::find("rig-setup").expect("the rig-setup guide");
    let unchanged = || {
        rig.files()
            .all(|file| fs::read_to_string(folder.join(file.name())).expect("file") == file.text)
    };

    stdout(&get(&[]));
    assert!(unchanged());

    let case = folder.join("references/cases/mine.json");
    let script = folder.join("scripts/gen_layout.py");
    let manifest = folder.join(MANIFEST);
    fs::write(&case, "{}").expect("add a case");
    fs::write(&script, "edited").expect("edit a script");
    fs::remove_file(&manifest).expect("remove the manifest");

    let refused = get(&[]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("scripts/gen_layout.py"));
    assert_eq!(fs::read_to_string(&script).expect("script"), "edited");
    assert!(!manifest.exists(), "a refusal writes nothing at all");

    stdout(&get(&["--force"]));
    assert!(unchanged());
    assert_eq!(fs::read_to_string(&case).expect("case"), "{}");
}

#[test]
fn install_writes_stubs_and_replaces_only_its_own() {
    let home = tempfile::tempdir().expect("temporary home");
    let install = |extra: &[&str]| {
        let mut args = vec!["install", "--dir", "skills", "-j"];
        args.extend(extra);
        skill(home.path(), &args)
    };
    let manifest = |guide: &Skill| home.path().join("skills").join(guide.name).join(MANIFEST);
    let installed = || {
        SKILLS
            .iter()
            .all(|guide| fs::read_to_string(manifest(guide)).expect("stub") == guide.stub())
    };

    assert_eq!(outcomes(&install(&[])), ["installed"; 3]);
    assert!(installed());
    assert_eq!(outcomes(&install(&[])), ["unchanged"; 3]);

    // What an earlier version wrote, and a full copy from before the stubs.
    let older = SKILLS[0].stub().replace("Load it", "Fetch it");
    let copy = SKILLS[1].file(MANIFEST).expect("manifest").text;
    fs::write(manifest(&SKILLS[0]), older).expect("write older stub");
    fs::write(manifest(&SKILLS[1]), copy).expect("write full copy");

    let partly = install(&[]);
    assert_eq!(partly.status.code(), Some(1));
    assert_eq!(outcomes(&partly), ["updated", "refused", "unchanged"]);
    assert!(String::from_utf8_lossy(&partly.stderr).contains("--force"));
    assert_eq!(
        fs::read_to_string(manifest(&SKILLS[1])).expect("copy"),
        copy
    );

    assert_eq!(
        outcomes(&install(&["--force"])),
        ["unchanged", "updated", "unchanged"]
    );
    assert!(installed());
}

/// `HOME` picks the home folder only on Unix; Windows asks the system.
#[cfg(unix)]
#[test]
fn install_reaches_the_shared_folder_and_claude_code_but_never_through_a_link() {
    use std::os::unix::fs::symlink;

    let home = tempfile::tempdir().expect("temporary home");
    let shared = home.path().join(".agents/skills");
    let claude = home.path().join(".claude/skills");
    let elsewhere = home.path().join("checkout");
    fs::create_dir_all(&claude).expect("create Claude Code's skills");
    fs::create_dir(&elsewhere).expect("create checkout");

    // As `npx skills add` links them: one copy, seen from both places.
    symlink(shared.join(SKILLS[0].name), claude.join(SKILLS[0].name)).expect("link to shared");
    // Somebody's own file, which not even --force reaches.
    fs::write(elsewhere.join(MANIFEST), "mine").expect("write own skill");
    symlink(&elsewhere, claude.join(SKILLS[1].name)).expect("link to checkout");

    let output = skill(home.path(), &["install", "--force", "-j"]);
    stdout(&output);
    assert_eq!(
        outcomes(&output),
        [
            "installed",
            "installed",
            "installed",
            "unchanged",
            "linked",
            "installed"
        ]
    );
    assert_eq!(
        fs::read_to_string(elsewhere.join(MANIFEST)).expect("own skill"),
        "mine"
    );
    assert_eq!(
        fs::read_to_string(claude.join(SKILLS[0].name).join(MANIFEST)).expect("stub"),
        SKILLS[0].stub()
    );
}
