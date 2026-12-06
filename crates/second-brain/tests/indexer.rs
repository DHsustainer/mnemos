//! Tests del indexador del segundo cerebro.
//!
//! Este crate llevaba **cero tests** desde que existe, y no es código inocente: lee
//! ficheros del disco del usuario, los mete en la memoria Warm y decide por su cuenta
//! qué ignora. Lo que se comprueba aquí es justo eso — a qué dice que sí, a qué dice que
//! no, y que no reescribe lo que no ha cambiado.
//!
//! Cada test abre su propia `Mnemos` sobre un `TempDir`. Sin `data_dir` explícito se
//! escribiría en la base de datos real del usuario.

use mnemos::embeddings::HashEmbedder;
use mnemos::{Mnemos, MnemosConfig};
use second_brain::{Indexer, IndexerConfig};
use std::path::{Path, PathBuf};
use std::sync::Arc;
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

/// `remove_file` olvida el hash, pero el hecho se queda como lápida: si el fichero vuelve
/// con el mismo contenido no hay nada que reescribir. Con otro contenido, sí.
#[tokio::test]
async fn olvidar_un_fichero_no_reescribe_lo_identico() {
    let (_data, roots, ix) = fixture().await;
    let f = write(&roots, "notas.md", "hola");

    assert!(ix.index_file(&f).await.unwrap());
    assert!(!ix.index_file(&f).await.unwrap());

    ix.remove_file(&f).await.unwrap();
    assert!(
        !ix.index_file(&f).await.unwrap(),
        "vuelve idéntico: el hecho guardado ya es ese"
    );

    std::fs::write(&f, "adiós").unwrap();
    assert!(
        ix.index_file(&f).await.unwrap(),
        "vuelve distinto: se escribe"
    );
}

