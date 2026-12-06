//! Grafo de conocimiento: qué entidades conoce Mnemos, cómo se relacionan y de dónde salió
//! cada relación.
//!
//! Se construye al vuelo sobre los hechos de la capa Warm, sin tabla propia: un grafo
//! materializado tendría que mantenerse en sincronía con cada `upsert`, `forget` y decay,
//! y con unos miles de hechos construirlo cuesta milisegundos.
//!
//! - **Nodos**: entidades y proyectos. Una entidad es el sujeto de un hecho, o un objeto
//!   que a su vez es sujeto de otro (`api-core`). Un objeto que solo aparece como valor
//!   (`"node": ">=22"`, `5`) es un atributo: se ve en la ficha de la entidad, no como nodo.
//!   Dibujar cada valor suelto convierte el grafo en una maraña de hojas.
//! - **Aristas**: `relation` entre dos entidades (un hecho cuyo objeto es otra entidad) y
//!   `mentions` de un proyecto a una entidad (hechos destilados de sesiones de ese
//!   proyecto).
//! - **Fusión**: los nombres se comparan normalizados y pasan por la tabla de alias
//!   (`entity_aliases`) antes de convertirse en nodo.
//!
//! La parte pura (`build`, `entity_detail`) no toca la base: recibe hechos, sesiones y
//! alias, y por eso se prueba sin SQLite.

use crate::error::{Error, Result};
use crate::types::{Fact, Session};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Nodo canónico del usuario. Los hechos lo llaman de muchas formas.
pub const USER_ENTITY: &str = "user";

/// Nombres que siempre son el usuario, sin que nadie tenga que fusionarlos a mano.
const USER_ALIASES: &[&str] = &[
    "user",
    "the user",
    "usuario",
    "el usuario",
    "usuaria",
    "la usuaria",
];

/// Más largo que esto no es el nombre de una cosa, es una frase.
const MAX_ENTITY_CHARS: usize = 80;

/// Cuántos nodos de entidad devuelve una consulta sin límite explícito. Por encima de
/// unos cientos, un grafo de fuerzas deja de leerse; lo demás se alcanza expandiendo.
pub const DEFAULT_NODE_LIMIT: usize = 150;

// ─── Normalización ──────────────────────────────────────────────────────────────────────

/// Forma de comparar nombres: minúsculas, sin comillas alrededor ni puntuación final, y
/// guiones, guiones bajos y espacios como un solo separador. `"API-Core".`, `api_core` y
/// `API Core` son la misma clave: `api core`.
pub fn normalize(name: &str) -> String {
    // El punto inicial se respeta: `.env` no es `env`.
    let quotes: &[char] = &['"', '\'', '`', '«', '»', '“', '”', '‘', '’'];
    let punct: &[char] = &['.', ',', ';', ':'];
    name.trim_start_matches(|c: char| c.is_whitespace() || quotes.contains(&c))
        .trim_end_matches(|c: char| c.is_whitespace() || quotes.contains(&c) || punct.contains(&c))
        .split(|c: char| c.is_whitespace() || c == '-' || c == '_')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// `true` si el texto es un valor y no el nombre de algo: números, booleanos, JSON,
/// frases largas. Un literal nunca es nodo, aunque aparezca como sujeto.
pub fn is_literal(name: &str) -> bool {
    let n = normalize(name);
    if n.is_empty() || n.chars().count() > MAX_ENTITY_CHARS || n.contains('\n') {
        return true;
    }
    if n.parse::<f64>().is_ok() {
        return true;
    }
    if matches!(
        n.as_str(),
        "true" | "false" | "null" | "none" | "nil" | "yes" | "no" | "sí" | "si" | "n/a"
    ) {
        return true;
    }
    let raw = name.trim();
    raw.starts_with('{') || raw.starts_with('[') || raw.contains("\": ")
}

// ─── Alias ──────────────────────────────────────────────────────────────────────────────

/// Un alias guardado: `alias` se dibuja como `canonical`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EntityAlias {
    pub alias: String,
    pub canonical: String,
    pub created_at: DateTime<Utc>,
}

/// Resolución de nombres a su entidad canónica: alias del usuario + los del usuario de
/// serie. Las cadenas no se siguen aquí porque `AliasStore::set` nunca las deja guardar.
#[derive(Debug, Clone, Default)]
pub struct Aliases {
    map: HashMap<String, String>,
}

impl Aliases {
    pub fn new(stored: &[EntityAlias]) -> Self {
        let mut map: HashMap<String, String> = USER_ALIASES
            .iter()
            .map(|a| (a.to_string(), USER_ENTITY.to_string()))
            .collect();
        for a in stored {
            map.insert(a.alias.clone(), a.canonical.clone());
        }
        Self { map }
    }

    /// Id canónico de un nombre (ya normalizado o no).
    pub fn resolve(&self, name: &str) -> String {
        let n = normalize(name);
        self.map.get(&n).cloned().unwrap_or(n)
    }
}

#[derive(Clone)]
pub struct AliasStore {
    pool: SqlitePool,
}

impl AliasStore {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn list(&self) -> Result<Vec<EntityAlias>> {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT alias, canonical, created_at FROM entity_aliases ORDER BY canonical, alias",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(alias, canonical, at)| EntityAlias {
                alias,
                canonical,
                created_at: DateTime::parse_from_rfc3339(&at)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            })
            .collect())
    }

    /// Fusiona `alias` dentro de `canonical`. Devuelve el canónico final.
    ///
    /// Nunca deja cadenas ni ciclos: si `canonical` ya es alias de otra cosa, `alias` va
    /// directo a esa otra cosa; y lo que apuntaba a `alias` pasa a apuntar al canónico
    /// final. Así resolver es siempre un solo salto.
    pub async fn set(&self, alias: &str, canonical: &str) -> Result<String> {
        let alias = normalize(alias);
        let target = normalize(canonical);
        if alias.is_empty() || target.is_empty() {
            return Err(Error::Other(
                "alias y entidad no pueden estar vacíos".into(),
            ));
        }
        let current = Aliases::new(&self.list().await?);
        let target = current.resolve(&target);
        if alias == target {
            return Err(Error::Other(format!("«{alias}» ya es esa entidad")));
        }
        if alias == USER_ENTITY || USER_ALIASES.contains(&alias.as_str()) {
            // El nodo del usuario puede absorber nombres («Daniel Herrera»), pero no
            // fusionarse dentro de otra cosa: se perderían sus alias de serie.
            return Err(Error::Other(
                "el usuario no se puede fusionar dentro de otra entidad".into(),
            ));
        }
        let now = Utc::now().to_rfc3339();
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO entity_aliases (alias, canonical, created_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(alias) DO UPDATE SET canonical = excluded.canonical",
        )
        .bind(&alias)
        .bind(&target)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE entity_aliases SET canonical = ?1 WHERE canonical = ?2")
            .bind(&target)
            .bind(&alias)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(target)
    }

    /// Separa un alias de su entidad. `true` si existía.
    pub async fn remove(&self, alias: &str) -> Result<bool> {
        let r = sqlx::query("DELETE FROM entity_aliases WHERE alias = ?1")
            .bind(normalize(alias))
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() > 0)
    }
}

