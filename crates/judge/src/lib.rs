//! Juez de decisiones tipadas para Mnemos.
//!
//! Mnemos necesita muchas decisiones pequeñas —¿esto merece recordarse?, ¿este hecho
//! contradice a aquel?, ¿este recuerdo sirve para esta pregunta?— que un LLM resuelve
//! generando texto que luego hay que volver a parsear. Un juez de tipo *System One*
//! (Laya, Jev) las responde directamente como probabilidades: `noul` (P(sí)), `choice`
//! (una opción de un conjunto) y `score` (posición en una escala).
//!
//! El juez **decide, no actúa**: las reglas, los umbrales y lo que se hace con cada
//! respuesta viven en el código que lo llama. Y el juez es prescindible por diseño: quien
//! lo use tiene que funcionar igual —quizá peor— cuando no está.

pub mod answer;
pub mod error;
pub mod question;
pub mod systemone;

pub use answer::{Answer, Answers};
pub use error::{Error, Result};
pub use question::{Question, Questions};
pub use systemone::{SystemOneJudge, DEFAULT_LAYA_URL};

use async_trait::async_trait;
use serde_json::Value;

/// Algo que responde preguntas tipadas sobre un estado.
///
/// `state` es todo lo que las preguntas necesitan para responderse: texto, o un objeto
/// JSON cuyos campos las preguntas citan entre comillas invertidas (`` `message` ``).
/// Las preguntas de una misma llamada se responden en paralelo y no ven las respuestas
/// de las otras.
#[async_trait]
pub trait Judge: Send + Sync {
    /// Para logs: qué juez respondió.
    fn name(&self) -> &str;

    async fn ask(&self, state: &Value, questions: &Questions) -> Result<Answers>;
}
