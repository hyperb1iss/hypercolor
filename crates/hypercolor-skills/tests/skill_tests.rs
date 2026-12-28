//! The table of skills against the files in the repository.

use std::fs;
use std::path::{Path, PathBuf};

use hypercolor_skills::{CONTROL, MANIFEST, SKILL_FILES, SKILLS, Skill, is_stub};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Everything that should be compiled in: each skill's own files, without its
/// unit tests or what running them leaves behind.
fn files_on_disk(directory: &Path, root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory).expect("read skill directory") {
        let entry_path = entry.expect("read skill entry").path();
        let name = entry_path.file_name().expect("entry name");
        if entry_path.is_dir() {
            if name != "tests" && name != "__pycache__" {
                files.extend(files_on_disk(&entry_path, root));
            }
        } else {
            files.push(
                entry_path
                    .strip_prefix(root)
                    .expect("entry below the guides directory")
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/"),
            );
        }
    }
    files.sort();
    files
}

#[test]
fn every_skill_file_is_compiled_in() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("guides");
    let mut compiled: Vec<_> = SKILL_FILES
        .iter()
        .map(|file| file.path.to_owned())
        .collect();
    compiled.sort();
    assert_eq!(compiled, files_on_disk(&root, &root));
}

#[test]
fn every_file_belongs_to_a_listed_skill() {
    for file in SKILL_FILES {
        let skill = Skill::find(file.skill()).expect("the file's folder is in SKILLS");
        assert_eq!(skill.file(file.name()), Some(file));
    }
    assert_eq!(Skill::find(CONTROL.name), Some(&CONTROL));
    assert_eq!(Skill::find("nope"), None);
}

#[test]
fn a_guide_is_its_manifest_without_the_frontmatter() {
    for skill in SKILLS {
        let manifest = skill
            .file(MANIFEST)
            .expect("every skill has a manifest")
            .text;
        assert!(
            skill
                .frontmatter()
                .starts_with(&format!("name: {}\ndescription:", skill.name)),
            "{}",
            skill.name
        );
        assert!(skill.guide().starts_with("# "), "{}", skill.name);
        assert!(manifest.ends_with(skill.guide()));
        assert!(!is_stub(manifest), "{}", skill.name);
    }
}

#[test]
fn only_a_guide_with_scripts_needs_a_folder() {
    let with_scripts: Vec<_> = SKILLS
        .iter()
        .filter(|skill| skill.has_scripts())
        .map(|skill| skill.name)
        .collect();
    assert_eq!(with_scripts, ["rig-setup"]);
}

/// `npx skills add` installs what is in `skills/`, and `hypercolor skill
/// install` writes the same thing.
#[test]
fn the_published_skills_are_the_stubs() {
    let published = repository().join("skills");
    let mut folders: Vec<_> = fs::read_dir(&published)
        .expect("read skills/")
        .map(|entry| entry.expect("read skills entry"))
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    folders.sort();
    let mut names: Vec<_> = SKILLS.iter().map(|skill| skill.name).collect();
    names.sort_unstable();
    assert_eq!(folders, names);

    for skill in SKILLS {
        let stub = skill.stub();
        assert!(is_stub(&stub));
        assert!(stub.contains(&format!("hypercolor skill get {}\n", skill.name)));
        assert_eq!(
            fs::read_to_string(published.join(skill.name).join(MANIFEST)).expect("read stub"),
            stub,
            "skills/{}/SKILL.md is out of date; run `just skill-stubs`",
            skill.name
        );
    }
}
