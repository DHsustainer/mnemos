//! Tests del indexador del segundo cerebro.
//!
//! Este crate llevaba **cero tests** desde que existe, y no es código inocente: lee
//! ficheros del disco del usuario, los mete en la memoria Warm y decide por su cuenta
//! qué ignora. Lo que se comprueba aquí es justo eso — a qué dice que sí, a qué dice que
//! no, y que no reescribe lo que no ha cambiado.
//!
//! Cada test abre su propia `Mnemos` sobre un `TempDir`. Sin `data_dir` explícito se
//! escribiría en la base de datos real del usuario.

use mnemos::{Mnemos, MnemosConfig};
use second_brain::{Indexer, IndexerConfig};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

async fn store_at(dir: &Path) -> Mnemos {
    Mnemos::open(MnemosConfig {
        data_dir: dir.to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    })
    .await
    .expect("abrir mnemos")
}

/// Un indexador con su almacén aislado y una carpeta vigilada vacía.
async fn fixture() -> (TempDir, TempDir, Indexer) {
    let data = TempDir::new().unwrap();
    let roots = TempDir::new().unwrap();
    let store = store_at(data.path()).await;
    let indexer = Indexer::new(
        IndexerConfig {
            roots: vec![roots.path().to_path_buf()],
            ..Default::default()
        },
        store,
    );
    (data, roots, indexer)
}

fn write(root: &TempDir, rel: &str, body: &str) -> PathBuf {
    let p = root.path().join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&p, body).unwrap();
    p
}

/// La lista blanca de extensiones, incluida la caja. `NOTAS.MD` es un fichero de texto
/// tanto como `notas.md`; en macOS y Windows el sistema de ficheros ni siquiera los
/// distingue.
#[tokio::test]
async fn allows_solo_las_extensiones_de_la_lista() {
    let (_data, _roots, ix) = fixture().await;

    assert!(ix.allows(Path::new("/tmp/notas.md")));
    assert!(ix.allows(Path::new("/tmp/main.rs")));
    assert!(
        ix.allows(Path::new("/tmp/NOTAS.MD")),
        "la caja no debe importar"
    );
    assert!(
        ix.allows(Path::new("/tmp/Leeme.Txt")),
        "la caja no debe importar"
    );

    assert!(!ix.allows(Path::new("/tmp/foto.png")));
    assert!(
        !ix.allows(Path::new("/tmp/binario")),
        "sin extensión, fuera"
    );
    assert!(
        !ix.allows(Path::new("/tmp/una/carpeta")),
        "sin extensión, fuera"
    );
}

/// El escaneo inicial recorre recursivamente, respeta la lista blanca y devuelve
/// cuántos ficheros indexó de verdad.
#[tokio::test]
async fn el_escaneo_inicial_indexa_lo_permitido_y_solo_eso() {
    let (_data, roots, ix) = fixture().await;
    write(&roots, "notas.md", "hola");
    write(&roots, "sub/otras.md", "adiós");
    write(&roots, "sub/codigo.rs", "fn main() {}");
    write(&roots, "foto.png", "no soy texto");
    write(&roots, "sin_extension", "tampoco");

    assert_eq!(ix.initial_scan().await.unwrap(), 3);

    let subject = format!("file://{}", roots.path().join("notas.md").display());
    let facts = ix.store().warm().by_subject(&subject).await.unwrap();
    assert_eq!(facts.len(), 1, "un hecho por fichero");
    assert_eq!(facts[0].predicate, "content");
    assert_eq!(facts[0].object, "hola");

    let png = format!("file://{}", roots.path().join("foto.png").display());
    assert!(ix.store().warm().by_subject(&png).await.unwrap().is_empty());
}

/// Una raíz que no existe no es un error: se ignora y se sigue con las demás.
#[tokio::test]
async fn una_raiz_inexistente_no_rompe_el_escaneo() {
    let data = TempDir::new().unwrap();
    let roots = TempDir::new().unwrap();
    write(&roots, "notas.md", "hola");
    let ix = Indexer::new(
        IndexerConfig {
            roots: vec![
                PathBuf::from("/no/existe/en/ninguna/maquina"),
                roots.path().to_path_buf(),
            ],
            ..Default::default()
        },
        store_at(data.path()).await,
    );
    assert_eq!(ix.initial_scan().await.unwrap(), 1);
}

