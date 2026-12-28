//! One running Hypercolor is an installation wherever the UI names it. The
//! page may be open somewhere else entirely, in a remote session or on a phone,
//! and there "this computer" is the wrong one.

use std::fs;
use std::path::{Path, PathBuf};

/// Copy that means hardware: a computer that sleeps, one a person signs in
/// to, or one of theirs that opens the page.
const ABOUT_HARDWARE: [&str; 5] = [
    "When the computer sleeps",
    "when the computer sleeps or its screen locks",
    "when you sign in to this computer",
    "Your lights come on with your computer",
    "from your phone or another computer",
];

fn rust_sources(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("source directory reads") {
        let entry = entry.expect("source entry reads").path();
        if entry.is_dir() {
            rust_sources(&entry, found);
        } else if entry.extension().is_some_and(|extension| extension == "rs") {
            found.push(entry);
        }
    }
}

#[test]
fn copy_never_calls_an_installation_a_computer() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    assert!(!sources.is_empty(), "no sources under {}", root.display());

    let mut wrong = Vec::new();
    for source in sources {
        let text = fs::read_to_string(&source).expect("source file reads");
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            let names_a_computer = line
                .split(|letter: char| !letter.is_ascii_alphanumeric())
                .any(|word| word == "computer");
            if line.starts_with("//")
                || !names_a_computer
                || ABOUT_HARDWARE.iter().any(|copy| line.contains(copy))
            {
                continue;
            }
            wrong.push(format!("{}:{}: {line}", source.display(), index + 1));
        }
    }
    assert!(
        wrong.is_empty(),
        "say \"installation\", or list copy that means the hardware:\n{}",
        wrong.join("\n")
    );
}
