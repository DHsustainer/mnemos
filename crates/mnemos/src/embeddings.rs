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

/// fastembed-rs local ONNX embeddings — fully offline, no API key needed.
/// Enable with `--features fastembed`. Downloads the model on first use.
#[cfg(feature = "fastembed")]
pub mod fastembed_local {
    use super::*;
    use std::sync::{Arc, Mutex};

    pub struct LocalEmbedder {
        // Arc so the model can be cloned into spawn_blocking closures without copying.
        inner: Arc<Mutex<fastembed::TextEmbedding>>,
        dim: usize,
        model_id: String,
    }

    impl LocalEmbedder {
        /// Repositorio HF del modelo por defecto.
        pub const DEFAULT_REPO: &'static str = "Xenova/paraphrase-multilingual-MiniLM-L12-v2";
        /// Pesos int8 publicados en ese mismo repositorio, con el mismo tokenizer.
        pub const DEFAULT_ONNX: &'static str = "onnx/model_quantized.onnx";
        /// Model id del embedder por defecto — se guarda como procedencia de cada vector.
        ///
        /// Es la versión **int8** del modelo. Medido contra la fp32 (`eval_model_footprint`):
        /// 655 MB residentes en vez de 1 059, 2.5 ms por embedding en vez de 4.3, y el mismo
        /// recall en los evals reales. El id es distinto del de la fp32 a propósito: sus
        /// vectores no son idénticos, y mezclarlos en una búsqueda la estropearía en
        /// silencio. Una base con vectores del modelo anterior se re-embebe al arrancar el
        /// daemon.
        pub const DEFAULT_MODEL_ID: &'static str =
            "Xenova/paraphrase-multilingual-MiniLM-L12-v2:int8";
        /// Dimension of the default model.
        pub const DEFAULT_DIM: usize = 384;

        /// Deterministic model-cache directory. fastembed's default is
        /// `.fastembed_cache` relative to the CWD — for a binary launched by an
        /// MCP client (arbitrary, possibly unwritable cwd) that makes model init
        /// intermittent: sometimes cache-hit, sometimes re-download or failure.
        /// Order: `$FASTEMBED_CACHE_DIR` (upstream convention) → `~/.mnemos/models/fastembed`.
        pub fn cache_dir() -> std::path::PathBuf {
            if let Ok(dir) = std::env::var("FASTEMBED_CACHE_DIR") {
                return std::path::PathBuf::from(dir);
            }
            match dirs::home_dir() {
                Some(home) => home.join(".mnemos").join("models").join("fastembed"),
                None => std::path::PathBuf::from(".fastembed_cache"),
            }
        }

        /// Tokens que se le pasan al modelo; el resto del texto se ignora.
        ///
        /// `paraphrase-multilingual-MiniLM-L12-v2` se entrenó con `max_seq_length = 128`,
        /// pero fastembed usa 512 por defecto. Por encima de 128 la calidad no mejora (el
        /// modelo nunca vio secuencias más largas) y el coste sí: con el contenido de un
        /// fichero del segundo cerebro, ~1 s de CPU por embedding frente a ~0.15 s. Un
        /// texto corto da exactamente el mismo vector con los dos límites.
        pub const MAX_TOKENS: usize = 128;

        /// Hilos de inferencia por defecto (`MNEMOS_EMBED_THREADS` lo cambia).
        ///
        /// fastembed 4 crea la sesión de ONNX Runtime con un hilo por CPU, sin opción para
        /// cambiarlo, y con entradas de ≤128 tokens repartir entre 12 hilos es casi todo
        /// sobrecarga de sincronización. Medido reembebiendo 3 435 textos en una máquina
        /// de 12 CPUs: 12 hilos → 1 027 s de CPU y 108 s de reloj; 4 hilos → 229 s de CPU
        /// y 60 s de reloj. Menos CPU **y** menos latencia.
        pub const DEFAULT_THREADS: usize = 4;

