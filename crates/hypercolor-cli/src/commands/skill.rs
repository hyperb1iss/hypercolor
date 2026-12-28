//! `hypercolor skill` -- the guides for AI agents that this program carries.
//!
//! Nothing here reads the configuration or talks to a daemon: an agent has to
//! be able to load its instructions before anything else works.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::builder::{PossibleValue, PossibleValuesParser};
use clap::{Args, Subcommand};
use hypercolor_core::config::paths;
use hypercolor_skills::{CONTROL, MANIFEST, SKILLS, Skill, SkillFile, is_stub};
use serde::Serialize;
use serde_json::json;

use crate::output::{OutputContext, OutputFormat};

/// Print the guides for AI agents, or install pointers to them.
#[derive(Debug, Args)]
pub struct SkillArgs {
    #[command(subcommand)]
    command: Option<SkillCommand>,
}

#[derive(Debug, Subcommand)]
enum SkillCommand {
    /// List the guides and their files
    List,

    /// Print a guide, or one of the files it names
    Get(SkillGetArgs),

    /// Tell your AI agents about the guides
    ///
    /// Writes a short SKILL.md for each guide into ~/.agents/skills, and into
    /// Claude Code's skills folder if you use it. Each one sends the agent to
    /// `hypercolor skill get`, so it never falls behind this program.
    Install(SkillInstallArgs),
}

#[derive(Debug, Args)]
struct SkillGetArgs {
    /// The guide
    #[arg(value_parser = skill_names())]
    skill: String,

    /// A file the guide names, such as references/surfaces.md
    file: Option<String>,

    /// Write the guide and all of its files to DIR/<SKILL> instead
    #[arg(long, short, value_name = "DIR", conflicts_with = "file")]
    output: Option<PathBuf>,

    /// Replace files in DIR/<SKILL> that differ
    #[arg(long, requires = "output")]
    force: bool,
}

#[derive(Debug, Args)]
struct SkillInstallArgs {
    /// Install into this skills folder only, such as .claude/skills
    #[arg(long, value_name = "DIR")]
    dir: Option<PathBuf>,

    /// Replace a skill of the same name that this command did not write
    #[arg(long)]
    force: bool,
}

fn skill_names() -> PossibleValuesParser {
    PossibleValuesParser::new(
        SKILLS
            .iter()
            .map(|skill| PossibleValue::new(skill.name).help(skill.summary)),
    )
}

/// Execute the `skill` subcommand.
///
/// # Errors
///
/// Returns an error if a file cannot be read or written, or if one that is
/// not ours is in the way.
pub fn execute(args: &SkillArgs, ctx: &OutputContext) -> Result<()> {
    match &args.command {
        None => print(&guide(&CONTROL)),
        Some(SkillCommand::List) => list(ctx),
        Some(SkillCommand::Get(args)) => get(args, ctx),
        Some(SkillCommand::Install(args)) => install(args, ctx),
    }
}

/// Write to stdout. A reader that has seen enough closes the pipe, which is
/// no failure of ours.
fn print(text: &str) -> Result<()> {
    match io::stdout().lock().write_all(text.as_bytes()) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(error.into()),
        _ => Ok(()),
    }
}

fn list(ctx: &OutputContext) -> Result<()> {
    match ctx.format {
        OutputFormat::Json => {
            let items: Vec<_> = SKILLS
                .iter()
                .map(|skill| {
                    json!({
                        "name": skill.name,
                        "summary": skill.summary,
                        "files": skill.files().map(SkillFile::name).collect::<Vec<_>>(),
                    })
                })
                .collect();
            ctx.print_json(&json!({ "total": items.len(), "items": items }))
        }
        OutputFormat::Plain => {
            let names: Vec<_> = SKILLS.iter().map(|skill| skill.name).collect();
            print(&format!("{}\n", names.join("\n")))
        }
        OutputFormat::Table => {
            let rows: Vec<_> = SKILLS
                .iter()
                .map(|skill| vec![skill.name.to_owned(), skill.summary.to_owned()])
                .collect();
            ctx.print_table(&["Skill", "Helps with"], &rows);
            Ok(())
        }
    }
}

// ── Reading ─────────────────────────────────────────────────────────────

