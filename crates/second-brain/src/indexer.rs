use crate::error::Result;
use mnemos::{Fact, Mnemos};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexerConfig {
    pub roots: Vec<PathBuf>,
    pub allowed_extensions: Vec<String>,
    pub max_file_bytes: u64,
    pub max_content_chars: usize,
    /// Lo que no se recorre, vigila ni indexa. Una entrada sin `/` es un **nombre**
    /// (carpeta o fichero) que se ignora en cualquier nivel: `node_modules`, `.git`. Una
    /// con `/` es una **ruta** (admite `~/`) y se ignora ella y lo que cuelgue de ella:
    /// sirve para dejar fuera un fichero concreto —un `ACCESOS.md` con contraseñas— sin
    /// perder todos los que se llamen igual.
    ///
    /// Sin esto el segundo cerebro no se podía encender sobre una carpeta de proyectos:
    /// `node_modules` tiene decenas de miles de `.js`/`.ts`/`.md` que el recorrido metía
    /// uno a uno en la memoria, y lo mismo `target/`, `.git/` o un `.venv`. No es ruido
    /// que empeore el recall: es ruido que lo sustituye.
    #[serde(default = "default_ignored_dirs")]
    pub ignored_dirs: Vec<String>,
}

pub fn default_ignored_dirs() -> Vec<String> {
    [
        "node_modules",
        ".git",
        "target",
        "dist",
        "build",
        "out",
        ".next",
        ".nuxt",
        ".svelte-kit",
        ".turbo",
        ".cache",
        ".venv",
        "venv",
        "__pycache__",
        ".mypy_cache",
        ".pytest_cache",
        "vendor",
        "coverage",
        ".gradle",
        ".idea",
        ".vscode",
        ".fastembed_cache",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

impl Default for IndexerConfig {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            allowed_extensions: vec![
                "md".into(),
                "txt".into(),
                "org".into(),
                "rst".into(),
                "py".into(),
                "rs".into(),
                "ts".into(),
                "tsx".into(),
                "js".into(),
                "go".into(),
            ],
            max_file_bytes: 2 * 1024 * 1024,
            max_content_chars: 32_000,
            ignored_dirs: default_ignored_dirs(),
        }
    }
}

/// Ver [`IndexerConfig::ignored_dirs`]: nombres en cualquier nivel, o rutas con `/`.
fn is_ignored(entries: &[String], p: &Path) -> bool {
    entries.iter().any(|entry| {
        if entry.contains('/') {
            let expanded = match entry.strip_prefix("~/") {
                Some(rest) => dirs::home_dir().map(|h| h.join(rest)),
                None => Some(PathBuf::from(entry)),
            };
            expanded.is_some_and(|prefix| p.starts_with(prefix))
        } else {
            p.components()
                .any(|c| c.as_os_str().to_str() == Some(entry.as_str()))
        }
    })
}

#[derive(Debug, Clone)]
pub enum IndexerEvent {
    Added(PathBuf),
    Updated(PathBuf),
    Removed(PathBuf),
}

pub struct Indexer {
    config: IndexerConfig,
    store: Mnemos,
    hashes: Arc<RwLock<HashMap<PathBuf, String>>>,
}

