//! Hypercolor's own skills, served over MCP's skills extension (SEP-2640).
//!
//! A skill teaches an agent what the tool descriptions have no room for: how
//! zones and scenes behave, how to undo a change, how to write an effect. The
//! files are compiled in, so every install has the ones that describe the
//! version it runs, whichever way it was packaged.

use std::sync::LazyLock;

use rmcp::ErrorData;
use rmcp::model::{
    CacheScope, GetSkillResult, ListSkillsResult, ReadResourceResult, Resource, ResourceContents,
    SKILL_MD, Skill, SkillFrontmatter, SkillResource, SkillResources,
};

/// How long a client may keep an answer. Skills change only when Hypercolor
/// itself is updated.
const CACHE_TTL_MS: u64 = 5 * 60 * 1000;

/// One file of a skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillFile {
    /// Path below `skills/`. The first segment is the skill's name.
    pub path: &'static str,
    pub text: &'static str,
}

macro_rules! skill_files {
    ($($path:literal),+ $(,)?) => {
        &[$(SkillFile {
            path: $path,
            text: include_str!(concat!("../../../../skills/", $path)),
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

impl SkillFile {
    fn skill(&self) -> &'static str {
        self.path.split('/').next().unwrap_or(self.path)
    }

    fn uri(&self) -> String {
        format!("skill://{}", self.path)
    }

    fn mime_type(&self) -> &'static str {
        match self.path.rsplit('.').next() {
            Some("md") => "text/markdown",
            Some("html") => "text/html",
            Some("json") => "application/json",
            Some("py") => "text/x-python",
            _ => "text/plain",
        }
    }
}

/// The skills with their manifests. They never change while the daemon runs,
/// so the digests are worked out once.
static SKILLS: LazyLock<Vec<Skill>> = LazyLock::new(|| {
    SKILL_FILES
        .iter()
        .filter(|file| file.path.ends_with(SKILL_MD))
        .map(|manifest| {
            let files = SKILL_FILES
                .iter()
                .filter(|file| file.skill() == manifest.skill())
                .map(|file| SkillResource::from_bytes(file.uri(), file.text.as_bytes()))
                .collect();
            Skill::new(
                manifest.uri(),
                frontmatter(manifest.text),
                SkillResources::Files(files),
            )
        })
        .collect()
});

/// A client compares these fields with the YAML it reads itself, so they come
/// from a YAML parser too.
fn frontmatter(manifest: &str) -> SkillFrontmatter {
    let yaml = manifest
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .map(|(yaml, _)| yaml)
        .expect("a compiled-in SKILL.md opens with frontmatter");
    yaml_serde::from_str(yaml).expect("compiled-in frontmatter names and describes its skill")
}

pub(super) fn list_skills() -> ListSkillsResult {
    ListSkillsResult::with_all_items(SKILLS.clone())
        .with_ttl_ms(CACHE_TTL_MS)
        .with_cache_scope(CacheScope::Public)
}

pub(super) fn get_skill(uri: &str) -> Result<GetSkillResult, ErrorData> {
    SKILLS
        .iter()
        .find(|skill| skill.uri == uri)
        .map(|skill| {
            GetSkillResult::new(skill.clone())
                .with_ttl_ms(CACHE_TTL_MS)
                .with_cache_scope(CacheScope::Public)
        })
        .ok_or_else(|| ErrorData::invalid_params(format!("unknown skill {uri}"), None))
}

/// One skill file, or `None` when `uri` is not one.
pub(super) fn read_skill_file(uri: &str) -> Option<ReadResourceResult> {
    let file = SKILL_FILES.iter().find(|file| file.uri() == uri)?;
    Some(ReadResourceResult::new(vec![
        ResourceContents::text(file.text, uri).with_mime_type(file.mime_type()),
    ]))
}

/// Each `SKILL.md` as an ordinary resource, which is how a client without the
/// skills extension finds them.
pub(super) fn skill_resources() -> impl Iterator<Item = Resource> {
    SKILLS.iter().filter_map(|skill| {
        let manifest = SKILL_FILES.iter().find(|file| file.uri() == skill.uri)?;
        Some(
            Resource::new(&skill.uri, skill.name())
                .with_description(&skill.frontmatter.description)
                .with_mime_type(manifest.mime_type())
                .with_size(manifest.text.len() as u64),
        )
    })
}
