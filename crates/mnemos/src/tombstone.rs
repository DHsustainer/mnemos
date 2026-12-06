//! Lápidas: que un borrado sobreviva a la sincronización.
//!
//! `sync push` vuelca el estado actual y `sync pull` lo importa haciendo upsert. Con eso,
//! sincronizar solo sabe **añadir**: el export dice qué existe, nunca qué dejó de existir.
//! La consecuencia es que borrar no funciona en cuanto hay más de una máquina:
//!
//! ```text
//! A borra X y hace push        → el fichero ya no trae X
//! B hace pull                  → import solo upsertea; B conserva X
//! B hace push                  → el fichero vuelve a traer X
//! A hace pull                  → X resucita en A
//! ```
//!
//! El usuario borró algo —a veces por privacidad— y el sistema se lo devolvió. Para un
//! motor que vende el olvido como feature, es el fallo más grave posible, y además es
//! silencioso: nadie revisa si lo que borró sigue borrado.
//!
//! Un borrado es información igual que un alta, así que se registra. La lápida guarda solo
//! el tipo y el id: **nunca el contenido**, porque una lápida que conservara lo borrado
//! sería una forma peculiar de no borrarlo.
//!
//! # Caducidad
//!
//! Las lápidas se podan a los [`RETENTION_DAYS`] días. Es la contrapartida honesta: una
//! máquina que pase más de ese tiempo sin sincronizar puede reintroducir algo que se borró
//! mientras estaba desconectada. La alternativa —guardarlas para siempre— hace crecer sin
//! techo un fichero que se versiona entero en cada push.

use crate::error::Result;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

/// Cuánto se recuerda un borrado. Tres meses cubre de sobra un portátil de vacaciones.
pub const RETENTION_DAYS: i64 = 90;

/// Qué se borró. Cadena y no enum en la base para que una versión vieja que se encuentre
/// un tipo nuevo lo ignore en vez de fallar al deserializar el export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Fact,
    Core,
    Note,
    Edge,
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Fact => "fact",
            Kind::Core => "core",
            Kind::Note => "note",
            Kind::Edge => "edge",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "fact" => Some(Kind::Fact),
            "core" => Some(Kind::Core),
            "note" => Some(Kind::Note),
            "edge" => Some(Kind::Edge),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tombstone {
    pub kind: Kind,
    pub id: String,
    pub deleted_at: DateTime<Utc>,
}

/// Anota un borrado. Función libre y no método de un store porque los borrados salen de
/// sitios distintos (facts, core, notas, aristas) que ya tienen el pool a mano.
pub async fn record(pool: &SqlitePool, kind: Kind, id: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO tombstones (kind, id, deleted_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(kind, id) DO UPDATE SET deleted_at = excluded.deleted_at",
    )
    .bind(kind.as_str())
    .bind(id)
    .bind(Utc::now())
    .execute(pool)
    .await?;
    Ok(())
}

/// Todas las lápidas vivas, para incluirlas en el export.
pub async fn all(pool: &SqlitePool) -> Result<Vec<Tombstone>> {
    let rows: Vec<(String, String, DateTime<Utc>)> =
        sqlx::query_as("SELECT kind, id, deleted_at FROM tombstones ORDER BY deleted_at")
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(kind, id, deleted_at)| {
            Kind::parse(&kind).map(|kind| Tombstone {
                kind,
                id,
                deleted_at,
            })
        })
        .collect())
}

/// Cuántas lápidas hay ahora mismo.
/// Quita la lápida de `id`: el borrado se deshizo (ver `Mnemos::restore_superseded`).
pub async fn lift(pool: &SqlitePool, kind: Kind, id: &str) -> Result<()> {
    sqlx::query("DELETE FROM tombstones WHERE kind = ?1 AND id = ?2")
        .bind(kind.as_str())
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn count(pool: &SqlitePool) -> Result<i64> {
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tombstones")
        .fetch_one(pool)
        .await?;
    Ok(n)
}

/// Olvida las lápidas más viejas que `RETENTION_DAYS`. Devuelve cuántas se fueron.
pub async fn prune(pool: &SqlitePool) -> Result<u64> {
    let cutoff = Utc::now() - Duration::days(RETENTION_DAYS);
    let r = sqlx::query("DELETE FROM tombstones WHERE deleted_at < ?1")
        .bind(cutoff)
        .execute(pool)
        .await?;
    Ok(r.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::raw_sql(include_str!("../migrations/006_tombstones.sql"))
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    #[tokio::test]
    async fn records_and_lists() {
        let p = pool().await;
        record(&p, Kind::Fact, "f1").await.unwrap();
        record(&p, Kind::Core, "c1").await.unwrap();

        let all = all(&p).await.unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|t| t.kind == Kind::Fact && t.id == "f1"));
    }

    /// Borrar dos veces lo mismo no puede acumular lápidas: el import las reaplica en cada
    /// sincronización y se duplicarían sin parar.
    #[tokio::test]
    async fn recording_twice_keeps_one() {
        let p = pool().await;
        record(&p, Kind::Fact, "f1").await.unwrap();
        record(&p, Kind::Fact, "f1").await.unwrap();
        assert_eq!(count(&p).await.unwrap(), 1);
    }

    /// El mismo id en dos tipos distintos son dos borrados distintos.
    #[tokio::test]
    async fn kind_is_part_of_the_identity() {
        let p = pool().await;
        record(&p, Kind::Fact, "x").await.unwrap();
        record(&p, Kind::Note, "x").await.unwrap();
        assert_eq!(count(&p).await.unwrap(), 2);
    }

    #[tokio::test]
    async fn prunes_only_the_old_ones() {
        let p = pool().await;
        record(&p, Kind::Fact, "reciente").await.unwrap();
        sqlx::query("INSERT INTO tombstones (kind, id, deleted_at) VALUES ('fact','viejo',?1)")
            .bind(Utc::now() - Duration::days(RETENTION_DAYS + 1))
            .execute(&p)
            .await
            .unwrap();

        assert_eq!(prune(&p).await.unwrap(), 1);
        let left = all(&p).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, "reciente");
    }

    /// Un tipo desconocido —export escrito por una versión más nueva— se ignora en vez de
    /// reventar la deserialización.
    #[tokio::test]
    async fn unknown_kinds_are_skipped() {
        let p = pool().await;
        record(&p, Kind::Fact, "f1").await.unwrap();
        sqlx::query("INSERT INTO tombstones (kind, id, deleted_at) VALUES ('futuro','x',?1)")
            .bind(Utc::now())
            .execute(&p)
            .await
            .unwrap();

        let all = all(&p).await.unwrap();
        assert_eq!(all.len(), 1, "solo el tipo conocido");
    }
}