/// Un indexador nuevo —lo que hay tras reiniciar el daemon— no vuelve a escribir ni a
/// embeber lo que ya está en la base. Antes los hashes vivían solo en RAM y cada
/// arranque reindexaba todos los ficheros vigilados.
#[tokio::test]
async fn tras_reiniciar_no_reindexa_lo_que_no_cambio() {
    let data = TempDir::new().unwrap();
    let roots = TempDir::new().unwrap();
    write(&roots, "notas.md", "contenido estable");
    let g = write(&roots, "otra.md", "antes");

    let new_indexer = || async {
        let store = Mnemos::open_with_embedder(
            MnemosConfig {
                data_dir: data.path().to_path_buf(),
                embedding_dim: 64,
                ..Default::default()
            },
            Some(Arc::new(HashEmbedder::new(64))),
        )
        .await
        .expect("abrir mnemos");
        Indexer::new(
            IndexerConfig {
                roots: vec![roots.path().to_path_buf()],
                ..Default::default()
            },
            store,
        )
    };

    let ix = new_indexer().await;
    assert_eq!(ix.initial_scan().await.unwrap(), 2);
    drop(ix);

    std::fs::write(&g, "después").unwrap();
    let ix = new_indexer().await;
    assert_eq!(
        ix.initial_scan().await.unwrap(),
        1,
        "solo el fichero que cambió mientras estaba parado"
    );

    // Y reescribirlo no deja vectores huérfanos: uno por fichero, no uno por versión.
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM vec_items WHERE collection = 'facts'")
        .fetch_one(ix.store().warm().pool_for_tests())
        .await
        .unwrap();
    assert_eq!(n, 2);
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

/// Lo que hacía imposible encender el segundo cerebro sobre una carpeta de proyectos:
/// `node_modules`, `.git` o `target` entraban en la memoria fichero a fichero.
#[tokio::test]
async fn las_carpetas_de_dependencias_y_build_no_se_indexan() {
    let (_data, roots, ix) = fixture().await;
    write(&roots, "proyecto/README.md", "lo que importa");
    write(
        &roots,
        "proyecto/node_modules/lib/README.md",
        "ruido de dependencia",
    );
    write(&roots, "proyecto/.git/description.md", "ruido de git");
    write(&roots, "proyecto/target/doc/index.md", "ruido de build");
    write(&roots, "proyecto/sub/.venv/x.md", "ruido de python");

    assert_eq!(
        ix.initial_scan().await.unwrap(),
        1,
        "solo el README del proyecto"
    );
    assert!(ix.allows(&roots.path().join("proyecto/README.md")));
    assert!(
        !ix.allows(&roots.path().join("proyecto/node_modules/x/y.md")),
        "el watcher tiene que ignorarlo igual que el recorrido inicial"
    );
}

/// Las extensiones se pueden restringir: sobre una carpeta de código, solo la
/// documentación.
#[tokio::test]
async fn las_extensiones_se_pueden_restringir() {
    let data = TempDir::new().unwrap();
    let roots = TempDir::new().unwrap();
    let ix = Indexer::new(
        IndexerConfig {
            roots: vec![roots.path().to_path_buf()],
            allowed_extensions: vec!["md".into()],
            ..Default::default()
        },
        store_at(data.path()).await,
    );
    write(&roots, "a/README.md", "doc");
    write(&roots, "a/main.rs", "fn main() {}");
    write(&roots, "a/app.ts", "export {}");
    assert_eq!(ix.initial_scan().await.unwrap(), 1);
}

/// El watcher no puede registrar un watch de inotify dentro de `node_modules` ni de
/// ninguna carpeta ignorada: sobre una carpeta de proyectos real, eso eran 220 000
/// watches de más.
#[tokio::test]
async fn el_watcher_no_vigila_las_carpetas_ignoradas() {
    let (_data, roots, ix) = fixture().await;
    write(&roots, "p/src/a.md", "x");
    write(&roots, "p/node_modules/dep/lib/b.md", "x");
    write(&roots, "p/.git/objects/c.md", "x");
    let dirs = second_brain::dirs_to_watch(&ix, roots.path());
    let rel: Vec<String> = dirs
        .iter()
        .map(|d| d.strip_prefix(roots.path()).unwrap().display().to_string())
        .collect();
    assert!(rel.iter().any(|d| d == "p/src"), "{rel:?}");
    assert!(
        !rel.iter()
            .any(|d| d.contains("node_modules") || d.contains(".git")),
        "no puede vigilarse nada ignorado: {rel:?}"
    );
}

/// Una entrada con `/` es una ruta: deja fuera ese fichero (o esa carpeta) y nada más.
/// Es cómo se excluye un documento de credenciales sin perder todos los que se llaman
/// igual en otros proyectos.
#[tokio::test]
async fn una_ruta_en_la_lista_de_ignorados_excluye_solo_esa() {
    let data = TempDir::new().unwrap();
    let roots = TempDir::new().unwrap();
    let secreto = write(&roots, "a/ACCESOS.md", "usuario y contraseña");
    let otro = write(&roots, "b/ACCESOS.md", "nada sensible");
    let carpeta = write(&roots, "c/privado/notas.md", "tampoco");
    let mut cfg = IndexerConfig {
        roots: vec![roots.path().to_path_buf()],
        ..Default::default()
    };
    cfg.ignored_dirs.push(secreto.display().to_string());
    cfg.ignored_dirs
        .push(roots.path().join("c/privado").display().to_string());
    let ix = Indexer::new(cfg, store_at(data.path()).await);

    assert!(!ix.allows(&secreto));
    assert!(ix.allows(&otro), "mismo nombre en otra ruta: se indexa");
    assert!(!ix.allows(&carpeta));
    assert_eq!(ix.initial_scan().await.unwrap(), 1);
}

/// Un fichero suelto puede ser raíz (`~/.claude/CLAUDE.md`): se indexa él, y nada más de
/// su carpeta, aunque para vigilarlo haya que vigilar la carpeta.
#[tokio::test]
async fn un_fichero_suelto_puede_ser_raiz() {
    let data = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let rules = write(&home, "CLAUDE.md", "Los commits van en inglés.");
    let other = write(&home, "otra-nota.md", "esto no se pidió");
    let indexer = Indexer::new(
        IndexerConfig {
            roots: vec![rules.clone()],
            ..Default::default()
        },
        store_at(data.path()).await,
    );
    assert_eq!(indexer.initial_scan().await.unwrap(), 1);
    assert!(indexer.in_scope(&rules));
    assert!(
        !indexer.in_scope(&other),
        "el resto de la carpeta no entra de rebote"
    );
    assert_eq!(
        second_brain::watcher::dirs_to_watch(&indexer, &rules),
        vec![home.path().to_path_buf()]
    );
}

/// Las copias de un worktree no se indexan, y las que ya estaban salen del índice.
#[tokio::test]
async fn los_worktrees_no_se_indexan() {
    let (_data, roots, indexer) = fixture().await;
    write(&roots, "repo/README.md", "el original");
    std::fs::create_dir_all(roots.path().join("repo/.git/worktrees/login")).unwrap();
    write(
        &roots,
        "repo-wt-login/.git",
        &format!(
            "gitdir: {}\n",
            roots.path().join("repo/.git/worktrees/login").display()
        ),
    );
    let copy = write(&roots, "repo-wt-login/README.md", "la copia");
    // Como si se hubiera indexado con una versión anterior.
    indexer
        .store()
        .upsert_fact(mnemos::Fact::new(
            format!("file://{}", copy.display()),
            "content",
            "la copia",
        ))
        .await
        .unwrap();

    assert_eq!(indexer.initial_scan().await.unwrap(), 1, "solo el original");
    let docs: Vec<String> = indexer
        .store()
        .warm()
        .all()
        .await
        .unwrap()
        .into_iter()
        .map(|f| f.subject)
        .filter(|s| s.starts_with("file://"))
        .collect();
    assert_eq!(docs.len(), 1, "{docs:?}");
    assert!(docs[0].ends_with("repo/README.md"));
    assert!(indexer.skips_dir(&roots.path().join("repo-wt-login")));
}

/// Un worktree borrado del disco deja sus copias en el índice: salen. Un documento propio
/// borrado se queda: sigue siendo memoria.
#[tokio::test]
async fn las_copias_de_un_worktree_borrado_salen_del_indice() {
    let (_data, roots, indexer) = fixture().await;
    for path in [
        roots.path().join("repo/.wt-vieja/README.md"),
        roots.path().join("repo/notas-borradas.md"),
    ] {
        indexer
            .store()
            .upsert_fact(mnemos::Fact::new(
                format!("file://{}", path.display()),
                "content",
                "algo",
            ))
            .await
            .unwrap();
    }
    indexer.initial_scan().await.unwrap();
    let docs: Vec<String> = indexer
        .store()
        .warm()
        .all()
        .await
        .unwrap()
        .into_iter()
        .map(|f| f.subject)
        .collect();
    assert_eq!(docs.len(), 1, "{docs:?}");
    assert!(docs[0].ends_with("notas-borradas.md"));
}

/// Un fichero borrado deja de servirse. Antes su contenido se quedaba en la memoria
/// para siempre, y borrar un fichero con algo que no debía estar ahí no servía de nada.
#[tokio::test]
async fn un_fichero_borrado_sale_de_la_memoria() {
    let (_data, roots, ix) = fixture().await;
    let f = write(&roots, "notas.md", "algo que no debía estar aquí");
    assert!(ix.index_file(&f).await.unwrap());
    let subject = format!("file://{}", f.display());
    assert_eq!(
        ix.store().warm().by_subject(&subject).await.unwrap().len(),
        1
    );

    std::fs::remove_file(&f).unwrap();
    ix.remove_file(&f).await.unwrap();

    assert!(ix
        .store()
        .warm()
        .by_subject(&subject)
        .await
        .unwrap()
        .is_empty());
}

/// Un enlace que apunta fuera de las carpetas indexadas no se lee: un repo clonado con
/// `notas.md -> ~/.ssh/id_ed25519` metía la clave en la memoria.
#[cfg(unix)]
#[tokio::test]
async fn un_enlace_que_sale_de_las_raices_no_se_indexa() {
    let (_data, roots, ix) = fixture().await;
    let outside = TempDir::new().unwrap();
    let secret = outside.path().join("id_ed25519.md");
    std::fs::write(&secret, "contenido privado de fuera").unwrap();
    let link = roots.path().join("notas.md");
    std::os::unix::fs::symlink(&secret, &link).unwrap();

    assert!(!ix.index_file(&link).await.unwrap());
    let subject = format!("file://{}", link.display());
    assert!(ix
        .store()
        .warm()
        .by_subject(&subject)
        .await
        .unwrap()
        .is_empty());

    // Un enlace a otro fichero de dentro sí vale.
    let real = write(&roots, "real.md", "contenido de dentro");
    let inner = roots.path().join("alias.md");
    std::os::unix::fs::symlink(&real, &inner).unwrap();
    assert!(ix.index_file(&inner).await.unwrap());
}
