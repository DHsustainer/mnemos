//! Invariantes de no-pérdida: lo que Mnemos no puede hacer nunca, pase lo que pase.
//!
//! Los tests de arriba prueban que cada operación hace lo suyo. Estos prueban lo otro:
//! que **ninguna combinación** de operaciones rompe las promesas del motor. Es la
//! diferencia entre "consolidar funciona" y "consolidar no se come nada", y para un motor
//! de memoria la segunda es la que importa: un fallo aquí no da un error, da un recuerdo
//! que ya no está y que nadie echará en falta hasta que haga falta.
//!
//! Las secuencias se generan con un PRNG propio y una semilla fija en vez de tirar de
//! `proptest`: mantiene el árbol de dependencias como está —"un binario, cualquier
//! máquina"— y una secuencia que falla se reproduce con solo apuntar la semilla.
//!
//! Los cuatro invariantes:
//!
//! 1. **Lo borrado no vuelve.** Por ningún camino: ni búsqueda, ni recall, ni export.
//! 2. **`export → import` es fiel.** Lo que sale es lo que entra, con sus ids y sus fechas.
//! 3. **Lo valioso sobrevive a la jardinería.** El olvido es una feature, pero solo del
//!    ruido: lo confiable y usado tiene que aguantar ciclos y ciclos.
//! 4. **La base siempre se puede volver a abrir.** Ninguna secuencia la deja ilegible.

use mnemos::consolidator::{Consolidator, HeuristicSynthesizer};
use mnemos::{Episode, Mnemos, MnemosConfig, Role};
use tempfile::TempDir;

/// xorshift64*: determinista, sin dependencias, suficiente para elegir operaciones.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

async fn open(dir: &TempDir) -> Mnemos {
    Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    })
    .await
    .expect("la base tiene que poder abrirse")
}

/// Todo lo que hay dentro, en una forma comparable.
async fn snapshot(store: &Mnemos) -> (Vec<String>, Vec<String>) {
    let mut facts: Vec<String> = store
        .warm()
        .all()
        .await
        .unwrap()
        .iter()
        .map(|f| {
            format!(
                "{}|{}|{}|{}|{:.3}",
                f.id, f.subject, f.predicate, f.object, f.confidence
            )
        })
        .collect();
    let mut cores: Vec<String> = store
        .cold()
        .list_core(None)
        .await
        .unwrap()
        .iter()
        .map(|c| format!("{}|{}|{}|{:.3}", c.id, c.category, c.content, c.importance))
        .collect();
    facts.sort();
    cores.sort();
    (facts, cores)
}

// ─────────────────────────────────────────────────────────────────────────────
// 1. Lo borrado no vuelve
// ─────────────────────────────────────────────────────────────────────────────

/// Un olvido tiene que ser definitivo por **todos** los caminos de lectura. Que
/// `memory forget` quite la fila pero el vector siga apareciendo en la búsqueda semántica
/// sería el peor fallo posible de un motor que promete olvido verificable.
#[tokio::test]
async fn forgotten_memories_never_come_back() {
    let dir = TempDir::new().unwrap();
    let store = open(&dir).await;

    let fact = store
        .learn_fact("user", "secreto", "la contraseña es hunter2")
        .await
        .unwrap();
    let core = store
        .put_core("secretos", "el gato se llama Pixel", 0.9)
        .await
        .unwrap();

    store.forget_fact(&fact.id).await.unwrap();
    store.forget_core(&core.id).await.unwrap();

    // Todos los caminos por los que un recuerdo puede volver a aparecer.
    assert!(
        store.warm().all().await.unwrap().is_empty(),
        "sigue en warm"
    );
    assert!(
        store.cold().list_core(None).await.unwrap().is_empty(),
        "sigue en cold"
    );
    assert!(
        store
            .warm()
            .search(&["hunter2".into()], 10)
            .await
            .unwrap()
            .is_empty(),
        "sigue en la búsqueda keyword"
    );
    assert!(
        store
            .hybrid_search_facts("contraseña hunter2", 10)
            .await
            .unwrap()
            .is_empty(),
        "sigue en la búsqueda híbrida"
    );
    assert!(
        store
            .hybrid_search_core("Pixel", 10)
            .await
            .unwrap()
            .is_empty(),
        "sigue en la búsqueda de core"
    );

    let export = store.export().await.unwrap();
    assert!(
        export.facts.is_empty() && export.core_memories.is_empty(),
        "sigue en el export"
    );

    let stats = store.stats().await.unwrap();
    assert_eq!(stats.facts, 0);
    assert_eq!(stats.core_memories, 0);
    assert_eq!(
        stats.vector_items, 0,
        "el vector huérfano sigue ocupando sitio"
    );
}

