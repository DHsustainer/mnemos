//! Reordenado de candidatos con un *cross-encoder* local.
//!
//! La búsqueda híbrida (vectores + palabras) compara la pregunta y cada recuerdo por
//! separado: un documento que «menciona de todo» se parece a todo. Un cross-encoder lee
//! la pregunta y el candidato **juntos** y puntúa si el candidato la responde. Es caro
//! (una inferencia por par), así que solo se aplica a los primeros candidatos de la
//! búsqueda híbrida.
//!
//! Modelo: `cross-encoder/mmarco-mMiniLMv2-L12-H384-v1`, multilingüe (entrenado con
//! mMARCO, MS MARCO traducido a 14 idiomas, español incluido), 12 capas, 384 de ancho.
//! Medido fuera de Mnemos el 2026-11-26 sobre las preguntas del examen con respuesta en
//! hechos: con los 50 primeros candidatos de e5-small, la respuesta en primer puesto pasó
//! de 43 a 60.

use crate::embeddings::fastembed_local::LocalEmbedder;
use crate::error::{Error, Result};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Un cross-encoder que Mnemos sabe cargar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RerankerSpec {
    pub name: &'static str,
    pub repo: &'static str,
    pub onnx: &'static str,
}

impl RerankerSpec {
    /// mmarco en int8 (cuantizado para AVX2): un cuarto del tamaño de la fp32.
    pub const MMARCO_INT8: RerankerSpec = RerankerSpec {
        name: "mmarco",
        repo: "cross-encoder/mmarco-mMiniLMv2-L12-H384-v1",
        onnx: "onnx/model_quint8_avx2.onnx",
    };
    /// La misma red en fp32, para comparar.
    pub const MMARCO_FP32: RerankerSpec = RerankerSpec {
        name: "mmarco-fp32",
        repo: "cross-encoder/mmarco-mMiniLMv2-L12-H384-v1",
        onnx: "onnx/model.onnx",
    };

    /// `bge-reranker-v2-m3` en int8: 568 M parámetros, más lento.
    pub const BGE_M3_INT8: RerankerSpec = RerankerSpec {
        name: "bge-m3",
        repo: "onnx-community/bge-reranker-v2-m3-ONNX",
        onnx: "onnx/model_int8.onnx",
    };

    pub const ALL: &'static [RerankerSpec] =
        &[Self::MMARCO_INT8, Self::MMARCO_FP32, Self::BGE_M3_INT8];

    /// El de ese nombre; `None` o vacío, el de por defecto (int8).
    pub fn by_name(name: Option<&str>) -> Result<RerankerSpec> {
        let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
            return Ok(Self::MMARCO_INT8);
        };
        Self::ALL
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name))
            .copied()
            .ok_or_else(|| {
                let known: Vec<&str> = Self::ALL.iter().map(|m| m.name).collect();
                Error::Other(format!(
                    "reranker desconocido «{name}»; los que hay: {}",
                    known.join(", ")
                ))
            })
    }
}

fn err(context: &str, e: impl std::fmt::Display) -> Error {
    Error::Other(format!("reranker local ({context}): {e}"))
}

enum Tokenizer {
    Compact(Box<crate::unigram::CompactTokenizer>),
    Hf(Box<tokenizers::Tokenizer>),
}

impl Tokenizer {
    fn load(path: &Path) -> Result<Self> {
        let truncation = Some(tokenizers::TruncationParams {
            max_length: LocalReranker::MAX_TOKENS,
            strategy: tokenizers::TruncationStrategy::OnlySecond,
            ..Default::default()
        });
        let mut tk = match crate::unigram::load(path) {
            Ok(t) => Tokenizer::Compact(Box::new(t)),
            Err(_) => Tokenizer::Hf(Box::new(
                tokenizers::Tokenizer::from_file(path).map_err(|e| err("tokenizer.json", e))?,
            )),
        };
        match &mut tk {
            Tokenizer::Compact(t) => {
                t.with_padding(None);
                t.with_truncation(truncation)
                    .map_err(|e| err("truncado", e))?;
            }
            Tokenizer::Hf(t) => {
                t.with_padding(None);
                t.with_truncation(truncation)
                    .map_err(|e| err("truncado", e))?;
            }
        }
        Ok(tk)
    }

    fn encode_pair(&self, query: &str, passage: &str) -> Result<tokenizers::Encoding> {
        let input = (query.to_string(), passage.to_string());
        match self {
            Tokenizer::Compact(t) => t.encode(input, true),
            Tokenizer::Hf(t) => t.encode(input, true),
        }
        .map_err(|e| err("tokenizar", e))
    }
}

struct Model {
    session: ort::session::Session,
    tokenizer: Tokenizer,
    needs_token_type_ids: bool,
}

/// Cross-encoder ONNX local. Clonarlo comparte el modelo.
#[derive(Clone)]
pub struct LocalReranker {
    inner: Arc<Mutex<Model>>,
    name: &'static str,
}

impl LocalReranker {
    /// Tokens por par (pregunta + candidato). La pregunta nunca se corta; el candidato,
    /// sí. 256 cubre un hecho entero y la ventana de ~700 caracteres de un documento.
    pub const MAX_TOKENS: usize = 256;