        fn thread_budget() -> usize {
            std::env::var("MNEMOS_EMBED_THREADS")
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .filter(|&n| n > 0)
                .unwrap_or(Self::DEFAULT_THREADS)
        }

        /// Ejecuta `build` con la afinidad del hilo actual reducida a `max` CPUs.
        ///
        /// fastembed dimensiona el pool con `available_parallelism()`, que en Linux lee la
        /// afinidad del hilo que llama; los hilos que ONNX Runtime crea al construir la
        /// sesión la heredan. Al terminar se restaura la del hilo actual (es uno de
        /// `spawn_blocking`, compartido). Se eligen CPUs espaciadas para no caer en los dos
        /// hilos hermanos de un mismo núcleo. Fuera de Linux no hace nada.
        #[cfg(target_os = "linux")]
        fn with_thread_budget<T>(max: usize, build: impl FnOnce() -> T) -> T {
            // SAFETY: `cpu_set_t` es un bitmap POD; las llamadas usan su tamaño real y
            // `pid 0` = el hilo actual. Cualquier fallo cae a construir sin límite.
            unsafe {
                let size = std::mem::size_of::<libc::cpu_set_t>();
                let mut original: libc::cpu_set_t = std::mem::zeroed();
                if libc::sched_getaffinity(0, size, &mut original) != 0 {
                    return build();
                }
                let allowed: Vec<usize> = (0..libc::CPU_SETSIZE as usize)
                    .filter(|&c| libc::CPU_ISSET(c, &original))
                    .collect();
                if allowed.len() <= max {
                    return build();
                }
                let mut limited: libc::cpu_set_t = std::mem::zeroed();
                let step = allowed.len() / max;
                for cpu in allowed.iter().step_by(step).take(max) {
                    libc::CPU_SET(*cpu, &mut limited);
                }
                if libc::sched_setaffinity(0, size, &limited) != 0 {
                    return build();
                }
                let out = build();
                libc::sched_setaffinity(0, size, &original);
                out
            }
        }

        #[cfg(not(target_os = "linux"))]
        fn with_thread_budget<T>(_max: usize, build: impl FnOnce() -> T) -> T {
            build()
        }

        /// Blocking constructor: loads the ONNX model from cache (or downloads it).
        /// Always call this via `tokio::task::spawn_blocking` when inside an async context
        /// — ONNX Runtime init is CPU-heavy and will starve the executor if called inline.
        pub fn new_default() -> Result<Self> {
            let err = |e: &dyn std::fmt::Display| {
                crate::error::Error::Other(format!("fastembed init ({}): {e}", Self::DEFAULT_REPO))
            };
            let endpoint = std::env::var("HF_ENDPOINT")
                .unwrap_or_else(|_| "https://huggingface.co".to_string());
            let cache = Self::cache_dir();
            let _ = std::fs::create_dir_all(&cache);
            let repo = hf_hub::api::sync::ApiBuilder::new()
                .with_cache_dir(cache)
                .with_endpoint(endpoint)
                .with_progress(false)
                .build()
                .map_err(|e| err(&e))?
                .model(Self::DEFAULT_REPO.to_string());
            // Con todo en caché, `get` no toca la red.
            let onnx = repo.get(Self::DEFAULT_ONNX).map_err(|e| err(&e))?;
            let mut tokenizer_dir = None;
            for f in [
                "tokenizer.json",
                "config.json",
                "special_tokens_map.json",
                "tokenizer_config.json",
            ] {
                let p = repo.get(f).map_err(|e| err(&e))?;
                tokenizer_dir = p.parent().map(std::path::Path::to_path_buf);
            }
            let tokenizer_dir = tokenizer_dir.ok_or_else(|| err(&"snapshot sin directorio"))?;
            Self::from_onnx_file(
                &onnx,
                &tokenizer_dir,
                Self::DEFAULT_MODEL_ID,
                Self::DEFAULT_DIM,
            )
        }

