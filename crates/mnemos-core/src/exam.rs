//! Examen de memoria: preguntas cuya respuesta se conoce, lanzadas contra la misma
//! búsqueda que usan los agentes (`mnemos_search`).
//!
//! Sin esto no hay forma de saber si un cambio —otro modelo de consolidación, otro
//! tamaño de fragmento, un filtro nuevo— mejora la memoria o la empeora: las impresiones
//! engañan, y una estimación sin medir ya se demostró falsa una vez (los fragmentos
//! grandes iban a ahorrar energía y gastaban un 23 % más).
//!
//! Qué mide, por pregunta:
//! - **Acierto**: si entre lo devuelto hay un hecho o memoria core con todos los
//!   términos esperados, y en qué puesto.
//! - **Dato caducado**: si aparece algo que *fue* verdad y ya no lo es («k3s no corre
//!   servicios de Acme» después de la unificación). Que salga **antes** que la
//!   respuesta buena es peor que no saber: el agente actúa sobre ello.
//! - **Coste**: caracteres devueltos (≈ tokens que paga el agente) y latencia.
//!
//! Los documentos del segundo cerebro (`file://…`) se cuentan aparte: traen ficheros
//! enteros, así que casi cualquier término aparece en alguno. Encontrar la respuesta
//! solo ahí no es recordarla.
//!
//! Las preguntas son datos del usuario y viven fuera del repositorio
//! (`~/.mnemos/exam.yaml`). La búsqueda se hace con `touch: false`: medir no puede
//! sumar calor y alterar lo que mide.

use mnemos::{Mnemos, SemHit};
use serde::{Deserialize, Serialize};
use std::time::Instant;

/// Prefijo de los hechos que son documentos del segundo cerebro.
const DOCUMENT_PREFIX: &str = "file://";
/// Caracteres por token, aproximado. Basta para comparar ejecuciones entre sí.
const CHARS_PER_TOKEN: usize = 4;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Exam {
    /// Resultados que se piden en total, como `limit` en `mnemos_search`.
    #[serde(default = "default_k")]
    pub k: usize,
    pub questions: Vec<Question>,
}

