//! Respuestas tipadas del juez.

use crate::error::{Error, Result};
use crate::question::{Question, Questions};
use serde_json::Value;
use std::collections::HashMap;

/// La respuesta a una pregunta, con el mismo tipo que la pregunta.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// P(sí), entre 0 y 1. Cerca de 0,5 significa «tan probable sí como no», no «a medias».
    Noul { p_true: f64 },
    /// La opción más probable y la distribución entera, en el orden de la pregunta.
    Choice {
        choice: String,
        probabilities: Vec<(String, f64)>,
        confidence: Option<f64>,
    },
    /// Media ponderada de niveles (puede ser fraccionaria) y la probabilidad de cada nivel.
    Score {
        score: f64,
        probabilities: Vec<f64>,
        confidence: Option<f64>,
    },
}

impl Answer {
    pub fn p_true(&self) -> Option<f64> {
        match self {
            Self::Noul { p_true } => Some(*p_true),
            _ => None,
        }
    }

    pub fn choice(&self) -> Option<&str> {
        match self {
            Self::Choice { choice, .. } => Some(choice),
            _ => None,
        }
    }

    /// Probabilidad de una opción concreta de un `choice`.
    pub fn probability_of(&self, option: &str) -> Option<f64> {
        match self {
            Self::Choice { probabilities, .. } => probabilities
                .iter()
                .find(|(n, _)| n == option)
                .map(|(_, p)| *p),
            _ => None,
        }
    }

    pub fn score(&self) -> Option<f64> {
        match self {
            Self::Score { score, .. } => Some(*score),
            _ => None,
        }
    }
}

/// Todas las respuestas de una petición, por nombre de pregunta.
#[derive(Debug, Clone, Default)]
pub struct Answers {
    pub answers: HashMap<String, Answer>,
    pub input_tokens: u64,
    /// Lo que tardó la petición entera, red incluida.
    pub elapsed_ms: f64,
}

impl Answers {
    pub fn get(&self, name: &str) -> Option<&Answer> {
        self.answers.get(name)
    }

    /// Lee la respuesta del protocolo comprobando que cada pregunta tiene la suya y del tipo
    /// pedido. Una respuesta que falta es un error, no un «no»: tratarla como negativa haría
    /// que un juez caído pareciera un juez que rechaza todo.
    pub(crate) fn from_wire(body: &Value, questions: &Questions) -> Result<Self> {
        let wire = body
            .get("answers")
            .and_then(Value::as_object)
            .ok_or_else(|| Error::Malformed("falta `answers`".into()))?;
        let mut answers = HashMap::with_capacity(questions.len());
        for (name, q) in questions.iter() {
            let a = wire
                .get(name)
                .ok_or_else(|| Error::Malformed(format!("sin respuesta para `{name}`")))?;
            answers.insert(name.to_string(), parse_answer(name, q, a)?);
        }
        let input_tokens = body
            .pointer("/usage/input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        Ok(Self {
            answers,
            input_tokens,
            elapsed_ms: 0.0,
        })
    }
}