// ─── Proyectos ──────────────────────────────────────────────────────────────────────────

/// Raíz del proyecto de un directorio de trabajo: el repo git que lo contiene. Un worktree
/// (`.git` es un fichero `gitdir: …/repo/.git/worktrees/x`) cuenta como su repo principal,
/// para que trabajar en una rama aparte no parta el proyecto en dos. Sin repo, el propio
/// directorio. Nunca sube hasta `$HOME` ni la raíz: si `$HOME` fuera un repo de dotfiles,
/// todo acabaría siendo un solo proyecto.
pub fn project_root(cwd: &Path) -> PathBuf {
    git_root(cwd).unwrap_or_else(|| cwd.to_path_buf())
}

/// Si `path` está dentro de un worktree de git: su `.git` más cercano es un fichero que
/// apunta a `…/.git/worktrees/<nombre>`. Por el nombre de la carpeta no se sabe (los hay
/// `.wt-x`, `repo-wt-x`…); por esto, siempre. Un submódulo también tiene `.git` fichero,
/// pero apunta a `…/.git/modules/…` y no cuenta.
pub fn is_worktree(path: &Path) -> bool {
    let home = dirs::home_dir();
    for dir in path.ancestors() {
        if dir.parent().is_none() || home.as_deref() == Some(dir) {
            break;
        }
        let git = dir.join(".git");
        if git.is_dir() {
            return false;
        }
        if git.is_file() {
            return std::fs::read_to_string(&git)
                .map(|s| s.contains("/worktrees/"))
                .unwrap_or(false);
        }
    }
    false
}

/// El repo git que contiene `cwd`, si hay uno (ver `project_root`).
pub fn git_root(cwd: &Path) -> Option<PathBuf> {
    let home = dirs::home_dir();
    for dir in cwd.ancestors() {
        if dir.parent().is_none() || home.as_deref() == Some(dir) {
            break;
        }
        let git = dir.join(".git");
        if git.is_dir() {
            return Some(dir.to_path_buf());
        }
        if git.is_file() {
            let main = std::fs::read_to_string(&git)
                .ok()
                .and_then(|s| {
                    s.trim()
                        .strip_prefix("gitdir:")
                        .map(|p| p.trim().to_string())
                })
                .and_then(|p| main_repo_of(&dir.join(p)));
            return Some(main.unwrap_or_else(|| dir.to_path_buf()));
        }
    }
    None
}

/// `…/repo/.git/worktrees/x` → `…/repo`.
fn main_repo_of(gitdir: &Path) -> Option<PathBuf> {
    gitdir
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == ".git"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

/// A qué proyecto pertenece cada sesión y cada documento.
#[derive(Debug, Clone, Default)]
pub struct Projects {
    /// Por id de sesión. Las sesiones sin directorio (`default`, `mnemos chat`) no tienen
    /// proyecto: sus hechos cuentan para el grafo pero no cuelgan de nadie.
    pub by_session: HashMap<String, Project>,
    /// Por ruta de documento del segundo cerebro.
    pub by_document: HashMap<String, Project>,
}

/// Resuelve proyectos mirando el disco (sube buscando `.git`), con caché por directorio:
/// mil documentos de la misma carpeta cuestan una búsqueda.
impl Projects {
    /// Proyecto del origen de un hecho: una sesión, o un documento cuando el hecho se
    /// destiló de un fichero del segundo cerebro (`file://<ruta>`).
    pub fn of_source(&self, source: &str) -> Option<&Project> {
        match source.strip_prefix(DOCUMENT_PREFIX) {
            Some(path) => self.by_document.get(path),
            None => self.by_session.get(source),
        }
    }
}

pub fn resolve_projects(sessions: &[Session], documents: &[String]) -> Projects {
    let mut cache: HashMap<PathBuf, Project> = HashMap::new();
    let mut resolve = |dir: PathBuf| {
        cache
            .entry(dir.clone())
            .or_insert_with(|| Project::from_root(&project_root(&dir)))
            .clone()
    };
    let mut out = Projects::default();
    for s in sessions {
        let Some(label) = s
            .label
            .as_deref()
            .filter(|l| l.starts_with('/') || l.starts_with('~'))
        else {
            continue;
        };
        out.by_session
            .insert(s.id.clone(), resolve(expand_home(label)));
    }
    // Un documento cuelga de su repo git, o si no está en ninguno, del proyecto conocido
    // (por las sesiones) más profundo que lo contenga. Si no, de nadie: cada carpeta de
    // notas sueltas no es un proyecto, y tratarla como tal llenaba el grafo de cientos.
    let mut known: Vec<Project> = out.by_session.values().cloned().collect();
    known.sort_by_key(|p| std::cmp::Reverse(p.path.len()));
    known.dedup_by(|a, b| a.id == b.id);
    let mut git_cache: HashMap<PathBuf, Option<Project>> = HashMap::new();
    for path in documents {
        let Some(dir) = Path::new(path).parent() else {
            continue;
        };
        let by_git = git_cache
            .entry(dir.to_path_buf())
            .or_insert_with(|| git_root(dir).map(|r| Project::from_root(&r)))
            .clone();
        let project = by_git.or_else(|| {
            known
                .iter()
                .find(|p| Path::new(path).starts_with(&p.path))
                .cloned()
        });
        if let Some(p) = project {
            out.by_document.insert(path.clone(), p);
        }
    }
    out
}

/// Prefijo con el que el segundo cerebro guarda cada documento: `file://<ruta>` →
/// `content` → el texto. Un documento no es una entidad: es una fuente que las menciona.
pub const DOCUMENT_PREFIX: &str = "file://";

pub fn document_path(f: &Fact) -> Option<&str> {
    f.subject
        .strip_prefix(DOCUMENT_PREFIX)
        .filter(|_| f.predicate == "content")
}

fn expand_home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(p),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Project {
    /// `project:/ruta/absoluta` — no choca con ningún nombre de entidad normalizado.
    pub id: String,
    pub name: String,
    pub path: String,
}

impl Project {
    fn from_root(root: &Path) -> Self {
        let path = root.to_string_lossy().to_string();
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.clone());
        Self {
            id: format!("project:{path}"),
            name,
            path,
        }
    }
}

