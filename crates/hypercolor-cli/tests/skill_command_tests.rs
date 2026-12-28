//! Every `hypercolor` command the agent guides mention must exist.
//!
//! The guides ship inside the program, so they cannot describe another
//! version. They can still describe this one wrongly after a command or a flag
//! is renamed, which is what this catches.

use std::path::Path;

use clap::CommandFactory;
use clap::error::ErrorKind;
use hypercolor_cli::Cli;
use hypercolor_skills::{SKILLS, SkillFile};

/// How sure the text is that its command can be typed as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// From a code block or a table of commands.
    Complete,
    /// From a sentence, which may name a command without its arguments.
    Mention,
}

/// Why `command`, without the program's name, is not one the CLI takes.
fn problem(command: &str, form: Form) -> Option<String> {
    let mut words = words(command);
    words.insert(0, "hypercolor".to_owned());
    match Cli::command().try_get_matches_from(words) {
        // Clap hands an unknown first word to extensions instead of refusing it.
        Ok(matches) => match matches.subcommand() {
            Some((name, _)) if Cli::command().find_subcommand(name).is_none() => {
                Some(format!("there is no command {name}"))
            }
            _ => None,
        },
        Err(error) => match error.kind() {
            ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => None,
            ErrorKind::MissingRequiredArgument
            | ErrorKind::MissingSubcommand
            | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                if form == Form::Mention =>
            {
                None
            }
            _ => Some(error.to_string()),
        },
    }
}

/// Split as a shell would, up to a pipe, a comment, or the next command. A
/// `<placeholder>`, or `{one}` that a script fills in, becomes `1`, which
/// passes as a name and as a number. `[optional]` parts are kept without their
/// brackets.
fn words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut characters = command.chars();
    while let Some(character) = characters.next() {
        match (quote, character) {
            (Some(open), _) if character == open => quote = None,
            (Some(_), _) => word.get_or_insert_default().push(character),
            (None, '"' | '\'') => {
                quote = Some(character);
                word.get_or_insert_default();
            }
            (None, '<' | '{') => {
                let end = if character == '<' { '>' } else { '}' };
                for skipped in characters.by_ref() {
                    if skipped == end {
                        break;
                    }
                }
                word.get_or_insert_default().push('1');
            }
            (None, '|' | ';' | '&' | ')' | '>' | '`' | '…') => break,
            (None, '#') if word.is_none() => break,
            (None, '[' | ']') => {}
            (None, _) if character.is_whitespace() => words.extend(word.take()),
            (None, _) => word.get_or_insert_default().push(character),
        }
    }
    words.extend(word);
    words
}

/// What follows each call of the CLI in a line of code. `bunx hypercolor` is
/// another program, and `claude mcp add hypercolor` only passes the name on.
fn calls(line: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for (at, name) in line.match_indices("hypercolor ") {
        let before = &line[..at];
        let starts_command = before.trim().is_empty()
            || before.ends_with(['/', '`', '(', '"'])
            || ["|", "&&", "||", ";", "then", "do", "else"]
                .iter()
                .any(|word| before.trim_end().ends_with(word));
        if starts_command {
            found.push(&line[at + name.len()..]);
        }
    }
    found
}

/// The code spans of a line of prose.
fn spans(line: &str) -> impl Iterator<Item = &str> {
    line.split('`').skip(1).step_by(2)
}

/// Whether a span is a command without the program's name in front, such as
/// `effects stop`. OpenRGB's own program, which only takes flags, shares its
/// name with `hypercolor openrgb`.
fn names_a_command(span: &str) -> bool {
    span.split_once(' ').is_some_and(|(first, rest)| {
        Cli::command().find_subcommand(first).is_some()
            && !(first == "openrgb" && rest.starts_with('-'))
    })
}

/// The commands a file of a skill mentions. Outside Markdown they are in
/// comments and in messages for the reader.
fn commands_in(file: &SkillFile) -> Vec<(String, Form)> {
    if Path::new(file.path)
        .extension()
        .is_some_and(|kind| kind == "md")
    {
        return commands(file.text);
    }
    // `gen_layout.py` prints commands with the daemon's address filled in.
    file.text
        .replace("{cli(api.base)}", "hypercolor")
        .lines()
        .flat_map(calls)
        .map(|call| (call.to_owned(), Form::Mention))
        .collect()
}

