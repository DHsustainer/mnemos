//! Semilla del harness de evals de recall + verificación del modelo multilingüe.
//!
//! Gated tras `--features fastembed` (descarga el modelo en la primera corrida).
//! Ejecutar: `cargo test -p mnemos --features fastembed --test embeddings_eval -- --nocapture`
//!
//! Propiedad clave que probamos: el embedder por defecto es MULTILINGÜE — el mismo
//! significado en español y en inglés debe quedar semánticamente cercano, y más cercano
//! entre sí que frente a una frase no relacionada. Si esto falla, la búsqueda semántica
//! cross-lingual (ES↔EN) no sirve para este usuario.

#![cfg(feature = "fastembed")]

use mnemos::embeddings::fastembed_local::LocalEmbedder;
use mnemos::embeddings::Embedder;

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (na * nb).max(1e-6)
}

#[tokio::test]
async fn multilingual_cross_lingual_alignment() {
    let e = LocalEmbedder::new_default().expect("load default multilingual embedder");
    assert_eq!(e.dim(), 384, "el modelo por defecto debe ser 384-dim");

    // Pares ES/EN del mismo significado + un distractor no relacionado.
    let cases: &[(&str, &str, &str)] = &[
        (
            "El usuario prefiere Rust sobre Python",
            "The user prefers Rust over Python",
            "La receta lleva tres huevos y harina",
        ),
        (
            "Reunión con el cliente el martes a las 10",
            "Meeting with the client on Tuesday at 10",
            "El gato duerme en el sofá toda la tarde",
        ),
    ];

    for (es, en, distractor) in cases {
        let v_es = e.embed(es).await.unwrap();
        let v_en = e.embed(en).await.unwrap();
        let v_dist = e.embed(distractor).await.unwrap();

        let cross = cosine(&v_es, &v_en); // mismo significado, distinto idioma
        let unrelated = cosine(&v_es, &v_dist); // no relacionado

        println!("ES↔EN={cross:.3}  ES↔distractor={unrelated:.3}  | '{es}'");
        assert!(
            cross > unrelated,
            "cross-lingual ({cross:.3}) debería superar a no-relacionado ({unrelated:.3}) para '{es}'"
        );
        // Umbral suave: pares traducidos deberían ser claramente similares.
        assert!(
            cross > 0.6,
            "similitud cross-lingual demasiado baja ({cross:.3}) — ¿el modelo es realmente multilingüe?"
        );
    }
}
