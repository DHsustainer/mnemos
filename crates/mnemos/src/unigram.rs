//! Modelo Unigram (SentencePiece) compacto para el tokenizer del embedder local.
//!
//! El `tokenizers` de HuggingFace guarda el vocabulario de un Unigram en un trie de bytes
//! con un `HashMap` por nodo. Con los 250 002 tokens del vocabulario multilingüe de
//! XLM-R eso son más de un millón de nodos: **281 MB residentes** solo para tokenizar, más
//! del doble que la sesión de ONNX Runtime del modelo. Aquí el vocabulario vive en un FST
//! (`fst::Map`) de unos pocos MB, y se reutiliza del crate todo lo demás —normalizador,
//! pre-tokenizador, plantilla de tokens especiales, truncado— para que la salida sea la
//! misma.
//!
//! El algoritmo es una transcripción de `Unigram::encode_optimized` de `tokenizers`
//! 0.21 (a su vez, el de SentencePiece): Viterbi sobre las piezas que empiezan en cada
//! posición, en orden de longitud creciente, desempate por puntuación estrictamente
//! mayor, `<unk>` con `min_score - 10` cuando ningún carácter suelto está en el
//! vocabulario, y los `<unk>` consecutivos fusionados. Que los ids coincidan con los de
//! `tokenizers` lo comprueba `tests/unigram_parity.rs` con el modelo real.

use fst::raw::{Fst, Output};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokenizers::decoders::DecoderWrapper;
use tokenizers::models::unigram::UnigramTrainer;
use tokenizers::normalizers::NormalizerWrapper;
use tokenizers::pre_tokenizers::PreTokenizerWrapper;
use tokenizers::processors::PostProcessorWrapper;
use tokenizers::{AddedToken, Model, Token, TokenizerImpl};

/// Penalización de `<unk>` respecto a la peor pieza del vocabulario, la de SentencePiece.
const K_UNK_PENALTY: f64 = 10.0;

pub type CompactTokenizer = TokenizerImpl<
    CompactUnigram,
    NormalizerWrapper,
    PreTokenizerWrapper,
    PostProcessorWrapper,
    DecoderWrapper,
>;

pub struct CompactUnigram {
    /// pieza (bytes) → id.
    index: fst::Map<Vec<u8>>,
    /// Puntuación de cada id.
    scores: Vec<f64>,
    /// Texto de cada pieza, concatenado; `ends[id]` marca dónde acaba.
    pieces: String,
    ends: Vec<u32>,
    unk_id: Option<u32>,
    min_score: f64,
}

#[derive(Deserialize)]
struct TokenizerFile {
    normalizer: Option<NormalizerWrapper>,
    pre_tokenizer: Option<PreTokenizerWrapper>,
    post_processor: Option<PostProcessorWrapper>,
    decoder: Option<DecoderWrapper>,
    truncation: Option<tokenizers::TruncationParams>,
    padding: Option<tokenizers::PaddingParams>,
    #[serde(default)]
    added_tokens: Vec<AddedTokenEntry>,
    model: UnigramFile,
}

#[derive(Deserialize)]
struct AddedTokenEntry {
    #[serde(flatten)]
    token: AddedToken,
}

#[derive(Deserialize)]
struct UnigramFile {
    #[serde(rename = "type")]
    kind: String,
    unk_id: Option<usize>,
    vocab: Vec<(String, f64)>,
    #[serde(default)]
    byte_fallback: bool,
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

impl CompactUnigram {
    pub fn new(vocab: Vec<(String, f64)>, unk_id: Option<usize>) -> Result<Self, BoxError> {
        if let Some(unk) = unk_id {
            if unk >= vocab.len() {
                return Err("unk_id fuera del vocabulario".into());
            }
        }
        let mut min_score = f64::INFINITY;
        let mut scores = Vec::with_capacity(vocab.len());
        let mut ends = Vec::with_capacity(vocab.len());
        let mut pieces = String::new();
        let mut sorted: Vec<(&[u8], u64)> = Vec::with_capacity(vocab.len());
        for (id, (piece, score)) in vocab.iter().enumerate() {
            min_score = min_score.min(*score);
            scores.push(*score);
            pieces.push_str(piece);
            ends.push(pieces.len() as u32);
            sorted.push((piece.as_bytes(), id as u64));
        }
        sorted.sort_unstable_by(|a, b| a.0.cmp(b.0));
        // Como en `tokenizers`, si una pieza se repitiera ganaría el último id.
        sorted.dedup_by(|later, earlier| {
            if later.0 == earlier.0 {
                earlier.1 = earlier.1.max(later.1);
                true
            } else {
                false
            }
        });
        let index = fst::Map::from_iter(sorted)?;
        pieces.shrink_to_fit();
        Ok(Self {
            index,
            scores,
            pieces,
            ends,
            unk_id: unk_id.map(|u| u as u32),
            min_score,
        })
    }