// ─── Consulta ───────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GraphQuery {
    /// Solo hechos de sesiones de este proyecto (`project:/ruta` o la ruta a secas).
    pub project: Option<String>,
    /// Lo que Mnemos sabía en esa fecha: hechos creados antes. Lo olvidado después ya no
    /// está en la base, así que esto es una cota inferior, no una foto exacta.
    pub as_of: Option<DateTime<Utc>>,
    /// Centra el grafo en una entidad: ella, sus vecinas y lo que las une.
    pub focus: Option<String>,
    /// Máximo de nodos de entidad. 0 = `DEFAULT_NODE_LIMIT`.
    pub limit: usize,
    pub min_confidence: Option<f32>,
    /// Añade los documentos del segundo cerebro: cuelgan de su proyecto y se unen a las
    /// entidades que nombran. Apagado por defecto: son miles y tapan lo demás.
    pub include_documents: bool,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    User,
    Entity,
    Project,
    Document,
}

#[derive(Debug, Clone, Serialize)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    /// Hechos en los que aparece (como sujeto u objeto).
    pub fact_count: usize,
    /// Aristas que tiene en el grafo completo, no solo en lo devuelto.
    pub degree: usize,
    /// Nombres con los que aparece en los hechos, si son más de uno.
    pub names: Vec<String>,
    pub needs_review: usize,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    /// Un hecho une dos entidades.
    Relation,
    /// Un proyecto (por sus sesiones) o un documento (por su texto) nombra una entidad.
    Mentions,
    /// Un proyecto contiene un documento.
    Contains,
}

#[derive(Debug, Clone, Serialize)]
pub struct GraphEdge {
    pub id: String,
    pub source: String,
    pub target: String,
    pub kind: EdgeKind,
    /// Los predicados que unen a los dos, sin repetir (`usa`, `depende de`…).
    pub labels: Vec<String>,
    pub fact_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct GraphStats {
    pub facts: usize,
    pub entities: usize,
    pub projects: usize,
    pub relations: usize,
    /// Hechos que no unen dos entidades (su objeto es un valor).
    pub attributes: usize,
    /// Documentos del segundo cerebro (estén o no en la respuesta).
    pub documents: usize,
    /// Nodos que no caben en el límite.
    pub hidden_nodes: usize,
    /// Cuándo se aprendió el primer y el último hecho (sin documentos): el rango de la
    /// línea de tiempo de «qué sabía en esa fecha».
    pub first_fact_at: Option<DateTime<Utc>>,
    pub last_fact_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct KnowledgeGraph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub stats: GraphStats,
}

/// Lo que ya se sabe de un hecho para construir el grafo.
struct Placed<'a> {
    fact: &'a Fact,
    subject: String,
    /// `Some` si el objeto es otra entidad.
    object: Option<String>,
    project: Option<&'a Project>,
}

fn place<'a>(
    facts: &'a [Fact],
    projects: &'a Projects,
    aliases: &Aliases,
    q: &GraphQuery,
) -> Vec<Placed<'a>> {
    let wanted_project = q.project.as_deref().map(|p| {
        if p.starts_with("project:") {
            p.to_string()
        } else {
            format!("project:{p}")
        }
    });
    let kept: Vec<&Fact> = facts
        .iter()
        .filter(|f| q.as_of.is_none_or(|t| f.created_at <= t))
        .filter(|f| q.min_confidence.is_none_or(|c| f.confidence >= c))
        .filter(|f| document_path(f).is_none() && !is_literal(&f.subject))
        .collect();
    let subjects: HashSet<String> = kept.iter().map(|f| aliases.resolve(&f.subject)).collect();
    kept.into_iter()
        .filter_map(|f| {
            let project = f
                .source_session
                .as_deref()
                .and_then(|s| projects.of_source(s));
            if let Some(w) = &wanted_project {
                if project.map(|p| &p.id) != Some(w) {
                    return None;
                }
            }
            let subject = aliases.resolve(&f.subject);
            let object = (!is_literal(&f.object))
                .then(|| aliases.resolve(&f.object))
                .filter(|o| subjects.contains(o) && *o != subject);
            Some(Placed {
                fact: f,
                subject,
                object,
                project,
            })
        })
        .collect()
}

