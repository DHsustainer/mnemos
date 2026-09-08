//! Cómo se interpreta la clave de cifrado, sobre todo cuando no la hay.
//!
//! Una cadena vacía no es una clave: es la ausencia de una. `encryption_key: ""` en el
//! config —o `MNEMOS_KEY=` en un perfil de shell o en una unit de systemd— hacía que
//! Mnemos no arrancara, con un "encryption key must be 64 hex chars (32 bytes), got 0"
//! que no dice de dónde sale ese 0. Para un motor cuya promesa es no perder nada, negarse
//! a abrir por una variable vacía es el peor final posible.

use mnemos::{Mnemos, MnemosConfig};
use tempfile::TempDir;

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

async fn open_with(dir: &TempDir, key: Option<&str>) -> mnemos::Result<Mnemos> {
    Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        encryption_key: key.map(|k| k.to_string()),
        ..Default::default()
    })
    .await
}

#[tokio::test]
async fn una_clave_vacia_es_no_tener_clave() {
    let dir = TempDir::new().unwrap();
    let store = open_with(&dir, Some(""))
        .await
        .expect("con la clave vacía Mnemos tiene que abrir igual");
    assert!(!store.is_encrypted());
}

#[tokio::test]
async fn una_clave_de_solo_espacios_tampoco_es_una_clave() {
    let dir = TempDir::new().unwrap();
    let store = open_with(&dir, Some("   "))
        .await
        .expect("espacios en blanco no son una clave");
    assert!(!store.is_encrypted());
}

#[tokio::test]
async fn una_clave_de_verdad_sigue_cifrando() {
    let dir = TempDir::new().unwrap();
    let store = open_with(&dir, Some(KEY)).await.expect("clave válida");
    assert!(store.is_encrypted());
}

/// Los espacios de más —un copiar-pegar desde el instalador, un salto de línea al final—
/// no deben cambiar la clave: si lo hicieran, la base se abriría como si fuera otra.
#[tokio::test]
async fn los_espacios_alrededor_de_la_clave_se_ignoran() {
    let dir = TempDir::new().unwrap();
    {
        let store = open_with(&dir, Some(KEY)).await.expect("clave válida");
        store
            .learn_fact("prueba", "dice", "hola")
            .await
            .expect("escribir");
    }
    let store = open_with(&dir, Some(&format!("  {KEY}\n")))
        .await
        .expect("la misma clave con espacios debe abrir la misma base");
    assert!(store.is_encrypted());
    let facts = store.warm().by_subject("prueba").await.unwrap();
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].object, "hola");
}

/// Una clave que no es hex sigue siendo un error: eso sí es una equivocación real y
/// abrir la base sin cifrar sería mucho peor que no abrirla.
#[tokio::test]
async fn una_clave_mal_formada_sigue_siendo_un_error() {
    let dir = TempDir::new().unwrap();
    let err = match open_with(&dir, Some("esto-no-es-hex")).await {
        Err(e) => e,
        Ok(_) => panic!("una clave que no es hex tiene que fallar"),
    };
    assert!(
        err.to_string().contains("64 hex"),
        "el error debe explicar qué se esperaba: {err}"
    );
}