fn default_k() -> usize {
    10
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Question {
    pub id: String,
    pub question: String,
    /// Términos que deben aparecer **todos** en un mismo resultado.
    #[serde(default)]
    pub expect: Vec<String>,
    /// Basta con que aparezca **uno** (sinónimos, idiomas). Se combina con `expect`.
    #[serde(default)]
    pub expect_any: Vec<String>,
    /// Texto de lo que ya no es verdad. Si aparece, la memoria está sirviendo algo
    /// caducado.
    #[serde(default)]
    pub stale: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// La respuesta está en la memoria y nada caducado sale antes.
    Correct,
    /// Está, pero un dato caducado sale antes: el agente probablemente use el malo.
    StaleFirst,
    /// No está en hechos ni en core; solo dentro de un documento entero.
    OnlyInDocument,
    /// No aparece en nada de lo devuelto.
    Missed,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuestionResult {
    pub id: String,
    pub question: String,
    pub verdict: Verdict,
    /// Puesto (desde 1) del primer hecho o core correcto, en la lista combinada.
    pub rank: Option<usize>,
    /// Puesto del primer resultado con un dato caducado.
    pub stale_rank: Option<usize>,
    /// Puesto del primer documento que contiene la respuesta.
    pub document_rank: Option<usize>,
    pub returned: usize,
    pub chars: usize,
    pub millis: u128,
    /// El primer resultado, recortado: para ver de un vistazo qué contesta la memoria.
    pub top: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExamReport {
    pub at: chrono::DateTime<chrono::Utc>,
    pub version: String,
    pub k: usize,
    pub total: usize,
    pub correct: usize,
    pub stale_first: usize,
    pub only_in_document: usize,
    pub missed: usize,
    /// Media de 1/puesto de la respuesta correcta (0 si no está). 1.0 = siempre primera.
    pub mrr: f64,
    pub avg_tokens: usize,
    pub max_tokens: usize,
    pub p50_ms: u128,
    pub results: Vec<QuestionResult>,
}

impl ExamReport {
    /// Fracción de preguntas acertadas limpiamente.
    pub fn score(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            self.correct as f64 / self.total as f64
        }
    }
}

/// Pasa a minúsculas y quita tildes, para que «Medellín» y «medellin» coincidan.
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

impl Question {
    fn answers(&self, text: &str) -> bool {
        if self.expect.is_empty() && self.expect_any.is_empty() {
            return false;
        }
        let text = fold(text);
        self.expect.iter().all(|t| text.contains(&fold(t)))
            && (self.expect_any.is_empty()
                || self.expect_any.iter().any(|t| text.contains(&fold(t))))
    }

    fn is_stale(&self, text: &str) -> bool {
        let text = fold(text);
        self.stale.iter().any(|t| text.contains(&fold(t)))
    }
}

/// Une hechos y core como los ve el agente: una sola lista por puntuación de fusión.
/// Las dos colecciones puntúan con la misma RRF, así que son comparables.
fn merged(mut facts: Vec<SemHit>, core: Vec<SemHit>) -> Vec<SemHit> {
    facts.extend(core);
    facts.sort_by(|a, b| b.score.total_cmp(&a.score));
    facts
}

/// Califica una pregunta a partir de lo que devolvió la búsqueda.
pub fn grade(q: &Question, hits: &[SemHit], millis: u128) -> QuestionResult {
    let mut rank = None;
    let mut stale_rank = None;
    let mut document_rank = None;
    for (i, h) in hits.iter().enumerate() {
        let pos = i + 1;
        let is_document = h.text.starts_with(DOCUMENT_PREFIX);
        if q.answers(&h.text) {
            if is_document {
                document_rank.get_or_insert(pos);
            } else {
                rank.get_or_insert(pos);
            }
        }
        // Un documento entero menciona de todo; un dato caducado solo cuenta si es un
        // hecho o una memoria que lo afirma.
        if !is_document && q.is_stale(&h.text) {
            stale_rank.get_or_insert(pos);
        }
    }
    let verdict = match (rank, stale_rank, document_rank) {
        (Some(r), Some(s), _) if s < r => Verdict::StaleFirst,
        (None, Some(_), _) => Verdict::StaleFirst,
        (Some(_), _, _) => Verdict::Correct,
        (None, None, Some(_)) => Verdict::OnlyInDocument,
        (None, None, None) => Verdict::Missed,
    };
    QuestionResult {
        id: q.id.clone(),
        question: q.question.clone(),
        verdict,
        rank,
        stale_rank,
        document_rank,
        returned: hits.len(),
        chars: hits.iter().map(|h| h.text.len()).sum(),
        millis,
        top: hits.first().map(|h| h.text.chars().take(140).collect()),
    }
}

/// Lanza el examen contra la memoria.
pub async fn run(store: &Mnemos, exam: &Exam) -> anyhow::Result<ExamReport> {
    let mut results = Vec::with_capacity(exam.questions.len());
    for q in &exam.questions {
        let started = Instant::now();
        let (facts, core) =
            crate::mcp_server::agent_search(store, &q.question, exam.k, false).await?;
        let millis = started.elapsed().as_millis();
        results.push(grade(q, &merged(facts, core), millis));
    }
    Ok(summarize(exam.k, results))
}

fn summarize(k: usize, results: Vec<QuestionResult>) -> ExamReport {
    let total = results.len();
    let count = |v: Verdict| results.iter().filter(|r| r.verdict == v).count();
    let mrr = if total == 0 {
        0.0
    } else {
        results
            .iter()
            .filter(|r| r.verdict == Verdict::Correct)
            .filter_map(|r| r.rank)
            .map(|r| 1.0 / r as f64)
            .sum::<f64>()
            / total as f64
    };
    let tokens: Vec<usize> = results.iter().map(|r| r.chars / CHARS_PER_TOKEN).collect();
    let mut ms: Vec<u128> = results.iter().map(|r| r.millis).collect();
    ms.sort_unstable();
    ExamReport {
        at: chrono::Utc::now(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        k,
        total,
        correct: count(Verdict::Correct),
        stale_first: count(Verdict::StaleFirst),
        only_in_document: count(Verdict::OnlyInDocument),
        missed: count(Verdict::Missed),
        mrr,
        avg_tokens: tokens.iter().sum::<usize>().checked_div(total).unwrap_or(0),
        max_tokens: tokens.into_iter().max().unwrap_or(0),
        p50_ms: ms.get(ms.len() / 2).copied().unwrap_or(0),
        results,
    }
}

/// Dónde viven el examen y su historia para una instalación: junto al directorio de
/// datos (`~/.mnemos/exam.yaml` y `~/.mnemos/exam-history.jsonl` en una normal).
pub fn paths(data_dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let home = data_dir.parent().unwrap_or(data_dir);
    (home.join("exam.yaml"), home.join("exam-history.jsonl"))
}

/// Añade un resultado a la historia.
pub fn append_history(history: &std::path::Path, report: &ExamReport) -> anyhow::Result<()> {
    use std::io::Write as _;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(history)?;
    writeln!(f, "{}", serde_json::to_string(report)?)?;
    Ok(())
}

/// Una pasada del examen tal como quedó en la historia: lo justo para comparar.
#[derive(Debug, Clone, PartialEq)]
pub struct PastRun {
    pub at: chrono::DateTime<chrono::Utc>,
    /// Ids de las preguntas, ordenados: dos pasadas solo son comparables si coinciden.
    pub questions: Vec<String>,
    /// Ids de las que acertó.
    pub correct: Vec<String>,
}

/// Lee la historia. Las líneas que no se entienden se saltan: es un fichero que crece
/// durante meses y una línea rota no puede dejar sin diagnóstico.
pub fn read_history(history: &std::path::Path) -> Vec<PastRun> {
    let Ok(raw) = std::fs::read_to_string(history) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).ok()?;
            let at = serde_json::from_value(v.get("at")?.clone()).ok()?;
            let mut questions = Vec::new();
            let mut correct = Vec::new();
            for r in v.get("results")?.as_array()? {
                let id = r.get("id")?.as_str()?.to_string();
                if r.get("verdict").and_then(|x| x.as_str()) == Some("correct") {
                    correct.push(id.clone());
                }
                questions.push(id);
            }
            questions.sort();
            Some(PastRun {
                at,
                questions,
                correct,
            })
        })
        .collect()
}