/// Construye el grafo. Puro: todo lo que necesita llega como argumento.
pub fn build(
    facts: &[Fact],
    projects: &Projects,
    aliases: &Aliases,
    q: &GraphQuery,
) -> KnowledgeGraph {
    let placed = place(facts, projects, aliases, q);
    let learned = facts
        .iter()
        .filter(|f| document_path(f).is_none())
        .map(|f| f.created_at);
    let (first_fact_at, last_fact_at) = (learned.clone().min(), learned.max());

    // Nodos y aristas del grafo completo.
    let mut nodes: HashMap<String, GraphNode> = HashMap::new();
    let mut names: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut edges: HashMap<(String, String, EdgeKind), GraphEdge> = HashMap::new();
    let mut stats = GraphStats {
        facts: placed.len(),
        first_fact_at,
        last_fact_at,
        ..Default::default()
    };

    let touch = |nodes: &mut HashMap<String, GraphNode>, id: &str, review: bool| {
        let n = nodes.entry(id.to_string()).or_insert_with(|| GraphNode {
            id: id.to_string(),
            label: id.to_string(),
            kind: if id == USER_ENTITY {
                NodeKind::User
            } else {
                NodeKind::Entity
            },
            fact_count: 0,
            degree: 0,
            names: Vec::new(),
            needs_review: 0,
            path: None,
        });
        n.fact_count += 1;
        n.needs_review += review as usize;
    };

    for p in &placed {
        let f = p.fact;
        touch(&mut nodes, &p.subject, f.needs_review);
        names
            .entry(p.subject.clone())
            .or_default()
            .insert(f.subject.trim().to_string());

        if let Some(o) = &p.object {
            touch(&mut nodes, o, f.needs_review);
            names
                .entry(o.clone())
                .or_default()
                .insert(f.object.trim().to_string());
            let e = edges
                .entry((p.subject.clone(), o.clone(), EdgeKind::Relation))
                .or_insert_with(|| GraphEdge {
                    id: String::new(),
                    source: p.subject.clone(),
                    target: o.clone(),
                    kind: EdgeKind::Relation,
                    labels: Vec::new(),
                    fact_ids: Vec::new(),
                });
            if !e.labels.contains(&f.predicate) {
                e.labels.push(f.predicate.clone());
            }
            e.fact_ids.push(f.id.clone());
        } else {
            stats.attributes += 1;
        }

        if let Some(proj) = p.project {
            let pn = nodes.entry(proj.id.clone()).or_insert_with(|| GraphNode {
                id: proj.id.clone(),
                label: proj.name.clone(),
                kind: NodeKind::Project,
                fact_count: 0,
                degree: 0,
                names: Vec::new(),
                needs_review: 0,
                path: Some(proj.path.clone()),
            });
            pn.fact_count += 1;
            let e = edges
                .entry((proj.id.clone(), p.subject.clone(), EdgeKind::Mentions))
                .or_insert_with(|| GraphEdge {
                    id: String::new(),
                    source: proj.id.clone(),
                    target: p.subject.clone(),
                    kind: EdgeKind::Mentions,
                    labels: Vec::new(),
                    fact_ids: Vec::new(),
                });
            e.fact_ids.push(f.id.clone());
        }
    }

    // Etiqueta: el nombre más frecuente tal como se escribió, no la clave en minúsculas.
    // A igualdad, el primero en orden: la etiqueta no cambia entre dos consultas.
    let mut spelled: HashMap<String, HashMap<String, usize>> = HashMap::new();
    for p in &placed {
        *spelled
            .entry(p.subject.clone())
            .or_default()
            .entry(p.fact.subject.trim().to_string())
            .or_default() += 1;
    }
    for (id, n) in nodes.iter_mut() {
        if n.kind != NodeKind::Entity {
            continue;
        }
        if let Some(best) = spelled.get(id).and_then(|m| {
            m.iter()
                .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
                .map(|(s, _)| s.clone())
        }) {
            n.label = best;
        }
        if let Some(ns) = names.get(id) {
            if ns.len() > 1 {
                n.names = ns.iter().cloned().collect();
            }
        }
    }
    if let Some(u) = nodes.get_mut(USER_ENTITY) {
        u.names = names
            .get(USER_ENTITY)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
    }

    let documents: Vec<(&str, &Fact)> = facts
        .iter()
        .filter(|f| q.as_of.is_none_or(|t| f.created_at <= t))
        .filter_map(|f| document_path(f).map(|p| (p, f)))
        .collect();
    stats.documents = documents.len();
    if q.include_documents && !documents.is_empty() {
        let mut variants: Vec<(String, String)> = Vec::new();
        for (id, n) in &nodes {
            if !matches!(n.kind, NodeKind::Entity | NodeKind::User) {
                continue;
            }
            let mut v: BTreeSet<String> = names.get(id).cloned().unwrap_or_default();
            v.insert(n.label.clone());
            if n.kind == NodeKind::Entity {
                v.insert(id.clone());
            }
            variants.extend(v.into_iter().map(|name| (name, id.clone())));
        }
        let mentions = document_mentions(&documents, &variants);
        for (i, (path, f)) in documents.iter().enumerate() {
            let project = projects.by_document.get(*path);
            if let Some(w) = &q.project {
                let w = w.strip_prefix("project:").unwrap_or(w);
                if project.map(|p| p.path.as_str()) != Some(w) {
                    continue;
                }
            }
            let id = format!("doc:{path}");
            nodes.insert(
                id.clone(),
                GraphNode {
                    id: id.clone(),
                    label: Path::new(path)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.to_string()),
                    kind: NodeKind::Document,
                    fact_count: 1,
                    degree: 0,
                    names: Vec::new(),
                    needs_review: f.needs_review as usize,
                    path: Some(path.to_string()),
                },
            );
            if let Some(proj) = project {
                nodes.entry(proj.id.clone()).or_insert_with(|| GraphNode {
                    id: proj.id.clone(),
                    label: proj.name.clone(),
                    kind: NodeKind::Project,
                    fact_count: 0,
                    degree: 0,
                    names: Vec::new(),
                    needs_review: 0,
                    path: Some(proj.path.clone()),
                });
                edges.insert(
                    (proj.id.clone(), id.clone(), EdgeKind::Contains),
                    GraphEdge {
                        id: String::new(),
                        source: proj.id.clone(),
                        target: id.clone(),
                        kind: EdgeKind::Contains,
                        labels: Vec::new(),
                        fact_ids: vec![f.id.clone()],
                    },
                );
            }
            for entity in mentions.get(&i).into_iter().flatten() {
                edges.insert(
                    (id.clone(), entity.clone(), EdgeKind::Mentions),
                    GraphEdge {
                        id: String::new(),
                        source: id.clone(),
                        target: entity.clone(),
                        kind: EdgeKind::Mentions,
                        labels: Vec::new(),
                        fact_ids: vec![f.id.clone()],
                    },
                );
            }
        }
    }

    for ((s, t, _), _) in edges.iter() {
        if let Some(n) = nodes.get_mut(s) {
            n.degree += 1;
        }
        if let Some(n) = nodes.get_mut(t) {
            n.degree += 1;
        }
    }

    stats.entities = nodes
        .values()
        .filter(|n| matches!(n.kind, NodeKind::Entity | NodeKind::User))
        .count();
    stats.projects = nodes
        .values()
        .filter(|n| n.kind == NodeKind::Project)
        .count();
    stats.relations = edges.keys().filter(|k| k.2 == EdgeKind::Relation).count();

    // Qué se devuelve: con foco, la entidad y sus vecinas; sin foco, las más conectadas.
    let limit = if q.limit == 0 {
        DEFAULT_NODE_LIMIT
    } else {
        q.limit
    };
    let keep: HashSet<String> = match q.focus.as_deref().map(|f| {
        if f.starts_with("project:") {
            f.to_string()
        } else {
            aliases.resolve(f)
        }
    }) {
        Some(focus) if nodes.contains_key(&focus) => {
            let mut neigh: Vec<&GraphNode> = edges
                .keys()
                .filter_map(|(s, t, _)| {
                    if *s == focus {
                        nodes.get(t)
                    } else if *t == focus {
                        nodes.get(s)
                    } else {
                        None
                    }
                })
                .collect();
            neigh.sort_by(|a, b| rank(b).cmp(&rank(a)).then_with(|| a.id.cmp(&b.id)));
            neigh.dedup_by(|a, b| a.id == b.id);
            std::iter::once(focus)
                .chain(neigh.into_iter().take(limit).map(|n| n.id.clone()))
                .collect()
        }
        _ => {
            let mut entities: Vec<&GraphNode> = nodes
                .values()
                .filter(|n| matches!(n.kind, NodeKind::Entity | NodeKind::User))
                .collect();
            entities.sort_by(|a, b| rank(b).cmp(&rank(a)).then_with(|| a.id.cmp(&b.id)));
            let mut keep: HashSet<String> = entities
                .into_iter()
                .take(limit)
                .map(|n| n.id.clone())
                .collect();
            // Documentos: los que más entidades visibles nombran, hasta la mitad del límite.
            // Sin tope, una entidad popular arrastraría cientos de documentos.
            let mut doc_hits: HashMap<&str, usize> = HashMap::new();
            for (s, t, k) in edges.keys() {
                if *k == EdgeKind::Mentions && s.starts_with("doc:") && keep.contains(t) {
                    *doc_hits.entry(s.as_str()).or_default() += 1;
                }
            }
            let mut docs: Vec<(&str, usize)> = doc_hits.into_iter().collect();
            docs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
            let docs: Vec<String> = docs
                .into_iter()
                .take(limit / 2)
                .map(|(d, _)| d.to_string())
                .collect();
            keep.extend(docs);
            // Los proyectos entran si tocan algo de lo que se muestra: son pocos y son el
            // contexto que da sentido al resto.
            for (s, t, k) in edges.keys() {
                if s.starts_with("project:") && keep.contains(t) && *k != EdgeKind::Relation {
                    keep.insert(s.clone());
                }
            }
            keep
        }
    };

    stats.hidden_nodes = nodes.len().saturating_sub(keep.len());
    let mut out_nodes: Vec<GraphNode> = nodes
        .into_values()
        .filter(|n| keep.contains(&n.id))
        .collect();
    out_nodes.sort_by(|a, b| a.id.cmp(&b.id));
    let mut out_edges: Vec<GraphEdge> = edges
        .into_iter()
        .filter(|((s, t, _), _)| keep.contains(s) && keep.contains(t))
        .map(|((s, t, k), mut e)| {
            e.id = format!(
                "{}|{s}|{t}",
                match k {
                    EdgeKind::Relation => "rel",
                    EdgeKind::Mentions => "men",
                    EdgeKind::Contains => "has",
                }
            );
            e
        })
        .collect();
    out_edges.sort_by(|a, b| a.id.cmp(&b.id));

    KnowledgeGraph {
        nodes: out_nodes,
        edges: out_edges,
        stats,
    }
}

