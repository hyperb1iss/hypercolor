//! The guides that teach an AI agent to run Hypercolor.
//!
//! A skill teaches an agent what a help text or a tool description has no room
//! for: how zones and scenes behave, how to undo a change, how to write an
//! effect. The files are compiled in, so the daemon (over MCP) and the CLI
//! (`hypercolor skill`) hand out the ones that describe the version they are,
//! whichever way Hypercolor was packaged.
//!
//! What gets installed into an agent's skills folder is only a [`Skill::stub`]:
//! enough for the agent to know when the skill applies, and the command that
//! prints the guide.

/// The file an agent reads first.
pub const MANIFEST: &str = "SKILL.md";

/// One file of a skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillFile {
    /// Path below `guides/`. The first segment is the skill's name.
    pub path: &'static str,
    pub text: &'static str,
}

impl SkillFile {
    /// The skill this file belongs to.
    pub fn skill(&self) -> &'static str {
        self.path
            .split_once('/')
            .map_or(self.path, |(name, _)| name)
    }

    /// The path a guide uses for this file, such as `references/surfaces.md`.
    pub fn name(&self) -> &'static str {
        self.path
            .split_once('/')
            .map_or(self.path, |(_, name)| name)
    }
}

macro_rules! skill_files {
    ($($path:literal),+ $(,)?) => {
        &[$(SkillFile {
            path: $path,
            text: include_str!(concat!("../guides/", $path)),
        }),+]
    };
}

/// Every file a reader of the skills needs. Their unit tests stay behind.
pub const SKILL_FILES: &[SkillFile] = skill_files![
    "effect-livecoding/SKILL.md",
    "effect-livecoding/references/sdk-workspace.md",
    "effect-livecoding/references/starter.html",
    "hypercolor-control/SKILL.md",
    "hypercolor-control/references/automation.md",
    "hypercolor-control/references/surfaces.md",
    "hypercolor-control/references/troubleshooting.md",
    "hypercolor-control/references/zones-and-scenes.md",
    "rig-setup/SKILL.md",
    "rig-setup/references/case-spec.md",
    "rig-setup/references/cases/lian-li-o11d-evo-rgb.json",
    "rig-setup/references/coverage.md",
    "rig-setup/references/daemon-api.md",
    "rig-setup/references/dial-in.md",
    "rig-setup/references/rig-spec.md",
    "rig-setup/references/rigs/o11d-evo-rgb-reversed-bridge-example.json",
    "rig-setup/references/rigs/o11d-evo-rgb-reversed-example.json",
    "rig-setup/scripts/coverage.py",
    "rig-setup/scripts/gen_layout.py",
    "rig-setup/scripts/request_support.py",
];

/// One skill: a guide and the files it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Skill {
    pub name: &'static str,
    /// What it is for, in one line for a person. Agents choose by the longer
    /// description in the frontmatter.
    pub summary: &'static str,
}

/// The skill for everyday requests.
pub const CONTROL: Skill = Skill {
    name: "hypercolor-control",
    summary: "Everyday control, and finding out why something is dark, slow, or wrong",
};

pub const SKILLS: &[Skill] = &[
    CONTROL,
    Skill {
        name: "effect-livecoding",
        summary: "Write, fix, and tune effects on the running lights",
    },
    Skill {
        name: "rig-setup",
        summary: "Map a PC build into a layout and a scene",
    },
];

/// Only a stub contains this, so its presence tells a stub from a full guide
/// or somebody's own file.
const STUB_MARK: &str = "`hypercolor skill install` writes this file";

impl Skill {
    pub fn find(name: &str) -> Option<&'static Self> {
        SKILLS.iter().find(|skill| skill.name == name)
    }

    pub fn files(&self) -> impl Iterator<Item = &'static SkillFile> + use<> {
        let name = self.name;
        SKILL_FILES.iter().filter(move |file| file.skill() == name)
    }

    /// One of the skill's files, by the path its guide uses.
    pub fn file(&self, name: &str) -> Option<&'static SkillFile> {
        self.files().find(|file| file.name() == name)
    }

    /// Whether the guide runs scripts, which have to be files on disk.
    pub fn has_scripts(&self) -> bool {
        self.files().any(|file| file.name().starts_with("scripts/"))
    }

    /// The YAML at the top of `SKILL.md`: the name, and the description an
    /// agent matches requests against.
    pub fn frontmatter(&self) -> &'static str {
        self.manifest().0
    }

    /// `SKILL.md` without its frontmatter.
    pub fn guide(&self) -> &'static str {
        self.manifest().1
    }

    fn manifest(&self) -> (&'static str, &'static str) {
        self.file(MANIFEST)
            .and_then(|file| file.text.strip_prefix("---\n"))
            .and_then(|rest| rest.split_once("\n---\n"))
            .map(|(frontmatter, guide)| (frontmatter, guide.trim_start()))
            .expect("a compiled-in SKILL.md opens with frontmatter")
    }

    /// The `SKILL.md` to install for an agent. It keeps the frontmatter, so
    /// the agent picks the skill for the same requests, and sends it to the
    /// guide in the installed Hypercolor instead of carrying a copy that ages.
    pub fn stub(&self) -> String {
        let Self { name, .. } = self;
        let frontmatter = self.frontmatter();
        let title = self.guide().lines().next().unwrap_or_default();
        format!(
            r"---
{frontmatter}
---

{title}

The guide for this skill comes with Hypercolor, so it matches the installed version. Load it
before you do anything else:

```bash
hypercolor skill get {name}
```

Read all of the output, without `head` or `tail`. It says how to open the other files it names.

If that does not work:

- **You are connected to Hypercolor over MCP.** Read the resource `skill://{name}/SKILL.md`.
- **`hypercolor` is not found.** It can be installed without being on `PATH`. The macOS app keeps
  it at `/Applications/Hypercolor.app/Contents/MacOS/hypercolor`. On Windows, use the newest
  `$env:ProgramFiles\Hypercolor\units\*\hypercolor.exe`.
- **`hypercolor` does not know `skill`, or runs only on another computer.** Read the guide on
  GitHub, and the files it names from the same folder. Use the version that is running, which
  `hypercolor --version` prints and `http://<host>:9420/health` returns, in place of the one here:
  - up to 0.13.0:
    <https://raw.githubusercontent.com/hyperb1iss/hypercolor/v0.13.0/skills/{name}/SKILL.md>
  - newer:
    `https://raw.githubusercontent.com/hyperb1iss/hypercolor/v<version>/crates/hypercolor-skills/guides/{name}/SKILL.md`

{STUB_MARK} and replaces it when it changes, so keep notes of
your own somewhere else.
"
        )
    }
}

/// Whether `text` is a stub, from this version or another one.
pub fn is_stub(text: &str) -> bool {
    text.contains(STUB_MARK)
}
