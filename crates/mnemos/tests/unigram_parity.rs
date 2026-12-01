//! `CompactUnigram` tiene que tokenizar **exactamente** igual que `tokenizers`: un id
//! distinto es un vector distinto, y los vectores guardados dejarían de ser comparables
//! con las consultas nuevas. Usa el `tokenizer.json` real del modelo por defecto, así que
//! solo corre con `MNEMOS_EVAL_REAL=1` (y el modelo en caché). `PARITY_CORPUS` añade un
//! JSON con una lista de textos, por ejemplo los de una base real.
#![cfg(feature = "fastembed")]

use mnemos::embeddings::fastembed_local::{LocalEmbedder, ModelSpec};

/// El `tokenizer.json` en caché de cada modelo local conocido que ya se haya descargado.
fn tokenizer_jsons() -> Vec<(&'static str, std::path::PathBuf)> {
    if std::env::var("MNEMOS_EVAL_REAL").as_deref() != Ok("1") {
        return Vec::new();
    }
    ModelSpec::ALL
        .iter()
        .filter_map(|m| {
            let snaps = LocalEmbedder::cache_dir()
                .join(format!("models--{}", m.repo.replace('/', "--")))
                .join("snapshots");
            let path = std::fs::read_dir(snaps)
                .ok()?
                .flatten()
                .map(|e| e.path().join("tokenizer.json"))
                .find(|p| p.exists())?;
            Some((m.name, path))
        })
        .collect()
}

fn corpus() -> Vec<String> {
    let mut v: Vec<String> = [
        "",
        " ",
        "hola",
        "Hola, ¿qué tal? Prefiero SQLite a Postgres para herramientas locales.",
        "The quick brown fox jumps over the lazy dog.",
        "会議は火曜日です。東京タワー",
        "café ☕ — naïve résumé, Ñandú, Ærø, straße",
        "emoji 👩‍💻🚀🇨🇴 y 😀😀😀",
        "   espacios    múltiples\t\ttabs\nnueva línea\r\n",
        "<s> tokens </s> especiales <mask> <pad> <unk> literales",
        "file:///home/user/Sites/Labs/mnemos/crates/mnemos/src/store.rs content fn main() {}",
        "𝔘𝔫𝔦𝔠𝔬𝔡𝔢 matemático ℕ ℤ ℚ ℝ ∀x∃y",
        "ｆｕｌｌｗｉｄｔｈ　ｔｅｘｔ ①②③ ﬁ ﬂ",
        "العربية עברית हिन्दी ไทย 한국어 Ελληνικά русский",
        "\u{200b}\u{feff}zero\u{200d}width",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "𐍈𐌰𐌽𓀀𓁐 scripts raros",
        // Los prefijos de e5 (ver `embeddings::query_prefix`).
        "query: ¿Dónde corre Aurora de producción?",
        "passage: Aurora de producción corre en k3s",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    // Texto largo: el truncado a 128 tokens tiene que cortar en el mismo sitio.
    v.push("Mnemos guarda memoria persistente para agentes. ".repeat(40));
    if let Ok(p) = std::env::var("PARITY_CORPUS") {
        let extra: Vec<String> =
            serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        v.extend(extra);
    }
    v
}

#[test]
fn tokeniza_igual_que_tokenizers() {
    let models = tokenizer_jsons();
    if models.is_empty() {
        eprintln!("saltado: MNEMOS_EVAL_REAL=1 y algún modelo en caché");
        return;
    }
    let texts = corpus();
    for (name, path) in models {
        let reference = tokenizers::Tokenizer::from_file(&path).unwrap();
        let compact = mnemos::unigram::load(&path).unwrap();
        for text in &texts {
            let a = reference.encode(text.as_str(), true).unwrap();
            let b = compact.encode(text.as_str(), true).unwrap();
            assert_eq!(
                a.get_ids(),
                b.get_ids(),
                "{name}: ids distintos para {text:?}"
            );
            assert_eq!(a.get_attention_mask(), b.get_attention_mask());
            assert_eq!(a.get_type_ids(), b.get_type_ids());
        }
        eprintln!("{name}: paridad exacta en {} textos", texts.len());
    }
}