/// Orden de importancia: conexiones primero, y a igualdad, cuánto se sabe de ella.
fn rank(n: &GraphNode) -> (usize, usize) {
    (n.degree, n.fact_count)
}

/// Nombres más cortos que esto no se buscan en documentos: `app`, `api`, `sql` aparecen en
/// cualquier texto técnico y unirían cada documento con todo.
const MIN_MENTION_CHARS: usize = 4;

/// Como mucho, cuántas entidades se unen a un documento: las más específicas.
const MAX_MENTIONS_PER_DOCUMENT: usize = 8;

/// Qué entidades nombra cada documento: `índice → ids`. Busca cada forma conocida del
/// nombre como palabra completa, sin distinguir mayúsculas, y se queda con las más
/// raras (como un IDF): «api-core» dice más de un documento que «dashboard». Una entidad
/// que sale en más del 5 % de los documentos no une nada: si todo la nombra, el enlace no
/// dice nada.
fn document_mentions(
    documents: &[(&str, &Fact)],
    variants: &[(String, String)],
) -> HashMap<usize, BTreeSet<String>> {
    let patterns: Vec<(String, &str)> = variants
        .iter()
        .map(|(name, id)| (name.trim().to_lowercase(), id.as_str()))
        .filter(|(n, _)| n.chars().count() >= MIN_MENTION_CHARS && !is_literal(n))
        .collect();
    if patterns.is_empty() {
        return HashMap::new();
    }
    let Ok(ac) = aho_corasick::AhoCorasick::builder()
        .match_kind(aho_corasick::MatchKind::LeftmostLongest)
        .build(patterns.iter().map(|(n, _)| n.as_str()))
    else {
        return HashMap::new();
    };
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut out: HashMap<usize, BTreeSet<String>> = HashMap::new();
    let mut per_entity: HashMap<String, usize> = HashMap::new();
    for (i, (_, f)) in documents.iter().enumerate() {
        let text = f.object.to_lowercase();
        let mut found: BTreeSet<String> = BTreeSet::new();
        for m in ac.find_iter(&text) {
            let before = text[..m.start()].chars().next_back();
            let after = text[m.end()..].chars().next();
            if !word(before) && !word(after) {
                found.insert(patterns[m.pattern().as_usize()].1.to_string());
            }
        }
        for e in &found {
            *per_entity.entry(e.clone()).or_default() += 1;
        }
        if !found.is_empty() {
            out.insert(i, found);
        }
    }
    let cap = (documents.len() / 20).max(3);
    for set in out.values_mut() {
        let mut ranked: Vec<(usize, String)> = set
            .iter()
            .map(|e| (per_entity.get(e).copied().unwrap_or(0), e.clone()))
            .filter(|(n, _)| *n <= cap)
            .collect();
        ranked.sort();
        *set = ranked
            .into_iter()
            .take(MAX_MENTIONS_PER_DOCUMENT)
            .map(|(_, e)| e)
            .collect();
    }
    out.retain(|_, s| !s.is_empty());
    out
}

