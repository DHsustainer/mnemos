//! Modelo de usuario evolutivo: la dimensión user-model de la capa Cold.
//!
//! # Qué es un rasgo, y qué no
//!
//! Una memoria es lo que pasó. Un **rasgo** es lo que se ha observado que se repite, con
//! las memorias que lo sustentan citadas al lado. «El usuario prefiere Rust» no es un
//! recuerdo: es una lectura de varios recuerdos, y como tal tiene que poder discutirse.
//!
//! Lo que se aprende es **observable**: preferencias declaradas o repetidas, entidades que
//! aparecen una y otra vez, patrones de trabajo. Nunca inferencia psicológica. La
//! diferencia práctica: «prefiere Rust sobre Python» se sostiene señalando tres episodios;
//! «es una persona impaciente» no se sostiene con nada y no se guarda.
//!
//! # Las cuatro reglas, y dónde vive cada una en el código
//!
//! 1. **Fiel con evidencia.** [`UserTrait::evidence`] lleva los ids que sustentan el
//!    rasgo, y [`UserModelStore::observe`] se **niega a crear un rasgo sin ninguno**. Un
//!    rasgo sin evidencia sería una opinión del sistema sobre alguien.
//! 2. **Transparente y editable.** [`list`](UserModelStore::list) para verlo,
//!    [`set_value`](UserModelStore::set_value) para corregirlo,
//!    [`forget`](UserModelStore::forget) para borrar uno,
//!    [`clear`](UserModelStore::clear) para borrarlo entero, y
//!    [`set_learning_enabled`](UserModelStore::set_learning_enabled) para apagarlo. El
//!    aprendizaje viene **apagado de fábrica**: modelar a alguien es algo que se pide, no
//!    algo que se descubre que llevaba semanas pasando.
//! 3. **Corregible.** Evidencia contraria no crea un segundo rasgo ni sobrescribe en
//!    silencio: cuenta como contradicción, baja la confianza, y solo cuando lo nuevo pesa
//!    más que lo viejo cambia el valor. Ver [`observe`](UserModelStore::observe).
//! 4. **Neutral.** Los rasgos viven en su propia tabla y **ninguna** ruta de recall los
//!    lee. Sirven para ordenar lo que se recupera; nunca son ellos lo recuperado. Que
//!    estén separados no es orden: es lo que hace imposible que se cuelen.

use crate::cipher::Cipher;
use crate::error::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};
use uuid::Uuid;

/// Qué clase de cosa se ha observado. Los tres son observables desde fuera; no hay un
/// cuarto para "cómo es" porque eso no se observa, se supone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraitKind {
    /// Cómo le gusta que se hagan las cosas: estilo, herramientas, idioma.
    Preference,
    /// Con qué trabaja: sus proyectos, personas, dominios recurrentes.
    Entity,
    /// Cómo trabaja: qué repite, qué pregunta, en qué orden.
    Pattern,
}

impl TraitKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TraitKind::Preference => "preference",
            TraitKind::Entity => "entity",
            TraitKind::Pattern => "pattern",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "entity" => TraitKind::Entity,
            "pattern" => TraitKind::Pattern,
            _ => TraitKind::Preference,
        }
    }
}

/// Un rasgo observado, con lo que lo sustenta.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserTrait {
    pub id: String,
    pub kind: TraitKind,
    /// Clave estable del rasgo: un slug, no contenido personal.
    pub key: String,
    pub value: String,
    /// Cuánto se sostiene, entre 0 y 1. Sube con cada observación coincidente y baja con
    /// cada contradicción.
    pub confidence: f32,
    /// Veces observado y veces contradicho. Se guardan los dos porque un rasgo observado
    /// 9 veces y contradicho 8 no es lo mismo que uno observado 1 vez, aunque la
    /// confianza acabe pareciéndose.
    pub observations: u32,
    pub contradictions: u32,
    /// Los ids (hechos, episodios) que lo sustentan. **Nunca vacío.**
    pub evidence: Vec<String>,
    pub source_agent: String,
    pub trust_level: f32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl UserTrait {
    /// Cómo se le explica al usuario, que es la prueba de fuego de la regla 1: si no se
    /// puede decir «creo esto por estas tres cosas», el rasgo no debería existir.
    pub fn explain(&self) -> String {
        format!(
            "{} = {} (confianza {:.0}%, {} observaciones, {} contradicciones; \
             sustentado por {} evidencia{})",
            self.key,
            self.value,
            self.confidence * 100.0,
            self.observations,
            self.contradictions,
            self.evidence.len(),
            if self.evidence.len() == 1 { "" } else { "s" }
        )
    }
}