/// Y sigue sin volver después de reabrir la base: el olvido tiene que estar en disco, no
/// solo en la copia en memoria.
#[tokio::test]
async fn forgetting_survives_a_reopen() {
    let dir = TempDir::new().unwrap();
    let store = open(&dir).await;
    let fact = store
        .learn_fact("user", "secreto", "hunter2")
        .await
        .unwrap();
    store.forget_fact(&fact.id).await.unwrap();
    drop(store);

    let store = open(&dir).await;
    assert!(store.warm().all().await.unwrap().is_empty());
}

// ─────────────────────────────────────────────────────────────────────────────
// 2. export → import es fiel
// ─────────────────────────────────────────────────────────────────────────────

/// El export es a la vez el backup y el formato de sincronización, así que su fidelidad
/// no es cosmética: si al importar cambian los ids, cada sincronización duplica todo, y
/// si cambian las fechas, el decay recalcula la confianza sobre un pasado inventado.
#[tokio::test]
async fn export_import_preserves_identity_and_time() {
    let dir_a = TempDir::new().unwrap();
    let a = open(&dir_a).await;
    a.learn_fact("user", "prefiere", "Rust").await.unwrap();
    a.learn_fact("user", "usa", "Linux").await.unwrap();
    a.put_core("identidad", "se llama Daniel", 0.95)
        .await
        .unwrap();
    a.put_core("prefs", "prefiere Neovim", 0.7).await.unwrap();

    let original = snapshot(&a).await;
    let export = a.export().await.unwrap();

    let dir_b = TempDir::new().unwrap();
    let b = open(&dir_b).await;
    b.import(export).await.unwrap();

    assert_eq!(
        snapshot(&b).await,
        original,
        "lo importado debe ser idéntico a lo exportado, ids y todo"
    );
}

/// El export lleva **todo**, no una página. `warm.all()` y `list_core()` cortaban en 1000
/// en silencio, así que un export —y con él cada `sync push` y cada copia por JSON— dejaba
/// fuera lo más antiguo en cuanto la base pasaba de mil hechos o mil memorias. Ninguno de
/// los tests de arriba lo veía: usan una docena de filas y el propio `snapshot` leía con
/// el mismo tope.
#[tokio::test]
async fn export_carries_everything_past_one_thousand() {
    const N: usize = 1_050;
    let dir_a = TempDir::new().unwrap();
    let a = open(&dir_a).await;
    for i in 0..N {
        a.learn_fact(&format!("entidad {i}"), "es", &format!("valor {i}"))
            .await
            .unwrap();
        a.put_core("bulk", &format!("memoria número {i}"), 0.5)
            .await
            .unwrap();
    }
    assert_eq!(a.warm().count().await.unwrap() as usize, N);

    let export = a.export().await.unwrap();
    assert_eq!(export.facts.len(), N, "el export perdió hechos");
    assert_eq!(
        export.core_memories.len(),
        N,
        "el export perdió memorias core"
    );

    let dir_b = TempDir::new().unwrap();
    let b = open(&dir_b).await;
    b.import(export).await.unwrap();
    assert_eq!(b.warm().count().await.unwrap() as usize, N);
    assert_eq!(b.cold().count_core(None).await.unwrap() as usize, N);
}