/// The commands in a Markdown guide.
fn commands(guide: &str) -> Vec<(String, Form)> {
    let mut found = Vec::new();
    let mut prose = String::new();
    let mut fenced = false;
    // The column of a table that holds commands without the program's name.
    let mut cli_column = None;
    for line in guide.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if fenced {
            found.extend(
                calls(line)
                    .into_iter()
                    .map(|call| (call.to_owned(), Form::Complete)),
            );
        } else if line.starts_with('|') {
            let cells: Vec<_> = line
                .replace("\\|", "/")
                .split('|')
                .map(str::to_owned)
                .collect();
            if let Some(column) = cells.iter().position(|cell| cell.trim() == "CLI") {
                cli_column = Some(column);
            } else if let Some(cell) = cli_column.and_then(|column| cells.get(column)) {
                found.extend(spans(cell).map(|span| {
                    let command = span.strip_prefix("hypercolor ").unwrap_or(span);
                    (command.to_owned(), Form::Complete)
                }));
            } else {
                prose.push_str(line);
                prose.push('\n');
            }
        } else {
            cli_column = None;
            // A span can wrap onto the next line.
            prose.push_str(line);
            prose.push(' ');
        }
        if line.is_empty() || line.starts_with('|') {
            prose.push('\n');
        }
    }
    for paragraph in prose.lines() {
        found.extend(
            spans(paragraph)
                .filter_map(|span| {
                    span.strip_prefix("hypercolor ")
                        .or_else(|| names_a_command(span).then_some(span))
                })
                .map(|call| (call.to_owned(), Form::Mention)),
        );
    }
    found
}

#[test]
fn every_command_in_the_guides_exists() {
    let mut problems = Vec::new();
    for skill in SKILLS {
        let mut checked = 0;
        for file in skill.files() {
            for (command, form) in commands_in(file) {
                checked += 1;
                if let Some(problem) = problem(&command, form) {
                    problems.push(format!("{}: `{command}`: {problem}", file.path));
                }
            }
        }
        assert!(checked > 10, "found only {checked} in {}", skill.name);
        assert_eq!(
            commands(&skill.stub()),
            [
                (format!("skill get {}", skill.name), Form::Complete),
                ("--version".to_owned(), Form::Mention),
                ("skill install".to_owned(), Form::Mention),
            ]
        );
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// No command in a guide goes unread because of how the text around it looks.
#[test]
fn every_way_the_guides_write_a_command_is_read() {
    let guide = r#"
Run `hypercolor zones
list -j` or `hypercolor scenes`. Not `bunx hypercolor build`, nor `hypercolor-daemon run`.
Then `effects stop`, but not `openrgb --list-devices`, `scenes` or `cargo run`.

| Ask | MCP | CLI |
|---|---|---|
| Off | `x {state:"paused"}` | `effects pause`, `hypercolor zones off Desk` |

| Symptom | Fix |
|---|---|
| Dark | `hypercolor effects resume` |

```bash
hypercolor scenes activate <scene-id> --transition 0   # note
0 19 * * *  /usr/bin/hypercolor status
if x; then hypercolor status -j | jq .; fi
bunx hypercolor add ember
claude mcp add --transport http hypercolor http://localhost:9420/mcp
```
"#;
    let found: Vec<_> = commands(guide)
        .into_iter()
        .map(|(command, _)| words(&command).join(" "))
        .collect();
    assert_eq!(
        found,
        [
            "effects pause",
            "zones off Desk",
            "scenes activate 1 --transition 0",
            "status",
            "status -j",
            "zones list -j",
            "scenes",
            "effects stop",
            "effects resume",
        ]
    );
    let script = SkillFile {
        path: "rig-setup/scripts/example.py",
        text: r#"print(f"undo with `{cli(api.base)} scenes activate {scene_id}` (or MCP)")"#,
    };
    let found: Vec<_> = commands_in(&script)
        .into_iter()
        .map(|(command, _)| words(&command).join(" "))
        .collect();
    assert_eq!(found, ["scenes activate 1"]);
    assert_eq!(
        words(r#"effects activate "Solid Color" --param color=#1e90ff [--zone Desk]"#),
        [
            "effects",
            "activate",
            "Solid Color",
            "--param",
            "color=#1e90ff",
            "--zone",
            "Desk"
        ]
    );
}

#[test]
fn a_command_that_does_not_exist_is_a_problem() {
    for wrong in [
        "scene list",
        "scenes lst",
        "zones list --nope",
        "effects console --level loud",
        "zones off Desk Shelf",
    ] {
        assert!(problem(wrong, Form::Mention).is_some(), "{wrong}");
    }
    assert!(problem("zones off", Form::Complete).is_some());
    assert!(problem("zones off", Form::Mention).is_none());
    assert!(problem("zones off Desk", Form::Complete).is_none());
}
