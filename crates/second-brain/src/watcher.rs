use crate::error::Result;
use crate::indexer::{Indexer, IndexerEvent};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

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
    let watcher_cfg = Config::default();
    watcher.configure(watcher_cfg)?;

    for r in &roots {
        if r.exists() {
            watcher.watch(r, RecursiveMode::Recursive)?;
        }
    }

    tokio::spawn(async move {
        // Keep watcher alive for the lifetime of this task.
        let _watcher = watcher;
        while let Some(ev) = raw_rx.recv().await {
            for path in ev.paths {
                if !indexer.allows(&path) {
                    continue;
                }
                match ev.kind {
                    EventKind::Create(_) => {
                        let ok = indexer.index_file(&path).await.is_ok();
                        if ok {
                            let _ = event_tx.send(IndexerEvent::Added(path)).await;
                        }
                    }
                    EventKind::Modify(_) => {
                        let ok = indexer.index_file(&path).await.is_ok();
                        if ok {
                            let _ = event_tx.send(IndexerEvent::Updated(path)).await;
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