/// Reindexar lo mismo no toca la base de datos. Es lo que hace que el watcher pueda
/// disparar varias veces por un solo guardado sin que pase nada.
#[tokio::test]
async fn no_reindexa_lo_que_no_ha_cambiado() {
    let (_data, roots, ix) = fixture().await;
    let f = write(&roots, "notas.md", "versión 1");

    assert!(ix.index_file(&f).await.unwrap(), "primera vez: sí");
    assert!(!ix.index_file(&f).await.unwrap(), "sin cambios: no");
    assert!(!ix.index_file(&f).await.unwrap(), "sigue sin cambios: no");

    std::fs::write(&f, "versión 2").unwrap();
    assert!(ix.index_file(&f).await.unwrap(), "cambió: sí");

    let subject = format!("file://{}", f.display());
    let facts = ix.store().warm().by_subject(&subject).await.unwrap();
    assert_eq!(facts.len(), 1, "se actualiza el hecho, no se acumulan");
    assert_eq!(facts[0].object, "versión 2");
}

/// `remove_file` olvida el hash: si el fichero vuelve, se indexa otra vez aunque su
/// contenido sea idéntico al que tenía.
#[tokio::test]
async fn olvidar_un_fichero_permite_reindexarlo() {
    let (_data, roots, ix) = fixture().await;
    let f = write(&roots, "notas.md", "hola");

    assert!(ix.index_file(&f).await.unwrap());
    assert!(!ix.index_file(&f).await.unwrap());

    ix.remove_file(&f).await.unwrap();
    assert!(
        ix.index_file(&f).await.unwrap(),
        "tras olvidarlo, el mismo contenido vuelve a indexarse"
    );
}

/// El contenido se corta en `max_content_chars`, y se cuentan **caracteres**, no bytes:
/// con acentos o CJK, cortar por bytes partiría el UTF-8 por la mitad.
#[tokio::test]
async fn el_contenido_se_trunca_por_caracteres() {
    let data = TempDir::new().unwrap();
    let roots = TempDir::new().unwrap();
    let ix = Indexer::new(
        IndexerConfig {
            roots: vec![roots.path().to_path_buf()],
            max_content_chars: 10,
            ..Default::default()
        },
        store_at(data.path()).await,
    );
    let f = write(&roots, "notas.md", "áéíóúñçüö-esto ya sobra");
    assert!(ix.index_file(&f).await.unwrap());

    let subject = format!("file://{}", f.display());
    let facts = ix.store().warm().by_subject(&subject).await.unwrap();
    assert_eq!(facts[0].object.chars().count(), 10);
    assert_eq!(facts[0].object, "áéíóúñçüö-");
}

/// El límite de tamaño lo respetan los dos caminos, no solo el escaneo inicial. El
/// watcher llama a `index_file` directamente, y antes ahí no lo miraba nadie: un fichero
/// enorme creado en una carpeta vigilada se leía entero a memoria.
#[tokio::test]
async fn un_fichero_demasiado_grande_se_ignora_venga_de_donde_venga() {
    let data = TempDir::new().unwrap();
    let roots = TempDir::new().unwrap();
    let ix = Indexer::new(
        IndexerConfig {
            roots: vec![roots.path().to_path_buf()],
            max_file_bytes: 16,
            ..Default::default()
        },
        store_at(data.path()).await,
    );
    let pequeno = write(&roots, "corto.md", "cabe");
    let enorme = write(&roots, "largo.md", &"x".repeat(1_000));

    // Camino del watcher.
    assert!(ix.index_file(&pequeno).await.unwrap());
    assert!(!ix.index_file(&enorme).await.unwrap(), "demasiado grande");

    // Camino del escaneo inicial: solo el pequeño, y ya estaba indexado.
    assert_eq!(ix.initial_scan().await.unwrap(), 0);

    let subject = format!("file://{}", enorme.display());
    assert!(
        ix.store()
            .warm()
            .by_subject(&subject)
            .await
            .unwrap()
            .is_empty(),
        "el fichero grande no debe dejar rastro en la memoria"
    );
}
