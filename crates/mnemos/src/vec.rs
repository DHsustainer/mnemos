//! Almacén vectorial sobre SQLite — KNN por fuerza bruta (coseno) en Rust.
//!
//! Sin extensión, sin FFI, sin dependencia de sistema: los embeddings se guardan como
//! BLOB en una tabla normal y la búsqueda recorre la colección calculando similitud
//! coseno. A la escala de un second brain personal (miles–cientos de miles de vectores)
//! la fuerza bruta es de milisegundos y mantiene el modelo "un binario + un SQLite" que
//! corre en cualquier máquina, incluida una Raspberry Pi.
//!
//! Si algún día la escala lo exige, esta misma interfaz (`open`/`upsert`/`search`) puede
//! respaldarse con `sqlite-vec` o un índice ANN sin tocar a los llamadores.
//!
//! # La norma vive con el vector
//!
//! El coseno necesita `‖v‖`, que solo depende del vector almacenado — no de la consulta.
//! Recalcularlo en cada búsqueda cuesta una pasada extra sobre **toda** la colección por
//! consulta (con el dot product son tres pasadas por fila en vez de dos). Se guarda junto
//! al BLOB y se calcula una sola vez, al escribir: es la misma idea que la escala por fila
//! de los pesos cuantizados —el factor de desnormalización viaja con los datos, no se
//! deriva en el camino caliente.

use crate::error::Result;
use sqlx::{Row, SqlitePool};

/// Centinela de `vec_items.norm` para filas escritas antes de que existiera la columna.
/// Se usa `-1` y no `0` porque `0` es la norma legítima del vector nulo: con `0` como
/// defecto no habría forma de distinguir "sin calcular" de "vector nulo", y las filas
/// antiguas puntuarían 0 en silencio.
#[cfg_attr(not(test), allow(dead_code))]
const NORM_UNSET: f32 = -1.0;

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub id: String,
    pub text: String,
    pub payload: Option<String>,
    /// Similitud coseno en [-1, 1]; mayor = más cercano.
    pub score: f32,
}

#[derive(Clone)]
pub struct VecStore {
    pool: SqlitePool,
    #[allow(dead_code)]
    dim: usize,
    /// Con cifrado, `text` y `payload` se guardan cifrados. Antes iban en claro siempre, y
    /// `text` es el hecho entero (`sujeto predicado objeto`): con la base cifrada, el
    /// objeto estaba protegido en `facts` y a la vista aquí.
    cipher: Option<crate::cipher::Cipher>,
}

impl VecStore {
    /// Cifra `text` y `payload` con `cipher` (ver el campo).
    pub fn with_cipher(mut self, cipher: Option<crate::cipher::Cipher>) -> Self {
        self.cipher = cipher;
        self
    }

    fn enc(&self, s: &str) -> String {
        match &self.cipher {
            Some(c) => c.encrypt(s),
            None => s.to_string(),
        }
    }

    fn dec(&self, s: String) -> String {
        match &self.cipher {
            Some(c) => c.decrypt_maybe(&s),
            None => s,
        }
    }

