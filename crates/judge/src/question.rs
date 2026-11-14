//! Preguntas del protocolo System One: `noul`, `choice` y `score`.
//!
//! Se serializan a mano porque el orden importa y `serde_json::Map` lo pierde (ordena las
//! claves): las opciones de un `choice` y, sobre todo, los niveles de un `score` llegan al
//! modelo en el orden en que se escriben, y en un `score` la posición *es* el valor.

use crate::error::{Error, Result};
use serde::ser::{SerializeMap, SerializeStruct};
use serde::{Serialize, Serializer};

/// Límites del protocolo (los de Jev; Laya acepta los mismos).
const MAX_CHOICE_OPTIONS: usize = 255;
const MAX_SCORE_LEVELS: usize = 10;

/// Una decisión que se le pide al juez.
#[derive(Debug, Clone, PartialEq)]
pub enum Question {
    /// ¿Se cumple una condición? Devuelve P(sí).
    Noul {
        instructions: String,
        /// Qué cuenta como sí y qué como no. Sin ellos el modelo solo tiene la pregunta.
        when_true: Option<String>,
        when_false: Option<String>,
    },
    /// Una opción de un conjunto cerrado: `(nombre, descripción)`, en orden.
    Choice {
        instructions: String,
        options: Vec<(String, String)>,
    },
    /// Posición en una escala ordenada; el nivel `i` vale `i`.
    Score {
        instructions: String,
        levels: Vec<String>,
    },
}

impl Question {
    pub fn noul(instructions: impl Into<String>) -> Self {
        Self::Noul {
            instructions: instructions.into(),
            when_true: None,
            when_false: None,
        }
    }

    /// Un `noul` con lo que cuenta como sí y como no. Es la forma recomendada: sin
    /// criterios, «¿es duradero?» significa lo que el modelo quiera.
    pub fn noul_with(
        instructions: impl Into<String>,
        when_true: impl Into<String>,
        when_false: impl Into<String>,
    ) -> Self {
        Self::Noul {
            instructions: instructions.into(),
            when_true: Some(when_true.into()),
            when_false: Some(when_false.into()),
        }
    }

    pub fn choice<N, D>(
        instructions: impl Into<String>,
        options: impl IntoIterator<Item = (N, D)>,
    ) -> Self
    where
        N: Into<String>,
        D: Into<String>,
    {
        Self::Choice {
            instructions: instructions.into(),
            options: options
                .into_iter()
                .map(|(n, d)| (n.into(), d.into()))
                .collect(),
        }
    }

    pub fn score<L: Into<String>>(
        instructions: impl Into<String>,
        levels: impl IntoIterator<Item = L>,
    ) -> Self {
        Self::Score {
            instructions: instructions.into(),
            levels: levels.into_iter().map(Into::into).collect(),
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Noul { .. } => "noul",
            Self::Choice { .. } => "choice",
            Self::Score { .. } => "score",
        }
    }

