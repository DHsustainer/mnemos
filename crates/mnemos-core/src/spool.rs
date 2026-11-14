//! Cola de mensajes que no se pudieron grabar en el momento.
//!
//! El hook de un agente graba cada mensaje abriendo la base. Si en ese instante estaba
//! ocupada más de lo que el hook puede esperar (un reindexado, una consolidación larga),
//! o no abría (clave ausente, migración a medias), el error iba a stderr, el hook salía
//! con 0 para no molestar al agente, y **el mensaje se perdía**. En un motor de memoria,
//! perder lo que se dijo es el fallo que no puede pasar.
//!
//! Ahora ese mensaje se escribe en un fichero bajo `<data_dir>/spool/` y el daemon —o
//! el siguiente hook que sí consiga abrir— lo graba después. El fichero lleva el texto
//! ya redactado (sin secretos) y solo lo lee su dueño; no va cifrado, porque uno de los
//! motivos para acabar aquí es justamente no tener la clave. Vive lo que tarda el
//! siguiente ciclo.

use chrono::{DateTime, Utc};
use mnemos::{Episode, Mnemos, Role};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Un mensaje pendiente de grabar.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Pending {
    pub session: String,
    pub label: Option<String>,
    pub role: String,
    pub content: String,
    pub at: DateTime<Utc>,
}

/// Graba un mensaje en la memoria. Devuelve `false` si ya estaba (el mismo mensaje dos
/// veces seguidas no es información nueva: Stop se dispara también al reanudar o
/// compactar una sesión, y un reintento puede repetir lo que sí llegó a escribirse).
pub async fn record(store: &Mnemos, p: &Pending) -> mnemos::Result<bool> {
    store
        .sessions()
        .upsert(&p.session, p.label.as_deref())
        .await?;
    let role = Role::parse_role(&p.role).unwrap_or(Role::User);
    let recent = store.hot().recent(&p.session, 5).await?;
    if recent
        .iter()
        .any(|e| e.role == role && e.content == p.content)
    {
        return Ok(false);
    }
    let mut ep = Episode::new(&p.session, role, &p.content);
    ep.created_at = p.at;
    store.hot().append(ep).await?;
    Ok(true)
}

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("spool")
}

/// Deja `p` en la cola. Devuelve la ruta del fichero.
pub fn write(data_dir: &Path, p: &Pending) -> std::io::Result<PathBuf> {
    let dir = dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    restrict(&dir, 0o700);
    let mut safe = p.clone();
    safe.content = mnemos::redact::redact_owned(&safe.content);
    // El nombre ordena por momento; el pid y el contador evitan que dos escrituras choquen.
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let name = format!(
        "{:020}-{}-{}.json",
        p.at.timestamp_nanos_opt().unwrap_or(0).max(0),
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let path = dir.join(name);
    // Se escribe con otro nombre y se renombra: quien vacía la cola nunca ve medio fichero.
    let tmp = path.with_extension("tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec(&safe).map_err(std::io::Error::other)?,
    )?;
    restrict(&tmp, 0o600);
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// Graba todo lo que haya en la cola, en orden. Devuelve cuántos mensajes entraron.
///
/// Un fichero que no se entiende se aparta como `.bad` en vez de borrarse o de bloquear
/// a los demás. Si la base falla, se para ahí: lo que queda sigue en la cola.
pub async fn drain(store: &Mnemos, data_dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir(data_dir)) else {
        return 0;
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    let mut recorded = 0;
    for path in files {
        let parsed = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Pending>(&b).ok());
        let Some(pending) = parsed else {
            let _ = std::fs::rename(&path, path.with_extension("bad"));
            continue;
        };
        match record(store, &pending).await {
            Ok(new) => {
                recorded += usize::from(new);
                let _ = std::fs::remove_file(&path);
            }
            Err(e) => {
                tracing::warn!("cola de grabación: la base no acepta escrituras todavía: {e}");
                break;
            }
        }
    }
    if recorded > 0 {
        tracing::info!(recorded, "mensajes de la cola grabados en la memoria");
    }
    recorded
}

fn restrict(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

#[cfg(test)]
mod tests {
    use super::*;
    use mnemos::MnemosConfig;

    async fn store(dir: &Path) -> Mnemos {
        Mnemos::open(MnemosConfig {
            data_dir: dir.to_path_buf(),
            embedding_dim: 64,
            ..Default::default()
        })
        .await
        .unwrap()
    }

    fn pending(content: &str, secs_ago: i64) -> Pending {
        Pending {
            session: "claude:abc".into(),
            label: Some("/home/u/proyecto".into()),
            role: "user".into(),
            content: content.into(),
            at: Utc::now() - chrono::Duration::seconds(secs_ago),
        }
    }

    #[tokio::test]
    async fn a_spooled_message_reaches_memory_in_order_and_leaves_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &pending("segundo", 10)).unwrap();
        write(dir.path(), &pending("primero", 20)).unwrap();

        let store = store(dir.path()).await;
        assert_eq!(drain(&store, dir.path()).await, 2);

        let mut eps = store.hot().recent("claude:abc", 10).await.unwrap();
        eps.sort_by_key(|e| e.created_at);
        let texts: Vec<&str> = eps.iter().map(|e| e.content.as_str()).collect();
        assert_eq!(texts, ["primero", "segundo"]);
        assert_eq!(
            std::fs::read_dir(dir.path().join("spool")).unwrap().count(),
            0
        );
        // Vaciar otra vez no duplica nada.
        assert_eq!(drain(&store, dir.path()).await, 0);
    }

    #[tokio::test]
    async fn a_message_already_recorded_is_not_duplicated() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path()).await;
        let p = pending("hola", 5);
        assert!(record(&store, &p).await.unwrap());
        write(dir.path(), &p).unwrap();
        assert_eq!(drain(&store, dir.path()).await, 0);
        assert_eq!(store.hot().recent("claude:abc", 10).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_unreadable_file_is_set_aside_and_does_not_block_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &pending("bueno", 5)).unwrap();
        std::fs::write(dir.path().join("spool").join("0000-roto.json"), b"{no json").unwrap();

        let store = store(dir.path()).await;
        assert_eq!(drain(&store, dir.path()).await, 1);
        assert!(dir.path().join("spool").join("0000-roto.bad").exists());
    }

    #[test]
    fn secrets_are_redacted_before_touching_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            &pending(
                "la clave es sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789",
                1,
            ),
        )
        .unwrap();
        let on_disk = std::fs::read_to_string(path).unwrap();
        assert!(!on_disk.contains("abcdefghijklmnopqrstuvwxyz0123456789"));
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_can_read_the_queue() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), &pending("hola", 1)).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir.path().join("spool")), 0o700);
    }
}