/// Importar dos veces el mismo export no puede duplicar nada. Es exactamente lo que pasa
/// en cada `mnemos sync pull`.
#[tokio::test]
async fn importing_twice_is_idempotent() {
    let dir_a = TempDir::new().unwrap();
    let a = open(&dir_a).await;
    a.learn_fact("user", "prefiere", "Rust").await.unwrap();
    a.put_core("identidad", "se llama Daniel", 0.95)
        .await
        .unwrap();
    let export = a.export().await.unwrap();

    let dir_b = TempDir::new().unwrap();
    let b = open(&dir_b).await;
    b.import(a.export().await.unwrap()).await.unwrap();
    let after_first = snapshot(&b).await;
    b.import(export).await.unwrap();

    assert_eq!(
        snapshot(&b).await,
        after_first,
        "el segundo import duplicó algo"
    );
}

/// **El ciclo completo de dos máquinas**, que es donde el borrado se rompía.
///
/// Antes de las lápidas, el export decía qué existe y nunca qué dejó de existir, así que
/// bastaba con que la otra máquina sincronizara para que lo borrado volviera. Aquí se
/// recorre el ciclo entero: A borra → A publica → B importa → B publica → A importa.
#[tokio::test]
async fn a_deletion_survives_a_full_sync_round_trip() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let a = open(&dir_a).await;
    let b = open(&dir_b).await;

    // A crea algo privado y lo comparte con B.
    let secret = a
        .put_core("secretos", "el gato se llama Pixel", 0.9)
        .await
        .unwrap();
    b.import(a.export().await.unwrap()).await.unwrap();
    assert_eq!(b.cold().list_core(None).await.unwrap().len(), 1);

    // A se arrepiente y lo borra.
    a.forget_core(&secret.id).await.unwrap();
    assert!(a.cold().list_core(None).await.unwrap().is_empty());

    // B sincroniza: tiene que enterarse del borrado, no solo de las altas.
    let report = b.import(a.export().await.unwrap()).await.unwrap();
    assert_eq!(report.deletions_applied, 1, "B no aplicó el borrado");
    assert!(
        b.cold().list_core(None).await.unwrap().is_empty(),
        "B conserva un recuerdo que A borró"
    );

    // Y B, al publicar, no puede devolvérselo a A.
    a.import(b.export().await.unwrap()).await.unwrap();
    assert!(
        a.cold().list_core(None).await.unwrap().is_empty(),
        "el recuerdo borrado resucitó al sincronizar de vuelta"
    );
}

/// Lo mismo con un hecho, y comprobando además que la lápida se **propaga**: una tercera
/// máquina que solo hable con B también tiene que enterarse.
#[tokio::test]
async fn tombstones_propagate_beyond_the_machine_that_deleted() {
    let (dir_a, dir_b, dir_c) = (
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
    );
    let (a, b, c) = (open(&dir_a).await, open(&dir_b).await, open(&dir_c).await);

    let fact = a.learn_fact("user", "vive_en", "Bogotá").await.unwrap();
    b.import(a.export().await.unwrap()).await.unwrap();
    c.import(b.export().await.unwrap()).await.unwrap();
    assert_eq!(c.warm().all().await.unwrap().len(), 1);

    a.forget_fact(&fact.id).await.unwrap();
    b.import(a.export().await.unwrap()).await.unwrap();
    // C nunca habla con A: solo puede enterarse si B reenvía la lápida.
    c.import(b.export().await.unwrap()).await.unwrap();

    assert!(
        c.warm().all().await.unwrap().is_empty(),
        "la lápida murió en B en vez de propagarse"
    );
}

/// Una lápida no puede borrar de más: solo mata lo que nombra.
#[tokio::test]
async fn tombstones_only_delete_what_they_name() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let a = open(&dir_a).await;
    let b = open(&dir_b).await;

    let doomed = a.learn_fact("user", "prueba", "efímero").await.unwrap();
    a.learn_fact("user", "se_llama", "Daniel").await.unwrap();
    a.forget_fact(&doomed.id).await.unwrap();

    b.learn_fact("otro", "hecho", "local de B").await.unwrap();
    b.import(a.export().await.unwrap()).await.unwrap();

    let left = b.warm().all().await.unwrap();
    assert_eq!(left.len(), 2, "sobreviven el de B y el que A conservó");
    assert!(left.iter().any(|f| f.object == "local de B"));
    assert!(left.iter().any(|f| f.object == "Daniel"));
}