fn get(args: &SkillGetArgs, ctx: &OutputContext) -> Result<()> {
    let skill = Skill::find(&args.skill).context("clap accepts only the names of guides")?;
    if let Some(directory) = &args.output {
        return write_out(skill, &directory.join(skill.name), args.force, ctx);
    }
    let (name, text) = match &args.file {
        None => (MANIFEST, guide(skill)),
        Some(name) => (name.as_str(), file_text(skill, name)?),
    };
    if ctx.format == OutputFormat::Json {
        return ctx.print_json(&json!({ "skill": skill.name, "file": name, "text": text }));
    }
    print(&text)
}

fn file_text(skill: &Skill, name: &str) -> Result<String> {
    match skill.file(name) {
        Some(file) => Ok(file.text.to_owned()),
        None => bail!(
            "{} has no file {name}. It has:\n{}",
            skill.name,
            skill
                .files()
                .map(|file| format!("  {}", file.name()))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    }
}

/// The guide, after a line on how to reach the files it names. An agent that
/// came here through a stub does not have them beside it.
fn guide(skill: &Skill) -> String {
    let name = skill.name;
    let files = if skill.has_scripts() {
        format!(
            "This guide runs scripts. Before you start, write its folder out with \
             `hypercolor skill get {name} --output <folder>`, and work in `<folder>/{name}`."
        )
    } else {
        let example = skill
            .files()
            .map(SkillFile::name)
            .find(|file| *file != MANIFEST)
            .unwrap_or(MANIFEST);
        format!(
            "To read a file this guide names, run for example \
             `hypercolor skill get {name} {example}`."
        )
    };
    format!(
        "Hypercolor {}. {files} `hypercolor skill list` names the other guides.\n\n{}",
        env!("CARGO_PKG_VERSION"),
        skill.guide()
    )
}

/// Write a whole skill below `target`. Files that differ are somebody's edits
/// or another version, so nothing is written until all of them may go.
fn write_out(skill: &Skill, target: &Path, force: bool, ctx: &OutputContext) -> Result<()> {
    for file in skill.files() {
        if let Some(link) = link_on_the_way(target, file.name()) {
            bail!(
                "{} is a link, and writing through it would change what it leads to. Nothing was \
                 written",
                link.display()
            );
        }
    }
    if !force {
        let mut changed = Vec::new();
        for file in skill.files() {
            let path = target.join(file.name());
            if read(&path)?.is_some_and(|current| current != file.text.as_bytes()) {
                changed.push(format!("  {}", file.name()));
            }
        }
        if !changed.is_empty() {
            bail!(
                "{} has files that differ from this version. Nothing was written; --force \
                 replaces them:\n{}",
                target.display(),
                changed.join("\n")
            );
        }
    }
    for file in skill.files() {
        write(&target.join(file.name()), file.text)?;
    }
    if ctx.format == OutputFormat::Json {
        return ctx.print_json(&json!({ "skill": skill.name, "path": target }));
    }
    ctx.success(&format!("Wrote {}", target.display()));
    Ok(())
}

// ── Installing ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Installed,
    Updated,
    Unchanged,
    /// The skill's folder or file is a link, so something else manages it.
    Linked,
    /// Somebody's own file, or a full copy of a guide. Needs `--force`.
    Refused,
    /// The file system said no. The other skills are still attempted.
    Failed,
}

fn install(args: &SkillInstallArgs, ctx: &OutputContext) -> Result<()> {
    let roots = match &args.dir {
        Some(directory) => vec![directory.clone()],
        None => default_roots()?,
    };
    let mut results = Vec::new();
    for root in &roots {
        for skill in SKILLS {
            let folder = root.join(skill.name);
            let (outcome, error) = match install_stub(&folder, &skill.stub(), args.force) {
                Ok(outcome) => (outcome, None),
                Err(error) => (Outcome::Failed, Some(format!("{error:#}"))),
            };
            results.push((skill, folder, outcome, error));
        }
    }

    if ctx.format == OutputFormat::Json {
        let items: Vec<_> = results
            .iter()
            .map(|(skill, folder, outcome, error)| {
                let mut item = json!({
                    "skill": skill.name,
                    "path": folder.join(MANIFEST),
                    "outcome": outcome,
                });
                if let Some(error) = error {
                    item["error"] = json!(error);
                }
                item
            })
            .collect();
        ctx.print_json(&json!({ "total": items.len(), "items": items }))?;
    } else {
        for (skill, folder, outcome, error) in &results {
            report(skill, folder, *outcome, error.as_deref(), ctx);
        }
    }

    let any = |wanted| results.iter().any(|(_, _, outcome, _)| *outcome == wanted);
    if any(Outcome::Failed) {
        bail!("some skills could not be installed");
    }
    if any(Outcome::Refused) {
        bail!("skills that this command did not write are still in place; --force replaces them");
    }
    Ok(())
}

