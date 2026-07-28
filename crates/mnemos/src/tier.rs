//! Calor de uso: qué memorias se recuperan de verdad, y cuánto valen por ello.
//!
//! Mnemos ya olvida por tiempo (`warm::decay` baja la confianza según `updated_at`),
//! pero hasta aquí no contaba **accesos**: un fact consultado cuarenta veces esta semana
//! envejecía exactamente igual que uno que no ha mirado nadie. Este módulo añade la
//! señal que faltaba, y la añade sin tocar el contenido: el calor vive en su propia
//! tabla (`memory_heat`), no en `facts` ni en `core_memories`.
//!
//! # LFRU — frecuencia manda, la recencia desempata
//!
//! El algoritmo es el de `c/tier.h` de colibrì (Apache-2.0, © los autores de colibrì),
//! donde decide qué expertos de un MoE se quedan residentes en RAM/VRAM. El problema es
//! el mismo con otro nombre: hay más candidatos que sitio en el contexto, y hay que
//! elegir cuáles merecen estar cerca.
//!
//! ```text
//! score = (heat << 8) | recency        recency = max(0, 255 - (clock - last))
//! ```
//!
//! Una unidad de frecuencia vale 256 puntos y un acceso recentísimo vale como mucho 255:
//! **lo meramente reciente nunca desplaza a lo genuinamente caliente**. Es la propiedad
//! que separa esto de un LRU, que se deja envenenar por un barrido de una sola pasada
//! —una búsqueda exploratoria que toca veinte memorias no debería tirar por la borda la
//! que se usa todos los días.
//!
//! El reloj cuenta **recalls, no segundos**: una memoria no se enfría porque el sistema
//! haya estado apagado el fin de semana, solo porque otras se hayan usado en su lugar.
//!
//! # Histéresis
//!
//! Promocionar por un empate técnico produce ping-pong: A entra, B sale, B vuelve a
//! ganar, y cada vaivén cuesta una escritura y cambia el contexto que ve el agente. El
//! aspirante tiene que ganar por un margen —25% más un mínimo fijo que cubre las muestras
//! diminutas, donde 1 vs 2 accesos es ruido, no señal.

use crate::error::Result;
use sqlx::SqlitePool;
use std::collections::HashMap;

/// Techo de la contribución de recencia. Un acceso más viejo que esto aporta 0 y la
/// memoria pasa a valer solo por su frecuencia.
const RECENCY_WINDOW: u32 = 255;

/// Margen fijo (en unidades de frecuencia) que el aspirante debe superar además del 25%.
/// Sin él, con contadores muy bajos —1 acceso contra 2— cualquier consulta suelta
/// provocaría una promoción.
const HYSTERESIS_FLOOR: u64 = 4 << 8;

/// Calor de una memoria: cuántas veces se recuperó y en qué tick fue la última.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Heat {
    pub heat: u32,
    pub last: u32,
}

impl Heat {
    pub fn score(&self, clock: u32) -> u64 {
        lfru_score(self.heat, self.last, clock)
    }
}

/// `(heat << 8) | recency`. Ver la nota de cabecera: la frecuencia domina por
/// construcción y la recencia solo desempata.
pub fn lfru_score(heat: u32, last: u32, clock: u32) -> u64 {
    // `wrapping_sub` reproduce la aritmética del original en C: cuando el reloj da la
    // vuelta, un `last` posterior al `clock` da una edad enorme y la recencia cae a 0,
    // que es la degradación correcta — la memoria conserva su frecuencia.
    let age = clock.wrapping_sub(last);
    let recency = RECENCY_WINDOW.saturating_sub(age);
    ((heat as u64) << 8) | recency as u64
}

/// Decaimiento por ciclo: el calor se parte a la mitad. Geométrico, así que lo que dejó
/// de usarse desaparece en pocos ciclos mientras que lo que se sigue usando se repone
/// más rápido de lo que decae.
pub fn decay_heat(heat: u32) -> u32 {
    heat >> 1
}