/// Las lápidas caducan, y eso es una decisión con consecuencias: se documenta con un test
/// para que quien cambie el plazo vea qué está cambiando.
#[tokio::test]
async fn tombstones_are_pruned_after_the_retention_window() {
    let dir = TempDir::new().unwrap();
    let store = open(&dir).await;
    let fact = store.learn_fact("user", "prueba", "x").await.unwrap();
    store.forget_fact(&fact.id).await.unwrap();
    assert_eq!(mnemos::tombstone::count(store.pool()).await.unwrap(), 1);

    // Envejecer la lápida más allá de la ventana.
    sqlx::query("UPDATE tombstones SET deleted_at = ?1")
        .bind(chrono::Utc::now() - chrono::Duration::days(mnemos::tombstone::RETENTION_DAYS + 1))
        .execute(store.pool())
        .await
        .unwrap();

    assert_eq!(mnemos::tombstone::prune(store.pool()).await.unwrap(), 1);
    assert_eq!(mnemos::tombstone::count(store.pool()).await.unwrap(), 0);
}

// ─────────────────────────────────────────────────────────────────────────────
// 3. Lo valioso sobrevive a la jardinería
// ─────────────────────────────────────────────────────────────────────────────

/// El olvido es una feature, pero solo contra el ruido. Un hecho reciente y con confianza
/// alta tiene que sobrevivir a muchos ciclos de consolidación y decaimiento; si no, el
/// sistema se vacía solo y nadie se entera hasta que pregunta.
#[tokio::test]
async fn valuable_memories_survive_the_gardening() {
    let dir = TempDir::new().unwrap();
    let store = open(&dir).await;
    let keeper = store
        .learn_fact("user", "se_llama", "Daniel")
        .await
        .unwrap();
    store
        .put_core("identidad", "el usuario se llama Daniel", 1.0)
        .await
        .unwrap();

    let c = Consolidator::new(store.clone(), HeuristicSynthesizer);
    for _ in 0..25 {
        c.run_once().await.unwrap();
        store.decay_facts(false).await.unwrap();
    }

    let facts = store.warm().all().await.unwrap();
    assert!(
        facts.iter().any(|f| f.id == keeper.id),
        "el hecho reciente y confiable desapareció tras 25 ciclos de jardinería"
    );
    assert_eq!(
        store.cold().list_core(None).await.unwrap().len(),
        1,
        "la memoria core no puede evaporarse"
    );
}