/// Cuántas pasadas hacia atrás se mira para decidir si la memoria ha empeorado.
const REGRESSION_WINDOW: usize = 30;

/// Una caída del examen: la última pasada acierta menos que la mejor reciente con las
/// mismas preguntas.
#[derive(Debug, Clone, PartialEq)]
pub struct Regression {
    pub now: usize,
    pub best: usize,
    pub total: usize,
    pub best_at: chrono::DateTime<chrono::Utc>,
    /// Preguntas que la mejor pasada acertaba y la última no.
    pub lost: Vec<String>,
}

/// Compara la última pasada con la mejor de las [`REGRESSION_WINDOW`] anteriores que
/// tengan exactamente las mismas preguntas. Cambiar el examen no es una regresión.
pub fn regression(runs: &[PastRun]) -> Option<Regression> {
    let (latest, earlier) = runs.split_last()?;
    let best = earlier
        .iter()
        .rev()
        .take(REGRESSION_WINDOW)
        .filter(|r| r.questions == latest.questions)
        .max_by_key(|r| r.correct.len())?;
    if latest.correct.len() >= best.correct.len() {
        return None;
    }
    Some(Regression {
        now: latest.correct.len(),
        best: best.correct.len(),
        total: latest.questions.len(),
        best_at: best.at,
        lost: best
            .correct
            .iter()
            .filter(|id| !latest.correct.contains(id))
            .cloned()
            .collect(),
    })
}

