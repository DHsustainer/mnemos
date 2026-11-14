//! Git-based DB sync — export the full snapshot as JSON, commit to a git repo,
//! push/pull to share across machines.
//!
//! Sync directory (default: `~/.mnemos/sync/`) is a plain git repo.
//! The single file `mnemos-export.json` holds the full `MnemosExport` snapshot.
//!
//! Workflow:
//!   mnemos sync init [--remote <url>]   # clone or init the sync repo
//!   mnemos sync push                    # export → commit → push
//!   mnemos sync pull                    # pull → import (merge by ID/dedup)
//!   mnemos sync status                  # git status of the sync dir

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, Result};

const EXPORT_FILE: &str = "mnemos-export.json";

// ── init ─────────────────────────────────────────────────────────────────────

/// Clone `remote_url` into `sync_dir`, or initialise a new local-only repo.
pub fn init(sync_dir: &Path, remote_url: Option<&str>) -> Result<()> {
    if let Some(url) = remote_url {
        if sync_dir.exists() {
            return Err(Error::Other(format!(
                "sync dir already exists: {} (delete it first or omit --remote)",
                sync_dir.display()
            )));
        }
        // `--` para que una URL que empiece por `-` no se lea como opción, y sin el
        // transporte `ext::`, que ejecuta el comando que diga la URL.
        git(&[
            "-c",
            "protocol.ext.allow=never",
            "clone",
            "--",
            url,
            &sync_dir.to_string_lossy(),
        ])?;
    } else {
        std::fs::create_dir_all(sync_dir)?;
        // Only init if not already a repo.
        if !sync_dir.join(".git").exists() {
            git_in(sync_dir, &["init"])?;
            let gitignore = sync_dir.join(".gitignore");
            std::fs::write(gitignore, "*.db\n*.db-shm\n*.db-wal\n")?;
            git_in(sync_dir, &["add", ".gitignore"])?;
            git_in(sync_dir, &["commit", "-m", "init: mnemos sync repo"])?;
        }
    }
    Ok(())
}

// ── push ─────────────────────────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize)]
pub struct SyncReport {
    pub facts: u64,
    pub core: u64,
    pub notes: u64,
    pub edges: u64,
    pub committed: bool,
    pub pushed: bool,
    pub commit_sha: Option<String>,
    pub message: String,
}

