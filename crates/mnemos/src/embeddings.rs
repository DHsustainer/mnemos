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

/// Prefijo que el modelo `model_id` espera delante de una **pregunta**.
///
/// La familia `multilingual-e5` se entrenó con `query: ` y `passage: ` delante de cada
/// texto, y sin ellos rinde por debajo de lo que puede. Va por el id del modelo y no por
/// el embedder porque el vector puede calcularlo otro proceso (el daemon, por IPC): así
/// el prefijo es el mismo venga de donde venga el embedder. Un modelo sin prefijos
/// devuelve `""` y el texto llega intacto.
pub fn query_prefix(model_id: &str) -> &'static str {
    if is_e5(model_id) {
        "query: "
    } else {
        ""
    }
}

/// Prefijo que el modelo `model_id` espera delante de lo que se **guarda** (ver
/// [`query_prefix`]).
pub fn passage_prefix(model_id: &str) -> &'static str {
    if is_e5(model_id) {
        "passage: "
    } else {
        ""
    }
}

/// `text` listo para embeberse como pregunta con `model_id`.
pub fn as_query(model_id: &str, text: &str) -> String {
    format!("{}{text}", query_prefix(model_id))
}

/// `text` listo para embeberse como texto guardado con `model_id`.
pub fn as_passage(model_id: &str, text: &str) -> String {
    format!("{}{text}", passage_prefix(model_id))
}

