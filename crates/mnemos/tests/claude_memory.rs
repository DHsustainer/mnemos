//! Sincronización de la memoria de ficheros de Claude con las memorias core.

use mnemos::claude_memory::{sync, AGENT};
use mnemos::{Mnemos, MnemosConfig};
use std::path::Path;
use tempfile::TempDir;

async fn fresh() -> (TempDir, Mnemos) {
    let dir = TempDir::new().unwrap();
    let cfg = MnemosConfig {
        data_dir: dir.path().join("db"),
        ..Default::default()
    };
    (dir, Mnemos::open(cfg).await.unwrap())
}

fn write(root: &Path, project: &str, file: &str, name: &str, body: &str) {
    let d = root.join(project).join("memory");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join(file),
        format!("---\nname: {name}\ndescription: nota {name}\nmetadata:\n  type: project\n---\n{body}\n"),
    )
    .unwrap();
}

async fn synced(store: &Mnemos) -> Vec<String> {
    let mut v: Vec<String> = store
        .cold()
        .list_core(None)
        .await
        .unwrap()
        .into_iter()
        .filter(|c| c.source_agent == AGENT)
        .map(|c| c.content)
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn sin_apply_no_escribe_y_con_apply_guarda_los_trozos() {
    let (tmp, store) = fresh().await;
    let root = tmp.path().join("projects");
    write(
        &root,
        "p1",
        "a.md",
        "despliegue",
        "Se despliega con Dokploy.",
    );
    std::fs::write(root.join("p1/memory/MEMORY.md"), "- índice").unwrap();

    let dry = sync(&store, &root, false).await.unwrap();
    assert_eq!((dry.notes, dry.added), (1, 1));
    assert!(synced(&store).await.is_empty());

    let r = sync(&store, &root, true).await.unwrap();
    assert_eq!(r.added, 1);
    let rows = synced(&store).await;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].starts_with("[claude-memory/project] despliegue: nota despliegue"));

    // Idempotente.
    let again = sync(&store, &root, true).await.unwrap();
    assert_eq!((again.added, again.removed, again.unchanged), (0, 0, 1));
}

#[tokio::test]
async fn sigue_los_cambios_y_los_borrados() {
    let (tmp, store) = fresh().await;
    let root = tmp.path().join("projects");
    write(&root, "p1", "a.md", "a", "Primera versión.");
    write(&root, "p2", "b.md", "b", "Se queda.");
    sync(&store, &root, true).await.unwrap();

    write(&root, "p1", "a.md", "a", "Segunda versión.");
    let r = sync(&store, &root, true).await.unwrap();
    assert_eq!((r.added, r.removed), (1, 1));
    let rows = synced(&store).await;
    assert!(rows.iter().any(|c| c.contains("Segunda versión")));
    assert!(!rows.iter().any(|c| c.contains("Primera versión")));

    std::fs::remove_file(root.join("p1/memory/a.md")).unwrap();
    let r = sync(&store, &root, true).await.unwrap();
    assert_eq!(r.removed, 1);
    let rows = synced(&store).await;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].contains("Se queda"));
}

#[tokio::test]
async fn una_carpeta_vacia_o_que_falta_no_borra_nada() {
    let (tmp, store) = fresh().await;
    let root = tmp.path().join("projects");
    write(&root, "p1", "a.md", "a", "Algo.");
    sync(&store, &root, true).await.unwrap();

    let r = sync(&store, &tmp.path().join("no-existe"), true)
        .await
        .unwrap();
    assert_eq!((r.notes, r.removed), (0, 0));
    assert_eq!(synced(&store).await.len(), 1);
}

#[tokio::test]
async fn sustituye_la_importacion_antigua_de_la_misma_nota() {
    let (tmp, store) = fresh().await;
    let root = tmp.path().join("projects");
    write(
        &root,
        "p1",
        "a.md",
        "ciudadela",
        "Se sirve desde Cloud Run.",
    );
    store
        .put_core(
            "project",
            "[claude-memory/project] ciudadela (proyecto: global)\nTexto viejo entero",
            0.5,
        )
        .await
        .unwrap();
    store
        .put_core(
            "project",
            "[claude-memory/project] sin-fichero (proyecto: global)\nSe conserva",
            0.5,
        )
        .await
        .unwrap();

    let r = sync(&store, &root, true).await.unwrap();
    assert_eq!(r.legacy_removed, 1);
    let all: Vec<String> = store
        .cold()
        .list_core(None)
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.content)
        .collect();
    assert!(!all.iter().any(|c| c.contains("Texto viejo")));
    assert!(all.iter().any(|c| c.contains("sin-fichero")));
    assert!(all.iter().any(|c| c.contains("Cloud Run")));
}