    /// Lo que el servidor rechazaría con un 422, dicho antes de gastar la petición.
    pub fn validate(&self) -> Result<()> {
        let empty = |s: &str| s.trim().is_empty();
        match self {
            Self::Noul { instructions, .. } if empty(instructions) => {
                Err(Error::InvalidQuestion("noul sin instrucciones".into()))
            }
            Self::Choice {
                instructions,
                options,
            } => {
                if empty(instructions) {
                    return Err(Error::InvalidQuestion("choice sin instrucciones".into()));
                }
                if options.is_empty() || options.len() > MAX_CHOICE_OPTIONS {
                    return Err(Error::InvalidQuestion(format!(
                        "choice con {} opciones (1..={MAX_CHOICE_OPTIONS})",
                        options.len()
                    )));
                }
                let mut seen = std::collections::HashSet::new();
                for (name, _) in options {
                    if empty(name) || !seen.insert(name.as_str()) {
                        return Err(Error::InvalidQuestion(format!(
                            "choice con una opción vacía o repetida: {name:?}"
                        )));
                    }
                }
                Ok(())
            }
            Self::Score {
                instructions,
                levels,
            } => {
                if empty(instructions) {
                    return Err(Error::InvalidQuestion("score sin instrucciones".into()));
                }
                if levels.is_empty() || levels.len() > MAX_SCORE_LEVELS {
                    return Err(Error::InvalidQuestion(format!(
                        "score con {} niveles (1..={MAX_SCORE_LEVELS})",
                        levels.len()
                    )));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// Mapa ordenado `nombre → pregunta`, en el orden en que se añaden.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Questions(Vec<(String, Question)>);

impl Questions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Añade una pregunta. El nombre es para el código: no llega al modelo, así que la
    /// pregunta tiene que entenderse sin él.
    pub fn ask(mut self, name: impl Into<String>, q: Question) -> Self {
        self.0.push((name.into(), q));
        self
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Question)> {
        self.0.iter().map(|(n, q)| (n.as_str(), q))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        if self.0.is_empty() {
            return Err(Error::InvalidQuestion("ninguna pregunta".into()));
        }
        let mut seen = std::collections::HashSet::new();
        for (name, q) in &self.0 {
            if !seen.insert(name.as_str()) {
                return Err(Error::InvalidQuestion(format!("nombre repetido: {name}")));
            }
            q.validate()?;
        }
        Ok(())
    }
}

/// `[(k, v)]` serializado como objeto JSON sin reordenar.
struct Ordered<'a, V>(&'a [(String, V)]);

impl<V: Serialize> Serialize for Ordered<'_, V> {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in self.0 {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

impl Serialize for Questions {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        Ordered(&self.0).serialize(s)
    }
}

impl Serialize for Question {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let mut st = s.serialize_struct("Question", 3)?;
        st.serialize_field("type", self.kind())?;
        match self {
            Self::Noul {
                instructions,
                when_true,
                when_false,
            } => {
                st.serialize_field("instructions", instructions)?;
                if let (Some(t), Some(f)) = (when_true, when_false) {
                    // Laya lee las dos claves; con una sola el otro lado queda indefinido.
                    let criteria = [("true".to_string(), t), ("false".to_string(), f)];
                    st.serialize_field("criteria", &Ordered(&criteria))?;
                }
            }
            Self::Choice {
                instructions,
                options,
            } => {
                st.serialize_field("instructions", instructions)?;
                st.serialize_field("criteria", &Ordered(options))?;
            }
            Self::Score {
                instructions,
                levels,
            } => {
                st.serialize_field("instructions", instructions)?;
                st.serialize_field("criteria", levels)?;
            }
        }
        st.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_orden_de_opciones_y_niveles_se_conserva() {
        let qs = Questions::new()
            .ask(
                "zeta",
                Question::choice(
                    "¿Qué es?",
                    [
                        ("tarea", "pedido puntual"),
                        ("preferencia", "cómo le gusta"),
                    ],
                ),
            )
            .ask(
                "alfa",
                Question::score("¿Cuánto dura?", ["nada", "semanas", "siempre"]),
            );
        let json = serde_json::to_string(&qs).unwrap();
        // Ni las preguntas ni las opciones salen ordenadas alfabéticamente.
        assert!(json.find("\"zeta\"").unwrap() < json.find("\"alfa\"").unwrap());
        assert!(json.find("\"tarea\"").unwrap() < json.find("\"preferencia\"").unwrap());
        assert!(json.contains(r#""criteria":["nada","semanas","siempre"]"#));
    }

    #[test]
    fn noul_solo_lleva_criterios_si_estan_los_dos() {
        let sin = serde_json::to_value(Question::noul("¿Es una regla?")).unwrap();
        assert_eq!(
            sin,
            serde_json::json!({"type": "noul", "instructions": "¿Es una regla?"})
        );
        let con = serde_json::to_value(Question::noul_with("¿Es una regla?", "sí", "no")).unwrap();
        assert_eq!(
            con["criteria"],
            serde_json::json!({"true": "sí", "false": "no"})
        );
    }

    #[test]
    fn valida_lo_que_el_servidor_rechazaria() {
        assert!(Questions::new().validate().is_err());
        let dup = Questions::new()
            .ask("a", Question::noul("x"))
            .ask("a", Question::noul("y"));
        assert!(dup.validate().is_err());
        let opcion_repetida = Question::choice("x", [("a", ""), ("a", "")]);
        assert!(opcion_repetida.validate().is_err());
        let once_niveles = Question::score("x", (0..11).map(|i| i.to_string()));
        assert!(once_niveles.validate().is_err());
        assert!(Question::choice("x", Vec::<(String, String)>::new())
            .validate()
            .is_err());
        assert!(Question::noul("  ").validate().is_err());
        assert!(Question::score("x", ["bajo", "alto"]).validate().is_ok());
    }
}
