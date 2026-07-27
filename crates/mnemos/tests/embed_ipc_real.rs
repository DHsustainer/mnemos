//! Comprueba que el embedder servido por IPC devuelve exactamente los mismos vectores
//! que el modelo cargado en proceso.
//!
//! Los `f32` viajan como números JSON, así que una pérdida de precisión en el
//! serializado degradaría la búsqueda de forma silenciosa: los vectores seguirían
//! pareciendo válidos, solo estarían ligeramente mal. Este test lo fija en igualdad
//! bit a bit contra el modelo real.
//!
//! Guardas:
//!   - Feature `fastembed` en compilación.
//!   - `MNEMOS_EVAL_REAL=1` en ejecución (el modelo pesa ~465 MB).
#![cfg(all(feature = "fastembed", unix))]
//!
//! Run:
//!   MNEMOS_EVAL_REAL=1 cargo test -p mnemos --features fastembed \
//!     --test embed_ipc_real -- --nocapture

use mnemos::embed_ipc::{serve_at, DaemonEmbedder};
use mnemos::embeddings::fastembed_local::LocalEmbedder;
use mnemos::embeddings::Embedder;
use std::sync::Arc;

fn should_run() -> bool {
    std::env::var("MNEMOS_EVAL_REAL").as_deref() == Ok("1")
}

#[tokio::test]
async fn ipc_vectors_match_local_bit_for_bit() {
    if !should_run() {
        eprintln!("saltado: define MNEMOS_EVAL_REAL=1 para ejecutarlo");
        return;
    }

    let local: Arc<dyn Embedder> = Arc::new(
        tokio::task::spawn_blocking(LocalEmbedder::new_default)
            .await
            .expect("spawn_blocking")
            .expect("cargar el modelo local"),
    );

    // Ruta corta: `sun_path` son 108 bytes y el tempdir del sistema ya come parte.
    let sock = std::env::temp_dir().join(format!("mnemos-ipc-test-{}.sock", std::process::id()));
    let _srv = serve_at(&sock, Arc::clone(&local))
        .await
        .expect("publicar el embedder");

    let client = DaemonEmbedder::connect_at(&sock, Some(LocalEmbedder::DEFAULT_MODEL_ID))
        .await
        .expect("conectar");

    assert_eq!(client.dim(), local.dim());
    assert_eq!(client.model_id(), local.model_id());

    // Textos con acentos, CJK y emoji: el marco es UTF-8 sobre líneas, así que un
    // fallo de codificación aparecería aquí antes que en texto ASCII.
    let texts: Vec<String> = vec![
        "el gato duerme sobre el tejado".into(),
        "la reunión de presupuesto es el martes".into(),
        "会議は火曜日です".into(),
        "café ☕ — naïve résumé".into(),
        String::new(),
    ];

    let via_ipc = client.embed_batch(&texts).await.expect("embed por ipc");
    let direct = local.embed_batch(&texts).await.expect("embed local");

    assert_eq!(via_ipc.len(), direct.len());
    for (i, (a, b)) in via_ipc.iter().zip(direct.iter()).enumerate() {
        assert_eq!(
            a, b,
            "el vector {i} difiere entre IPC y local — se perdió precisión en el transporte"
        );
    }

    let single = client.embed(&texts[0]).await.expect("embed suelto");
    assert_eq!(single, direct[0]);

    std::fs::remove_file(&sock).ok();
}