fn parse_answer(name: &str, q: &Question, a: &Value) -> Result<Answer> {
    let bad = |what: &str| Error::Malformed(format!("`{name}`: {what}"));
    let got = a.get("type").and_then(Value::as_str).unwrap_or("");
    if got != q.kind() {
        return Err(bad(&format!("se pidió {} y llegó {got:?}", q.kind())));
    }
    let prob = |v: &Value| v.as_f64().filter(|p| (0.0..=1.0).contains(p));
    let confidence = a.get("confidence").and_then(Value::as_f64);
    match q {
        Question::Noul { .. } => {
            let p_true = a
                .get("noul")
                .and_then(prob)
                .ok_or_else(|| bad("`noul` fuera de [0,1]"))?;
            Ok(Answer::Noul { p_true })
        }
        Question::Choice { options, .. } => {
            let choice = a
                .get("choice")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("falta `choice`"))?;
            if !options.iter().any(|(n, _)| n == choice) {
                return Err(bad(&format!("eligió una opción que no existe: {choice:?}")));
            }
            let dist = a.get("probabilities").and_then(Value::as_object);
            let probabilities = options
                .iter()
                .map(|(n, _)| {
                    let p = dist.and_then(|d| d.get(n)).and_then(prob).unwrap_or(0.0);
                    (n.clone(), p)
                })
                .collect();
            Ok(Answer::Choice {
                choice: choice.to_string(),
                probabilities,
                confidence,
            })
        }
        Question::Score { levels, .. } => {
            let max = (levels.len() - 1) as f64;
            let score = a
                .get("score")
                .and_then(Value::as_f64)
                .filter(|s| (0.0..=max).contains(s))
                .ok_or_else(|| bad("`score` fuera de la escala"))?;
            // Las claves de la distribución son las posiciones como texto: "0", "1"…
            let dist = a.get("probabilities").and_then(Value::as_object);
            let probabilities = (0..levels.len())
                .map(|i| {
                    dist.and_then(|d| d.get(&i.to_string()))
                        .and_then(prob)
                        .unwrap_or(0.0)
                })
                .collect();
            Ok(Answer::Score {
                score,
                probabilities,
                confidence,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn qs() -> Questions {
        Questions::new()
            .ask(
                "kind",
                Question::choice("¿Qué es?", [("preference", ""), ("task", "")]),
            )
            .ask(
                "dur",
                Question::score("¿Cuánto dura?", ["nada", "semanas", "siempre"]),
            )
            .ask("rule", Question::noul("¿Es una regla?"))
    }

    /// Respuesta real de `laya-serve` 0.4.12, recortada.
    fn laya_body() -> Value {
        json!({"model":"laya-rl-agent","answers":{
            "kind":{"type":"choice","choice":"task","probabilities":{"preference":0.3773,"task":0.6227},"confidence":0.0439},
            "dur":{"type":"score","score":1.4384,"legend":{"0":"nada","1":"semanas","2":"siempre"},
                   "probabilities":{"0":0.0581,"1":0.4453,"2":0.4966},"confidence":0.2051},
            "rule":{"type":"noul","noul":0.8175}},
            "usage":{"input_tokens":134,"output_tokens":0}})
    }

    #[test]
    fn lee_los_tres_tipos() {
        let a = Answers::from_wire(&laya_body(), &qs()).unwrap();
        assert_eq!(a.get("kind").unwrap().choice(), Some("task"));
        assert_eq!(
            a.get("kind").unwrap().probability_of("preference"),
            Some(0.3773)
        );
        assert_eq!(a.get("dur").unwrap().score(), Some(1.4384));
        assert_eq!(a.get("rule").unwrap().p_true(), Some(0.8175));
        assert_eq!(a.input_tokens, 134);
    }

    #[test]
    fn una_respuesta_que_falta_es_error_no_un_no() {
        let mut body = laya_body();
        body["answers"].as_object_mut().unwrap().remove("rule");
        assert!(matches!(
            Answers::from_wire(&body, &qs()),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn rechaza_tipos_cruzados_y_valores_imposibles() {
        let mut b = laya_body();
        b["answers"]["rule"] = json!({"type":"choice","choice":"x"});
        assert!(Answers::from_wire(&b, &qs()).is_err());

        let mut b = laya_body();
        b["answers"]["rule"]["noul"] = json!(1.7);
        assert!(Answers::from_wire(&b, &qs()).is_err());

        let mut b = laya_body();
        b["answers"]["kind"]["choice"] = json!("inventada");
        assert!(Answers::from_wire(&b, &qs()).is_err());

        let mut b = laya_body();
        b["answers"]["dur"]["score"] = json!(5.0);
        assert!(Answers::from_wire(&b, &qs()).is_err());
    }
}