    fn piece(&self, id: u32) -> Option<&str> {
        let i = id as usize;
        let end = *self.ends.get(i)? as usize;
        let start = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        Some(&self.pieces[start..end])
    }

    /// Piezas del vocabulario que empiezan en `bytes[0]`, como `(longitud, id)`, en orden
    /// de longitud creciente — el mismo orden que la búsqueda de prefijos del trie.
    fn prefixes(&self, bytes: &[u8], out: &mut Vec<(usize, u32)>) {
        out.clear();
        let fst: &Fst<Vec<u8>> = self.index.as_fst();
        let mut node = fst.root();
        let mut acc = Output::zero();
        for (i, b) in bytes.iter().enumerate() {
            let Some(t) = node.find_input(*b) else { return };
            let tr = node.transition(t);
            acc = acc.cat(tr.out);
            node = fst.node(tr.addr);
            if node.is_final() {
                out.push((i + 1, acc.cat(node.final_output()).value() as u32));
            }
        }
    }

    /// Segmenta `sentence` en piezas: `(inicio, fin, id)` en bytes.
    fn encode(&self, sentence: &str) -> Result<Vec<(usize, usize, u32)>, BoxError> {
        #[derive(Clone, Copy)]
        struct Best {
            id: u32,
            score: f64,
            starts_at: Option<usize>,
        }
        let size = sentence.len();
        if size == 0 {
            return Ok(Vec::new());
        }
        let unk_score = self.min_score - K_UNK_PENALTY;
        let bytes = sentence.as_bytes();
        let mut best = vec![
            Best {
                id: 0,
                score: 0.0,
                starts_at: None
            };
            size + 1
        ];
        let mut found = Vec::new();
        let mut starts_at = 0;
        while starts_at < size {
            let here = best[starts_at].score;
            let mblen = sentence[starts_at..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(1);
            let mut has_single_node = false;
            self.prefixes(&bytes[starts_at..], &mut found);
            for &(len, id) in &found {
                let target = &mut best[starts_at + len];
                let candidate = self.scores[id as usize] + here;
                if target.starts_at.is_none() || candidate > target.score {
                    *target = Best {
                        id,
                        score: candidate,
                        starts_at: Some(starts_at),
                    };
                }
                if len == mblen {
                    has_single_node = true;
                }
            }
            if !has_single_node {
                let unk = self.unk_id.ok_or("carácter desconocido y sin unk_id")?;
                let target = &mut best[starts_at + mblen];
                let candidate = unk_score + here;
                if target.starts_at.is_none() || candidate > target.score {
                    *target = Best {
                        id: unk,
                        score: candidate,
                        starts_at: Some(starts_at),
                    };
                }
            }
            starts_at += mblen;
        }

        // Retroceso, fusionando los `<unk>` consecutivos en uno.
        let mut out: Vec<(usize, usize, u32)> = Vec::new();
        let mut ends_at = size;
        let mut unk_run_start: Option<usize> = None;
        let mut unk_run_end = 0;
        while ends_at > 0 {
            let node = best[ends_at];
            let starts_at = node.starts_at.ok_or("retroceso roto")?;
            if Some(node.id) == self.unk_id {
                if unk_run_start.is_none() {
                    unk_run_end = ends_at;
                }
                unk_run_start = Some(starts_at);
            } else {
                if let (Some(s), Some(unk)) = (unk_run_start.take(), self.unk_id) {
                    out.push((s, unk_run_end, unk));
                }
                out.push((starts_at, ends_at, node.id));
            }
            ends_at = starts_at;
        }
        if let (Some(s), Some(unk)) = (unk_run_start, self.unk_id) {
            out.push((s, unk_run_end, unk));
        }
        out.reverse();
        Ok(out)
    }
}

impl Model for CompactUnigram {
    type Trainer = UnigramTrainer;