    /// Carga `spec` desde la caché de modelos, descargándolo la primera vez. Bloqueante.
    pub fn new(spec: RerankerSpec) -> Result<Self> {
        let endpoint =
            std::env::var("HF_ENDPOINT").unwrap_or_else(|_| "https://huggingface.co".to_string());
        let cache = LocalEmbedder::cache_dir();
        let _ = std::fs::create_dir_all(&cache);
        let repo = hf_hub::api::sync::ApiBuilder::new()
            .with_cache_dir(cache)
            .with_endpoint(endpoint)
            .with_progress(false)
            .build()
            .map_err(|e| err(spec.repo, e))?
            .model(spec.repo.to_string());
        let onnx = repo.get(spec.onnx).map_err(|e| err(spec.onnx, e))?;
        let tokenizer = repo
            .get("tokenizer.json")
            .map_err(|e| err("tokenizer.json", e))?;
        let tokenizer = Tokenizer::load(&tokenizer)?;
        let threads = std::env::var("MNEMOS_EMBED_THREADS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(LocalEmbedder::DEFAULT_THREADS);
        let session = ort::session::Session::builder()
            .and_then(|b| {
                b.with_execution_providers([
                    ort::execution_providers::CPUExecutionProvider::default().build(),
                ])
            })
            .and_then(|b| b.with_memory_pattern(false))
            .and_then(|b| {
                b.with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level3)
            })
            .and_then(|b| b.with_intra_threads(threads))
            .and_then(|b| b.with_inter_threads(1))
            .and_then(|b| b.commit_from_file(&onnx))
            .map_err(|e| err(&onnx.display().to_string(), e))?;
        let needs_token_type_ids = session.inputs.iter().any(|i| i.name == "token_type_ids");
        Ok(Self {
            inner: Arc::new(Mutex::new(Model {
                session,
                tokenizer,
                needs_token_type_ids,
            })),
            name: spec.name,
        })
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Puntuación de cada candidato para `query` (más alto, más relevante), en el mismo
    /// orden. Un par por inferencia: con int8 la escala de activaciones depende del
    /// tensor entero, y en lote la nota de un candidato dependería de sus vecinos.
    pub async fn score(&self, query: &str, passages: &[String]) -> Result<Vec<f32>> {
        let query = query.to_string();
        let passages = passages.to_vec();
        let inner = Arc::clone(&self.inner);
        tokio::task::spawn_blocking(move || {
            let model = inner
                .lock()
                .map_err(|_| Error::Other("reranker local: mutex envenenado".into()))?;
            passages
                .iter()
                .map(|p| model.score_one(&query, p))
                .collect()
        })
        .await
        .map_err(|e| err("spawn_blocking", e))?
    }
}

impl Model {
    fn score_one(&self, query: &str, passage: &str) -> Result<f32> {
        let enc = self.tokenizer.encode_pair(query, passage)?;
        let n = enc.get_ids().len();
        let as_i64 = |v: &[u32]| v.iter().map(|&x| x as i64).collect::<Vec<i64>>();
        let shape = [1usize, n];
        let tensor =
            |v: Vec<i64>| ort::value::Tensor::from_array((shape, v)).map_err(|e| err("tensor", e));
        let mut inputs: Vec<(
            std::borrow::Cow<'_, str>,
            ort::session::SessionInputValue<'_>,
        )> = vec![
            ("input_ids".into(), tensor(as_i64(enc.get_ids()))?.into()),
            (
                "attention_mask".into(),
                tensor(as_i64(enc.get_attention_mask()))?.into(),
            ),
        ];
        if self.needs_token_type_ids {
            inputs.push((
                "token_type_ids".into(),
                tensor(as_i64(enc.get_type_ids()))?.into(),
            ));
        }
        let outputs = self.session.run(inputs).map_err(|e| err("inferencia", e))?;
        if outputs.len() == 0 {
            return Err(err("inferencia", "el modelo no devolvió ninguna salida"));
        }
        let out = match outputs.get("logits") {
            Some(v) => v,
            None => &outputs[0],
        };
        let (_, data) = out
            .try_extract_raw_tensor::<f32>()
            .map_err(|e| err("salida", e))?;
        data.first()
            .copied()
            .ok_or_else(|| err("salida", "logits vacíos"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elige_por_nombre() {
        assert_eq!(
            RerankerSpec::by_name(None).unwrap(),
            RerankerSpec::MMARCO_INT8
        );
        assert_eq!(
            RerankerSpec::by_name(Some("MMARCO-fp32")).unwrap(),
            RerankerSpec::MMARCO_FP32
        );
        assert!(RerankerSpec::by_name(Some("otro")).is_err());
    }

    /// Con el modelo real (`MNEMOS_EVAL_REAL=1`, lo descarga la primera vez): el
    /// candidato que responde gana al que solo comparte palabras.
    #[tokio::test]
    async fn el_que_responde_gana() {
        if std::env::var("MNEMOS_EVAL_REAL").is_err() {
            return;
        }
        let r = LocalReranker::new(RerankerSpec::MMARCO_INT8).unwrap();
        let s = r
            .score(
                "¿Con qué plataforma se despliega?",
                &[
                    "La plataforma tiene un panel de usuarios y otro de pagos.".into(),
                    "Los despliegues se hacen con Dokploy, primero en stage.".into(),
                ],
            )
            .await
            .unwrap();
        assert!(s[1] > s[0], "{s:?}");
    }
}