fn is_e5(model_id: &str) -> bool {
    model_id.to_ascii_lowercase().contains("multilingual-e5")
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

/// Embedder que suelta el modelo cuando nadie lo usa.
///
/// El modelo ONNX ocupa ~1 GB residente y en el daemon se usa a ráfagas: una búsqueda
/// MCP, un fichero editado, el ciclo horario de consolidación. Los hooks de los agentes
/// no lo tocan. Mantenerlo cargado 24 h para eso era la mayor parte de la RAM de Mnemos.
///
/// Esto lo carga bajo demanda, lo libera tras `idle` sin peticiones y lo vuelve a
/// cargar en la siguiente (~1.5 s). `dim` y `model_id` se conocen sin cargar nada: son
/// los del modelo configurado, y tienen que serlo para que el handshake IPC y el
/// almacén vectorial no dependan de si en ese momento está en memoria.
pub mod idle {
    use super::Embedder;
    use crate::error::{Error, Result};
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex, Weak};
    use std::time::Duration;
    use tokio::time::Instant;

    /// Construye el embedder real. Bloqueante (ONNX Runtime): se ejecuta en
    /// `spawn_blocking`.
    pub type Loader = Arc<dyn Fn() -> Result<Arc<dyn Embedder>> + Send + Sync>;

    pub struct IdleEmbedder {
        dim: usize,
        model_id: String,
        idle: Duration,
        loader: Loader,
        slot: tokio::sync::Mutex<Option<Arc<dyn Embedder>>>,
        last_used: Mutex<Instant>,
    }

    impl IdleEmbedder {
        /// `initial` permite arrancar ya cargado (el daemon lo carga al inicio para
        /// fallar pronto si el modelo no está); el reloj de inactividad empieza ahora.
        pub fn new(
            dim: usize,
            model_id: impl Into<String>,
            idle: Duration,
            loader: Loader,
            initial: Option<Arc<dyn Embedder>>,
        ) -> Arc<Self> {
            let me = Arc::new(Self {
                dim,
                model_id: model_id.into(),
                idle,
                loader,
                slot: tokio::sync::Mutex::new(initial),
                last_used: Mutex::new(Instant::now()),
            });
            if !idle.is_zero() {
                let weak = Arc::downgrade(&me);
                let tick = (idle / 4).clamp(Duration::from_secs(1), Duration::from_secs(60));
                tokio::spawn(reap(weak, tick));
            }
            me
        }

        /// Si el modelo está en memoria ahora mismo.
        pub async fn is_loaded(&self) -> bool {
            self.slot.lock().await.is_some()
        }

        fn touch(&self) {
            if let Ok(mut t) = self.last_used.lock() {
                *t = Instant::now();
            }
        }

        fn idle_for(&self) -> Duration {
            self.last_used
                .lock()
                .map(|t| t.elapsed())
                .unwrap_or_default()
        }

        async fn get(&self) -> Result<Arc<dyn Embedder>> {
            self.touch();
            let mut slot = self.slot.lock().await;
            if let Some(e) = slot.as_ref() {
                return Ok(e.clone());
            }
            let loader = self.loader.clone();
            let loaded = tokio::task::spawn_blocking(move || loader())
                .await
                .map_err(|e| Error::Other(format!("cargar embedder: {e}")))??;
            tracing::info!(model = %self.model_id, "embedder cargado bajo demanda");
            *slot = Some(loaded.clone());
            Ok(loaded)
        }

        /// Suelta el modelo si lleva `idle` sin usarse. Devuelve si lo soltó.
        async fn release_if_idle(&self) -> bool {
            if self.idle_for() < self.idle {
                return false;
            }
            let Ok(mut slot) = self.slot.try_lock() else {
                return false; // cargándose o en uso: ya habrá otra ocasión
            };
            if slot.take().is_none() {
                return false;
            }
            drop(slot);
            trim_heap();
            tracing::info!(model = %self.model_id, "embedder liberado por inactividad");
            true
        }
    }

    async fn reap(weak: Weak<IdleEmbedder>, tick: Duration) {
        loop {
            tokio::time::sleep(tick).await;
            let Some(me) = weak.upgrade() else { return };
            me.release_if_idle().await;
        }
    }

    /// glibc no devuelve al sistema la memoria liberada que queda en medio del heap: sin
    /// esto, soltar el modelo apenas bajaba el RSS.
    fn trim_heap() {
        #[cfg(all(target_os = "linux", target_env = "gnu", feature = "fastembed"))]
        // SAFETY: `malloc_trim` solo reorganiza el heap del propio proceso.
        unsafe {
            libc::malloc_trim(0);
        }
    }

    #[async_trait]
    impl Embedder for IdleEmbedder {
        fn dim(&self) -> usize {
            self.dim
        }

        fn model_id(&self) -> String {
            self.model_id.clone()
        }

        async fn embed(&self, text: &str) -> Result<Vec<f32>> {
            let e = self.get().await?;
            let out = e.embed(text).await;
            self.touch();
            out
        }

        async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
            let e = self.get().await?;
            let out = e.embed_batch(texts).await;
            self.touch();
            out
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::embeddings::HashEmbedder;
        use std::sync::atomic::{AtomicUsize, Ordering};

        fn counting_loader(n: Arc<AtomicUsize>) -> Loader {
            Arc::new(move || {
                n.fetch_add(1, Ordering::SeqCst);
                Ok(Arc::new(HashEmbedder::new(16)) as Arc<dyn Embedder>)
            })
        }

        #[tokio::test(start_paused = true)]
        async fn se_libera_tras_la_inactividad_y_se_recarga_al_usarlo() {
            let loads = Arc::new(AtomicUsize::new(0));
            let e = IdleEmbedder::new(
                16,
                "hash-16",
                Duration::from_secs(300),
                counting_loader(loads.clone()),
                None,
            );
            assert!(!e.is_loaded().await, "perezoso: nada cargado al crear");

            let a = e.embed("hola").await.unwrap();
            assert_eq!(loads.load(Ordering::SeqCst), 1);
            assert!(e.is_loaded().await);

            // Uso dentro de la ventana: no se libera ni se recarga.
            tokio::time::sleep(Duration::from_secs(200)).await;
            e.embed("otra").await.unwrap();
            tokio::time::sleep(Duration::from_secs(200)).await;
            assert!(e.is_loaded().await);
            assert_eq!(loads.load(Ordering::SeqCst), 1);

            // Pasada la ventana sin uso, se suelta.
            tokio::time::sleep(Duration::from_secs(400)).await;
            assert!(!e.is_loaded().await);

            // Y vuelve a cargarse dando el mismo vector.
            let b = e.embed("hola").await.unwrap();
            assert_eq!(loads.load(Ordering::SeqCst), 2);
            assert_eq!(a, b);
            assert_eq!(e.dim(), 16);
            assert_eq!(e.model_id(), "hash-16");
        }

        #[tokio::test(start_paused = true)]
        async fn idle_cero_no_libera_nunca() {
            let loads = Arc::new(AtomicUsize::new(0));
            let e = IdleEmbedder::new(
                16,
                "hash-16",
                Duration::ZERO,
                counting_loader(loads.clone()),
                None,
            );
            e.embed("x").await.unwrap();
            tokio::time::sleep(Duration::from_secs(100_000)).await;
            assert!(e.is_loaded().await);
        }
    }
}

