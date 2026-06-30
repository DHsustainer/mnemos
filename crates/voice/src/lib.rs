//! Voice IO — transcription (STT) and synthesis (TTS).
//!
//! - STT: Whisper-rs local model (feature `whisper`, requires GGUF file path).
//! - TTS: Piper bridge — Gnostor shells out to the `piper` CLI binary because
//!   building Piper from source pulls heavyweight C++ deps.
//!
//! The scaffolding gives you typed traits + a Piper process wrapper that
//! works as long as the binary is on PATH. Whisper is feature-gated.

use anyhow::{Context, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

#[async_trait]
pub trait SpeechToText: Send + Sync {
    /// Transcribe 16-bit, 16 kHz, mono PCM samples to text.
    async fn transcribe_pcm(&self, samples: &[i16]) -> Result<String>;
}

#[async_trait]
pub trait TextToSpeech: Send + Sync {
    /// Synthesize speech for `text`; write WAV bytes to `out`.
    async fn synthesize(&self, text: &str, out: &Path) -> Result<()>;
}

// ───────── Whisper (feature-gated)

#[cfg(feature = "whisper")]
pub mod whisper {
    use super::*;
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

    pub struct WhisperTranscriber {
        ctx: WhisperContext,
    }

    impl WhisperTranscriber {
        pub fn from_model(path: &Path) -> Result<Self> {
            let ctx = WhisperContext::new_with_params(
                path.to_string_lossy().as_ref(),
                WhisperContextParameters::default(),
            )
            .map_err(|e| anyhow::anyhow!("whisper context: {e}"))?;
            Ok(Self { ctx })
        }
    }

    #[async_trait]
    impl SpeechToText for WhisperTranscriber {
        async fn transcribe_pcm(&self, samples: &[i16]) -> Result<String> {
            // Convert i16 → f32 normalized
            let mut audio = Vec::with_capacity(samples.len());
            for &s in samples {
                audio.push((s as f32) / 32768.0);
            }
            let mut state = self
                .ctx
                .create_state()
                .map_err(|e| anyhow::anyhow!("whisper state: {e}"))?;
            let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
            params.set_print_progress(false);
            params.set_print_realtime(false);
            params.set_print_special(false);
            params.set_print_timestamps(false);
            state
                .full(params, &audio)
                .map_err(|e| anyhow::anyhow!("whisper full: {e}"))?;
            let n = state
                .full_n_segments()
                .map_err(|e| anyhow::anyhow!("whisper n_segments: {e}"))?;
            let mut out = String::new();
            for i in 0..n {
                let seg = state
                    .full_get_segment_text(i)
                    .map_err(|e| anyhow::anyhow!("whisper get_segment: {e}"))?;
                out.push_str(&seg);
            }
            Ok(out.trim().to_string())
        }
    }
}

// ───────── Piper TTS via external CLI

/// Calls the Piper CLI: `piper --model <model> --output-file <out>`.
pub struct PiperCli {
    bin: PathBuf,
    model: PathBuf,
}

impl PiperCli {
    pub fn new(bin: PathBuf, model: PathBuf) -> Self {
        Self { bin, model }
    }
}

#[async_trait]
impl TextToSpeech for PiperCli {
    async fn synthesize(&self, text: &str, out: &Path) -> Result<()> {
        let mut child = Command::new(&self.bin)
            .arg("--model")
            .arg(&self.model)
            .arg("--output_file")
            .arg(out)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("spawn piper: {}", self.bin.display()))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes()).await?;
            stdin.shutdown().await.ok();
        }
        let status = child.wait().await?;
        if !status.success() {
            anyhow::bail!("piper exited {}", status);
        }
        Ok(())
    }
}

/// Config carried in GnostorConfig.voice.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VoiceConfig {
    /// Path to a whisper.cpp GGUF model. Required when `whisper` feature on.
    #[serde(default)]
    pub whisper_model: Option<PathBuf>,
    /// Path to the `piper` CLI binary. Default: lookup on PATH.
    #[serde(default)]
    pub piper_bin: Option<PathBuf>,
    /// Path to a Piper ONNX voice model.
    #[serde(default)]
    pub piper_model: Option<PathBuf>,
}