impl Indexer {
    pub fn new(config: IndexerConfig, store: Mnemos) -> Self {
        Self {
            config,
            store,
            hashes: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// El almacén en el que se indexa. Los tests lo usan para comprobar qué acabó
    /// escrito de verdad, en vez de fiarse del valor de retorno.
    pub fn store(&self) -> &Mnemos {
        &self.store
    }

    /// Si la extensión está en la lista blanca. Se compara **sin distinguir mayúsculas**:
    /// `NOTAS.MD` y `README.Md` son ficheros de texto igual que `notas.md`, y en macOS y
    /// Windows —donde el sistema de ficheros ya ignora la caja— dejarlos fuera era una
    /// sorpresa difícil de diagnosticar: el fichero está, el watcher lo ve, y no se indexa.
    /// Si alguna carpeta del camino está en la lista de ignorados. Lo usa también el
    /// watcher: un cambio dentro de `node_modules` tiene que ignorarse igual que en el
    /// recorrido inicial, o el primer `npm install` lo llenaría todo.
    pub fn ignored(&self, p: &Path) -> bool {
        is_ignored(&self.config.ignored_dirs, p)
    }

    pub fn allows(&self, p: &Path) -> bool {
        if self.ignored(p) {
            return false;
        }
        p.extension()
            .and_then(|e| e.to_str())
            .map(|e| {
                self.config
                    .allowed_extensions
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(e))
            })
            .unwrap_or(false)
    }

    pub async fn initial_scan(&self) -> Result<usize> {
        let mut count = 0;
        for root in &self.config.roots {
            if !root.exists() {
                continue;
            }
            // `filter_entry` poda el subárbol entero: no basta con descartar los ficheros
            // de `node_modules` al verlos, hay que no bajar ahí, o recorrerlo solo cuesta
            // minutos aunque no se indexe nada.
            let ignored = self.config.ignored_dirs.clone();
            let walker = WalkDir::new(root)
                .follow_links(false)
                .into_iter()
                .filter_entry(move |e| !(e.file_type().is_dir() && is_ignored(&ignored, e.path())));
            for entry in walker.flatten() {
                if !entry.file_type().is_file() {
                    continue;
                }
                if !self.allows(entry.path()) {
                    continue;
                }
                if self.index_file(entry.path()).await? {
                    count += 1;
                }
            }
        }
        Ok(count)
    }

    /// Indexa un fichero si hace falta. `Ok(false)` = no había nada que hacer (contenido
    /// idéntico al de la última vez, o fichero demasiado grande).
    ///
    /// El límite de tamaño se comprueba **aquí**, no en el escaneo inicial. Estaba solo
    /// allí, y el watcher —que es por donde entra casi todo: lo que se crea o se edita
    /// mientras Mnemos corre— llamaba directo a esta función. Un volcado de 800 MB
    /// guardado en una carpeta vigilada se leía entero a memoria sin que nadie mirara el
    /// tamaño. Poniéndolo aquí lo respetan los dos caminos.
    pub async fn index_file(&self, path: &Path) -> Result<bool> {
        if let Ok(m) = tokio::fs::metadata(path).await {
            if m.len() > self.config.max_file_bytes {
                tracing::debug!(
                    "second-brain: {} ignorado ({} bytes > max_file_bytes {})",
                    path.display(),
                    m.len(),
                    self.config.max_file_bytes
                );
                return Ok(false);
            }
        }
        let bytes = tokio::fs::read(path).await?;
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let hash = format!("{:x}", hasher.finalize());
        {
            let map = self.hashes.read().await;
            if map.get(path).map(|h| h == &hash).unwrap_or(false) {
                return Ok(false);
            }
        }
        let content = String::from_utf8_lossy(&bytes);
        let truncated = if content.chars().count() > self.config.max_content_chars {
            content
                .chars()
                .take(self.config.max_content_chars)
                .collect()
        } else {
            content.to_string()
        };
        let subject = format!("file://{}", path.display());
        // Tras un reinicio el mapa de hashes está vacío: sin esta comprobación, cada
        // arranque del daemon volvía a embeber todos los ficheros vigilados (1 074 en
        // una instalación real: 20 minutos de CPU) y a reescribirlos en la base.
        if self
            .store
            .fact_is_current(&subject, "content", &truncated)
            .await
        {
            self.hashes.write().await.insert(path.to_path_buf(), hash);
            return Ok(false);
        }
        let mut fact = Fact::new(subject, "content", truncated);
        fact.confidence = 1.0;
        self.store.upsert_fact(fact).await?;
        self.hashes.write().await.insert(path.to_path_buf(), hash);
        Ok(true)
    }

    pub async fn remove_file(&self, path: &Path) -> Result<()> {
        self.hashes.write().await.remove(path);
        // (we keep the Warm fact as a tombstone — could be deleted via SQL too)
        Ok(())
    }
}
