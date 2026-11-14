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