/// Embeddings locales con ONNX Runtime — sin red (tras la primera descarga) ni clave.
///
/// Se activa con `--features fastembed`. El nombre es histórico: el módulo usaba el crate
/// `fastembed`, y la feature y `embedder.kind: fastembed` se conservan para no romper
/// configuraciones existentes. Ahora habla con `ort` y `tokenizers` directamente, porque
/// fastembed no dejaba controlar lo que cuesta memoria: cargaba la sesión desde un búfer
/// (~345 MB residentes frente a ~128 MB desde fichero), con la arena de ONNX Runtime y un
/// hilo por CPU. Lo que hace es poco y está aquí entero: tokenizar, inferir, *mean
/// pooling* con la máscara de atención y normalizar L2.
#[cfg(feature = "fastembed")]
pub mod fastembed_local {
    use super::*;
    use crate::error::Error;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    /// El tokenizer compacto para los Unigram (el vocabulario por defecto: 281 MB con
    /// `tokenizers`, unos pocos con [`crate::unigram`]); el de `tokenizers` para el resto.
    enum Tokenizer {
        Compact(Box<crate::unigram::CompactTokenizer>),
        Hf(Box<tokenizers::Tokenizer>),
    }

    impl Tokenizer {
        fn load(path: &Path) -> Result<Self> {
            let mut tk = match crate::unigram::load(path) {
                Ok(t) => Tokenizer::Compact(Box::new(t)),
                Err(compact_err) => {
                    tracing::debug!(
                        "tokenizer compacto no aplicable ({compact_err}); usando tokenizers"
                    );
                    Tokenizer::Hf(Box::new(
                        tokenizers::Tokenizer::from_file(path)
                            .map_err(|e| err("tokenizer.json", e))?,
                    ))
                }
            };
            // Un texto por inferencia, así que no hay relleno; solo el corte.
            let truncation = Some(tokenizers::TruncationParams {
                max_length: LocalEmbedder::MAX_TOKENS,
                ..Default::default()
            });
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

        fn encode(&self, text: &str) -> Result<tokenizers::Encoding> {
            match self {
                Tokenizer::Compact(t) => t.encode(text, true),
                Tokenizer::Hf(t) => t.encode(text, true),
            }
            .map_err(|e| err("tokenizar", e))
        }
    }

    struct Model {
        session: ort::session::Session,
        tokenizer: Tokenizer,
        needs_token_type_ids: bool,
    }

    pub struct LocalEmbedder {
        inner: Arc<Mutex<Model>>,
        dim: usize,
        model_id: String,
    }

    fn err(context: &str, e: impl std::fmt::Display) -> Error {
        Error::Other(format!("embedder local ({context}): {e}"))
    }

    /// Un modelo local que Mnemos sabe cargar: dónde está y qué produce.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ModelSpec {
        /// Nombre corto para el config (`embedder: {kind: fastembed, model: <name>}`).
        pub name: &'static str,
        /// Repositorio de HuggingFace con el ONNX y el `tokenizer.json`.
        pub repo: &'static str,
        /// Fichero ONNX dentro del repositorio.
        pub onnx: &'static str,
        /// Procedencia de cada vector. Vectores de ids distintos no se mezclan.
        pub model_id: &'static str,
        pub dim: usize,
    }

    impl ModelSpec {
        /// El de siempre: `paraphrase-multilingual-MiniLM-L12-v2` en int8.
        pub const MINILM: ModelSpec = ModelSpec {
            name: "minilm",
            repo: LocalEmbedder::DEFAULT_REPO,
            onnx: LocalEmbedder::DEFAULT_ONNX,
            model_id: LocalEmbedder::DEFAULT_MODEL_ID,
            dim: LocalEmbedder::DEFAULT_DIM,
        };