/// Cada cuánto repite el daemon el examen.
const SCHEDULE: chrono::Duration = chrono::Duration::hours(24);

/// Pasa el examen si existe y hace más de un día de la última pasada, y lo deja en la
/// historia. `None` si no tocaba o no hay examen. Buscar con `touch: false` no cambia
/// la memoria, así que pasarlo solo es seguro.
pub async fn run_if_due(store: &Mnemos) -> anyhow::Result<Option<ExamReport>> {
    let (file, history) = paths(&store.config().data_dir);
    let Ok(raw) = std::fs::read_to_string(&file) else {
        return Ok(None);
    };
    if let Some(last) = read_history(&history).last() {
        if chrono::Utc::now() - last.at < SCHEDULE {
            return Ok(None);
        }
    }
    let exam: Exam = serde_yaml::from_str(&raw)?;
    if exam.questions.is_empty() {
        return Ok(None);
    }
    let report = run(store, &exam).await?;
    append_history(&history, &report)?;
    Ok(Some(report))
}

/// Plantilla con datos inventados, para empezar un examen propio.
pub const TEMPLATE: &str = r#"# Examen de memoria de Mnemos. Ejecuta: mnemos exam
#
# Cada pregunta es algo que Mnemos debería saber de ti. Escríbela como la haría un
# agente. Los términos se comparan sin mayúsculas ni tildes:
#   expect:     deben aparecer TODOS en un mismo hecho
#   expect_any: basta con UNO (sinónimos, otro idioma)
#   stale:      lo que fue verdad y ya no lo es; si aparece, la memoria sirve algo caducado
k: 10
questions:
  - id: base-de-datos-blog
    question: "¿Qué base de datos usa el blog?"
    expect: ["sqlite"]
    stale: ["postgres"]
    tags: [proyecto]
  - id: idioma-respuestas
    question: "¿En qué idioma prefiere el usuario las respuestas?"
    expect_any: ["español", "spanish"]
    tags: [preferencia]
"#;

#[cfg(test)]
mod tests {

