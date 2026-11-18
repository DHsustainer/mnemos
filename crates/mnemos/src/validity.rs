//! Filtro de validez de un hecho: lo que se puede rechazar o arreglar **por código**,
//! sin preguntar a un modelo.
//!
//! El destilador devuelve tripletas que pasan el esquema JSON y aun así no dicen nada:
//! el objeto repite el sujeto porque la frase entera se quedó en el predicado, el
//! objeto repite el predicado, el predicado es el nombre del campo. En una instalación
//! real eran unos 800 de 10 700 hechos. Ninguno se detecta comparando con otro hecho:
//! basta mirar la tripleta.
//!
//! Las reglas son deliberadamente pocas y de precisión alta. Lo que exige criterio
//! («¿esto es duradero?») no va aquí: un filtro que acierta a veces borra hechos buenos.

/// Por qué una tripleta no sirve tal como llegó.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Defect {
    /// Sujeto, predicado u objeto vacíos.
    Empty,
    /// El objeto repite el sujeto: la frase entera se quedó en el predicado
    /// («Samuel | ya está grabando el recorrido | Samuel»).
    ObjectRepeatsSubject,
    /// El objeto repite el predicado («pwa | producción | producción»).
    ObjectRepeatsPredicate,
    /// El predicado es el nombre de un campo del esquema («user | subject | Sí, sigue»).
    FieldNameAsPredicate,
    /// Narra lo que hizo el asistente en una sesión («assistant | subió ramas | GitHub»):
    /// es el diario de la conversación, no algo que saber del usuario o del proyecto.
    NarratesAssistant,
}

impl Defect {
    /// Etiqueta estable: va a la historia como motivo de retirada y a los informes.
    pub fn as_str(self) -> &'static str {
        match self {
            Defect::Empty => "empty",
            Defect::ObjectRepeatsSubject => "object_repeats_subject",
            Defect::ObjectRepeatsPredicate => "object_repeats_predicate",
            Defect::FieldNameAsPredicate => "field_name_as_predicate",
            Defect::NarratesAssistant => "narrates_assistant",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Defect::Empty => "falta sujeto, predicado u objeto",
            Defect::ObjectRepeatsSubject => "el objeto repite el sujeto",
            Defect::ObjectRepeatsPredicate => "el objeto repite el predicado",
            Defect::FieldNameAsPredicate => "el predicado es el nombre de un campo",
            Defect::NarratesAssistant => "narra lo que hizo el asistente",
        }
    }
}

/// Qué hacer con una tripleta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Vale como está.
    Keep,
    /// Tiene un defecto que se arregla sin perder una palabra: se guarda la tripleta
    /// corregida.
    Repair {
        defect: Defect,
        predicate: String,
        object: String,
    },
    /// No se guarda.
    Reject(Defect),
}

const FIELD_NAMES: &[&str] = &[
    "subject",
    "predicate",
    "object",
    "sujeto",
    "predicado",
    "objeto",
];

const ASSISTANT_NAMES: &[&str] = &["assistant", "the assistant", "asistente", "el asistente"];

/// Igualdad «a ojo»: sin mayúsculas ni espacios o puntuación en los bordes.
fn same(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> String {
        s.trim()
            .trim_matches(|c: char| c.is_ascii_punctuation())
            .trim()
            .to_lowercase()
    }
    norm(a) == norm(b)
}

/// Juzga una tripleta. Los documentos del segundo cerebro (`file://…`) no pasan por
/// aquí: su «objeto» es el texto del fichero, no una afirmación.
pub fn check(subject: &str, predicate: &str, object: &str) -> Verdict {
    if subject.starts_with(crate::graph::DOCUMENT_PREFIX) {
        return Verdict::Keep;
    }
    let (s, p, o) = (subject.trim(), predicate.trim(), object.trim());
    if s.is_empty() || p.is_empty() || o.is_empty() {
        return Verdict::Reject(Defect::Empty);
    }
    if FIELD_NAMES.iter().any(|f| p.eq_ignore_ascii_case(f)) {
        return Verdict::Reject(Defect::FieldNameAsPredicate);
    }
    if same(p, o) {
        return Verdict::Reject(Defect::ObjectRepeatsPredicate);
    }
    if ASSISTANT_NAMES.iter().any(|a| s.eq_ignore_ascii_case(a)) {
        return Verdict::Reject(Defect::NarratesAssistant);
    }
    if same(s, o) {
        // La frase está entera en el predicado. Partirla tras la primera palabra da una
        // tripleta que se lee igual («Samuel | tiene | dirección de correo…») sin el
        // sujeto repetido al final. Con un predicado de una sola palabra no hay nada
        // que mover: la tripleta no decía nada.
        return match p.split_once(char::is_whitespace) {
            Some((head, tail)) if !tail.trim().is_empty() => Verdict::Repair {
                defect: Defect::ObjectRepeatsSubject,
                predicate: head.to_string(),
                object: tail.trim().to_string(),
            },
            _ => Verdict::Reject(Defect::ObjectRepeatsSubject),
        };
    }
    Verdict::Keep
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_normal_fact_is_kept() {
        assert_eq!(check("Daniel", "prefiere", "SQLite"), Verdict::Keep);
        assert_eq!(check("user", "works at", "Digamma Studio"), Verdict::Keep);
    }

    #[test]
    fn a_sentence_stuck_in_the_predicate_is_split_without_losing_words() {
        let v = check(
            "Samuel",
            "tiene dirección de correo del simulador",
            "samuel",
        );
        assert_eq!(
            v,
            Verdict::Repair {
                defect: Defect::ObjectRepeatsSubject,
                predicate: "tiene".into(),
                object: "dirección de correo del simulador".into(),
            }
        );
    }

    #[test]
    fn a_one_word_predicate_with_repeated_subject_says_nothing() {
        assert_eq!(
            check("content", "exists", "Content."),
            Verdict::Reject(Defect::ObjectRepeatsSubject)
        );
    }

    #[test]
    fn object_repeating_the_predicate_is_rejected() {
        assert_eq!(
            check("pwa", "producción", "Producción"),
            Verdict::Reject(Defect::ObjectRepeatsPredicate)
        );
    }

    #[test]
    fn schema_field_names_are_not_predicates() {
        assert_eq!(
            check("user", "subject", "Sí, sigue con la Fase B"),
            Verdict::Reject(Defect::FieldNameAsPredicate)
        );
    }

    #[test]
    fn what_the_assistant_did_is_not_memory_but_other_agents_are() {
        assert_eq!(
            check("assistant", "subió ramas", "GitHub"),
            Verdict::Reject(Defect::NarratesAssistant)
        );
        // «agente de conducción» es un concepto del dominio, no el asistente.
        assert_eq!(check("agente", "función", "conducción"), Verdict::Keep);
    }

    #[test]
    fn empty_parts_are_rejected() {
        assert_eq!(check("a", " ", "b"), Verdict::Reject(Defect::Empty));
    }

    #[test]
    fn documents_are_not_judged() {
        assert_eq!(
            check("file:///x/notas.md", "content", "content"),
            Verdict::Keep
        );
    }
}