    fn tokenize(&self, sequence: &str) -> tokenizers::Result<Vec<Token>> {
        Ok(self
            .encode(sequence)?
            .into_iter()
            .map(|(s, e, id)| Token::new(id, sequence[s..e].to_string(), (s, e)))
            .collect())
    }

    fn token_to_id(&self, token: &str) -> Option<u32> {
        self.index.get(token).map(|v| v as u32)
    }

    fn id_to_token(&self, id: u32) -> Option<String> {
        self.piece(id).map(str::to_string)
    }

    fn get_vocab(&self) -> HashMap<String, u32> {
        (0..self.scores.len() as u32)
            .filter_map(|id| Some((self.piece(id)?.to_string(), id)))
            .collect()
    }

    fn get_vocab_size(&self) -> usize {
        self.scores.len()
    }

    fn save(&self, _folder: &Path, _prefix: Option<&str>) -> tokenizers::Result<Vec<PathBuf>> {
        Err("CompactUnigram es de solo lectura".into())
    }

    fn get_trainer(&self) -> Self::Trainer {
        UnigramTrainer::default()
    }
}

/// Carga un `tokenizer.json` de tipo Unigram sobre `CompactUnigram`. Rechaza cualquier
/// otro tipo de modelo, y el `byte_fallback`, que no está implementado.
pub fn load(path: &Path) -> Result<CompactTokenizer, BoxError> {
    let file: TokenizerFile = serde_json::from_slice(&std::fs::read(path)?)?;
    if file.model.kind != "Unigram" {
        return Err(format!("modelo {} no soportado (solo Unigram)", file.model.kind).into());
    }
    if file.model.byte_fallback {
        return Err("byte_fallback no soportado".into());
    }
    let model = CompactUnigram::new(file.model.vocab, file.model.unk_id)?;
    let mut tk = TokenizerImpl::new(model);
    if let Some(n) = file.normalizer {
        tk.with_normalizer(Some(n));
    }
    if let Some(p) = file.pre_tokenizer {
        tk.with_pre_tokenizer(Some(p));
    }
    if let Some(p) = file.post_processor {
        tk.with_post_processor(Some(p));
    }
    if let Some(d) = file.decoder {
        tk.with_decoder(Some(d));
    }
    tk.with_truncation(file.truncation)?;
    tk.with_padding(file.padding);
    let added: Vec<AddedToken> = file.added_tokens.into_iter().map(|t| t.token).collect();
    tk.add_tokens(&added);
    Ok(tk)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> CompactUnigram {
        CompactUnigram::new(
            vec![
                ("<unk>".into(), 0.0),
                ("a".into(), -1.0),
                ("b".into(), -1.0),
                ("ab".into(), -1.5),
                ("abc".into(), -4.0),
                ("c".into(), -2.0),
            ],
            Some(0),
        )
        .unwrap()
    }

    #[test]
    fn prefiere_el_camino_de_mayor_puntuacion() {
        let m = model();
        // "ab"+"c" (-1.5 - 2.0 = -3.5) gana a "abc" (-4.0) y a "a"+"b"+"c" (-4.0).
        let ids: Vec<u32> = m.encode("abc").unwrap().into_iter().map(|t| t.2).collect();
        assert_eq!(ids, vec![3, 5]);
    }

    #[test]
    fn fusiona_los_desconocidos_consecutivos() {
        let m = model();
        let toks = m.encode("xyab").unwrap();
        assert_eq!(toks, vec![(0, 2, 0), (2, 4, 3)]);
    }

    #[test]
    fn ida_y_vuelta_de_ids() {
        let m = model();
        for id in 0..6 {
            let p = m.id_to_token(id).unwrap();
            assert_eq!(m.token_to_id(&p), Some(id));
        }
        assert_eq!(m.get_vocab_size(), 6);
    }
}