    fn past(day: u32, questions: &[&str], correct: &[&str]) -> PastRun {
        use chrono::TimeZone;
        let mut questions: Vec<String> = questions.iter().map(|s| s.to_string()).collect();
        questions.sort();
        PastRun {
            at: chrono::Utc
                .with_ymd_and_hms(2026, 11, day, 0, 0, 0)
                .unwrap(),
            questions,
            correct: correct.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// Acertar menos que la mejor pasada reciente es una regresión, y dice qué se perdió.
    #[test]
    fn a_lower_score_than_the_recent_best_is_a_regression() {
        let q = ["a", "b", "c"];
        let runs = [
            past(1, &q, &["a", "b"]),
            past(2, &q, &["a", "b", "c"]),
            past(3, &q, &["a", "c"]),
        ];
        let r = regression(&runs).unwrap();
        assert_eq!((r.now, r.best, r.total), (2, 3, 3));
        assert_eq!(r.lost, ["b"]);
    }

    /// Igualar o mejorar no avisa, y un examen con otras preguntas no se compara.
    #[test]
    fn same_score_or_a_changed_exam_is_not_a_regression() {
        let q = ["a", "b"];
        assert!(regression(&[past(1, &q, &["a"]), past(2, &q, &["b"])]).is_none());
        let runs = [
            past(1, &["a", "b", "c"], &["a", "b", "c"]),
            past(2, &q, &["a"]),
        ];
        assert!(regression(&runs).is_none());
        assert!(regression(&[past(1, &q, &["a"])]).is_none());
    }

    use super::*;

    fn hit(text: &str, score: f32) -> SemHit {
        SemHit {
            id: text.to_string(),
            text: text.to_string(),
            payload: None,
            score,
            source_agent: String::new(),
            source_session: None,
            trust_level: 0.0,
        }
    }

    fn q(expect: &[&str], stale: &[&str]) -> Question {
        Question {
            id: "q".into(),
            question: "¿Dónde corre Aurora en producción?".into(),
            expect: expect.iter().map(|s| s.to_string()).collect(),
            expect_any: vec![],
            stale: stale.iter().map(|s| s.to_string()).collect(),
            tags: vec![],
        }
    }

    #[test]
    fn a_fact_with_every_term_is_correct() {
        let hits = [hit(
            "Aurora corre en el clúster k3s desde la unificación",
            0.9,
        )];
        let r = grade(&q(&["aurora", "K3S"], &[]), &hits, 1);
        assert_eq!(r.verdict, Verdict::Correct);
        assert_eq!(r.rank, Some(1));
    }

    #[test]
    fn accents_and_case_do_not_matter() {
        let hits = [hit("La empresa está en MEDELLÍN", 0.9)];
        let mut question = q(&[], &[]);
        question.expect_any = vec!["medellin".into(), "colombia".into()];
        assert_eq!(grade(&question, &hits, 1).verdict, Verdict::Correct);
    }

    /// El caso real que motivó el examen: lo caducado delante de lo vigente.
    #[test]
    fn a_stale_fact_ranked_first_is_flagged() {
        let hits = [
            hit("k3s no corren en servicios de Acme", 0.9),
            hit("Aurora de producción corre en k3s", 0.5),
        ];
        let r = grade(
            &q(&["aurora", "k3s"], &["no corren en servicios"]),
            &hits,
            1,
        );
        assert_eq!(r.verdict, Verdict::StaleFirst);
        assert_eq!((r.stale_rank, r.rank), (Some(1), Some(2)));
    }

    #[test]
    fn a_stale_fact_below_the_answer_does_not_fail_it() {
        let hits = [
            hit("Aurora de producción corre en k3s", 0.9),
            hit("k3s no corren en servicios de Acme", 0.5),
        ];
        let r = grade(
            &q(&["aurora", "k3s"], &["no corren en servicios"]),
            &hits,
            1,
        );
        assert_eq!(r.verdict, Verdict::Correct);
    }

    /// Un documento entero menciona de todo: encontrarlo ahí no es recordarlo.
    #[test]
    fn an_answer_only_inside_a_document_is_not_a_memory() {
        let hits = [hit(
            "file:///home/x/infra.md content … Aurora … muchas líneas … k3s …",
            0.9,
        )];
        let r = grade(&q(&["aurora", "k3s"], &["k3s"]), &hits, 1);
        assert_eq!(
            r.verdict,
            Verdict::OnlyInDocument,
            "ni el «caducado» cuenta en un doc"
        );
        assert_eq!(r.document_rank, Some(1));
    }

    #[test]
    fn nothing_relevant_is_a_miss_and_costs_are_counted() {
        let hits = [hit("algo que no tiene nada que ver", 0.9)];
        let r = grade(&q(&["aurora"], &[]), &hits, 7);
        assert_eq!(r.verdict, Verdict::Missed);
        assert_eq!(r.chars, "algo que no tiene nada que ver".len());
        assert_eq!(r.millis, 7);
    }

    #[test]
    fn the_template_parses() {
        let exam: Exam = serde_yaml::from_str(TEMPLATE).unwrap();
        assert_eq!(exam.k, 10);
        assert_eq!(exam.questions.len(), 2);
    }

    #[test]
    fn mrr_rewards_answers_ranked_higher() {
        let results = vec![
            grade(&q(&["a"], &[]), &[hit("a", 1.0)], 1),
            grade(&q(&["a"], &[]), &[hit("x", 1.0), hit("a", 0.5)], 1),
            grade(&q(&["a"], &[]), &[hit("x", 1.0)], 1),
        ];
        let report = summarize(10, results);
        assert_eq!(report.correct, 2);
        assert!((report.mrr - 0.5).abs() < 1e-9, "(1 + 1/2 + 0) / 3 = 0.5");
    }
}
