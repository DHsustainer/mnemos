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
        // Un rasgo nunca puede ser un secreto: se redacta como cualquier otro contenido.
        let value_owned = crate::redact::redact_owned(value);
        let value: &str = &value_owned;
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
        let mut nueva_evidencia = false;
        for e in evidence {
            if !t.evidence.contains(e) {
                t.evidence.push(e.clone());
                nueva_evidencia = true;
            }
        }

        // Idempotencia, y no es un detalle: el consolidador corre cada hora sobre los
        // mismos hechos. Sin esto, repasar la misma prueba sube la confianza por el paso
        // del tiempo en vez de por haberse observado más veces — y, peor, en la rama de
        // contradicción la **baja** hasta voltear el rasgo. Una prueba ya conocida no
        // vuelve a observar nada, coincida o no con lo que ya se creía.
        if !nueva_evidencia {
            return Ok(Some(t));
        }

        // Una corrección del usuario no la pisa un observador automático. La evidencia
        // contraria se anota y se enseña —para eso está `contradictions`— pero cambiar en
        // silencio lo que su dueño escribió a mano convertiría «el modelo es tuyo» en una
        // frase de folleto. Si de verdad se equivocó, que lo vea y lo corrija él.
        let fijado_por_el_usuario = t.source_agent == "user" && source_agent != "user";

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
            if t.confidence <= INITIAL_CONFIDENCE && !fijado_por_el_usuario {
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
        // La autoría tampoco se pisa: un rasgo que puso el usuario sigue siendo suyo
        // aunque un observador automático lo contradiga. Si se sobrescribiera aquí, el
        // rasgo dejaría de estar protegido en la siguiente pasada.
        .bind(if fijado_por_el_usuario {
            t.source_agent.clone()
        } else {
            source_agent.to_string()
        })
        .bind(if fijado_por_el_usuario {
            t.trust_level as f64
        } else {
            trust_level as f64
        })
        .bind(now)
        .bind(&t.id)
        .execute(&self.pool)
        .await?;
        t.updated_at = now;
        if !fijado_por_el_usuario {
            t.source_agent = source_agent.into();
            t.trust_level = trust_level;
        }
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
        let value_owned = crate::redact::redact_owned(value);
        let value: &str = &value_owned;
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

// ─────────────────────────────────────────────────────────────────────────────
// Extracción: de hechos a rasgos, sin inventar
// ─────────────────────────────────────────────────────────────────────────────

/// Cómo se nombra el usuario en los hechos. Solo se aprende **sobre el usuario**: un
/// hecho sobre un tercero es información, no un rasgo suyo.
const USER_ALIASES: &[&str] = &["user", "usuario", "yo", "i", "me"];

/// Predicados genéricos: dicen que hay una preferencia pero no **sobre qué**.
///
/// Es la distinción que evita el peor error del extractor. Con `user prefers café` y
/// `user prefers Rust`, si la clave fuera el predicado los dos rasgos se contradirían
/// —«prefiere café» contra «prefiere Rust»— y el modelo se pelearía consigo mismo por
/// dos frases que no se contradicen en nada. Así que un predicado genérico produce una
/// clave por objeto (`prefers:rust`), donde repetir solo puede reforzar.
///
/// Un predicado que **sí** lleva tema (`prefiere_lenguaje`) va como clave entera: ahí un
/// objeto distinto es una contradicción de verdad, y debe tratarse como tal.
const GENERIC_PREDICATES: &[&str] = &[
    "prefers", "prefiere", "likes", "gusta", "usa", "uses", "use", "quiere", "wants",
];

/// Predicados que expresan preferencia con tema propio. La lista es corta y explícita a
/// propósito: en esta capa un falso positivo no es un resultado peor, es el sistema
/// atribuyéndole a alguien algo que no ha dicho. Todo lo que no esté aquí se ignora.
fn preference_predicate(predicate: &str) -> bool {
    let p = predicate.to_lowercase();
    if GENERIC_PREDICATES.contains(&p.as_str()) {
        return true;
    }
    const PREFIXES: &[&str] = &[
        "prefiere_",
        "prefers_",
        "prefer_",
        "usa_",
        "uses_",
        "use_",
        "gusta_",
        "likes_",
        "odia_",
        "hates_",
        "quiere_",
        "wants_",
        "escribe_",
        "writes_",
        "trabaja_",
        "works_",
        "habla_",
        "speaks_",
    ];
    PREFIXES.iter().any(|pre| p.starts_with(pre))
}

fn is_user(subject: &str) -> bool {
    let s = subject.trim().to_lowercase();
    USER_ALIASES.contains(&s.as_str())
}

/// Slug estable para una clave: minúsculas, sin acentos y con separadores normalizados.
fn slug(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' => 'a',
            'é' => 'e',
            'í' => 'i',
            'ó' => 'o',
            'ú' | 'ü' => 'u',
            'ñ' => 'n',
            c if c.is_alphanumeric() => c,
            _ => '_',
        })
        .collect::<String>()
        .split('_')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