        /// `multilingual-e5-small` en int8: mismo tamaño y dimensión que MiniLM, con
        /// prefijos `query: `/`passage: ` (ver [`super::query_prefix`]). Medido el
        /// 2026-11-26 sobre 122 preguntas del examen con la memoria real: la respuesta
        /// entre los 10 primeros pasó de 57 a 71 (búsqueda híbrida), con el mismo corte
        /// de 128 tokens.
        pub const E5_SMALL: ModelSpec = ModelSpec {
            name: "e5-small",
            repo: "Xenova/multilingual-e5-small",
            onnx: "onnx/model_quantized.onnx",
            model_id: "Xenova/multilingual-e5-small:int8",
            dim: 384,
        };

        pub const ALL: &'static [ModelSpec] = &[Self::MINILM, Self::E5_SMALL];

        /// El modelo de ese nombre; `None` pide el de siempre.
        pub fn by_name(name: Option<&str>) -> Result<ModelSpec> {
            let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else {
                return Ok(Self::MINILM);
            };
            Self::ALL
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(name))
                .copied()
                .ok_or_else(|| {
                    let known: Vec<&str> = Self::ALL.iter().map(|m| m.name).collect();
                    Error::Other(format!(
                        "modelo de embeddings desconocido «{name}»; los que hay: {}",
                        known.join(", ")
                    ))
                })
        }
    }

    impl LocalEmbedder {
        /// Repositorio HF del modelo por defecto.
        pub const DEFAULT_REPO: &'static str = "Xenova/paraphrase-multilingual-MiniLM-L12-v2";
        /// Pesos int8 publicados en ese mismo repositorio, con el mismo tokenizer.
        pub const DEFAULT_ONNX: &'static str = "onnx/model_quantized.onnx";
        /// Model id del embedder por defecto — se guarda como procedencia de cada vector.
        ///
        /// Es la versión **int8** del modelo: la mitad de memoria que la fp32, más rápida, y
        /// el mismo recall en los evals reales. El id es distinto del de la fp32 a
        /// propósito: sus vectores no son idénticos, y mezclarlos en una búsqueda la
        /// estropearía en silencio. Una base con vectores de otro modelo se re-embebe al
        /// arrancar el daemon.
        pub const DEFAULT_MODEL_ID: &'static str =
            "Xenova/paraphrase-multilingual-MiniLM-L12-v2:int8";
        /// Dimension of the default model.
        pub const DEFAULT_DIM: usize = 384;

        /// Tokens que se le pasan al modelo; el resto del texto se ignora.
        ///
        /// `paraphrase-multilingual-MiniLM-L12-v2` se entrenó con `max_seq_length = 128`.
        /// Por encima la calidad no mejora (el modelo nunca vio secuencias más largas) y el
        /// coste sí: con el contenido de un fichero del segundo cerebro a 512 tokens, ~1 s
        /// de CPU por embedding frente a ~0.15 s.
        pub const MAX_TOKENS: usize = 128;

        /// Hilos de inferencia por defecto (`MNEMOS_EMBED_THREADS` lo cambia).
        ///
        /// Con entradas de ≤128 tokens, repartir entre todas las CPUs es casi todo
        /// sobrecarga de sincronización. Medido reembebiendo 3 435 textos en una máquina
        /// de 12 CPUs: 12 hilos → 1 027 s de CPU y 108 s de reloj; 4 hilos → 229 s de CPU
        /// y 60 s de reloj. Menos CPU **y** menos latencia.
        pub const DEFAULT_THREADS: usize = 4;

        /// Directorio de caché de modelos, fijo: `$FASTEMBED_CACHE_DIR` →
        /// `~/.mnemos/models/fastembed`. Relativo al cwd —lo que hacía fastembed por
        /// defecto— un binario lanzado por un cliente MCP descargaba el modelo o fallaba
        /// según desde dónde lo arrancaran.
        pub fn cache_dir() -> std::path::PathBuf {
            if let Ok(dir) = std::env::var("FASTEMBED_CACHE_DIR") {
                return std::path::PathBuf::from(dir);
            }
            match dirs::home_dir() {
                Some(home) => home.join(".mnemos").join("models").join("fastembed"),
                None => std::path::PathBuf::from(".fastembed_cache"),
            }
        }

        fn thread_budget() -> usize {
            std::env::var("MNEMOS_EMBED_THREADS")
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .filter(|&n| n > 0)
                .unwrap_or(Self::DEFAULT_THREADS)
        }

        /// Carga el modelo por defecto desde la caché, descargándolo la primera vez.
        /// Bloqueante (ONNX Runtime): úsese vía `spawn_blocking`.
        pub fn new_default() -> Result<Self> {
            Self::new(ModelSpec::MINILM)
        }

        /// Carga `spec` desde la caché, descargándolo la primera vez. Bloqueante.
        pub fn new(spec: ModelSpec) -> Result<Self> {
            let endpoint = std::env::var("HF_ENDPOINT")
                .unwrap_or_else(|_| "https://huggingface.co".to_string());
            let cache = Self::cache_dir();
            let _ = std::fs::create_dir_all(&cache);
            let repo = hf_hub::api::sync::ApiBuilder::new()
                .with_cache_dir(cache)
                .with_endpoint(endpoint)
                .with_progress(false)
                .build()
                .map_err(|e| err(spec.repo, e))?
                .model(spec.repo.to_string());
            // Con todo en caché, `get` no toca la red.
            let onnx = repo.get(spec.onnx).map_err(|e| err(spec.onnx, e))?;
            let tokenizer = repo
                .get("tokenizer.json")
                .map_err(|e| err("tokenizer.json", e))?;
            let dir = tokenizer
                .parent()
                .ok_or_else(|| err(spec.repo, "snapshot sin directorio"))?;
            Self::from_onnx_file(&onnx, dir, spec.model_id, spec.dim)
        }

        /// Carga un ONNX con el `tokenizer.json` de `tokenizer_dir` (el snapshot de
        /// HuggingFace del modelo). *Mean pooling* y normalización L2, que es lo que usa
        /// el modelo por defecto. Bloqueante: úsese vía `spawn_blocking`.
        pub fn from_onnx_file(
            onnx: &Path,
            tokenizer_dir: &Path,
            model_id: &str,
            dim: usize,
        ) -> Result<Self> {
            let tokenizer = Tokenizer::load(&tokenizer_dir.join("tokenizer.json"))?;

            // Desde fichero y sin arena: la sesión cargada desde un búfer y con la arena
            // de ONNX Runtime ocupaba ~345 MB residentes; así, ~128 MB.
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
                .and_then(|b| b.with_intra_threads(Self::thread_budget()))
                .and_then(|b| b.with_inter_threads(1))
                .and_then(|b| b.commit_from_file(onnx))
                .map_err(|e| err(&onnx.display().to_string(), e))?;
            let needs_token_type_ids = session.inputs.iter().any(|i| i.name == "token_type_ids");

            Ok(Self {
                inner: Arc::new(Mutex::new(Model {
                    session,
                    tokenizer,
                    needs_token_type_ids,
                })),
                dim,
                model_id: model_id.to_string(),
            })
        }
    }

    impl Model {
        /// Un texto, una inferencia. Con modelos int8 la escala de las activaciones se
        /// calcula sobre todo el tensor: en lote, el vector de un texto dependía de los
        /// que lo acompañaban.
        fn embed_one(&self, text: &str) -> Result<Vec<f32>> {
            let enc = self.tokenizer.encode(text)?;
            let n = enc.get_ids().len();
            let as_i64 = |v: &[u32]| v.iter().map(|&x| x as i64).collect::<Vec<i64>>();
            let mask = as_i64(enc.get_attention_mask());
            let shape = [1usize, n];

            let tensor = |v: Vec<i64>| {
                ort::value::Tensor::from_array((shape, v)).map_err(|e| err("tensor", e))
            };
            let mut inputs: Vec<(
                std::borrow::Cow<'_, str>,
                ort::session::SessionInputValue<'_>,
            )> = vec![
                ("input_ids".into(), tensor(as_i64(enc.get_ids()))?.into()),
                ("attention_mask".into(), tensor(mask.clone())?.into()),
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
            let out = match outputs.get("last_hidden_state") {
                Some(v) => v,
                None => &outputs[0],
            };
            let (dims, data) = out
                .try_extract_raw_tensor::<f32>()
                .map_err(|e| err("salida", e))?;

            // [1, n, dim] → mean pooling con la máscara; [1, dim] → ya viene agregado.
            let pooled: Vec<f32> = match dims {
                [_, seq, hidden] => {
                    let (seq, hidden) = (*seq as usize, *hidden as usize);
                    let mut sum = vec![0f32; hidden];
                    let mut count = 0f32;
                    for (t, &m) in mask.iter().enumerate().take(seq) {
                        if m == 0 {
                            continue;
                        }
                        count += 1.0;
                        let row = &data[t * hidden..(t + 1) * hidden];
                        for (acc, x) in sum.iter_mut().zip(row) {
                            *acc += x;
                        }
                    }
                    let count = if count == 0.0 { 1.0 } else { count };
                    sum.into_iter().map(|x| x / count).collect()
                }
                [_, hidden] => data[..*hidden as usize].to_vec(),
                other => return Err(err("salida", format!("forma inesperada {other:?}"))),
            };
            let norm = pooled.iter().map(|x| x * x).sum::<f32>().sqrt();
            Ok(pooled.into_iter().map(|x| x / (norm + 1e-12)).collect())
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
            // La inferencia es síncrona y pesada: en un hilo del executor de tokio lo
            // bloquearía (y en release, con LTO, llegó a colgarse).
            let inner = Arc::clone(&self.inner);
            tokio::task::spawn_blocking(move || {
                let model = inner
                    .lock()
                    .map_err(|_| Error::Other("embedder local: mutex envenenado".into()))?;
                texts.iter().map(|t| model.embed_one(t)).collect()
            })
            .await
            .map_err(|e| err("spawn_blocking", e))?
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

#[cfg(test)]
mod prefix_tests {
    use super::*;

    #[test]
    fn e5_lleva_prefijos_y_minilm_no() {
        let e5 = "Xenova/multilingual-e5-small:int8";
        assert_eq!(as_query(e5, "¿dónde?"), "query: ¿dónde?");
        assert_eq!(
            as_passage(e5, "Aurora corre en k3s"),
            "passage: Aurora corre en k3s"
        );
        let minilm = "Xenova/paraphrase-multilingual-MiniLM-L12-v2:int8";
        assert_eq!(as_query(minilm, "¿dónde?"), "¿dónde?");
        assert_eq!(as_passage(minilm, "x"), "x");
        // Un embedder sin id conocido (hash, HTTP) no recibe prefijos.
        assert_eq!(as_query("unknown", "x"), "x");
        assert_eq!(as_passage("text-embedding-3-small", "x"), "x");
    }

    #[cfg(feature = "fastembed")]
    #[test]
    fn el_config_elige_el_modelo_por_nombre() {
        use fastembed_local::ModelSpec;
        assert_eq!(ModelSpec::by_name(None).unwrap(), ModelSpec::MINILM);
        assert_eq!(ModelSpec::by_name(Some("  ")).unwrap(), ModelSpec::MINILM);
        assert_eq!(
            ModelSpec::by_name(Some("E5-Small")).unwrap(),
            ModelSpec::E5_SMALL
        );
        let e = ModelSpec::by_name(Some("bge")).unwrap_err().to_string();
        assert!(e.contains("minilm") && e.contains("e5-small"), "{e}");
        // Cada modelo con su id: si dos compartieran id, sus vectores se mezclarían.
        let mut ids: Vec<&str> = ModelSpec::ALL.iter().map(|m| m.model_id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ModelSpec::ALL.len());
        assert!(ModelSpec::ALL
            .iter()
            .all(|m| is_e5(m.model_id) == m.name.starts_with("e5")));
    }
}
