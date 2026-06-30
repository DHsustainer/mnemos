//! Embeddings — trait + simple impls.
//!
//! Real production embeddings can be supplied via:
//! - `fastembed-rs` (local ONNX) — wire in your binary
//! - OpenAI/Voyage/Cohere embedding APIs — implement `Embedder` trait
//!
//! The crate ships with a deterministic hash-based fallback (`HashEmbedder`)
//! so the rest of the pipeline can be exercised without external dependencies.

use crate::error::Result;
use async_trait::async_trait;

#[async_trait]
pub trait Embedder: Send + Sync {
    fn dim(&self) -> usize;

    /// Identificador del modelo (procedencia). Vectores de modelos distintos NO son
    /// comparables, así que el almacén vectorial los segrega por este id. Default genérico
    /// para implementaciones que no lo especifican.
    fn model_id(&self) -> String {
        "unknown".to_string()
    }

    async fn embed(&self, text: &str) -> Result<Vec<f32>>;

    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        for t in texts {
            out.push(self.embed(t).await?);
        }
        Ok(out)
    }
}

/// Deterministic, no-network fallback: hashes the input into a dense vector.
/// Useful for tests and as a temporary stand-in.
pub struct HashEmbedder {
    dim: usize,
}

impl HashEmbedder {
    pub fn new(dim: usize) -> Self {
        Self { dim: dim.max(8) }
    }
}

#[async_trait]
impl Embedder for HashEmbedder {
    fn dim(&self) -> usize {
        self.dim
    }

    fn model_id(&self) -> String {
        format!("hash-{}", self.dim)
    }

    async fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let bytes = sha2_like_digest(text, self.dim * 4);
        let mut v = Vec::with_capacity(self.dim);
        for chunk in bytes.chunks(4).take(self.dim) {
            let mut buf = [0u8; 4];
            buf.copy_from_slice(chunk);
            let raw = u32::from_le_bytes(buf);
            let signed = (raw as i32) as f32 / i32::MAX as f32;
            v.push(signed);
        }
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
        Ok(v.into_iter().map(|x| x / norm).collect())
    }
}

fn sha2_like_digest(text: &str, len_bytes: usize) -> Vec<u8> {
    // Lightweight expanding hash without pulling in sha2 (it is already a dep
    // elsewhere but mnemos avoids extra deps here). Uses fnv-style mixing.
    let mut out = Vec::with_capacity(len_bytes);
    let bytes = text.as_bytes();
    let mut state: u64 = 0xcbf29ce484222325;
    let mut i: u64 = 0;
    while out.len() < len_bytes {
        for &b in bytes {
            state ^= b as u64;
            state = state.wrapping_mul(0x100000001b3);
        }
        state ^= i;
        state = state.wrapping_mul(0x100000001b3);
        out.extend_from_slice(&state.to_le_bytes());
        i += 1;
    }
    out.truncate(len_bytes);
    out
}

/// fastembed-rs local ONNX embeddings — fully offline, no API key needed.
/// Enable with `--features fastembed`. Downloads the model on first use.
#[cfg(feature = "fastembed")]
pub mod fastembed_local {
    use super::*;
    use std::sync::Mutex;

    pub struct LocalEmbedder {
        inner: Mutex<fastembed::TextEmbedding>,
        dim: usize,
        model_id: String,
    }

    impl LocalEmbedder {
        /// Model id (HF) of the default embedder — store as provenance alongside vectors.
        pub const DEFAULT_MODEL_ID: &'static str = "Xenova/paraphrase-multilingual-MiniLM-L12-v2";
        /// Dimension of the default model.
        pub const DEFAULT_DIM: usize = 384;

