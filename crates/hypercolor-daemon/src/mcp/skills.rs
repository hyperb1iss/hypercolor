//! Hypercolor's own skills, served over MCP's skills extension (SEP-2640).
//!
//! The files come from `hypercolor-skills`, which the CLI prints them from too.

use std::sync::LazyLock;

use hypercolor_skills::{MANIFEST, SKILLS as GUIDES};
pub use hypercolor_skills::{SKILL_FILES, SkillFile};
use rmcp::ErrorData;
use rmcp::model::{
    CacheScope, GetSkillResult, ListSkillsResult, ReadResourceResult, Resource, ResourceContents,
    Skill, SkillFrontmatter, SkillResource, SkillResources,
};

/// How long a client may keep an answer. Skills change only when Hypercolor
/// itself is updated.
const CACHE_TTL_MS: u64 = 5 * 60 * 1000;

fn uri(file: &SkillFile) -> String {
    format!("skill://{}", file.path)
}

fn mime_type(file: &SkillFile) -> &'static str {
    match file.path.rsplit('.').next() {
        Some("md") => "text/markdown",
        Some("html") => "text/html",
        Some("json") => "application/json",
        Some("py") => "text/x-python",
        _ => "text/plain",
    }
}

/// The skills with their manifests. They never change while the daemon runs,
/// so the digests are worked out once.
static SKILLS: LazyLock<Vec<Skill>> = LazyLock::new(|| {
    GUIDES
        .iter()
        .map(|skill| {
            // A client compares these fields with the YAML it reads itself, so
            // they come from a YAML parser too.
            let frontmatter: SkillFrontmatter = yaml_serde::from_str(skill.frontmatter())
                .expect("compiled-in frontmatter names and describes its skill");
            let files = skill
                .files()
                .map(|file| SkillResource::from_bytes(uri(file), file.text.as_bytes()))
                .collect();
            Skill::new(
                format!("skill://{}/{MANIFEST}", skill.name),
                frontmatter,
                SkillResources::Files(files),
            )
        })
        .collect()
});

pub(super) fn list_skills() -> ListSkillsResult {
    ListSkillsResult::with_all_items(SKILLS.clone())
        .with_ttl_ms(CACHE_TTL_MS)
        .with_cache_scope(CacheScope::Public)
}

pub(super) fn get_skill(wanted: &str) -> Result<GetSkillResult, ErrorData> {
    SKILLS
        .iter()
        .find(|skill| skill.uri == wanted)
        .map(|skill| {
            GetSkillResult::new(skill.clone())
                .with_ttl_ms(CACHE_TTL_MS)
                .with_cache_scope(CacheScope::Public)
        })
        .ok_or_else(|| ErrorData::invalid_params(format!("unknown skill {wanted}"), None))
}

/// One skill file, or `None` when `wanted` is not one.
pub(super) fn read_skill_file(wanted: &str) -> Option<ReadResourceResult> {
    let file = SKILL_FILES.iter().find(|file| uri(file) == wanted)?;
    Some(ReadResourceResult::new(vec![
        ResourceContents::text(file.text, wanted).with_mime_type(mime_type(file)),
    ]))
}

/// Each `SKILL.md` as an ordinary resource, which is how a client without the
/// skills extension finds them.
pub(super) fn skill_resources() -> impl Iterator<Item = Resource> {
    SKILLS.iter().filter_map(|skill| {
        let manifest = SKILL_FILES.iter().find(|file| uri(file) == skill.uri)?;
        Some(
            Resource::new(&skill.uri, skill.name())
                .with_description(&skill.frontmatter.description)
                .with_mime_type(mime_type(manifest))
                .with_size(manifest.text.len() as u64),
        )
    })
}
