//! Copia de seguridad y restauración de la base.
//!
//! Antes eran un `std::fs::copy` en cada sentido, y los dos podían estropear la memoria:
//!
//! - **La copia** se llevaba solo `mnemos.db`. La base está en modo WAL: lo escrito y aún
//!   no volcado vive en `mnemos.db-wal`, así que la copia salía sin lo último, y si el
//!   daemon escribía a la vez, salía a medias.
//! - **La restauración** sobrescribía `mnemos.db` y dejaba el `-wal` de la base anterior
//!   al lado. SQLite, al abrir, reaplicaba encima páginas de un WAL que no era suyo.
//!
//! `VACUUM INTO` produce una imagen coherente de un instante aunque haya escritores, WAL
//! incluido. Y nada se da por bueno sin `PRAGMA integrity_check`.

use crate::error::{Error, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::{ConnectOptions, Connection};
use std::path::{Path, PathBuf};

async fn open_read_only(db: &Path) -> Result<SqliteConnection> {
    Ok(SqliteConnectOptions::new()
        .filename(db)
        .read_only(true)
        .busy_timeout(std::time::Duration::from_secs(30))
        .connect()
        .await?)
}

/// Comprueba que `db` es una base de Mnemos íntegra. No la modifica.
pub async fn verify(db: &Path) -> Result<()> {
    let mut conn = open_read_only(db).await.map_err(|e| {
        Error::Other(format!(
            "{} no se puede abrir como SQLite: {e}",
            db.display()
        ))
    })?;
    let (check,): (String,) = sqlx::query_as("PRAGMA integrity_check")
        .fetch_one(&mut conn)
        .await
        .map_err(|e| Error::Other(format!("{} no es una base SQLite: {e}", db.display())))?;
    if check != "ok" {
        return Err(Error::Other(format!(
            "{} está dañada (integrity_check: {check})",
            db.display()
        )));
    }
    let (tables,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('facts', 'episodes')",
    )
    .fetch_one(&mut conn)
    .await?;
    conn.close().await?;
    if tables != 2 {
        return Err(Error::Other(format!(
            "{} es SQLite pero no una base de Mnemos",
            db.display()
        )));
    }
    Ok(())
}

/// Copia `db` a `dst` como una imagen coherente y la verifica. `dst` no debe existir: una
/// copia nunca pisa a otra.
pub async fn backup(db: &Path, dst: &Path) -> Result<()> {
    if dst.exists() {
        return Err(Error::Other(format!("{} ya existe", dst.display())));
    }
    let mut conn = open_read_only(db).await?;
    sqlx::query("VACUUM INTO ?1")
        .bind(dst.to_string_lossy().as_ref())
        .execute(&mut conn)
        .await?;
    conn.close().await?;
    restrict(dst);
    if let Err(e) = verify(dst).await {
        let _ = std::fs::remove_file(dst);
        return Err(e);
    }
    Ok(())
}

/// Sustituye `db` por la copia `from`. La base que había no se borra: se aparta, con su
/// `-wal` y su `-shm`, a `<db>.antes-de-restaurar-<marca>`, y se devuelve esa ruta.
///
/// Quien llama debe asegurarse de que ningún proceso tiene `db` abierta.
pub async fn restore(from: &Path, db: &Path, stamp: &str) -> Result<Option<PathBuf>> {
    verify(from).await?;

    // Primero la copia nueva, al lado y con otro nombre: si falla, no se ha tocado nada.
    let incoming = sibling(db, &format!("restaurando-{stamp}"));
    std::fs::copy(from, &incoming)?;
    restrict(&incoming);
    if let Err(e) = verify(&incoming).await {
        let _ = std::fs::remove_file(&incoming);
        return Err(e);
    }

    let aside = if db.exists() {
        let aside = sibling(db, &format!("antes-de-restaurar-{stamp}"));
        std::fs::rename(db, &aside)?;
        for ext in ["-wal", "-shm"] {
            let side = with_suffix(db, ext);
            if side.exists() {
                std::fs::rename(&side, with_suffix(&aside, ext))?;
            }
        }
        Some(aside)
    } else {
        None
    };
    std::fs::rename(&incoming, db)?;
    Ok(aside)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn sibling(path: &Path, tag: &str) -> PathBuf {
    with_suffix(path, &format!(".{tag}"))
}

/// Solo el dueño lee una copia de la memoria.
fn restrict(path: &Path) {
    crate::fsperm::private_file(path);
}
