use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Trust {
    Verified,
    Community,
    #[default]
    Local,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillManifest {
    pub id: String,
    pub version: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub trust: Trust,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub requires: SkillRequires,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SkillRequires {
    #[serde(default)]
    pub toolset: Vec<String>,
    #[serde(default)]
    pub llm_min: Option<String>,
    #[serde(default)]
    pub mcp_servers: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Skill {
    pub manifest: SkillManifest,
    pub body: String,
    pub source_dir: PathBuf,
}

/// Reconcilia el frontmatter con nuestro esquema antes de deserializarlo como
/// `SkillManifest`. Dos formas de entrada:
///
/// - El nuestro: `id` (obligatorio) + `version` (obligatorio) + `trust`/`requires`.
/// - El estándar comunitario Agent Skills (el que usa Claude Code y repos como
///   Gentleman-Skills): solo `name` + `description`, sin `id` ni `version` — ese
///   formato no tiene noción de versión en absoluto.
///
/// Sin esto, cualquier SKILL.md que no sea nuestro (instalado a mano, copiado de
/// otro repo de skills) fallaba a deserializar con "missing field `id`" aunque el
/// frontmatter fuera perfectamente válido para su propio estándar. `name` pasa a
/// `id` cuando falta `id`; `version` se rellena con un valor centinela cuando el
/// frontmatter no trae ninguno — nada que dependa de comparar versiones (el
/// registry) ve jamás un skill que no traiga la suya de verdad.
pub(crate) fn normalize_frontmatter(mut value: serde_yaml::Value) -> serde_yaml::Value {
    const UNVERSIONED: &str = "0.0.0";
    if let Some(map) = value.as_mapping_mut() {
        let has_id = map.contains_key("id");
        if !has_id {
            if let Some(name) = map.get("name").cloned() {
                map.insert("id".into(), name);
            }
        }
        if !map.contains_key("version") {
            map.insert("version".into(), UNVERSIONED.into());
        }
    }
    value
}