/// Export the store snapshot, commit it, and push to origin.
pub async fn push(
    store: &mnemos::Mnemos,
    sync_dir: &Path,
    msg: Option<&str>,
) -> Result<SyncReport> {
    if !sync_dir.join(".git").exists() {
        return Err(Error::Other(format!(
            "sync dir is not a git repo: {} — run `mnemos sync init` first",
            sync_dir.display()
        )));
    }

    // Pull with rebase before writing so we don't conflict.
    let _ = Command::new("git")
        .arg("-C")
        .arg(sync_dir)
        .args(["pull", "--rebase", "--autostash"])
        .status();

    let export = store
        .export()
        .await
        .map_err(|e| Error::Other(e.to_string()))?;

    let stats = SyncReport {
        facts: export.facts.len() as u64,
        core: export.core_memories.len() as u64,
        notes: export.notes.len() as u64,
        edges: export.edges.len() as u64,
        committed: false,
        pushed: false,
        commit_sha: None,
        message: String::new(),
    };

    // El export lleva el contenido **descifrado**. Con la base cifrada se escribía así,
    // en claro, y se subía al remoto: la memoria que en disco estaba protegida quedaba
    // legible para siempre en el historial de git. Ahora viaja sellado con la misma
    // clave; quien haga `pull` necesita esa clave, y un fichero manipulado no abre.
    let json = serde_json::to_string_pretty(&export)?;
    let payload = store.seal(&json).unwrap_or(json);
    mnemos::fsperm::write_private(&sync_dir.join(EXPORT_FILE), payload.as_bytes())?;

    git_in(sync_dir, &["add", EXPORT_FILE])?;

    // Is there anything staged?
    let porcelain = Command::new("git")
        .arg("-C")
        .arg(sync_dir)
        .args(["status", "--porcelain"])
        .output()
        .map_err(|e| Error::Other(e.to_string()))?;

    if porcelain.stdout.is_empty() {
        return Ok(SyncReport {
            message: "nothing changed — already up to date".into(),
            ..stats
        });
    }

    let host = hostname();
    let default_msg = format!("mnemos sync from {host}");
    let commit_msg = msg.unwrap_or(&default_msg);
    git_in(sync_dir, &["commit", "-m", commit_msg])?;

    let sha = short_sha(sync_dir);

    // Push. `-u origin HEAD` y no `git push` a secas: en un repo recién inicializado la
    // rama no tiene upstream todavía, así que `git push` falla con "no upstream branch"
    // y el commit se quedaba **solo en local**. Como el fallo se tragaba en un warn, el
    // usuario creía haber sincronizado y en el remoto no había nada: la primera
    // sincronización de cada máquina no funcionaba, en silencio.
    let out = Command::new("git")
        .arg("-C")
        .arg(sync_dir)
        .args(["push", "-u", "origin", "HEAD"])
        .output();
    let pushed = out.as_ref().map(|o| o.status.success()).unwrap_or(false);
    let push_err = out
        .ok()
        .filter(|o| !o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
        .unwrap_or_default();

    if !pushed {
        tracing::warn!("git push falló — commit hecho en local, remoto sin actualizar: {push_err}");
    }

    Ok(SyncReport {
        committed: true,
        pushed,
        commit_sha: sha,
        // El mensaje dice qué pasó de verdad. "committed (no remote push)" a secas dejaba
        // al usuario creyendo que había sincronizado: si el push falla hay que decir por qué.
        message: if pushed {
            "committed and pushed".into()
        } else if push_err.is_empty() {
            "committed LOCALLY — no remote configured (`mnemos sync init <url>`)".into()
        } else {
            format!("committed LOCALLY — el push al remoto FALLÓ: {push_err}")
        },
        ..stats
    })
}

// ── pull ─────────────────────────────────────────────────────────────────────

/// Pull from origin and import the remote snapshot into the local store.
/// Import is merge-additive: facts dedup by (subject,predicate), core by content_hash,
/// notes/edges by id.
pub async fn pull(store: &mnemos::Mnemos, sync_dir: &Path) -> Result<SyncReport> {
    if !sync_dir.join(".git").exists() {
        return Err(Error::Other(format!(
            "sync dir is not a git repo: {} — run `mnemos sync init` first",
            sync_dir.display()
        )));
    }

    let pull_out = Command::new("git")
        .arg("-C")
        .arg(sync_dir)
        .args(["pull"])
        .output()
        .map_err(|e| Error::Other(e.to_string()))?;

    if !pull_out.status.success() {
        let stderr = String::from_utf8_lossy(&pull_out.stderr);
        return Err(Error::Other(format!("git pull failed: {stderr}")));
    }

    let export_path = sync_dir.join(EXPORT_FILE);
    if !export_path.exists() {
        return Ok(SyncReport {
            facts: 0,
            core: 0,
            notes: 0,
            edges: 0,
            committed: false,
            pushed: false,
            commit_sha: short_sha(sync_dir),
            message: "no export file on remote yet".into(),
        });
    }

    let json = store
        .unseal(&std::fs::read_to_string(&export_path)?)
        .map_err(|e| Error::Other(format!("no se pudo abrir el export: {e}")))?;
    let export: mnemos::MnemosExport = serde_json::from_str(&json)?;
    let report = store
        .import(export)
        .await
        .map_err(|e| Error::Other(e.to_string()))?;

    Ok(SyncReport {
        facts: report.facts_added,
        core: report.core_added,
        notes: report.notes_added,
        edges: report.edges_added,
        committed: false,
        pushed: false,
        commit_sha: short_sha(sync_dir),
        message: "pulled and imported".into(),
    })
}

// ── status ───────────────────────────────────────────────────────────────────

/// Returns the git status output of the sync directory.
pub fn status(sync_dir: &Path) -> Result<String> {
    if !sync_dir.join(".git").exists() {
        return Ok(format!(
            "(not initialised — run `mnemos sync init`) — {}",
            sync_dir.display()
        ));
    }
    let out = Command::new("git")
        .arg("-C")
        .arg(sync_dir)
        .args(["status", "--short", "--branch"])
        .output()
        .map_err(|e| Error::Other(e.to_string()))?;
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Default sync directory: `~/.mnemos/sync`.
pub fn default_sync_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".mnemos")
        .join("sync")
}

// ── helpers ───────────────────────────────────────────────────────────────────

fn git_in(dir: &Path, args: &[&str]) -> Result<()> {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .map_err(|e| Error::Other(e.to_string()))?;
    if !status.success() {
        return Err(Error::Other(format!(
            "git {} (in {}) exited with {:?}",
            args.join(" "),
            dir.display(),
            status.code()
        )));
    }
    Ok(())
}

fn git(args: &[&str]) -> Result<()> {
    let status = Command::new("git")
        .args(args)
        .status()
        .map_err(|e| Error::Other(e.to_string()))?;
    if !status.success() {
        return Err(Error::Other(format!(
            "git {} exited with {:?}",
            args.join(" "),
            status.code()
        )));
    }
    Ok(())
}

fn short_sha(dir: &Path) -> Option<String> {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("HOST"))
        .unwrap_or_else(|_| {
            Command::new("hostname")
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_else(|_| "unknown".to_string())
        })
}