// ─── Ficha de entidad ───────────────────────────────────────────────────────────────────

/// De dónde salió un hecho.
#[derive(Debug, Clone, Serialize)]
pub struct Provenance {
    pub session_id: Option<String>,
    pub project: Option<String>,
    pub project_path: Option<String>,
    pub agent: String,
    pub trust: f32,
    /// Episodios citados que siguen en Hot. Los ya destilados se purgan, así que lo
    /// habitual es que esté vacío aunque `cited_episodes` no lo esté.
    pub cited_episodes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct EntityFact {
    pub id: String,
    /// `out`: la entidad es el sujeto. `in`: es el objeto.
    pub direction: &'static str,
    pub subject: String,
    pub predicate: String,
    pub object: String,
    /// El otro extremo, si es una entidad (para navegar a ella).
    pub other: Option<String>,
    pub confidence: f32,
    pub needs_review: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub provenance: Provenance,
}

#[derive(Debug, Clone, Serialize)]
pub struct EntityDetail {
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    /// Alias guardados que apuntan a ella (se pueden separar).
    pub aliases: Vec<String>,
    /// Nombres con los que aparece en los hechos.
    pub names: Vec<String>,
    pub facts: Vec<EntityFact>,
    pub projects: Vec<String>,
}

/// Todo lo que se sabe de una entidad, con la procedencia de cada hecho.
pub fn entity_detail(
    id: &str,
    facts: &[Fact],
    projects: &Projects,
    aliases: &Aliases,
    stored: &[EntityAlias],
) -> Option<EntityDetail> {
    let id = if id.starts_with("project:") {
        id.to_string()
    } else {
        aliases.resolve(id)
    };
    let all = place(facts, projects, aliases, &GraphQuery::default());
    let is_project = id.starts_with("project:");
    let mut out: Vec<EntityFact> = Vec::new();
    let mut names = BTreeSet::new();
    let mut in_projects = BTreeSet::new();
    let mut label: Option<String> = None;

    for p in &all {
        let f = p.fact;
        let direction = if is_project {
            if p.project.map(|x| &x.id) != Some(&id) {
                continue;
            }
            "out"
        } else if p.subject == id {
            names.insert(f.subject.trim().to_string());
            "out"
        } else if p.object.as_deref() == Some(id.as_str()) {
            names.insert(f.object.trim().to_string());
            "in"
        } else {
            continue;
        };
        if is_project && label.is_none() {
            label = p.project.map(|x| x.name.clone());
        }
        if let Some(pr) = p.project {
            in_projects.insert(pr.name.clone());
        }
        let other = match direction {
            "out" if !is_project => p.object.clone(),
            "out" => Some(p.subject.clone()),
            _ => Some(p.subject.clone()),
        };
        out.push(EntityFact {
            id: f.id.clone(),
            direction,
            subject: f.subject.clone(),
            predicate: f.predicate.clone(),
            object: f.object.clone(),
            other,
            confidence: f.confidence,
            needs_review: f.needs_review,
            created_at: f.created_at,
            updated_at: f.updated_at,
            provenance: Provenance {
                session_id: f.source_session.clone(),
                project: p.project.map(|x| x.name.clone()),
                project_path: p.project.map(|x| x.path.clone()),
                agent: f.source_agent.clone(),
                trust: f.trust_level,
                cited_episodes: f.source_episodes.len(),
            },
        });
    }
    if out.is_empty() {
        return None;
    }
    // Lo dudoso arriba (es lo que hay que mirar), luego lo más reciente.
    out.sort_by(|a, b| {
        b.needs_review
            .cmp(&a.needs_review)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    let kind = if is_project {
        NodeKind::Project
    } else if id == USER_ENTITY {
        NodeKind::User
    } else {
        NodeKind::Entity
    };
    let label = label.unwrap_or_else(|| names.iter().next().cloned().unwrap_or_else(|| id.clone()));
    Some(EntityDetail {
        aliases: stored
            .iter()
            .filter(|a| a.canonical == id)
            .map(|a| a.alias.clone())
            .collect(),
        id,
        label,
        kind,
        names: names.into_iter().collect(),
        facts: out,
        projects: in_projects.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(s: &str, p: &str, o: &str, session: Option<&str>) -> Fact {
        let mut f = Fact::new(s, p, o);
        f.source_session = session.map(String::from);
        f
    }

    fn proj(path: &str) -> Project {
        Project::from_root(Path::new(path))
    }

    fn sessions() -> Projects {
        Projects {
            by_session: HashMap::from([
                ("s1".to_string(), proj("/w/acme")),
                ("s2".to_string(), proj("/w/mnemos")),
            ]),
            by_document: HashMap::from([(
                "/w/acme/docs/arquitectura.md".to_string(),
                proj("/w/acme"),
            )]),
        }
    }

    /// Un hecho destilado de un documento cuelga del proyecto de ese documento, no de una
    /// sesión que no existe.
    #[test]
    fn un_hecho_de_un_documento_es_de_su_proyecto() {
        let p = sessions();
        assert_eq!(
            p.of_source("file:///w/acme/docs/arquitectura.md")
                .map(|x| x.path.as_str()),
            Some("/w/acme")
        );
        assert_eq!(
            p.of_source("s2").map(|x| x.path.as_str()),
            Some("/w/mnemos")
        );
        assert!(p.of_source("file:///no/indexado.md").is_none());
    }

    #[test]
    fn normaliza_y_reconoce_literales() {
        assert_eq!(normalize("  \"API-Core\". "), "api core");
        assert_eq!(normalize("api_core"), "api core");
        assert_eq!(normalize(".env"), ".env");
        assert_eq!(normalize("Daniel   Herrera"), "daniel herrera");
        for lit in ["5", "true", "Sí", "{\"a\":1}", "\"node\": \">=22\"", ""] {
            assert!(is_literal(lit), "{lit}");
        }
        assert!(is_literal(&"x".repeat(81)));
        for ent in ["api-core", "Acme", "ops.acme.example", "Twilio"] {
            assert!(!is_literal(ent), "{ent}");
        }
    }

    #[test]
    fn fusiona_al_usuario_de_serie_y_por_alias() {
        let facts = vec![
            fact("user", "prefiere", "respuestas cortas", None),
            fact("usuario", "usa", "SQLite", None),
            fact("Daniel Herrera", "trabaja en", "Digamma", None),
            fact("SQLite", "es", "una base de datos", None),
        ];
        let stored = vec![EntityAlias {
            alias: "daniel herrera".into(),
            canonical: USER_ENTITY.into(),
            created_at: Utc::now(),
        }];
        let g = build(
            &facts,
            &Projects::default(),
            &Aliases::new(&stored),
            &GraphQuery::default(),
        );
        let user = g.nodes.iter().find(|n| n.id == USER_ENTITY).unwrap();
        assert_eq!(user.kind, NodeKind::User);
        assert_eq!(user.fact_count, 3);
        assert_eq!(user.names, vec!["Daniel Herrera", "user", "usuario"]);
        // `SQLite` es objeto y también sujeto: entidad, y la une al usuario.
        assert!(g
            .edges
            .iter()
            .any(|e| e.source == USER_ENTITY && e.target == "sqlite"));
        // `Digamma` y `respuestas cortas` solo aparecen como valores: atributos.
        assert!(!g.nodes.iter().any(|n| n.id == "digamma"));
        assert_eq!(g.stats.attributes, 3);
    }

    #[test]
    fn junta_predicados_entre_el_mismo_par_y_cuelga_proyectos() {
        let facts = vec![
            fact("api-core", "usa", "Postgres", Some("s1")),
            fact("API Core", "depende de", "postgres", Some("s1")),
            fact("Postgres", "versión", "16", Some("s1")),
            fact("mnemos", "usa", "SQLite", Some("s2")),
            fact("SQLite", "es", "embebida", None),
        ];
        let g = build(
            &facts,
            &sessions(),
            &Aliases::default(),
            &GraphQuery::default(),
        );
        let rel = g
            .edges
            .iter()
            .find(|e| e.kind == EdgeKind::Relation && e.source == "api core")
            .unwrap();
        assert_eq!(rel.target, "postgres");
        assert_eq!(rel.labels, vec!["usa", "depende de"]);
        assert_eq!(rel.fact_ids.len(), 2);
        let api = g.nodes.iter().find(|n| n.id == "api core").unwrap();
        // Empate a una aparición cada uno: gana el primero en orden, para que no baile.
        assert_eq!(api.label, "API Core");
        assert_eq!(api.names, vec!["API Core", "api-core"]);

        let tc = g.nodes.iter().find(|n| n.id == "project:/w/acme").unwrap();
        assert_eq!((tc.kind, tc.label.as_str()), (NodeKind::Project, "acme"));
        assert!(g
            .edges
            .iter()
            .any(|e| e.kind == EdgeKind::Mentions && e.source == tc.id && e.target == "postgres"));
        assert_eq!(g.stats.projects, 2);
        assert_eq!(g.stats.relations, 2);
    }

    #[test]
    fn filtra_por_proyecto_fecha_y_foco() {
        let mut old = fact("viejo", "usa", "cosa", Some("s2"));
        old.created_at = "2026-01-01T00:00:00Z".parse().unwrap();
        let facts = vec![
            old,
            fact("cosa", "es", "x", Some("s2")),
            fact("api-core", "usa", "postgres", Some("s1")),
            fact("postgres", "es", "sql", Some("s1")),
        ];
        let solo_tc = GraphQuery {
            project: Some("/w/acme".into()),
            ..Default::default()
        };
        let g = build(&facts, &sessions(), &Aliases::default(), &solo_tc);
        assert!(g.nodes.iter().all(|n| n.id != "viejo" && n.id != "cosa"));
        assert!(g.nodes.iter().any(|n| n.id == "api core"));

        let en_febrero = GraphQuery {
            as_of: Some("2026-02-01T00:00:00Z".parse().unwrap()),
            ..Default::default()
        };
        let g = build(&facts, &sessions(), &Aliases::default(), &en_febrero);
        assert_eq!(g.stats.facts, 1);

        let foco = GraphQuery {
            focus: Some("API-Core".into()),
            ..Default::default()
        };
        let g = build(&facts, &sessions(), &Aliases::default(), &foco);
        let ids: BTreeSet<&str> = g.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            ids,
            BTreeSet::from(["api core", "postgres", "project:/w/acme"])
        );
    }

    #[test]
    fn el_limite_conserva_las_mas_conectadas_y_lo_dice() {
        let mut facts = vec![];
        for i in 0..10 {
            facts.push(fact("hub", "conoce", &format!("e{i}"), None));
            facts.push(fact(&format!("e{i}"), "es", "algo", None));
        }
        let q = GraphQuery {
            limit: 3,
            ..Default::default()
        };
        let g = build(&facts, &Projects::default(), &Aliases::default(), &q);
        assert_eq!(g.nodes.len(), 3);
        assert!(g.nodes.iter().any(|n| n.id == "hub"));
        assert_eq!(g.stats.hidden_nodes, 8);
        // Solo aristas entre nodos devueltos.
        let ids: HashSet<&str> = g.nodes.iter().map(|n| n.id.as_str()).collect();
        assert!(g
            .edges
            .iter()
            .all(|e| ids.contains(e.source.as_str()) && ids.contains(e.target.as_str())));
    }

    #[test]
    fn sin_autobucles_ni_literales_como_nodo() {
        let facts = vec![
            fact("gestor-api", "arregla", "gestor-api", None),
            fact("true", "has_data", "DS Agent Core", None),
            fact("CSV", "entradas", "5", None),
        ];
        let g = build(
            &facts,
            &Projects::default(),
            &Aliases::default(),
            &GraphQuery::default(),
        );
        assert!(g.edges.is_empty());
        assert!(!g.nodes.iter().any(|n| n.id == "true" || n.id == "5"));
    }

    #[test]
    fn la_ficha_trae_hechos_en_ambos_sentidos_con_procedencia() {
        let mut dudoso = fact("api-core", "corre en", "Dokploy", Some("s1"));
        dudoso.needs_review = true;
        let facts = vec![
            fact("api-core", "usa", "postgres", Some("s1")),
            fact("pwa", "llama a", "api-core", Some("s1")),
            fact("pwa", "es", "react", None),
            dudoso,
        ];
        let d = entity_detail("API-Core", &facts, &sessions(), &Aliases::default(), &[]).unwrap();
        assert_eq!(d.id, "api core");
        assert_eq!(d.facts.len(), 3);
        assert!(d.facts[0].needs_review, "lo dudoso va primero");
        let entrante = d.facts.iter().find(|f| f.direction == "in").unwrap();
        assert_eq!(entrante.other.as_deref(), Some("pwa"));
        assert_eq!(entrante.provenance.project.as_deref(), Some("acme"));
        assert_eq!(d.projects, vec!["acme"]);
        // Un atributo no tiene otro extremo al que navegar.
        let attr = d.facts.iter().find(|f| f.object == "Dokploy").unwrap();
        assert_eq!(attr.other, None);

        let p = entity_detail(
            "project:/w/acme",
            &facts,
            &sessions(),
            &Aliases::default(),
            &[],
        )
        .unwrap();
        assert_eq!(
            (p.kind, p.label.as_str(), p.facts.len()),
            (NodeKind::Project, "acme", 3)
        );
        assert!(entity_detail("nadie", &facts, &sessions(), &Aliases::default(), &[]).is_none());
    }

    #[test]
    fn los_documentos_cuelgan_de_su_proyecto_y_nombran_entidades() {
        let doc = |path: &str, body: &str| Fact::new(format!("file://{path}"), "content", body);
        let facts = vec![
            fact("api-core", "usa", "postgres", Some("s1")),
            fact("postgres", "es", "sql", Some("s1")),
            fact("app", "es", "genérica", Some("s1")),
            doc(
                "/w/acme/docs/arquitectura.md",
                "# Arquitectura\nEl API-Core habla con Postgres. La app y la postgresql-extra no.",
            ),
        ];
        // Sin la capa, el documento no es nodo, ni entidad, ni se pierde en la cuenta.
        let g = build(
            &facts,
            &sessions(),
            &Aliases::default(),
            &GraphQuery::default(),
        );
        assert!(g.nodes.iter().all(|n| n.kind != NodeKind::Document));
        assert!(g.nodes.iter().all(|n| !n.id.starts_with("file://")));
        assert_eq!(g.stats.documents, 1);

        let q = GraphQuery {
            include_documents: true,
            ..Default::default()
        };
        let g = build(&facts, &sessions(), &Aliases::default(), &q);
        let d = g
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Document)
            .unwrap();
        assert_eq!(d.label, "arquitectura.md");
        let named: BTreeSet<&str> = g
            .edges
            .iter()
            .filter(|e| e.source == d.id && e.kind == EdgeKind::Mentions)
            .map(|e| e.target.as_str())
            .collect();
        // `API-Core` casa con `api core` y `Postgres` como palabra completa; `app` es
        // demasiado corta para buscarla y `postgresql-extra` no es `postgres`.
        assert_eq!(named, BTreeSet::from(["api core", "postgres"]));
        assert!(g.edges.iter().any(|e| e.kind == EdgeKind::Contains
            && e.source == "project:/w/acme"
            && e.target == d.id));
    }

    #[test]
    fn la_raiz_de_un_worktree_es_su_repo_principal() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let wt = tmp.path().join("repo-wt");
        std::fs::create_dir_all(repo.join(".git/worktrees/x")).unwrap();
        std::fs::create_dir_all(repo.join("src/deep")).unwrap();
        std::fs::create_dir_all(wt.join("sub")).unwrap();
        std::fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", repo.join(".git/worktrees/x").display()),
        )
        .unwrap();
        assert_eq!(project_root(&repo.join("src/deep")), repo);
        assert_eq!(project_root(&wt.join("sub")), repo);
        let suelto = tmp.path().join("suelto");
        std::fs::create_dir_all(&suelto).unwrap();
        assert_eq!(project_root(&suelto), suelto);
    }

    async fn alias_store() -> AliasStore {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::raw_sql(include_str!("../migrations/009_entity_aliases.sql"))
            .execute(&pool)
            .await
            .unwrap();
        AliasStore::new(pool)
    }

    #[tokio::test]
    async fn los_alias_nunca_forman_cadenas_ni_ciclos() {
        let s = alias_store().await;
        assert_eq!(s.set("El API", "api-core").await.unwrap(), "api core");
        // api-core se fusiona en backend: lo que apuntaba a api-core se reapunta.
        assert_eq!(s.set("api-core", "Backend").await.unwrap(), "backend");
        let a = Aliases::new(&s.list().await.unwrap());
        assert_eq!(a.resolve("El API"), "backend");
        assert_eq!(a.resolve("api-core"), "backend");
        // Fusionar backend en algo que ya es backend es un ciclo: se rechaza.
        assert!(s.set("backend", "api core").await.is_err());
        // Apuntar a un alias va directo a su canónico.
        assert_eq!(s.set("el core", "El API").await.unwrap(), "backend");

        assert!(s.remove("El API").await.unwrap());
        assert!(!s.remove("El API").await.unwrap());
        assert_eq!(
            Aliases::new(&s.list().await.unwrap()).resolve("El API"),
            "el api"
        );
    }

    #[tokio::test]
    async fn el_usuario_absorbe_nombres_pero_no_se_fusiona_en_otro() {
        let s = alias_store().await;
        assert_eq!(
            s.set("Daniel Herrera", "usuario").await.unwrap(),
            USER_ENTITY
        );
        assert!(s.set("usuario", "daniel herrera").await.is_err());
        assert!(s.set("user", "algo").await.is_err());
        assert!(s.set("", "algo").await.is_err());
    }
}