/// Cuántos hechos distintos tiene que mencionar algo para considerarlo una entidad
/// recurrente. Con menos, cualquier nombre citado de pasada se convertiría en «uno de sus
/// proyectos».
pub const ENTITY_MIN_MENTIONS: usize = 3;

/// Lo que produjo una pasada de extracción. Se devuelve entero para que sea auditable:
/// quién aprendió qué y por qué, sin tener que leer la base después.
#[derive(Debug, Default, Clone, Serialize)]
pub struct ExtractionReport {
    pub facts_scanned: usize,
    pub preferences: usize,
    pub entities: usize,
    /// Hechos mirados y descartados por no ser observables sobre el usuario. Se cuenta
    /// para poder decir «de 400 hechos, 396 no dicen nada sobre ti» en vez de dar la
    /// impresión de que el sistema no miró.
    pub skipped: usize,
    pub learning_disabled: bool,
}

impl UserModelStore {
    /// Deriva rasgos de los hechos Warm ya destilados.
    ///
    /// Se aprende **de hechos, no de episodios en crudo**, y eso es deliberado: un hecho
    /// ya pasó por el consolidador, ya tiene sus episodios citados y ya tiene confianza.
    /// Extraer de la conversación en bruto significaría reimplementar la destilación aquí
    /// y, peor, hacerlo sin las citas que exige la regla 1.
    ///
    /// Qué se aprende:
    /// - **Preferencias**: hechos *sobre el usuario* con un predicado de preferencia.
    /// - **Entidades recurrentes**: sujetos que aparecen en al menos
    ///   [`ENTITY_MIN_MENTIONS`] hechos distintos y no son el usuario.
    ///
    /// Qué **no** se aprende, a propósito: patrones de trabajo. Deducir «cómo trabaja»
    /// de los hechos que hay hoy sería suponer, no observar, y la regla es que un rasgo
    /// se pueda sostener señalando lo que lo produjo.
    ///
    /// Es idempotente: volver a pasarla sobre los mismos hechos no infla nada, porque la
    /// evidencia ya estaba y `observe` no cuenta una observación sin evidencia nueva.
    pub async fn extract_from_facts(&self, facts: &[crate::Fact]) -> Result<ExtractionReport> {
        let mut report = ExtractionReport {
            facts_scanned: facts.len(),
            ..Default::default()
        };
        if !self.learning_enabled().await? {
            report.learning_disabled = true;
            return Ok(report);
        }

        // clave → (forma canónica, ids de hechos distintos, evidencia completa)
        let mut mentions: std::collections::HashMap<String, (String, Vec<String>, Vec<String>)> =
            std::collections::HashMap::new();

        for f in facts {
            // Un hecho marcado para revisión ya no se sostiene solo; no puede sostener
            // además un rasgo.
            if f.needs_review {
                report.skipped += 1;
                continue;
            }
            // La evidencia de un rasgo son el hecho y los episodios que lo produjeron.
            let mut evidence = vec![f.id.clone()];
            evidence.extend(f.source_episodes.iter().cloned());

            if is_user(&f.subject) && preference_predicate(&f.predicate) {
                let p = f.predicate.to_lowercase();
                let key = if GENERIC_PREDICATES.contains(&p.as_str()) {
                    format!("{}:{}", slug(&p), slug(&f.object))
                } else {
                    slug(&p)
                };
                if self
                    .observe(
                        TraitKind::Preference,
                        &key,
                        f.object.trim(),
                        &evidence,
                        "extractor",
                        f.trust_level,
                    )
                    .await?
                    .is_some()
                {
                    report.preferences += 1;
                }
                continue;
            }

            if !is_user(&f.subject) && !f.subject.trim().is_empty() {
                let key = slug(&f.subject);
                if !key.is_empty() {
                    let entry = mentions
                        .entry(key)
                        .or_insert_with(|| (f.subject.trim().to_string(), Vec::new(), Vec::new()));
                    if !entry.1.contains(&f.id) {
                        entry.1.push(f.id.clone());
                    }
                    entry.2.extend(evidence);
                    continue;
                }
            }
            report.skipped += 1;
        }

        for (key, (canonical, fact_ids, evidence)) in mentions {
            // El umbral cuenta **hechos distintos**, no evidencias. Contar evidencias
            // dejaría que un solo hecho con tres episodios citados se disfrazara de
            // entidad recurrente: tres pruebas de lo mismo no son tres menciones.
            if fact_ids.len() < ENTITY_MIN_MENTIONS {
                report.skipped += 1;
                continue;
            }
            if self
                .observe(
                    TraitKind::Entity,
                    &key,
                    &canonical,
                    &evidence,
                    "extractor",
                    0.6,
                )
                .await?
                .is_some()
            {
                report.entities += 1;
            }
        }
        Ok(report)
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// El pago: el modelo ordena lo que se recupera (regla 4)
// ─────────────────────────────────────────────────────────────────────────────

/// Cuánto puede mover un rasgo a una memoria, en proporción al mejor resultado de la
/// consulta.
///
/// Relativo al top y no absoluto porque los scores de RRF dependen del tamaño del pool:
/// un empujón fijo sería enorme en una consulta y despreciable en otra. Con 0,5 un rasgo
/// plenamente confiable puede desempatar entre resultados parecidos, pero **no puede
/// derribar a un ganador claro**: si el primero saca más del doble que el segundo, sigue
/// primero. Es justo lo que se quiere — la preferencia inclina, no decide.
const PERSONALIZE_WEIGHT: f32 = 0.5;

/// Por debajo de esta confianza un rasgo no toca el ranking. Un indicio no debería estar
/// cambiándole a nadie los resultados.
const PERSONALIZE_MIN_CONFIDENCE: f32 = 0.5;

/// Normaliza para comparar: minúsculas, sin acentos. Un rasgo que dice «café» tiene que
/// casar con una memoria que diga «cafe».
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' => 'a',
            'é' => 'e',
            'í' => 'i',
            'ó' => 'o',
            'ú' | 'ü' => 'u',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

/// Reordena un ranking ya calculado según lo que se sabe del usuario.
///
/// **Solo reordena.** No añade, no quita y no inventa: el conjunto de ids que entra es
/// exactamente el que sale. Es la regla 4 hecha función, y lo comprueba un test.
///
/// Un rasgo empuja a una memoria cuando su valor aparece en el texto. La idea no es
/// adivinar qué quiere el usuario, sino romper empates con lo que ya se sabe que le
/// importa: entre dos memorias igual de relevantes para «el proyecto», la que habla del
/// proyecto que aparece en su modelo va primero.
pub fn personalize(hits: &[crate::SemHit], traits: &[UserTrait]) -> Vec<crate::SemHit> {
    let usables: Vec<&UserTrait> = traits
        .iter()
        .filter(|t| t.confidence >= PERSONALIZE_MIN_CONFIDENCE)
        .collect();
    if usables.is_empty() || hits.is_empty() {
        return hits.to_vec();
    }
    let top = hits
        .iter()
        .map(|h| h.score)
        .fold(f32::MIN, f32::max)
        .max(f32::EPSILON);

    let mut scored: Vec<(usize, crate::SemHit, f32)> = hits
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, h)| {
            let text = fold(&h.text);
            // Un solo empujón por memoria, el del rasgo más confiable que casa. Sumar
            // todos premiaría a la memoria que menciona muchas cosas por mencionarlas,
            // no por venir más al caso.
            let best = usables
                .iter()
                .filter(|t| {
                    let v = fold(&t.value);
                    !v.is_empty() && text.contains(&v)
                })
                .map(|t| t.confidence)
                .fold(0.0f32, f32::max);
            let boost = PERSONALIZE_WEIGHT * best * top;
            (i, h, boost)
        })
        .collect();

    // Orden estable: a igual score gana el que ya iba delante. Sin esto, personalizar
    // barajaría los empates y el ranking dejaría de ser reproducible.
    scored.sort_by(|a, b| {
        let sa = a.1.score + a.2;
        let sb = b.1.score + b.2;
        sb.partial_cmp(&sa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
    scored.into_iter().map(|(_, h, _)| h).collect()
}