#[derive(FromRow)]
struct TraitRow {
    id: String,
    kind: String,
    trait_key: String,
    trait_value: String,
    confidence: f64,
    observations: i64,
    contradictions: i64,
    evidence: String,
    source_agent: String,
    trust_level: f64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// Cuánto sube la confianza cada vez que se vuelve a observar lo mismo, y cuánto baja al
/// contradecirse. Baja **más rápido de lo que sube** a propósito: equivocarse sobre
/// alguien tiene que costar más barato de deshacer que de mantener.
const CONFIDENCE_STEP_UP: f32 = 0.1;
const CONFIDENCE_STEP_DOWN: f32 = 0.25;
/// Con qué confianza nace un rasgo. Deliberadamente tibia: una observación es un indicio.
const INITIAL_CONFIDENCE: f32 = 0.5;
/// Por debajo de esto el rasgo deja de considerarse sostenido y se borra solo.
pub const ABANDON_BELOW: f32 = 0.15;

#[derive(Clone)]
pub struct UserModelStore {
    pool: SqlitePool,
    cipher: Option<Cipher>,
}

impl UserModelStore {
    pub fn new(pool: SqlitePool, cipher: Option<Cipher>) -> Self {
        Self { pool, cipher }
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

    fn hydrate(&self, row: TraitRow) -> UserTrait {
        UserTrait {
            id: row.id,
            kind: TraitKind::parse(&row.kind),
            key: row.trait_key,
            value: self.dec(row.trait_value),
            confidence: row.confidence as f32,
            observations: row.observations.max(0) as u32,
            contradictions: row.contradictions.max(0) as u32,
            evidence: serde_json::from_str(&row.evidence).unwrap_or_default(),
            source_agent: row.source_agent,
            trust_level: row.trust_level as f32,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }

    // ── Regla 2: el interruptor ──────────────────────────────────────────────

    /// Si el aprendizaje está encendido. **Apagado si no hay fila**, que es el estado de
    /// cualquier instalación que no lo haya pedido explícitamente.
    pub async fn learning_enabled(&self) -> Result<bool> {
        let v: Option<i64> =
            sqlx::query_scalar("SELECT learning_enabled FROM user_model_settings WHERE id = 1")
                .fetch_optional(&self.pool)
                .await?;
        Ok(v.unwrap_or(0) != 0)
    }

    /// Enciende o apaga el aprendizaje. Apagarlo **no** borra lo aprendido: son dos
    /// decisiones distintas y mezclarlas sería quitarle una al usuario. Para borrarlo,
    /// [`clear`](Self::clear).
    pub async fn set_learning_enabled(&self, enabled: bool) -> Result<()> {
        sqlx::query(
            "INSERT INTO user_model_settings (id, learning_enabled, updated_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET learning_enabled = ?1, updated_at = ?2",
        )
        .bind(i64::from(enabled))
        .bind(Utc::now())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // ── Reglas 1 y 3: observar, con evidencia y sin fosilizar ────────────────

    /// Registra una observación.
    ///
    /// - Sin evidencia no hay rasgo: devuelve `Ok(None)` (**regla 1**).
    /// - Con el aprendizaje apagado no pasa nada: devuelve `Ok(None)` (**regla 2**).
    /// - Si ya había un rasgo con esa clave y **el mismo** valor, se refuerza: sube la
    ///   confianza y la evidencia nueva se acumula.
    /// - Si el valor es **distinto**, es una contradicción (**regla 3**): baja la
    ///   confianza y solo se cambia el valor cuando lo viejo ya no se sostiene. Así una
    ///   observación suelta no derriba algo visto veinte veces, pero veinte observaciones
    ///   nuevas sí acaban derribándolo.
    /// - Si la confianza cae por debajo de [`ABANDON_BELOW`], el rasgo se borra: es
    ///   preferible no saber a sostener algo que ya no se sostiene.
    pub async fn observe(
        &self,
        kind: TraitKind,
        key: &str,
        value: &str,
        evidence: &[String],
        source_agent: &str,
        trust_level: f32,
    ) -> Result<Option<UserTrait>> {
        if !self.learning_enabled().await? {
            return Ok(None);
        }
        if evidence.is_empty() {
            return Ok(None);
        }
        let now = Utc::now();
        let trust_level = trust_level.clamp(0.0, 1.0);

        let existing = self.get(kind, key).await?;
        let Some(mut t) = existing else {
            let id = Uuid::new_v4().to_string();
            let ev = serde_json::to_string(evidence).unwrap_or_else(|_| "[]".into());
            sqlx::query(
                "INSERT INTO user_traits
                   (id, kind, trait_key, trait_value, confidence, observations,
                    contradictions, evidence, source_agent, trust_level, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, 0, ?6, ?7, ?8, ?9, ?9)",
            )
            .bind(&id)
            .bind(kind.as_str())
            .bind(key)
            .bind(self.enc(value))
            .bind(INITIAL_CONFIDENCE as f64)
            .bind(&ev)
            .bind(source_agent)
            .bind(trust_level as f64)
            .bind(now)
            .execute(&self.pool)
            .await?;
            return Ok(Some(UserTrait {
                id,
                kind,
                key: key.into(),
                value: value.into(),
                confidence: INITIAL_CONFIDENCE,
                observations: 1,
                contradictions: 0,
                evidence: evidence.to_vec(),
                source_agent: source_agent.into(),
                trust_level,
                created_at: now,
                updated_at: now,
            }));
        };

        // La evidencia se acumula sin repetir: cita todo lo que sustenta el rasgo, tanto
        // lo que lo confirma como lo que lo contradijo. Un rasgo cuya historia solo
        // guarda lo que le da la razón no es inspeccionable, es propaganda.
        for e in evidence {
            if !t.evidence.contains(e) {
                t.evidence.push(e.clone());
            }
        }

        if t.value == value {
            t.observations += 1;
            t.confidence = (t.confidence + CONFIDENCE_STEP_UP).min(1.0);
        } else {
            t.contradictions += 1;
            t.confidence -= CONFIDENCE_STEP_DOWN;
            // El valor solo cambia cuando lo anterior ya no se sostiene. Mientras aguante,
            // la contradicción queda anotada pero no manda.
            //
            // Al cambiar, el valor nuevo hereda la confianza **ya bajada**, no vuelve a
            // `INITIAL_CONFIDENCE`. Resetearla hacia arriba era un error de verdad, no un
            // detalle: hacía que una contradicción que llegaba a voltear el rasgo subiera
            // la confianza respecto a lo que dejaba la resta, y entonces contradecir salía
            // igual de barato que confirmar. Además le regalaba a un valor visto **una
            // vez** la misma confianza que a uno visto dos. Acabamos de descubrir que el
            // modelo estaba equivocado: ese es el peor momento para tenerse más fe.
            if t.confidence <= INITIAL_CONFIDENCE {
                t.value = value.to_string();
                t.observations = 1;
            }
        }

        if t.confidence < ABANDON_BELOW {
            self.forget(&t.id).await?;
            return Ok(None);
        }

        let ev = serde_json::to_string(&t.evidence).unwrap_or_else(|_| "[]".into());
        sqlx::query(
            "UPDATE user_traits
             SET trait_value = ?1, confidence = ?2, observations = ?3,
                 contradictions = ?4, evidence = ?5, source_agent = ?6,
                 trust_level = ?7, updated_at = ?8
             WHERE id = ?9",
        )
        .bind(self.enc(&t.value))
        .bind(t.confidence as f64)
        .bind(t.observations as i64)
        .bind(t.contradictions as i64)
        .bind(&ev)
        .bind(source_agent)
        .bind(trust_level as f64)
        .bind(now)
        .bind(&t.id)
        .execute(&self.pool)
        .await?;
        t.updated_at = now;
        t.source_agent = source_agent.into();
        t.trust_level = trust_level;
        Ok(Some(t))
    }

    // ── Regla 2: verlo, corregirlo, borrarlo ─────────────────────────────────

    pub async fn get(&self, kind: TraitKind, key: &str) -> Result<Option<UserTrait>> {
        let row: Option<TraitRow> =
            sqlx::query_as("SELECT * FROM user_traits WHERE kind = ?1 AND trait_key = ?2")
                .bind(kind.as_str())
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|r| self.hydrate(r)))
    }

    /// Todo el modelo, lo más sostenido primero. Es la vista que se le enseña al usuario.
    pub async fn list(&self, kind: Option<TraitKind>) -> Result<Vec<UserTrait>> {
        let rows: Vec<TraitRow> =
            match kind {
                Some(k) => sqlx::query_as(
                    "SELECT * FROM user_traits WHERE kind = ?1 ORDER BY confidence DESC, trait_key",
                )
                .bind(k.as_str())
                .fetch_all(&self.pool)
                .await?,
                None => {
                    sqlx::query_as("SELECT * FROM user_traits ORDER BY confidence DESC, trait_key")
                        .fetch_all(&self.pool)
                        .await?
                }
            };
        Ok(rows.into_iter().map(|r| self.hydrate(r)).collect())
    }

    /// Corrección **del usuario**. Va con confianza 1.0 y `source_agent = "user"` porque
    /// no es una observación más: es la fuente diciendo cómo son las cosas. Y se marca
    /// como una sola observación sin contradicciones, para que el historial anterior no
    /// siga tirando del rasgo hacia lo que el sistema creía.
    pub async fn set_value(&self, kind: TraitKind, key: &str, value: &str) -> Result<UserTrait> {
        let now = Utc::now();
        let existing = self.get(kind, key).await?;
        let id = existing
            .as_ref()
            .map(|t| t.id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        // La evidencia de una corrección es la propia corrección: se cita como tal en vez
        // de dejarla vacía, que rompería la regla 1, o de heredar la que sostenía el valor
        // antiguo, que sería atribuirle al usuario unas pruebas que no son suyas.
        let evidence = vec![format!("user-edit:{}", now.to_rfc3339())];
        let ev = serde_json::to_string(&evidence).unwrap_or_else(|_| "[]".into());
        sqlx::query(
            "INSERT INTO user_traits
               (id, kind, trait_key, trait_value, confidence, observations,
                contradictions, evidence, source_agent, trust_level, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1.0, 1, 0, ?5, 'user', 1.0, ?6, ?6)
             ON CONFLICT(kind, trait_key) DO UPDATE SET
               trait_value = ?4, confidence = 1.0, observations = 1, contradictions = 0,
               evidence = ?5, source_agent = 'user', trust_level = 1.0, updated_at = ?6",
        )
        .bind(&id)
        .bind(kind.as_str())
        .bind(key)
        .bind(self.enc(value))
        .bind(&ev)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(UserTrait {
            id,
            kind,
            key: key.into(),
            value: value.into(),
            confidence: 1.0,
            observations: 1,
            contradictions: 0,
            evidence,
            source_agent: "user".into(),
            trust_level: 1.0,
            created_at: existing.map(|t| t.created_at).unwrap_or(now),
            updated_at: now,
        })
    }

    pub async fn forget(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM user_traits WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Borra el modelo entero. Una sola operación, sin dejar restos: es la mitad de la
    /// promesa «el modelo es tuyo», y no puede depender de recorrer nada.
    pub async fn clear(&self) -> Result<u64> {
        let r = sqlx::query("DELETE FROM user_traits")
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected())
    }

    pub async fn count(&self) -> Result<i64> {
        Ok(sqlx::query_scalar("SELECT COUNT(*) FROM user_traits")
            .fetch_one(&self.pool)
            .await?)
    }
}