    /// Comparte el pool SQLite del resto del motor (un solo archivo, transaccional).
    pub async fn open(pool: SqlitePool, dim: usize) -> Result<Self> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS vec_items (
                collection TEXT NOT NULL,
                id         TEXT NOT NULL,
                text       TEXT NOT NULL,
                payload    TEXT,
                embedding  BLOB NOT NULL,
                model_id   TEXT NOT NULL DEFAULT 'unknown',
                norm       REAL NOT NULL DEFAULT -1,
                PRIMARY KEY (collection, id)
            )",
        )
        .execute(&pool)
        .await?;
        // Migraciones in-place para DBs anteriores a estas columnas.
        add_column(&pool, "model_id TEXT NOT NULL DEFAULT 'unknown'").await?;
        add_column(&pool, "norm REAL NOT NULL DEFAULT -1").await?;

        // Índice parcial sobre las filas pendientes de norma: una vez rellenadas el
        // índice queda vacío, así que el chequeo de arranque deja de costar un escaneo
        // de la tabla y el backfill no se paga en cada apertura.
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_vec_norm_pending ON vec_items(norm) WHERE norm < 0",
        )
        .execute(&pool)
        .await?;

        let store = Self {
            pool,
            dim,
            cipher: None,
        };
        store.backfill_norms().await?;
        Ok(store)
    }

    /// Calcula la norma de las filas heredadas (`norm < 0`). Es un no-op después de la
    /// primera pasada, y la búsqueda funciona igual mientras tanto: sin norma guardada
    /// cae al cálculo al vuelo, así que el backfill es una optimización, no un requisito.
    async fn backfill_norms(&self) -> Result<usize> {
        let pending: Vec<(String, String, Vec<u8>)> =
            sqlx::query_as("SELECT collection, id, embedding FROM vec_items WHERE norm < 0")
                .fetch_all(&self.pool)
                .await?;
        if pending.is_empty() {
            return Ok(0);
        }
        let n = pending.len();
        for (collection, id, blob) in pending {
            let norm = l2_norm(&bytes_to_f32_vec(&blob));
            sqlx::query("UPDATE vec_items SET norm = ?1 WHERE collection = ?2 AND id = ?3")
                .bind(norm)
                .bind(&collection)
                .bind(&id)
                .execute(&self.pool)
                .await?;
        }
        tracing::info!("vec_items: norma precalculada para {n} vectores heredados");
        Ok(n)
    }

    /// Inserta o actualiza (id es único por colección). Idempotente por (collection, id).
    /// `model_id` registra qué modelo produjo el vector (procedencia): vectores de modelos
    /// distintos no son comparables y la búsqueda los segrega por este id.
    pub async fn upsert(
        &self,
        collection: &str,
        model_id: &str,
        items: Vec<(String, String, Option<String>, Vec<f32>)>,
    ) -> Result<()> {
        for (id, text, payload, vec) in items {
            // `text` va en claro en esta tabla —incluso con cifrado activado—, así que es
            // la última puerta: si algo llegó hasta aquí sin redactar, se para aquí.
            let text = self.enc(&crate::redact::redact_owned(&text));
            let payload = payload.map(|p| self.enc(&p));
            let norm = l2_norm(&vec);
            let blob = f32_vec_to_bytes(&vec);
            sqlx::query(
                "INSERT INTO vec_items (collection, id, text, payload, embedding, model_id, norm)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(collection, id) DO UPDATE SET
                    text = excluded.text,
                    payload = excluded.payload,
                    embedding = excluded.embedding,
                    model_id = excluded.model_id,
                    norm = excluded.norm",
            )
            .bind(collection)
            .bind(id)
            .bind(text)
            .bind(payload)
            .bind(blob)
            .bind(model_id)
            .bind(norm)
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    /// Top-k por similitud coseno descendente, restringido a vectores del mismo `model_id`
    /// (vectores de otro modelo no son comparables). Dimensión distinta también se ignora.
    pub async fn search(
        &self,
        collection: &str,
        model_id: &str,
        query: Vec<f32>,
        k: usize,
    ) -> Result<Vec<SearchHit>> {
        if query.is_empty() || k == 0 {
            return Ok(Vec::new());
        }
        let q_norm = l2_norm(&query);
        if q_norm == 0.0 {
            return Ok(Vec::new());
        }

        // Dos pasadas. La primera lee solo lo que hace falta para puntuar (1.5 KB por
        // vector); la segunda trae `text` y `payload` únicamente de los k ganadores. Antes
        // se leían enteros los textos de toda la colección —hasta 32 000 caracteres por
        // fichero del segundo cerebro— para tirar todos menos k: cientos de MB leídos y
        // alojados en cada búsqueda, que es lo que disparaba la RAM de `mcp serve`.
        let rows = sqlx::query(
            "SELECT id, embedding, norm FROM vec_items
             WHERE collection = ?1 AND model_id = ?2",
        )
        .bind(collection)
        .bind(model_id)
        .fetch_all(&self.pool)
        .await?;

        let mut scored: Vec<(String, f32)> = Vec::with_capacity(rows.len());
        for row in rows {
            let blob: Vec<u8> = row.get("embedding");
            let v = bytes_to_f32_vec(&blob);
            if v.len() != query.len() {
                continue;
            }
            // Norma guardada; solo se recalcula en filas heredadas que el backfill no
            // haya alcanzado (o si el vector se escribió por fuera de `upsert`).
            let stored: f32 = row.get("norm");
            let v_norm = if stored < 0.0 { l2_norm(&v) } else { stored };
            scored.push((row.get("id"), cosine(&query, q_norm, &v, v_norm)));
        }

        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        scored.truncate(k);

        let mut hits = Vec::with_capacity(scored.len());
        for (id, score) in scored {
            let row = sqlx::query(
                "SELECT text, payload FROM vec_items WHERE collection = ?1 AND id = ?2",
            )
            .bind(collection)
            .bind(&id)
            .fetch_optional(&self.pool)
            .await?;
            if let Some(row) = row {
                hits.push(SearchHit {
                    id,
                    text: self.dec(row.get("text")),
                    payload: row.get::<Option<String>, _>("payload").map(|p| self.dec(p)),
                    score,
                });
            }
        }
        Ok(hits)
    }

    /// Borra los vectores cuyo registro de origen ya no existe en `source_table` (una
    /// tabla con columna `id`, fija en el código: no viene nunca de fuera). Devuelve
    /// cuántos se borraron.
    pub async fn prune_orphans(&self, collection: &str, source_table: &str) -> Result<u64> {
        let sql = format!(
            "DELETE FROM vec_items WHERE collection = ?1
               AND id NOT IN (SELECT id FROM {source_table})"
        );
        let res = sqlx::query(&sql)
            .bind(collection)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }

    /// Si existe el vector de `id` calculado con `model_id`.
    pub async fn exists(&self, collection: &str, id: &str, model_id: &str) -> Result<bool> {
        let row: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM vec_items WHERE collection = ?1 AND id = ?2 AND model_id = ?3",
        )
        .bind(collection)
        .bind(id)
        .bind(model_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.is_some())
    }

    /// El texto guardado del vector `id` si se calculó con `model_id`. Sirve para no
    /// recalcular un vector cuyo texto no ha cambiado.
    pub async fn text_of(
        &self,
        collection: &str,
        id: &str,
        model_id: &str,
    ) -> Result<Option<String>> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT text FROM vec_items WHERE collection = ?1 AND id = ?2 AND model_id = ?3",
        )
        .bind(collection)
        .bind(id)
        .bind(model_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| self.dec(r.0)))
    }

    /// Ids que empiezan por `prefix` (los trozos de un documento).
    pub async fn ids_with_prefix(&self, collection: &str, prefix: &str) -> Result<Vec<String>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT id FROM vec_items WHERE collection = ?1 AND substr(id, 1, ?2) = ?3",
        )
        .bind(collection)
        .bind(prefix.chars().count() as i64)
        .bind(prefix)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|r| r.0).collect())
    }

    /// Borra un item (para `forget`).
    pub async fn delete(&self, collection: &str, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM vec_items WHERE collection = ?1 AND id = ?2")
            .bind(collection)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

fn f32_vec_to_bytes(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

// `as_chunks::<4>()`, que es lo que pide clippy aquí, se estabilizó en Rust 1.88 y
// el workspace declara `rust-version = "1.80"`. El lint no es consciente del MSRV,
// así que se silencia en vez de subir el mínimo por un detalle de estilo.
// `unknown_lints` va delante porque el lint es de clippy 1.98: sin él, un toolchain
// anterior convierte este mismo `allow` en un error bajo `-D warnings`.
#[allow(unknown_lints)]
#[allow(clippy::chunks_exact_to_as_chunks)]
fn bytes_to_f32_vec(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// Añade una columna ignorando el error de "ya existe" (SQLite no tiene
/// `ADD COLUMN IF NOT EXISTS`). Cualquier otro error sí se propaga.
async fn add_column(pool: &SqlitePool, decl: &str) -> Result<()> {
    if let Err(e) = sqlx::query(&format!("ALTER TABLE vec_items ADD COLUMN {decl}"))
        .execute(pool)
        .await
    {
        if !e.to_string().contains("duplicate column name") {
            return Err(e.into());
        }
    }
    Ok(())
}

fn l2_norm(v: &[f32]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

/// Coseno con **ambas** normas ya calculadas: la de la consulta (una vez por búsqueda)
/// y la del vector almacenado (una vez en su vida, al escribirlo). El camino caliente
/// queda reducido al producto escalar.
fn cosine(query: &[f32], query_norm: f32, other: &[f32], other_norm: f32) -> f32 {
    if other_norm == 0.0 {
        return 0.0;
    }
    let dot: f32 = query.iter().zip(other).map(|(a, b)| a * b).sum();
    dot / (query_norm * other_norm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_bytes() {
        let v = vec![0.0f32, 1.5, -2.25, 3.125];
        assert_eq!(bytes_to_f32_vec(&f32_vec_to_bytes(&v)), v);
    }

    #[test]
    fn cosine_identical_is_one() {
        let v = vec![1.0f32, 2.0, 3.0];
        let n = l2_norm(&v);
        assert!((cosine(&v, n, &v, n) - 1.0).abs() < 1e-6);
    }

    async fn memory_store() -> VecStore {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        VecStore::open(pool, 3).await.unwrap()
    }

    async fn seed(store: &VecStore, id: &str, v: Vec<f32>) {
        store
            .upsert("c", "m", vec![(id.into(), format!("text {id}"), None, v)])
            .await
            .unwrap();
    }

    /// La norma guardada tiene que ser la del vector escrito; si `upsert` la olvidara,
    /// las filas nuevas quedarían con el centinela y la búsqueda volvería al cálculo al
    /// vuelo sin que nadie se enterase.
    #[tokio::test]
    async fn upsert_stores_the_norm() {
        let store = memory_store().await;
        seed(&store, "a", vec![3.0, 4.0, 0.0]).await;

        let (norm,): (f32,) = sqlx::query_as("SELECT norm FROM vec_items WHERE id = 'a'")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert!((norm - 5.0).abs() < 1e-6, "‖(3,4,0)‖ = 5, fue {norm}");
    }

    /// Un upsert sobre un id existente tiene que reescribir la norma. Si se quedara la
    /// vieja, el coseno se dividiría por la magnitud del vector anterior y el ranking
    /// saldría mal sin ningún error visible.
    #[tokio::test]
    async fn upsert_refreshes_the_norm() {
        let store = memory_store().await;
        seed(&store, "a", vec![3.0, 4.0, 0.0]).await;
        seed(&store, "a", vec![1.0, 0.0, 0.0]).await;

        let (norm,): (f32,) = sqlx::query_as("SELECT norm FROM vec_items WHERE id = 'a'")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert!(
            (norm - 1.0).abs() < 1e-6,
            "la norma debe seguir al vector nuevo, fue {norm}"
        );
    }

    /// Filas heredadas (centinela `-1`): la búsqueda debe dar exactamente el mismo score
    /// que con la norma guardada. Es la garantía de que la migración no cambia resultados.
    #[tokio::test]
    async fn legacy_rows_score_the_same() {
        let store = memory_store().await;
        seed(&store, "a", vec![3.0, 4.0, 0.0]).await;
        let with_norm = store
            .search("c", "m", vec![3.0, 4.0, 0.0], 1)
            .await
            .unwrap()[0]
            .score;

        // Devuelve la fila al estado previo a la columna.
        sqlx::query("UPDATE vec_items SET norm = ?1")
            .bind(NORM_UNSET)
            .execute(&store.pool)
            .await
            .unwrap();
        let legacy = store
            .search("c", "m", vec![3.0, 4.0, 0.0], 1)
            .await
            .unwrap()[0]
            .score;

        assert!(
            (with_norm - legacy).abs() < 1e-6,
            "la norma precalculada cambió el score: {with_norm} vs {legacy}"
        );
    }

    /// El backfill rellena el centinela al abrir, y `open` sobre una DB ya migrada no
    /// tiene nada que hacer.
    #[tokio::test]
    async fn backfill_fills_the_sentinel_once() {
        let store = memory_store().await;
        seed(&store, "a", vec![3.0, 4.0, 0.0]).await;
        seed(&store, "b", vec![0.0, 0.0, 2.0]).await;
        sqlx::query("UPDATE vec_items SET norm = ?1")
            .bind(NORM_UNSET)
            .execute(&store.pool)
            .await
            .unwrap();

        assert_eq!(store.backfill_norms().await.unwrap(), 2);
        assert_eq!(
            store.backfill_norms().await.unwrap(),
            0,
            "debe ser idempotente"
        );

        let norms: Vec<(f32,)> = sqlx::query_as("SELECT norm FROM vec_items ORDER BY id")
            .fetch_all(&store.pool)
            .await
            .unwrap();
        assert!((norms[0].0 - 5.0).abs() < 1e-6);
        assert!((norms[1].0 - 2.0).abs() < 1e-6);
    }

    /// El vector nulo tiene norma 0 legítima y debe puntuar 0 — no confundirse con el
    /// centinela ni dividir por cero.
    #[tokio::test]
    async fn zero_vector_scores_zero() {
        let store = memory_store().await;
        seed(&store, "z", vec![0.0, 0.0, 0.0]).await;
        let hits = store
            .search("c", "m", vec![1.0, 0.0, 0.0], 5)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].score, 0.0);
    }
}
