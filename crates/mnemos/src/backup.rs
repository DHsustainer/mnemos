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

/// Las copias automáticas se llaman `mnemos-auto-AAAA-MM-DD.db`. El prefijo las separa
/// de las hechas a mano (`mnemos backup`), que la retención nunca toca.
pub const AUTO_PREFIX: &str = "mnemos-auto-";

fn auto_path(dir: &Path, day: chrono::NaiveDate) -> PathBuf {
    dir.join(format!("{AUTO_PREFIX}{}.db", day.format("%Y-%m-%d")))
}

/// Copias automáticas que hay en `dir`, de la más reciente a la más antigua.
pub fn auto_backups(dir: &Path) -> Vec<(chrono::NaiveDate, PathBuf)> {
    let mut found: Vec<(chrono::NaiveDate, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let day = name.strip_prefix(AUTO_PREFIX)?.strip_suffix(".db")?;
            let day = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
            Some((day, e.path()))
        })
        .collect();
    found.sort_by_key(|b| std::cmp::Reverse(b.0));
    found
}

/// Qué días sobran. Se conservan los `keep_daily` más recientes y, de los anteriores,
/// el más reciente de cada semana anterior a esas hasta `keep_weekly` semanas. `days` va
/// de más reciente a más antiguo.
pub fn days_to_prune(
    days: &[chrono::NaiveDate],
    keep_daily: usize,
    keep_weekly: usize,
) -> Vec<chrono::NaiveDate> {
    use chrono::Datelike;
    let week_of = |day: &chrono::NaiveDate| {
        let iso = day.iso_week();
        (iso.year(), iso.week())
    };
    // Una semana que ya tiene una copia diaria no necesita además la semanal.
    let recent: Vec<(i32, u32)> = days.iter().take(keep_daily).map(week_of).collect();
    let mut weeks: Vec<(i32, u32)> = Vec::new();
    let mut prune = Vec::new();
    for day in days.iter().skip(keep_daily) {
        let week = week_of(day);
        if recent.contains(&week) || weeks.contains(&week) {
            prune.push(*day);
        } else if weeks.len() < keep_weekly {
            weeks.push(week);
        } else {
            prune.push(*day);
        }
    }
    prune
}

/// Lo que hizo una pasada de la copia automática.
#[derive(Debug, Default)]
pub struct Rotation {
    /// La copia de hoy, si se hizo en esta pasada (si ya existía, `None`).
    pub created: Option<PathBuf>,
    /// Copias antiguas borradas por la retención.
    pub removed: Vec<PathBuf>,
}

/// Hace la copia de `today` en `dir` si aún no existe y aplica la retención. Las copias
/// antiguas solo se borran cuando la de hoy existe y está verificada: si copiar falla,
/// no se pierde ninguna de las anteriores.
pub async fn rotate(
    db: &Path,
    dir: &Path,
    today: chrono::NaiveDate,
    keep_daily: usize,
    keep_weekly: usize,
) -> Result<Rotation> {
    let mut out = Rotation::default();
    std::fs::create_dir_all(dir)?;
    crate::fsperm::private_dir(dir);
    let dst = auto_path(dir, today);
    if !dst.exists() {
        backup(db, &dst).await?;
        out.created = Some(dst);
    }
    let all = auto_backups(dir);
    let days: Vec<chrono::NaiveDate> = all.iter().map(|(d, _)| *d).collect();
    // Al menos la de hoy se queda, se configure lo que se configure.
    let prune = days_to_prune(&days, keep_daily.max(1), keep_weekly);
    for (day, path) in all {
        if prune.contains(&day) && std::fs::remove_file(&path).is_ok() {
            out.removed.push(path);
        }
    }
    Ok(out)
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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    /// Treinta días seguidos con 7 diarias y 4 semanales: quedan las 7 últimas y la más
    /// reciente de cada una de las 4 semanas anteriores.
    #[test]
    fn retention_keeps_recent_days_and_one_per_older_week() {
        let end = d("2026-11-30"); // lunes
        let days: Vec<NaiveDate> = (0..30).map(|i| end - chrono::Duration::days(i)).collect();
        let prune = days_to_prune(&days, 7, 4);
        let kept: Vec<NaiveDate> = days
            .iter()
            .filter(|x| !prune.contains(x))
            .copied()
            .collect();
        assert_eq!(kept.len(), 11);
        assert_eq!(&kept[..7], &days[..7]);
        // El lunes 23 cae en una semana que ya tiene diarias: la primera semanal es el
        // domingo 22.
        assert_eq!(kept[7], d("2026-11-22"));
        assert_eq!(kept[8], d("2026-11-15"));
        assert_eq!(kept[9], d("2026-11-08"));
        assert_eq!(kept[10], d("2026-11-01"));
    }

    #[test]
    fn with_few_backups_nothing_is_pruned() {
        let days = vec![d("2026-11-18"), d("2026-11-10"), d("2026-10-01")];
        assert!(days_to_prune(&days, 7, 4).is_empty());
    }
}
