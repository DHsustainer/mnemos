use crate::error::Result;
use crate::indexer::{Indexer, IndexerEvent};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::mpsc;
use walkdir::WalkDir;

/// Vigila las raíces **directorio a directorio**, podando los ignorados.
///
/// Antes se usaba `RecursiveMode::Recursive`, que en Linux (inotify) registra un watch en
/// **cada** subdirectorio y no sabe nada de la lista de ignorados. Sobre una carpeta de
/// proyectos real eso eran 257 544 directorios —la mitad del límite de inotify de la
/// máquina—, casi todos dentro de `node_modules`, compitiendo con los watchers de los
/// editores. Recorriendo a mano y podando quedan unos 37 000: el mismo conocimiento, un
/// séptimo del coste.
///
/// La contrapartida es que un directorio nuevo no queda vigilado solo: se añade al ver su
/// evento de creación, y se indexa lo que traiga dentro (un `git clone` crea el árbol de
/// golpe y sus ficheros no generan eventos propios).
pub async fn watch(
    indexer: Arc<Indexer>,
    roots: Vec<PathBuf>,
) -> Result<mpsc::Receiver<IndexerEvent>> {
    let (event_tx, event_rx) = mpsc::channel::<IndexerEvent>(256);
    let (raw_tx, mut raw_rx) = mpsc::channel::<Event>(256);

    let mut watcher: RecommendedWatcher =
        notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(ev) = res {
                let _ = raw_tx.blocking_send(ev);
            }
        })?;
    watcher.configure(Config::default())?;

    let mut watched = 0usize;
    for r in &roots {
        if r.exists() {
            watched += watch_tree(&mut watcher, &indexer, r);
        }
    }
    tracing::info!(directorios = watched, "second-brain: vigilando");

    tokio::spawn(async move {
        // El watcher vive en esta tarea: se usa para añadir los directorios nuevos.
        let mut watcher = watcher;
        while let Some(ev) = raw_rx.recv().await {
            for path in ev.paths {
                if !indexer.in_scope(&path) {
                    continue;
                }
                if matches!(ev.kind, EventKind::Create(_)) && path.is_dir() {
                    if !indexer.skips_dir(&path) {
                        watch_tree(&mut watcher, &indexer, &path);
                        index_tree(&indexer, &path, &event_tx).await;
                    }
                    continue;
                }
                if !indexer.allows(&path) {
                    continue;
                }
                match ev.kind {
                    EventKind::Create(_) | EventKind::Modify(_) => {
                        let nuevo = matches!(ev.kind, EventKind::Create(_));
                        if indexer.index_file(&path).await.unwrap_or(false) {
                            let ev = if nuevo {
                                IndexerEvent::Added(path)
                            } else {
                                IndexerEvent::Updated(path)
                            };
                            let _ = event_tx.send(ev).await;
                        }
                    }
                    EventKind::Remove(_) => {
                        let _ = indexer.remove_file(&path).await;
                        let _ = event_tx.send(IndexerEvent::Removed(path)).await;
                    }
                    _ => {}
                }
            }
        }
    });

    Ok(event_rx)
}

/// Directorios de un árbol que hay que vigilar: todos menos los ignorados y lo que
/// cuelga de ellos. Separado para poder probarlo sin inotify.
pub fn dirs_to_watch(indexer: &Indexer, root: &Path) -> Vec<PathBuf> {
    // Un fichero suelto se vigila a través de su carpeta (sin bajar a ella): así se ven
    // también los guardados atómicos, que sustituyen el fichero por otro. `in_scope`
    // filtra lo demás de esa carpeta.
    if root.is_file() {
        return root
            .parent()
            .map(|p| vec![p.to_path_buf()])
            .unwrap_or_default();
    }
    WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !(e.file_type().is_dir() && indexer.skips_dir(e.path())))
        .flatten()
        .filter(|e| e.file_type().is_dir())
        .map(|e| e.into_path())
        .collect()
}

fn watch_tree(watcher: &mut RecommendedWatcher, indexer: &Indexer, root: &Path) -> usize {
    let mut n = 0;
    for dir in dirs_to_watch(indexer, root) {
        match watcher.watch(&dir, RecursiveMode::NonRecursive) {
            Ok(()) => n += 1,
            Err(e) => tracing::debug!("second-brain: no se pudo vigilar {}: {e}", dir.display()),
        }
    }
    n
}

async fn index_tree(indexer: &Indexer, root: &Path, tx: &mpsc::Sender<IndexerEvent>) {
    for dir in dirs_to_watch(indexer, root) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file() && indexer.allows(&p) && indexer.index_file(&p).await.unwrap_or(false) {
                let _ = tx.send(IndexerEvent::Added(p)).await;
            }
        }
    }
}