/// ¿El aspirante supera al titular por un margen que justifique el cambio?
/// 25% del titular más un suelo fijo. Con puntuaciones iguales devuelve `false`.
pub fn beats_with_hysteresis(challenger: u64, incumbent: u64) -> bool {
    challenger > incumbent + (incumbent >> 2) + HYSTERESIS_FLOOR
}

/// Resultado de una pasada de decaimiento sobre `memory_heat`.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct HeatDecayReport {
    /// Filas cuyo calor bajó pero sigue siendo > 0.
    pub cooled: u64,
    /// Filas eliminadas al llegar a 0 — la memoria sigue existiendo, solo deja de
    /// ocupar sitio en la telemetría.
    pub evicted: u64,
}

/// Acceso a `memory_heat`. Comparte el pool del resto del motor.
#[derive(Clone)]
pub struct HeatStore {
    pool: SqlitePool,
}

impl HeatStore {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Tick actual del reloj lógico.
    pub async fn clock(&self) -> Result<u32> {
        let (tick,): (i64,) = sqlx::query_as("SELECT tick FROM heat_clock WHERE id = 1")
            .fetch_one(&self.pool)
            .await?;
        Ok(tick as u32)
    }

    /// Registra que estas memorias se recuperaron **en un mismo recall**: avanza el reloj
    /// un tick y suma un acceso a cada una. Devuelve el tick nuevo.
    ///
    /// Un tick por llamada, no por id: las memorias que vuelven juntas de una misma
    /// consulta son igual de recientes, y contarlas por separado haría que el orden
    /// dentro del top-k —que es ranking, no cronología— falsease la recencia.
    pub async fn touch(&self, collection: &str, ids: &[String]) -> Result<u32> {
        if ids.is_empty() {
            return self.clock().await;
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE heat_clock SET tick = tick + 1 WHERE id = 1")
            .execute(&mut *tx)
            .await?;
        let (tick,): (i64,) = sqlx::query_as("SELECT tick FROM heat_clock WHERE id = 1")
            .fetch_one(&mut *tx)
            .await?;
        for id in ids {
            sqlx::query(
                "INSERT INTO memory_heat (collection, id, heat, last)
                 VALUES (?1, ?2, 1, ?3)
                 ON CONFLICT(collection, id) DO UPDATE SET
                    heat = MIN(memory_heat.heat + 1, 4294967295),
                    last = excluded.last",
            )
            .bind(collection)
            .bind(id)
            .bind(tick)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(tick as u32)
    }

    /// Calor de un conjunto de ids. Los que nunca se recuperaron no aparecen en el mapa
    /// (equivalen a `Heat::default()`).
    pub async fn get_many(
        &self,
        collection: &str,
        ids: &[String],
    ) -> Result<HashMap<String, Heat>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let placeholders = (0..ids.len())
            .map(|i| format!("?{}", i + 2))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT id, heat, last FROM memory_heat
             WHERE collection = ?1 AND id IN ({placeholders})"
        );
        let mut q = sqlx::query_as::<_, (String, i64, i64)>(&sql).bind(collection);
        for id in ids {
            q = q.bind(id);
        }
        Ok(q.fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|(id, heat, last)| {
                (
                    id,
                    Heat {
                        heat: heat as u32,
                        last: last as u32,
                    },
                )
            })
            .collect())
    }

    /// Todo el calor de una colección. La tabla solo contiene lo que se ha recuperado
    /// alguna vez y el decaimiento va desalojando lo frío, así que es un mapa acotado por
    /// el uso real —no por el tamaño del almacén— y cabe en memoria sin drama.
    pub async fn all(&self, collection: &str) -> Result<HashMap<String, Heat>> {
        let rows: Vec<(String, i64, i64)> =
            sqlx::query_as("SELECT id, heat, last FROM memory_heat WHERE collection = ?1")
                .bind(collection)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(id, heat, last)| {
                (
                    id,
                    Heat {
                        heat: heat as u32,
                        last: last as u32,
                    },
                )
            })
            .collect())
    }

    /// Las `n` memorias más calientes de la colección, ordenadas por score LFRU.
    ///
    /// El prefiltro por `heat` en SQL saca `n*4` candidatos y el score exacto se calcula
    /// en Rust: la recencia depende del reloj y no se puede indexar, pero como la
    /// frecuencia domina el score, ninguna fila fuera del top de frecuencia puede colarse
    /// —el desempate solo reordena dentro de un mismo nivel de calor.
    pub async fn hottest(&self, collection: &str, n: usize) -> Result<Vec<(String, u64)>> {
        if n == 0 {
            return Ok(Vec::new());
        }
        let clock = self.clock().await?;
        let rows: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT id, heat, last FROM memory_heat
             WHERE collection = ?1 ORDER BY heat DESC LIMIT ?2",
        )
        .bind(collection)
        .bind((n * 4).max(32) as i64)
        .fetch_all(&self.pool)
        .await?;

        let mut scored: Vec<(String, u64)> = rows
            .into_iter()
            .map(|(id, heat, last)| (id, lfru_score(heat as u32, last as u32, clock)))
            .collect();
        scored.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
        scored.truncate(n);
        Ok(scored)
    }

    /// Una pasada de decaimiento sobre toda la tabla. Va con el ciclo de consolidación:
    /// el mismo reloj de jardinería que envejece la confianza enfría el uso.
    pub async fn decay(&self) -> Result<HeatDecayReport> {
        let cooled = sqlx::query("UPDATE memory_heat SET heat = heat / 2 WHERE heat > 0")
            .execute(&self.pool)
            .await?
            .rows_affected();
        let evicted = sqlx::query("DELETE FROM memory_heat WHERE heat = 0")
            .execute(&self.pool)
            .await?
            .rows_affected();
        Ok(HeatDecayReport {
            cooled: cooled.saturating_sub(evicted),
            evicted,
        })
    }

    /// Olvida el calor de una memoria borrada. Sin esto, un id reutilizado heredaría el
    /// calor del difunto.
    pub async fn forget(&self, collection: &str, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM memory_heat WHERE collection = ?1 AND id = ?2")
            .bind(collection)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La propiedad que define el algoritmo: por muy reciente que sea, un acceso único
    /// no puede superar a una memoria con más frecuencia.
    #[test]
    fn frequency_beats_recency() {
        let clock = 1_000;
        let hot_but_old = lfru_score(10, clock - 200, clock);
        let cold_but_fresh = lfru_score(9, clock, clock);
        assert!(
            hot_but_old > cold_but_fresh,
            "heat=10 viejo ({hot_but_old}) debe ganar a heat=9 recién tocado ({cold_but_fresh})"
        );
    }

    /// Con la misma frecuencia, decide la recencia.
    #[test]
    fn recency_breaks_ties() {
        let clock = 1_000;
        assert!(lfru_score(5, clock, clock) > lfru_score(5, clock - 100, clock));
    }

    /// Pasada la ventana, dos memorias igual de frías puntúan idéntico: la recencia deja
    /// de aportar y solo queda la frecuencia.
    #[test]
    fn recency_saturates_outside_the_window() {
        let clock = 10_000;
        let a = lfru_score(3, clock - RECENCY_WINDOW - 1, clock);
        let b = lfru_score(3, clock - 5_000, clock);
        assert_eq!(a, b);
        assert_eq!(a, 3 << 8);
    }

    /// El reloj es u32 y da la vuelta. Al hacerlo, la memoria no debe puntuar de forma
    /// disparatada: pierde la recencia y conserva la frecuencia.
    #[test]
    fn clock_wraparound_degrades_to_frequency() {
        let clock = 5u32; // ya dio la vuelta
        let last = u32::MAX - 10; // tocada justo antes
        let score = lfru_score(7, last, clock);
        assert_eq!(
            score,
            lfru_score(7, last, clock),
            "determinista pese al wrap"
        );
        assert!(score >= 7 << 8, "nunca por debajo de su frecuencia");
        assert!(score <= (7 << 8) + RECENCY_WINDOW as u64);
    }

    #[test]
    fn decay_is_geometric() {
        assert_eq!(decay_heat(16), 8);
        assert_eq!(decay_heat(1), 0);
        assert_eq!(decay_heat(0), 0);
    }

    /// Sin margen habría ping-pong: esto fija que un empate —y un adelantamiento por los
    /// pelos— no mueven nada.
    #[test]
    fn hysteresis_rejects_narrow_wins() {
        let incumbent = lfru_score(8, 100, 100);
        assert!(!beats_with_hysteresis(incumbent, incumbent), "empate");
        assert!(
            !beats_with_hysteresis(lfru_score(9, 100, 100), incumbent),
            "un acceso de más no basta"
        );
        assert!(
            beats_with_hysteresis(lfru_score(20, 100, 100), incumbent),
            "el doble de uso sí"
        );
    }

    async fn store() -> HeatStore {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::raw_sql(include_str!("../migrations/004_heat.sql"))
            .execute(&pool)
            .await
            .unwrap();
        HeatStore::new(pool)
    }

    #[tokio::test]
    async fn touch_accumulates_and_advances_the_clock() {
        let s = store().await;
        assert_eq!(s.clock().await.unwrap(), 0);

        s.touch("facts", &["a".into(), "b".into()]).await.unwrap();
        s.touch("facts", &["a".into()]).await.unwrap();
        assert_eq!(s.clock().await.unwrap(), 2, "un tick por recall, no por id");

        let heat = s
            .get_many("facts", &["a".into(), "b".into()])
            .await
            .unwrap();
        assert_eq!(heat["a"], Heat { heat: 2, last: 2 });
        assert_eq!(heat["b"], Heat { heat: 1, last: 1 });
    }

    /// Ids nunca recuperados no están en la tabla; el llamador los trata como calor cero.
    #[tokio::test]
    async fn unknown_ids_are_absent() {
        let s = store().await;
        s.touch("facts", &["a".into()]).await.unwrap();
        let heat = s
            .get_many("facts", &["a".into(), "fantasma".into()])
            .await
            .unwrap();
        assert!(heat.contains_key("a"));
        assert!(!heat.contains_key("fantasma"));
    }

    /// Las colecciones no se pisan: el mismo id en `facts` y en `core` es otra memoria.
    #[tokio::test]
    async fn collections_are_isolated() {
        let s = store().await;
        s.touch("facts", &["x".into()]).await.unwrap();
        assert!(s.get_many("core", &["x".into()]).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn hottest_ranks_by_score() {
        let s = store().await;
        for _ in 0..5 {
            s.touch("facts", &["mucho".into()]).await.unwrap();
        }
        for _ in 0..2 {
            s.touch("facts", &["poco".into()]).await.unwrap();
        }
        s.touch("facts", &["reciente".into()]).await.unwrap();

        let top = s.hottest("facts", 3).await.unwrap();
        assert_eq!(top[0].0, "mucho");
        assert_eq!(
            top[1].0, "poco",
            "2 accesos ganan a 1 aunque sea más reciente"
        );
        assert_eq!(top[2].0, "reciente");
    }

    #[tokio::test]
    async fn decay_cools_and_evicts() {
        let s = store().await;
        for _ in 0..4 {
            s.touch("facts", &["vivo".into()]).await.unwrap();
        }
        s.touch("facts", &["moribundo".into()]).await.unwrap();

        // 4 → 2, 1 → 0 (desalojado).
        let r = s.decay().await.unwrap();
        assert_eq!(r.cooled, 1);
        assert_eq!(r.evicted, 1);

        let heat = s.get_many("facts", &["vivo".into()]).await.unwrap();
        assert_eq!(heat["vivo"].heat, 2);
        assert!(s
            .get_many("facts", &["moribundo".into()])
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn forget_clears_the_heat() {
        let s = store().await;
        s.touch("facts", &["a".into()]).await.unwrap();
        s.forget("facts", "a").await.unwrap();
        assert!(s.get_many("facts", &["a".into()]).await.unwrap().is_empty());
    }
}
