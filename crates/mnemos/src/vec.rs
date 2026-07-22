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

use crate::error::Result;
use sqlx::{Row, SqlitePool};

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
}

impl VecStore {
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
                PRIMARY KEY (collection, id)
            )",
        )
        .execute(&pool)
        .await?;
        // Migración in-place para DBs anteriores a la columna de procedencia:
        // ALTER falla con "duplicate column name" si ya existe — ese caso se ignora;
        // cualquier otro error sí se propaga.
        if let Err(e) =
            sqlx::query("ALTER TABLE vec_items ADD COLUMN model_id TEXT NOT NULL DEFAULT 'unknown'")
                .execute(&pool)
                .await
        {
            if !e.to_string().contains("duplicate column name") {
                return Err(e.into());
            }
        }
        Ok(Self { pool, dim })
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
            let blob = f32_vec_to_bytes(&vec);
            sqlx::query(
                "INSERT INTO vec_items (collection, id, text, payload, embedding, model_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(collection, id) DO UPDATE SET
                    text = excluded.text,
                    payload = excluded.payload,
                    embedding = excluded.embedding,
                    model_id = excluded.model_id",
            )
            .bind(collection)
            .bind(id)
            .bind(text)
            .bind(payload)
            .bind(blob)
            .bind(model_id)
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

        let rows = sqlx::query(
            "SELECT id, text, payload, embedding FROM vec_items
             WHERE collection = ?1 AND model_id = ?2",
        )
        .bind(collection)
        .bind(model_id)
        .fetch_all(&self.pool)
        .await?;

        let mut hits: Vec<SearchHit> = Vec::with_capacity(rows.len());
        for row in rows {
            let blob: Vec<u8> = row.get("embedding");
            let v = bytes_to_f32_vec(&blob);
            if v.len() != query.len() {
                continue;
            }
            let score = cosine(&query, q_norm, &v);
            hits.push(SearchHit {
                id: row.get("id"),
                text: row.get("text"),
                payload: row.get("payload"),
                score,
            });
        }

        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        hits.truncate(k);
        Ok(hits)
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

fn bytes_to_f32_vec(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn l2_norm(v: &[f32]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

/// Coseno con la norma de la consulta precomputada.
fn cosine(query: &[f32], query_norm: f32, other: &[f32]) -> f32 {
    let dot: f32 = query.iter().zip(other).map(|(a, b)| a * b).sum();
    let on = l2_norm(other);
    if on == 0.0 {
        return 0.0;
    }
    dot / (query_norm * on)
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
        assert!((cosine(&v, n, &v) - 1.0).abs() < 1e-6);
    }
}