/// La consolidación solo toca episodios **expirados**. Uno vivo aún no se ha destilado:
/// ni se archiva ni, por supuesto, desaparece.
#[tokio::test]
async fn consolidation_never_touches_live_episodes() {
    let dir = TempDir::new().unwrap();
    let store = open(&dir).await;

    let mut old = Episode::new("s1", Role::User, "my name is Daniel");
    old.created_at = chrono::Utc::now() - chrono::Duration::days(30);
    store.hot().append(old).await.unwrap();
    store
        .hot()
        .append(Episode::new("s1", Role::User, "esto es de ahora mismo"))
        .await
        .unwrap();

    Consolidator::new(store.clone(), HeuristicSynthesizer)
        .run_once()
        .await
        .unwrap();

    let all = store.hot().recent("s1", 50).await.unwrap();
    assert_eq!(all.len(), 2, "no se borra nada: el expirado se archiva");
    let live = all
        .iter()
        .find(|e| e.content == "esto es de ahora mismo")
        .unwrap();
    assert!(
        live.expires_at.is_some(),
        "el vivo sigue pendiente de destilar"
    );
    let archived = all.iter().find(|e| e.content.contains("Daniel")).unwrap();
    assert!(
        archived.expires_at.is_none(),
        "el destilado queda archivado"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// 4. Ninguna secuencia deja la base inutilizable
// ─────────────────────────────────────────────────────────────────────────────

/// Secuencias aleatorias de todo lo que un agente puede hacer, comprobando tras cada paso
/// que la base sigue viva y coherente. No busca un fallo concreto: busca la combinación
/// que a nadie se le ocurrió probar.
#[tokio::test]
async fn random_operation_sequences_keep_the_store_consistent() {
    for seed in [1u64, 7, 42, 1337, 90210] {
        let mut rng = Rng::new(seed);
        let dir = TempDir::new().unwrap();
        let store = open(&dir).await;
        let c = Consolidator::new(store.clone(), HeuristicSynthesizer);
        let mut forgotten: Vec<String> = Vec::new();

        for step in 0..60 {
            match rng.below(8) {
                0 => {
                    store
                        .learn_fact(
                            &format!("sujeto{}", rng.below(5)),
                            &format!("predicado{}", rng.below(5)),
                            &format!("objeto {step}"),
                        )
                        .await
                        .unwrap();
                }
                1 => {
                    store
                        .put_core("cat", &format!("memoria core {step}"), 0.5)
                        .await
                        .unwrap();
                }
                2 => {
                    let mut ep = Episode::new("s1", Role::User, format!("mensaje {step}"));
                    if rng.below(2) == 0 {
                        ep.created_at = chrono::Utc::now() - chrono::Duration::days(30);
                    }
                    store.hot().append(ep).await.unwrap();
                }
                3 => {
                    c.run_once().await.unwrap();
                }
                4 => {
                    store.decay_facts(false).await.unwrap();
                }
                5 => {
                    // Olvidar algo al azar, y anotarlo para comprobar que no reaparece.
                    let facts = store.warm().all().await.unwrap();
                    if !facts.is_empty() {
                        let victim = &facts[rng.below(facts.len())];
                        forgotten.push(victim.id.clone());
                        store.forget_fact(&victim.id).await.unwrap();
                    }
                }
                6 => {
                    let export = store.export().await.unwrap();
                    store.import(export).await.unwrap();
                }
                _ => {
                    store
                        .hybrid_search_facts(&format!("objeto {}", rng.below(60)), 5)
                        .await
                        .unwrap();
                }
            }

            // Invariantes tras cada paso.
            let stats = store.stats().await.unwrap();
            let facts = store.warm().all().await.unwrap();
            assert_eq!(
                stats.facts as usize,
                facts.len(),
                "semilla {seed}, paso {step}: el conteo no cuadra con las filas"
            );
            for id in &forgotten {
                assert!(
                    !facts.iter().any(|f| &f.id == id),
                    "semilla {seed}, paso {step}: reapareció un hecho olvidado ({id})"
                );
            }
        }

        // Y después de todo eso, la base tiene que poder reabrirse y leerse.
        drop(store);
        let reopened = open(&dir).await;
        reopened.stats().await.expect("la base quedó ilegible");
    }
}

/// **Un episodio que nadie destiló no se borra porque otro de su sesión sí.**
///
/// El invariante que faltaba, y el que más caro salía. El purgado agrupaba por sesión:
/// si UN episodio producía un hecho, se borraban todos los del lote. Con una sola sesión
/// —`default`, la de por defecto y la de producción— un «I prefer X» se llevaba por
/// delante todo lo demás que se hubiera dicho en la conversación.
///
/// `consolidation_never_purges_live_episodes` no lo veía porque prueba el otro eje (lo
/// no expirado), y el test del backlog en `integration.rs` tampoco: usa un sintetizador
/// que no destila **nada**, así que la lista de borrado sale vacía y el fallo no aparece.
/// Hace falta el caso mixto — algo se destila y algo no — que es justo el caso real.
#[tokio::test]
async fn consolidation_keeps_what_it_could_not_distill_even_when_it_distilled_something() {
    let dir = TempDir::new().unwrap();
    let store = open(&dir).await;

    // Mismo `session_id` a propósito: es donde estaba el fallo.
    let mut distillable = Episode::new("default", Role::User, "my name is Daniel");
    distillable.created_at = chrono::Utc::now() - chrono::Duration::days(30);
    distillable.expires_at = Some(chrono::Utc::now() - chrono::Duration::days(23));
    store.hot().append(distillable).await.unwrap();

    for texto in [
        "decidimos usar SQLite embebido en vez de Postgres por el coste",
        "la PWA se trabaja solo en develop, no tocar main",
    ] {
        let mut ep = Episode::new("default", Role::User, texto);
        ep.created_at = chrono::Utc::now() - chrono::Duration::days(30);
        ep.expires_at = Some(chrono::Utc::now() - chrono::Duration::days(23));
        store.hot().append(ep).await.unwrap();
    }

    let report = Consolidator::new(store.clone(), HeuristicSynthesizer)
        .run_once()
        .await
        .unwrap();

    assert_eq!(
        report.facts_created, 1,
        "el heurístico solo entiende uno de los tres"
    );
    assert_eq!(
        report.episodes_archived, 1,
        "solo se da por destilado el episodio que acabó dentro de un hecho"
    );
    assert_eq!(
        store.hot().undistilled_count().await.unwrap(),
        2,
        "los dos que el sintetizador no supo resumir siguen esperando un ciclo posterior"
    );

    let quedan = store.hot().recent("default", 50).await.unwrap();
    assert_eq!(quedan.len(), 3, "y ninguno de los tres se ha borrado");
    assert!(quedan.iter().any(|e| e.content.contains("SQLite")));
    assert!(quedan.iter().any(|e| e.content.contains("develop")));
}

/// Y la otra mitad del mismo arreglo: un hecho cita **el episodio que lo produjo**, no la
/// conversación entera. «Creo esto por [estos 40 mensajes]» no es una cita.
#[tokio::test]
async fn a_distilled_fact_cites_only_the_episode_it_came_from() {
    let dir = TempDir::new().unwrap();
    let store = open(&dir).await;

    for texto in [
        "my name is Daniel",
        "algo que el heurístico no entiende",
        "i prefer Rust",
    ] {
        let mut ep = Episode::new("default", Role::User, texto);
        ep.created_at = chrono::Utc::now() - chrono::Duration::days(30);
        ep.expires_at = Some(chrono::Utc::now() - chrono::Duration::days(23));
        store.hot().append(ep).await.unwrap();
    }

    Consolidator::new(store.clone(), HeuristicSynthesizer)
        .run_once()
        .await
        .unwrap();

    for f in store.warm().all().await.unwrap() {
        assert_eq!(
            f.source_episodes.len(),
            1,
            "«{} {} {}» cita {} episodios; el heurístico sabe exactamente cuál fue",
            f.subject,
            f.predicate,
            f.object,
            f.source_episodes.len()
        );
    }
}

/// Destilar no es borrar. Un hecho es un resumen, y el resumen pierde el matiz y el
/// porqué; la conversación original tiene que seguir existiendo después de destilarse,
/// para siempre, y sin volver a consolidarse en cada ciclo.
#[tokio::test]
async fn a_distilled_episode_is_archived_not_deleted() {
    let dir = TempDir::new().unwrap();
    let store = Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    })
    .await
    .unwrap();
    let mut ep = Episode::new("s1", Role::User, "I prefer tabs over spaces");
    ep.created_at = chrono::Utc::now() - chrono::Duration::days(30);
    // Creado hace 30 días: con el TTL por defecto (7) ya caducó y entra en el ciclo.
    store.hot().append(ep).await.unwrap();

    let first = Consolidator::new(store.clone(), HeuristicSynthesizer)
        .run_once()
        .await
        .unwrap();
    assert_eq!(first.facts_created, 1);
    assert_eq!(first.episodes_archived, 1);

    let kept = store.hot().recent("s1", 10).await.unwrap();
    assert_eq!(kept.len(), 1, "la conversación original debe seguir ahí");
    assert_eq!(kept[0].content, "I prefer tabs over spaces");
    assert!(kept[0].expires_at.is_none(), "archivado: ya no caduca");
    assert_eq!(store.hot().archived_count().await.unwrap(), 1);
    assert_eq!(store.hot().undistilled_count().await.unwrap(), 0);

    // Ni el siguiente ciclo lo vuelve a procesar, ni la purga explícita de lo expirado
    // se lo lleva.
    let second = Consolidator::new(store.clone(), HeuristicSynthesizer)
        .run_once()
        .await
        .unwrap();
    assert_eq!(second.episodes_processed, 0);
    assert_eq!(store.hot().purge_expired().await.unwrap(), 0);
    assert_eq!(store.hot().recent("s1", 10).await.unwrap().len(), 1);
}