        /// Loads `paraphrase-multilingual-MiniLM-L12-v2` by default: multilingual
        /// (50+ languages incl. ES/EN), 384-dim, Pi-viable, and **symmetric** — needs no
        /// query/passage prefixes, so it is correct with this crate's prefix-less embed API.
        /// (A prefixed model like multilingual-e5-small can be A/B-tested later via the eval
        /// harness once the Embedder API distinguishes query vs passage.)
        pub fn new_default() -> Result<Self> {
            let opts =
                fastembed::InitOptions::new(fastembed::EmbeddingModel::ParaphraseMLMiniLML12V2)
                    .with_show_download_progress(false);
            let model = fastembed::TextEmbedding::try_new(opts)
                .map_err(|e| crate::error::Error::Other(format!("fastembed init: {e}")))?;
            Ok(Self {
                inner: Mutex::new(model),
                dim: Self::DEFAULT_DIM,
                model_id: Self::DEFAULT_MODEL_ID.to_string(),
            })
        }

        pub fn new_with(model: fastembed::EmbeddingModel, dim: usize) -> Result<Self> {
            let model_id = format!("{model:?}");
            let opts = fastembed::InitOptions::new(model).with_show_download_progress(false);
            let m = fastembed::TextEmbedding::try_new(opts)
                .map_err(|e| crate::error::Error::Other(format!("fastembed init: {e}")))?;
            Ok(Self {
                inner: Mutex::new(m),
                dim,
                model_id,
            })
        }
    }

    #[async_trait]
    impl Embedder for LocalEmbedder {
        fn dim(&self) -> usize {
            self.dim
        }
        fn model_id(&self) -> String {
            self.model_id.clone()
        }
        async fn embed(&self, text: &str) -> Result<Vec<f32>> {
            let out = self.embed_batch(&[text.to_string()]).await?;
            Ok(out.into_iter().next().unwrap_or_default())
        }
        async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
            let texts = texts.to_vec();
            let inner = self.inner.lock().unwrap();
            // fastembed is sync-only; we call it inline. Inputs are batched.
            let v: Vec<Vec<f32>> = inner
                .embed(texts, None)
                .map_err(|e| crate::error::Error::Other(format!("fastembed embed: {e}")))?;
            Ok(v)
        }
    }
}

/// OpenAI-compatible embedding HTTP client. Works with OpenAI, Voyage, etc.
/// Behind feature flag to keep mnemos light when unused.
#[cfg(feature = "http-embeddings")]
pub mod http {
    use super::*;
    use serde::{Deserialize, Serialize};

    pub struct HttpEmbedder {
        client: reqwest::Client,
        url: String,
        model: String,
        api_key: Option<String>,
        dim: usize,
    }

    impl HttpEmbedder {
        pub fn new(url: String, model: String, api_key: Option<String>, dim: usize) -> Self {
            Self {
                client: reqwest::Client::new(),
                url,
                model,
                api_key,
                dim,
            }
        }
    }

    #[derive(Serialize)]
    struct Req<'a> {
        input: &'a [String],
        model: &'a str,
    }
    #[derive(Deserialize)]
    struct Resp {
        data: Vec<RespEntry>,
    }
    #[derive(Deserialize)]
    struct RespEntry {
        embedding: Vec<f32>,
    }

    #[async_trait]
    impl Embedder for HttpEmbedder {
        fn dim(&self) -> usize {
            self.dim
        }
        fn model_id(&self) -> String {
            self.model.clone()
        }
        async fn embed(&self, text: &str) -> Result<Vec<f32>> {
            let v = self.embed_batch(&[text.to_string()]).await?;
            Ok(v.into_iter().next().unwrap_or_default())
        }
        async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
            let body = Req {
                input: texts,
                model: &self.model,
            };
            let mut req = self.client.post(&self.url).json(&body);
            if let Some(k) = &self.api_key {
                req = req.bearer_auth(k);
            }
            let res = req
                .send()
                .await
                .map_err(|e| crate::error::Error::Other(format!("embed http: {e}")))?;
            if !res.status().is_success() {
                let txt = res.text().await.unwrap_or_default();
                return Err(crate::error::Error::Other(format!("embed: {txt}")));
            }
            let parsed: Resp = res
                .json()
                .await
                .map_err(|e| crate::error::Error::Other(format!("embed parse: {e}")))?;
            Ok(parsed.data.into_iter().map(|e| e.embedding).collect())
        }
    }
}