        /// Carga un ONNX propio con los ficheros de tokenizer de un directorio (el snapshot
        /// de HuggingFace del modelo). Mean pooling, que es el que usa el modelo por defecto:
        /// una variante del mismo modelo —int8, por ejemplo— tiene que agregar igual o sus
        /// vectores no serían comparables. Use via `spawn_blocking`.
        pub fn from_onnx_file(
            onnx: &std::path::Path,
            tokenizer_dir: &std::path::Path,
            model_id: &str,
            dim: usize,
        ) -> Result<Self> {
            let read = |name: &str| {
                std::fs::read(tokenizer_dir.join(name)).map_err(|e| {
                    crate::error::Error::Other(format!(
                        "{}: {e}",
                        tokenizer_dir.join(name).display()
                    ))
                })
            };
            let onnx_bytes = std::fs::read(onnx)
                .map_err(|e| crate::error::Error::Other(format!("{}: {e}", onnx.display())))?;
            let tokenizer = fastembed::TokenizerFiles {
                tokenizer_file: read("tokenizer.json")?,
                config_file: read("config.json")?,
                special_tokens_map_file: read("special_tokens_map.json")?,
                tokenizer_config_file: read("tokenizer_config.json")?,
            };
            let model = fastembed::UserDefinedEmbeddingModel::new(onnx_bytes, tokenizer)
                .with_pooling(fastembed::Pooling::Mean);
            let m = Self::with_thread_budget(Self::thread_budget(), || {
                fastembed::TextEmbedding::try_new_from_user_defined(
                    model,
                    fastembed::InitOptionsUserDefined::new().with_max_length(Self::MAX_TOKENS),
                )
            })
            .map_err(|e| crate::error::Error::Other(format!("fastembed init: {e}")))?;
            Ok(Self {
                inner: Arc::new(Mutex::new(m)),
                dim,
                model_id: model_id.to_string(),
            })
        }

        /// Blocking constructor for a custom model. Use via `spawn_blocking`.
        pub fn new_with(model: fastembed::EmbeddingModel, dim: usize) -> Result<Self> {
            let model_id = format!("{model:?}");
            let cache = Self::cache_dir();
            let _ = std::fs::create_dir_all(&cache);
            let opts = fastembed::InitOptions::new(model)
                .with_cache_dir(cache)
                .with_show_download_progress(false)
                .with_max_length(Self::MAX_TOKENS);
            let m = Self::with_thread_budget(Self::thread_budget(), || {
                fastembed::TextEmbedding::try_new(opts)
            })
            .map_err(|e| crate::error::Error::Other(format!("fastembed init: {e}")))?;
            Ok(Self {
                inner: Arc::new(Mutex::new(m)),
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
            // ONNX inference is synchronous and CPU-heavy. Running it inline on a tokio
            // executor thread blocks the thread pool and causes intermittent hangs in
            // release builds (LTO + smaller thread pool + ORT's own thread pool compete).
            // spawn_blocking hands the work to a dedicated blocking-I/O thread.
            let inner = Arc::clone(&self.inner);
            tokio::task::spawn_blocking(move || {
                let guard = inner
                    .lock()
                    .map_err(|_| crate::error::Error::Other("fastembed mutex poisoned".into()))?;
                // Lotes de uno. Los modelos int8 cuantizan las activaciones con una escala
                // calculada sobre todo el tensor del lote —relleno incluido—, así que el
                // vector de un texto cambiaba según qué otros textos lo acompañaran (el
                // test IPC bit a bit lo pilló). Mnemos embebe casi siempre textos sueltos:
                // el throughput de lote no se echa de menos, la reproducibilidad sí.
                guard
                    .embed(texts, Some(1))
                    .map_err(|e| crate::error::Error::Other(format!("fastembed embed: {e}")))
            })
            .await
            .map_err(|e| crate::error::Error::Other(format!("fastembed spawn_blocking: {e}")))?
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
