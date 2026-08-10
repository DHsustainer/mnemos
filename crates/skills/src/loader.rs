use crate::error::{Error, Result};
use crate::manifest::{normalize_frontmatter, Skill, SkillManifest};
use gray_matter::engine::YAML;
use gray_matter::Matter;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub fn load_skill(path: &Path) -> Result<Skill> {
    let raw = std::fs::read_to_string(path)?;
    let matter = Matter::<YAML>::new();
    let parsed = matter.parse(&raw);
    let fm = parsed
        .data
        .ok_or_else(|| Error::InvalidManifest("missing frontmatter".into()))?;
    let yaml_value: serde_yaml::Value = fm
        .deserialize()
        .map_err(|e| Error::InvalidManifest(format!("frontmatter deserialize: {e}")))?;
    let manifest: SkillManifest = serde_yaml::from_value(normalize_frontmatter(yaml_value))?;
    let source_dir = path
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    Ok(Skill {
        manifest,
        body: parsed.content,
        source_dir,
    })
}

pub fn load_skill_dir(dir: &Path) -> Result<Vec<Skill>> {
    let mut out = Vec::new();
    for entry in WalkDir::new(dir).follow_links(true).into_iter().flatten() {
        if entry.file_type().is_file() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name == "skill.md" {
                match load_skill(entry.path()) {
                    Ok(s) => out.push(s),
                    Err(e) => tracing::warn!("skip {}: {}", entry.path().display(), e),
                }
            }
        }
    }
    Ok(out)
}
