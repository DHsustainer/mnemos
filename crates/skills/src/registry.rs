//! Registry client — discovers, installs, updates skills from a Git-based
//! trusted registry.
//!
//! Registry layout:
//!   index.json — { "skills": [ { id, version, sha256, repo_url, path } ] }
//!   skills/<id>/SKILL.md (vendored copy)

use crate::error::{Error, Result};
use crate::manifest::SkillManifest;
use git2::Repository;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryIndex {
    pub registry_version: u32,
    pub skills: Vec<RegistryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryEntry {
    pub id: String,
    pub version: String,
    pub sha256: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

pub struct RegistryClient {
    repo_url: String,
    cache_dir: PathBuf,
    install_dir: PathBuf,
}

impl RegistryClient {
    pub fn new(repo_url: impl Into<String>, cache_dir: PathBuf, install_dir: PathBuf) -> Self {
        Self {
            repo_url: repo_url.into(),
            cache_dir,
            install_dir,
        }
    }

    pub fn default_paths() -> (PathBuf, PathBuf) {
        let base = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".mnemos")
            .join("skills");
        (base.join("registry-cache"), base.join("installed"))
    }

    pub fn fetch_or_clone(&self) -> Result<()> {
        std::fs::create_dir_all(&self.cache_dir)?;
        let repo_dir = self.cache_dir.join("repo");
        if repo_dir.join(".git").exists() {
            let repo = Repository::open(&repo_dir)?;
            let mut remote = repo.find_remote("origin")?;
            remote.fetch(&["HEAD"], None, None)?;
            let head = repo.find_reference("FETCH_HEAD")?;
            let oid = head
                .target()
                .ok_or_else(|| Error::Other("no fetch head".into()))?;
            let commit = repo.find_commit(oid)?;
            repo.reset(commit.as_object(), git2::ResetType::Hard, None)?;
        } else {
            std::fs::create_dir_all(&repo_dir)?;
            Repository::clone(&self.repo_url, &repo_dir)?;
        }
        Ok(())
    }

    pub fn read_index(&self) -> Result<RegistryIndex> {
        let path = self.cache_dir.join("repo").join("index.json");
        let text = std::fs::read_to_string(&path)?;
        Ok(serde_json::from_str(&text)?)
    }

    pub fn list(&self) -> Result<Vec<RegistryEntry>> {
        Ok(self.read_index()?.skills)
    }

    pub fn search(&self, query: &str) -> Result<Vec<RegistryEntry>> {
        let q = query.to_lowercase();
        Ok(self
            .list()?
            .into_iter()
            .filter(|e| {
                e.id.to_lowercase().contains(&q)
                    || e.description
                        .as_ref()
                        .map(|d| d.to_lowercase().contains(&q))
                        .unwrap_or(false)
                    || e.tags.iter().any(|t| t.to_lowercase().contains(&q))
            })
            .collect())
    }

    pub fn install(&self, id: &str) -> Result<PathBuf> {
        check_id(id)?;
        let index = self.read_index()?;
        let entry = index
            .skills
            .iter()
            .find(|e| e.id == id)
            .ok_or_else(|| Error::NotFound(id.into()))?;
        let src = self.cache_dir.join("repo").join("skills").join(id);
        if !src.exists() {
            return Err(Error::NotFound(format!("{id} in repo")));
        }
        let skill_md = src.join("SKILL.md");
        let bytes = std::fs::read(&skill_md)?;
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let got = format!("{:x}", hasher.finalize());
        if got != entry.sha256 {
            return Err(Error::ChecksumMismatch(id.into()));
        }
        let dst = self.install_dir.join(id);
        std::fs::create_dir_all(&dst)?;
        copy_dir(&src, &dst)?;
        Ok(dst)
    }

    pub fn installed_manifest(&self, id: &str) -> Result<SkillManifest> {
        check_id(id)?;
        let path = self.install_dir.join(id).join("SKILL.md");
        let skill = crate::loader::load_skill(&path)?;
        Ok(skill.manifest)
    }

    pub fn list_installed(&self) -> Result<Vec<PathBuf>> {
        if !self.install_dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for e in walkdir::WalkDir::new(&self.install_dir)
            .into_iter()
            .flatten()
        {
            if e.file_type().is_file()
                && e.file_name().to_string_lossy().to_lowercase() == "skill.md"
            {
                out.push(e.path().to_path_buf());
            }
        }
        Ok(out)
    }

    /// Returns fully loaded skill manifests for everything that is currently installed.
    pub fn installed_skills(&self) -> Result<Vec<crate::manifest::Skill>> {
        let mut out = Vec::new();
        for path in self.list_installed()? {
            match crate::loader::load_skill(&path) {
                Ok(s) => out.push(s),
                Err(e) => tracing::warn!("skip {}: {}", path.display(), e),
            }
        }
        Ok(out)
    }

    pub fn install_dir(&self) -> &std::path::Path {
        &self.install_dir
    }

    pub fn cache_dir(&self) -> &std::path::Path {
        &self.cache_dir
    }

    pub fn uninstall(&self, id: &str) -> Result<()> {
        check_id(id)?;
        let path = self.install_dir.join(id);
        if path.exists() {
            std::fs::remove_dir_all(&path)?;
        }
        Ok(())
    }

    pub fn is_installed(&self, id: &str) -> bool {
        self.install_dir.join(id).join("SKILL.md").exists()
    }
}

/// Un id de skill es `nombre` o `espacio/nombre`: segmentos de letras, números, `.`,
/// `_` y `-`, que no empiezan por punto.
///
/// El id llega de la interfaz y del CLI y se une a una ruta. Sin esta comprobación,
/// `uninstall("../..")` hacía `remove_dir_all` del directorio de datos de Mnemos, y un
/// id absoluto (`/home/u`) sustituía la ruta entera: `Path::join` descarta lo anterior.
fn check_id(id: &str) -> Result<()> {
    let segment_ok = |seg: &str| {
        !seg.is_empty()
            && !seg.starts_with('.')
            && seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    if id.len() <= 200 && id.split('/').count() <= 3 && id.split('/').all(segment_ok) {
        Ok(())
    } else {
        Err(Error::NotFound(format!("id de skill no válido: {id:?}")))
    }
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ft.is_dir() {
            std::fs::create_dir_all(&dst_path)?;
            copy_dir(&entry.path(), &dst_path)?;
        } else {
            std::fs::copy(entry.path(), &dst_path)?;
        }
    }
    Ok(())
}