fn report(
    skill: &Skill,
    folder: &Path,
    outcome: Outcome,
    error: Option<&str>,
    ctx: &OutputContext,
) {
    let path = folder.join(MANIFEST);
    let path = path.display();
    match outcome {
        Outcome::Installed => ctx.success(&format!("Installed {path}")),
        Outcome::Updated => ctx.success(&format!("Updated {path}")),
        Outcome::Unchanged => ctx.success(&format!("Up to date: {path}")),
        Outcome::Linked => ctx.warning(&format!("Left alone, it is a link: {path}")),
        Outcome::Refused => ctx.warning(&format!(
            "Left alone, this command did not write it: {path}"
        )),
        Outcome::Failed => ctx.error(error.unwrap_or("unknown error")),
    }
    if outcome == Outcome::Updated {
        // Only names the guide itself has. Anything else is the owner's, and a
        // file of ours may hold their edits, so this gives no advice to delete.
        let unused: Vec<_> = skill
            .files()
            .map(SkillFile::name)
            .filter(|name| *name != MANIFEST && folder.join(name).exists())
            .collect();
        if !unused.is_empty() {
            ctx.warning(&format!(
                "The skill no longer reads these files of an earlier full copy in {}: {}",
                folder.display(),
                unused.join(", ")
            ));
        }
    }
}

fn install_stub(folder: &Path, stub: &str, force: bool) -> Result<Outcome> {
    let path = folder.join(MANIFEST);
    let current = read(&path)?;
    if current.as_deref() == Some(stub.as_bytes()) {
        return Ok(Outcome::Unchanged);
    }
    if link_on_the_way(folder, MANIFEST).is_some() {
        return Ok(Outcome::Linked);
    }
    let outcome = match current {
        None => Outcome::Installed,
        Some(text) if force || is_stub(&String::from_utf8_lossy(&text)) => Outcome::Updated,
        Some(_) => return Ok(Outcome::Refused),
    };
    write(&path, stub)?;
    Ok(outcome)
}

fn default_roots() -> Result<Vec<PathBuf>> {
    let home =
        paths::home_dir().context("no home folder found; name a skills folder with --dir")?;
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|directory| !directory.is_empty())
        .map_or_else(|| home.join(".claude"), PathBuf::from);
    Ok(skill_roots(&home, &claude))
}

/// `~/.agents/skills` is where Codex, Cursor, Gemini CLI, and others look.
/// Claude Code reads only its own folder, which exists once it has run.
fn skill_roots(home: &Path, claude: &Path) -> Vec<PathBuf> {
    let mut roots = vec![home.join(".agents").join("skills")];
    if claude.is_dir() {
        roots.push(claude.join("skills"));
    }
    roots
}

// ── Files ───────────────────────────────────────────────────────────────

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("could not read {}", path.display())),
    }
}

/// The first link among `folder`, the folders below it, and the file `name`.
/// Writing through one would change whatever it leads to, such as somebody's
/// checkout.
fn link_on_the_way(folder: &Path, name: &str) -> Option<PathBuf> {
    let mut path = folder.to_owned();
    for part in name.split('/') {
        if path.is_symlink() {
            return Some(path);
        }
        path.push(part);
    }
    path.is_symlink().then_some(path)
}

fn write(path: &Path, text: &str) -> Result<()> {
    path.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(path, text))
        .with_context(|| format!("could not write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_code_gets_the_skills_only_where_it_has_run() {
        let home = tempfile::tempdir().expect("temporary home");
        let claude = home.path().join(".claude");
        let agents = home.path().join(".agents/skills");
        assert_eq!(skill_roots(home.path(), &claude), [agents.as_path()]);

        fs::create_dir(&claude).expect("create Claude Code's folder");
        assert_eq!(
            skill_roots(home.path(), &claude),
            [agents, claude.join("skills")]
        );
    }
}
