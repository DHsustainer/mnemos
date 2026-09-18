//! Las cuatro reglas del modelo de usuario, como tests.
//!
//! El roadmap las escribe como principios, y un principio que no falla cuando se
//! incumple es una declaración de intenciones. Aquí cada una tiene su test, y varios
//! están escritos para fallar si alguien "mejora" el sistema en la dirección cómoda:
//! aprender sin permiso, guardar un rasgo sin poder justificarlo, dejar que un rasgo se
//! fosilice, o dejar que el modelo se cuele en lo que se recupera.

use mnemos::user_model::{TraitKind, UserTrait};
use mnemos::{Fact, Mnemos, MnemosConfig, RecallOptions};
use tempfile::TempDir;

async fn store(dir: &TempDir) -> Mnemos {
    Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        ..Default::default()
    })
    .await
    .unwrap()
}

/// Un almacén con el aprendizaje ya encendido, que es lo que necesita casi todo test.
async fn learning(dir: &TempDir) -> Mnemos {
    let s = store(dir).await;
    s.user_model().set_learning_enabled(true).await.unwrap();
    s
}

fn ev(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

async fn observe(s: &Mnemos, key: &str, value: &str, evidence: &[&str]) -> Option<UserTrait> {
    s.user_model()
        .observe(
            TraitKind::Preference,
            key,
            value,
            &ev(evidence),
            "consolidator",
            0.5,
        )
        .await
        .unwrap()
}

// ─────────────────────────────────────────────────────────────────────────────
// Regla 2 — el modelo es del usuario: apagado de fábrica, y se puede apagar y borrar
// ─────────────────────────────────────────────────────────────────────────────

/// Lo primero, porque es lo que separa un second brain de la vigilancia: **una
/// instalación nueva no aprende nada de nadie**. Modelar a alguien se pide; no se
/// descubre semanas después que llevaba pasando.
#[tokio::test]
async fn el_aprendizaje_viene_apagado_de_fabrica() {
    let dir = TempDir::new().unwrap();
    let s = store(&dir).await;

    assert!(!s.user_model().learning_enabled().await.unwrap());
    assert!(
        observe(&s, "lenguaje", "Rust", &["f1"]).await.is_none(),
        "con el aprendizaje apagado, observar no puede crear nada"
    );
    assert_eq!(s.user_model().count().await.unwrap(), 0);
}

/// Y sobrevive a reabrir la base: el interruptor es un dato, no un estado en memoria que
/// se reinicie al arrancar en el modo cómodo.
#[tokio::test]
async fn el_interruptor_sobrevive_a_reabrir() {
    let dir = TempDir::new().unwrap();
    {
        let s = learning(&dir).await;
        assert!(s.user_model().learning_enabled().await.unwrap());
    }
    let s = store(&dir).await;
    assert!(s.user_model().learning_enabled().await.unwrap());

    s.user_model().set_learning_enabled(false).await.unwrap();
    drop(s);
    let s = store(&dir).await;
    assert!(!s.user_model().learning_enabled().await.unwrap());
}

/// Apagar el aprendizaje **no** borra lo aprendido, y borrar es una operación aparte.
/// Son dos decisiones distintas: mezclarlas le quitaría una al usuario.
#[tokio::test]
async fn apagar_no_borra_y_borrar_no_deja_restos() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    observe(&s, "lenguaje", "Rust", &["f1"]).await.unwrap();
    observe(&s, "editor", "Neovim", &["f2"]).await.unwrap();
    assert_eq!(s.user_model().count().await.unwrap(), 2);

    s.user_model().set_learning_enabled(false).await.unwrap();
    assert_eq!(
        s.user_model().count().await.unwrap(),
        2,
        "apagar el aprendizaje no puede borrar lo que ya se aprendió"
    );

    let borrados = s.user_model().clear().await.unwrap();
    assert_eq!(borrados, 2);
    assert_eq!(s.user_model().count().await.unwrap(), 0);
    assert!(s.user_model().list(None).await.unwrap().is_empty());
}

/// El usuario corrige, y su corrección no es una observación más: manda.
#[tokio::test]
async fn la_correccion_del_usuario_manda_sobre_lo_observado() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    for i in 0..5 {
        observe(&s, "lenguaje", "Python", &[&format!("f{i}")]).await;
    }
    let observado = s
        .user_model()
        .get(TraitKind::Preference, "lenguaje")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(observado.value, "Python");

    let corregido = s
        .user_model()
        .set_value(TraitKind::Preference, "lenguaje", "Rust")
        .await
        .unwrap();
    assert_eq!(corregido.value, "Rust");
    assert_eq!(corregido.confidence, 1.0);
    assert_eq!(corregido.source_agent, "user");
    assert_eq!(
        corregido.contradictions, 0,
        "el historial de lo que el sistema creía no puede seguir tirando del rasgo"
    );
    assert_eq!(
        s.user_model().count().await.unwrap(),
        1,
        "corregir actualiza el rasgo, no crea uno paralelo"
    );
}

#[tokio::test]
async fn se_puede_borrar_un_rasgo_suelto() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let t = observe(&s, "lenguaje", "Rust", &["f1"]).await.unwrap();
    observe(&s, "editor", "Neovim", &["f2"]).await.unwrap();

    s.user_model().forget(&t.id).await.unwrap();
    let quedan = s.user_model().list(None).await.unwrap();
    assert_eq!(quedan.len(), 1);
    assert_eq!(quedan[0].key, "editor");
}

// ─────────────────────────────────────────────────────────────────────────────
// Regla 1 — fiel con evidencia: sin citas no hay rasgo
// ─────────────────────────────────────────────────────────────────────────────

/// Un rasgo sin evidencia sería una opinión del sistema sobre alguien. No se guarda.
#[tokio::test]
async fn sin_evidencia_no_hay_rasgo() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let sin = s
        .user_model()
        .observe(
            TraitKind::Preference,
            "lenguaje",
            "Rust",
            &[],
            "consolidator",
            0.5,
        )
        .await
        .unwrap();
    assert!(
        sin.is_none(),
        "un rasgo sin nada que lo sustente no puede existir"
    );
    assert_eq!(s.user_model().count().await.unwrap(), 0);
}

/// La evidencia se acumula sin repetirse, y se puede enseñar. Es la prueba de fuego de la
/// regla 1: «creo esto por estas tres cosas».
#[tokio::test]
async fn la_evidencia_se_acumula_y_se_puede_explicar() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    observe(&s, "lenguaje", "Rust", &["ep1"]).await;
    observe(&s, "lenguaje", "Rust", &["ep2", "ep3"]).await;
    // Evidencia ya conocida: ni se duplica en la lista ni cuenta como observación nueva.
    // Volver a ver la misma prueba no es volver a observar el rasgo — es lo que hace que
    // el consolidador pueda repasar los mismos hechos cada hora sin inflar el modelo.
    observe(&s, "lenguaje", "Rust", &["ep2"]).await;

    let t = s
        .user_model()
        .get(TraitKind::Preference, "lenguaje")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(t.evidence, vec!["ep1", "ep2", "ep3"]);
    assert_eq!(
        t.observations, 2,
        "dos observaciones con pruebas nuevas, no tres llamadas"
    );

    let explicacion = t.explain();
    assert!(explicacion.contains("lenguaje"), "{explicacion}");
    assert!(explicacion.contains("Rust"), "{explicacion}");
    assert!(explicacion.contains("3 evidencias"), "{explicacion}");
}

/// Incluso la corrección del usuario se cita. Dejar la evidencia vacía rompería la regla
/// 1; heredar la del valor anterior sería atribuirle al usuario unas pruebas que no son
/// suyas.
#[tokio::test]
async fn la_correccion_tambien_cita_su_origen() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    observe(&s, "lenguaje", "Python", &["ep-viejo"]).await;
    let t = s
        .user_model()
        .set_value(TraitKind::Preference, "lenguaje", "Rust")
        .await
        .unwrap();

    assert_eq!(t.evidence.len(), 1);
    assert!(t.evidence[0].starts_with("user-edit:"), "{:?}", t.evidence);
    assert!(
        !t.evidence.iter().any(|e| e == "ep-viejo"),
        "la corrección no puede apropiarse de las pruebas del valor anterior"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Regla 3 — corregible: la evidencia contraria pesa, y no fosiliza
// ─────────────────────────────────────────────────────────────────────────────

/// Repetir lo mismo sube la confianza; contradecirlo la baja. Y baja más rápido de lo que
/// sube: equivocarse sobre alguien tiene que salir más barato de deshacer que de
/// mantener.
#[tokio::test]
async fn observar_sube_la_confianza_y_contradecir_la_baja_mas_rapido() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;

    let t = observe(&s, "lenguaje", "Rust", &["e1"]).await.unwrap();
    let inicial = t.confidence;
    let t = observe(&s, "lenguaje", "Rust", &["e2"]).await.unwrap();
    let subida = t.confidence - inicial;
    assert!(subida > 0.0, "repetir lo observado tiene que reforzarlo");

    let antes = t.confidence;
    let t = observe(&s, "lenguaje", "Python", &["e3"]).await.unwrap();
    let bajada = antes - t.confidence;
    assert!(
        bajada > subida,
        "una contradicción ({bajada:.2}) tiene que pesar más que una confirmación ({subida:.2})"
    );
    assert_eq!(t.contradictions, 1);
}

/// Una observación suelta no derriba lo visto muchas veces — pero la insistencia sí. Es
/// la diferencia entre no fosilizar y ser voluble.
#[tokio::test]
async fn una_contradiccion_no_derriba_lo_muy_observado_pero_la_insistencia_si() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    for i in 0..8 {
        observe(&s, "editor", "Neovim", &[&format!("e{i}")]).await;
    }
    let t = observe(&s, "editor", "VS Code", &["c1"]).await.unwrap();
    assert_eq!(t.value, "Neovim", "una sola contradicción no puede mandar");
    assert_eq!(t.contradictions, 1);

    let mut valor = t.value;
    for i in 0..6 {
        if let Some(t) = observe(&s, "editor", "VS Code", &[&format!("c{i}")]).await {
            valor = t.value;
        }
    }
    assert_eq!(
        valor, "VS Code",
        "insistir con evidencia nueva tiene que acabar cambiando el rasgo"
    );
}

/// Cuando ya no se sostiene, se abandona. Es preferible no saber a sostener algo falso:
/// un rasgo equivocado con confianza baja sigue ensuciando el ranking.
#[tokio::test]
async fn un_rasgo_que_deja_de_sostenerse_se_abandona() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    observe(&s, "so", "Windows", &["e1"]).await.unwrap();

    // Contradicciones con valores distintos entre sí: nada que reforzar, todo que restar.
    for i in 0..12 {
        observe(&s, "so", &format!("otro-{i}"), &[&format!("c{i}")]).await;
    }
    let t = s
        .user_model()
        .get(TraitKind::Preference, "so")
        .await
        .unwrap();
    if let Some(t) = t {
        assert!(
            t.confidence >= mnemos::user_model::ABANDON_BELOW,
            "si sobrevive, tiene que ser porque se sostiene: {:.2}",
            t.confidence
        );
    }
}

/// La evidencia que contradijo también queda citada. Un rasgo cuya historia solo guarda
/// lo que le da la razón no es inspeccionable.
#[tokio::test]
async fn la_evidencia_contraria_tambien_queda_citada() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    observe(&s, "lenguaje", "Rust", &["a-favor"]).await;
    let t = observe(&s, "lenguaje", "Go", &["en-contra"]).await.unwrap();
    assert!(t.evidence.contains(&"a-favor".to_string()));
    assert!(
        t.evidence.contains(&"en-contra".to_string()),
        "lo que contradijo el rasgo forma parte de su historia: {:?}",
        t.evidence
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Regla 4 — neutral: el modelo ordena, nunca es lo devuelto
// ─────────────────────────────────────────────────────────────────────────────

/// El test que impide el fallo más grave imaginable en esta capa: que un rasgo aparezca
/// como si fuera un recuerdo. Los rasgos sirven para ordenar lo que se recupera; nunca
/// son ellos lo recuperado.
#[tokio::test]
async fn el_modelo_de_usuario_no_se_cuela_en_ningun_recall() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;

    s.upsert_fact(Fact::new("user", "usa", "SQLite a diario"))
        .await
        .unwrap();
    s.put_core("entorno", "trabaja en Linux", 0.9)
        .await
        .unwrap();
    // Un rasgo con un valor inconfundible: si aparece en algún resultado, se ve.
    s.user_model()
        .observe(
            TraitKind::Preference,
            "lenguaje",
            "RASGO_QUE_NO_DEBE_SALIR",
            &ev(&["e1"]),
            "consolidator",
            0.9,
        )
        .await
        .unwrap();

    let opts = RecallOptions {
        k: 20,
        touch: false,
        ..Default::default()
    };
    let mut textos: Vec<String> = Vec::new();
    for q in ["lenguaje", "RASGO_QUE_NO_DEBE_SALIR", "preferencia", "usa"] {
        textos.extend(
            s.recall_facts(q, &opts)
                .await
                .unwrap()
                .hits
                .into_iter()
                .map(|h| h.text),
        );
        textos.extend(
            s.recall_core(q, &opts)
                .await
                .unwrap()
                .hits
                .into_iter()
                .map(|h| h.text),
        );
        textos.extend(
            s.hybrid_search_facts(q, 20)
                .await
                .unwrap()
                .into_iter()
                .map(|h| h.text),
        );
        textos.extend(
            s.hybrid_search_core(q, 20)
                .await
                .unwrap()
                .into_iter()
                .map(|h| h.text),
        );
        textos.extend(
            s.warm()
                .search(&["lenguaje".into()], 20)
                .await
                .unwrap()
                .into_iter()
                .map(|f| f.object),
        );
    }
    assert!(
        !textos.iter().any(|t| t.contains("RASGO_QUE_NO_DEBE_SALIR")),
        "un rasgo del modelo apareció como si fuera un recuerdo: {textos:?}"
    );
}

/// Y tampoco sale por el export, que es lo que se sincroniza entre máquinas y lo que
/// alguien puede acabar leyendo. Que el modelo no viaje solo es parte de que sea suyo.
#[tokio::test]
async fn el_modelo_no_viaja_en_el_export() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    s.user_model()
        .observe(
            TraitKind::Preference,
            "lenguaje",
            "RASGO_QUE_NO_DEBE_SALIR",
            &ev(&["e1"]),
            "consolidator",
            0.9,
        )
        .await
        .unwrap();

    let dump = serde_json::to_string(&s.export().await.unwrap()).unwrap();
    assert!(
        !dump.contains("RASGO_QUE_NO_DEBE_SALIR"),
        "el modelo de usuario no puede salir en un export sin pedirlo"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// Lo observable, no lo supuesto
// ─────────────────────────────────────────────────────────────────────────────

/// Los tres tipos son observables desde fuera, y cada uno guarda su clave por separado:
/// «lenguaje» como preferencia y «lenguaje» como entidad son cosas distintas.
#[tokio::test]
async fn los_tipos_no_se_pisan_entre_si() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let um = s.user_model();
    for kind in [TraitKind::Preference, TraitKind::Entity, TraitKind::Pattern] {
        um.observe(kind, "mnemos", &format!("{kind:?}"), &ev(&["e1"]), "c", 0.5)
            .await
            .unwrap();
    }
    assert_eq!(um.count().await.unwrap(), 3);
    assert_eq!(um.list(Some(TraitKind::Entity)).await.unwrap().len(), 1);
    assert_eq!(
        um.get(TraitKind::Entity, "mnemos")
            .await
            .unwrap()
            .unwrap()
            .value,
        "Entity"
    );
}

/// El modelo se lista por confianza: lo más sostenido primero, que es el orden en el que
/// tiene sentido enseñárselo a alguien.
#[tokio::test]
async fn el_modelo_se_lista_por_confianza() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    observe(&s, "poco_visto", "a", &["e1"]).await;
    for i in 0..4 {
        observe(&s, "muy_visto", "b", &[&format!("e{i}")]).await;
    }
    let l = s.user_model().list(None).await.unwrap();
    assert_eq!(l[0].key, "muy_visto");
    assert!(l[0].confidence > l[1].confidence);
}

/// Con cifrado activo, el valor del rasgo no puede quedar en claro en el fichero: es
/// contenido personal como cualquier otro.
#[tokio::test]
async fn el_valor_del_rasgo_se_cifra_como_todo_lo_demas() {
    let dir = TempDir::new().unwrap();
    let key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let s = Mnemos::open(MnemosConfig {
        data_dir: dir.path().to_path_buf(),
        embedding_dim: 64,
        encryption_key: Some(key.into()),
        ..Default::default()
    })
    .await
    .unwrap();
    s.user_model().set_learning_enabled(true).await.unwrap();
    s.user_model()
        .observe(
            TraitKind::Preference,
            "lenguaje",
            "VALOR_EN_CLARO",
            &ev(&["e1"]),
            "c",
            0.9,
        )
        .await
        .unwrap();

    // Se lee bien a través del store…
    let t = s
        .user_model()
        .get(TraitKind::Preference, "lenguaje")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(t.value, "VALOR_EN_CLARO");

    // …y no aparece en crudo en el fichero.
    let raw: String = sqlx::query_scalar("SELECT trait_value FROM user_traits LIMIT 1")
        .fetch_one(s.pool())
        .await
        .unwrap();
    assert_ne!(raw, "VALOR_EN_CLARO", "el valor quedó en claro en la base");
}

// ─────────────────────────────────────────────────────────────────────────────
// Extracción: de hechos a rasgos, sin inventar
// ─────────────────────────────────────────────────────────────────────────────

use mnemos::user_model::ENTITY_MIN_MENTIONS;

/// Siembra hechos y devuelve los que quedaron guardados (con sus ids reales).
async fn seed(s: &Mnemos, facts: Vec<Fact>) -> Vec<Fact> {
    let mut out = Vec::new();
    for f in facts {
        out.push(s.upsert_fact(f).await.unwrap());
    }
    out
}

fn fact_ep(subject: &str, predicate: &str, object: &str, ep: &str) -> Fact {
    let mut f = Fact::new(subject, predicate, object);
    f.source_episodes.push(ep.to_string());
    f
}

/// Lo básico: un hecho sobre el usuario con predicado de preferencia se convierte en
/// rasgo, citando el hecho **y** los episodios que lo produjeron.
#[tokio::test]
async fn extrae_preferencias_del_usuario_citando_su_origen() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let facts = seed(
        &s,
        vec![fact_ep("user", "prefiere_lenguaje", "Rust", "ep-42")],
    )
    .await;

    let r = s.user_model().extract_from_facts(&facts).await.unwrap();
    assert_eq!(r.preferences, 1);

    let t = s
        .user_model()
        .get(TraitKind::Preference, "prefiere_lenguaje")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(t.value, "Rust");
    assert!(
        t.evidence.contains(&facts[0].id),
        "tiene que citar el hecho"
    );
    assert!(
        t.evidence.contains(&"ep-42".to_string()),
        "y el episodio que lo produjo: {:?}",
        t.evidence
    );
}

/// Solo se aprende **sobre el usuario**. Un hecho sobre un tercero es información, no un
/// rasgo suyo, y confundirlos sería empezar a modelar a gente que no ha pedido nada.
#[tokio::test]
async fn no_aprende_preferencias_de_terceros() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let facts = seed(
        &s,
        vec![
            fact_ep("colega", "prefiere_lenguaje", "Go", "ep1"),
            fact_ep("user", "prefiere_lenguaje", "Rust", "ep2"),
        ],
    )
    .await;
    s.user_model().extract_from_facts(&facts).await.unwrap();

    let t = s
        .user_model()
        .get(TraitKind::Preference, "prefiere_lenguaje")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        t.value, "Rust",
        "la preferencia del colega no puede ser la del usuario"
    );
    assert_eq!(t.observations, 1);
}

/// El error que el diseño evita: con un predicado genérico, dos preferencias distintas no
/// pueden contradecirse entre sí. «Prefiere café» y «prefiere Rust» no se pelean.
#[tokio::test]
async fn dos_preferencias_genericas_distintas_no_se_contradicen() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let facts = seed(
        &s,
        vec![
            fact_ep("user", "prefers", "café por la mañana", "ep1"),
            fact_ep("user", "prefers", "Rust sobre Python", "ep2"),
        ],
    )
    .await;
    s.user_model().extract_from_facts(&facts).await.unwrap();

    let prefs = s
        .user_model()
        .list(Some(TraitKind::Preference))
        .await
        .unwrap();
    assert_eq!(
        prefs.len(),
        2,
        "cada preferencia genérica es su propio rasgo: {prefs:?}"
    );
    assert!(prefs.iter().all(|t| t.contradictions == 0), "{prefs:?}");
}

/// Pero un predicado **con tema** sí puede contradecirse: es el mismo hueco con dos
/// respuestas, y ahí la contradicción es real.
#[tokio::test]
async fn un_predicado_con_tema_si_admite_contradiccion() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let facts = seed(
        &s,
        vec![
            fact_ep("user", "prefiere_editor", "Neovim", "ep1"),
            fact_ep("user", "prefiere_editor", "VS Code", "ep2"),
        ],
    )
    .await;
    // El upsert de Warm deduplica por (subject, predicate), así que el segundo hecho
    // sustituye al primero: se extrae de los dos por separado para ver el conflicto.
    s.user_model()
        .extract_from_facts(&facts[..1])
        .await
        .unwrap();
    s.user_model()
        .extract_from_facts(&facts[1..])
        .await
        .unwrap();

    let t = s
        .user_model()
        .get(TraitKind::Preference, "prefiere_editor")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        t.contradictions, 1,
        "mismo tema, respuesta distinta: eso sí es un conflicto"
    );
}

/// Lo que no está en el vocabulario se ignora. Un falso positivo aquí no es un resultado
/// peor: es el sistema atribuyéndole a alguien algo que no ha dicho.
#[tokio::test]
async fn los_predicados_fuera_del_vocabulario_se_ignoran() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let facts = seed(
        &s,
        vec![
            fact_ep("user", "estuvo_en", "una reunión larga", "ep1"),
            fact_ep("user", "parece", "cansado", "ep2"),
            fact_ep("user", "es", "impaciente", "ep3"),
        ],
    )
    .await;
    let r = s.user_model().extract_from_facts(&facts).await.unwrap();
    assert_eq!(
        r.preferences, 0,
        "«parece cansado» no es una preferencia observable"
    );
    assert_eq!(s.user_model().count().await.unwrap(), 0);
    assert_eq!(r.skipped, 3);
}

/// Una entidad recurrente necesita aparecer en varios hechos distintos. Con menos,
/// cualquier nombre citado de pasada se convertiría en «uno de sus proyectos».
#[tokio::test]
async fn una_entidad_necesita_varias_menciones() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let mut facts = Vec::new();
    for i in 0..ENTITY_MIN_MENTIONS {
        facts.push(fact_ep(
            "mnemos",
            &format!("tiene_{i}"),
            "algo",
            &format!("ep{i}"),
        ));
    }
    facts.push(fact_ep("proyecto_fugaz", "se_menciono", "una vez", "epx"));
    let facts = seed(&s, facts).await;

    let r = s.user_model().extract_from_facts(&facts).await.unwrap();
    assert_eq!(r.entities, 1, "solo la que se repite");

    let ents = s.user_model().list(Some(TraitKind::Entity)).await.unwrap();
    assert_eq!(ents.len(), 1);
    assert_eq!(ents[0].value, "mnemos");
    assert!(
        s.user_model()
            .get(TraitKind::Entity, "proyecto_fugaz")
            .await
            .unwrap()
            .is_none(),
        "una sola mención no hace una entidad recurrente"
    );
}

/// Un hecho con muchos episodios citados no es lo mismo que muchas menciones. Tres
/// pruebas de lo mismo son una mención con tres pruebas.
#[tokio::test]
async fn un_hecho_muy_citado_no_se_disfraza_de_entidad_recurrente() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let mut f = Fact::new("hermes", "es", "un proyecto anterior");
    for i in 0..6 {
        f.source_episodes.push(format!("ep{i}"));
    }
    let facts = seed(&s, vec![f]).await;

    let r = s.user_model().extract_from_facts(&facts).await.unwrap();
    assert_eq!(
        r.entities, 0,
        "un solo hecho no es una entidad recurrente por muy citado que esté"
    );
}

/// **Idempotencia**, que aquí no es elegancia sino corrección: el consolidador corre cada
/// hora sobre los mismos hechos. Sin esto, un rasgo llegaría a confianza máxima por el
/// paso del tiempo en vez de por haberse observado más veces.
#[tokio::test]
async fn repasar_los_mismos_hechos_no_infla_el_modelo() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let facts = seed(&s, vec![fact_ep("user", "prefiere_so", "Linux", "ep1")]).await;

    s.user_model().extract_from_facts(&facts).await.unwrap();
    let primera = s
        .user_model()
        .get(TraitKind::Preference, "prefiere_so")
        .await
        .unwrap()
        .unwrap();

    for _ in 0..10 {
        s.user_model().extract_from_facts(&facts).await.unwrap();
    }
    let despues = s
        .user_model()
        .get(TraitKind::Preference, "prefiere_so")
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        despues.observations, primera.observations,
        "diez pasadas, una observación"
    );
    assert_eq!(despues.confidence, primera.confidence);
    assert_eq!(despues.evidence.len(), primera.evidence.len());
}

/// Un hecho marcado para revisión ya no se sostiene solo; no puede sostener además un
/// rasgo.
#[tokio::test]
async fn un_hecho_dudoso_no_sostiene_un_rasgo() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let mut f = fact_ep("user", "prefiere_lenguaje", "Rust", "ep1");
    f.needs_review = true;
    let facts = vec![f];

    let r = s.user_model().extract_from_facts(&facts).await.unwrap();
    assert_eq!(r.preferences, 0);
    assert_eq!(s.user_model().count().await.unwrap(), 0);
}

/// Y la regla 2 manda también aquí: con el aprendizaje apagado, la extracción mira y no
/// escribe nada. Lo dice en el informe en vez de fingir que trabajó.
#[tokio::test]
async fn con_el_aprendizaje_apagado_la_extraccion_no_escribe() {
    let dir = TempDir::new().unwrap();
    let s = store(&dir).await; // sin encender
    let facts = seed(
        &s,
        vec![fact_ep("user", "prefiere_lenguaje", "Rust", "ep1")],
    )
    .await;

    let r = s.user_model().extract_from_facts(&facts).await.unwrap();
    assert!(r.learning_disabled);
    assert_eq!(r.preferences, 0);
    assert_eq!(s.user_model().count().await.unwrap(), 0);
}

// Los dos fallos que solo aparecieron al usar el extractor de verdad desde el CLI, y que
// ningún test cubría. El primero se comía la corrección del usuario; el segundo, la
// idempotencia en cuanto la observación contradecía en vez de confirmar.

/// **La corrección del usuario no la pisa un observador automático.** Corregir a mano y
/// que el sistema te lo deshaga en la siguiente pasada convertiría «el modelo es tuyo» en
/// una frase de folleto.
#[tokio::test]
async fn el_extractor_no_deshace_una_correccion_del_usuario() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    let facts = seed(
        &s,
        vec![fact_ep("user", "prefiere_editor", "Neovim", "ep1")],
    )
    .await;
    s.user_model().extract_from_facts(&facts).await.unwrap();

    s.user_model()
        .set_value(TraitKind::Preference, "prefiere_editor", "Helix")
        .await
        .unwrap();

    // Veinte pasadas del extractor sobre el hecho que dice lo contrario.
    for _ in 0..20 {
        s.user_model().extract_from_facts(&facts).await.unwrap();
    }

    let t = s
        .user_model()
        .get(TraitKind::Preference, "prefiere_editor")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        t.value, "Helix",
        "el extractor deshizo la corrección del usuario"
    );
    assert_eq!(t.source_agent, "user", "y encima se apropió del rasgo");
}

/// **La idempotencia vale también cuando la observación contradice.** Sin esto, repasar
/// el mismo hecho cada hora resta confianza hasta voltear el rasgo: el sistema cambiaría
/// de opinión por el paso del tiempo, no por evidencia nueva.
#[tokio::test]
async fn repasar_una_contradiccion_conocida_no_la_cuenta_dos_veces() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    // Ocho observaciones: el rasgo llega arriba del todo. Con tres (confianza 0,7) una
    // sola contradicción ya lo voltea legítimamente, y entonces el test no mediría el
    // repaso sino el volteo — que es correcto y ya lo cubre otro test.
    for i in 0..8 {
        observe(&s, "so", "Linux", &[&format!("e{i}")]).await;
    }
    let t = observe(&s, "so", "Windows", &["contra-1"]).await.unwrap();
    assert_eq!(t.contradictions, 1);
    let conf = t.confidence;

    // La misma contradicción, con la misma prueba, veinte veces.
    for _ in 0..20 {
        observe(&s, "so", "Windows", &["contra-1"]).await;
    }
    let t = s
        .user_model()
        .get(TraitKind::Preference, "so")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(t.contradictions, 1, "una prueba, una contradicción");
    assert_eq!(
        t.confidence, conf,
        "y la confianza no se erosiona por repasar"
    );
    assert_eq!(t.value, "Linux");
}

// ─────────────────────────────────────────────────────────────────────────────
// El pago: el modelo ordena, y hay que demostrar que eso mejora algo
// ─────────────────────────────────────────────────────────────────────────────

use mnemos::user_model::personalize;
use mnemos::SemHit;

fn hit(id: &str, text: &str, score: f32) -> SemHit {
    SemHit {
        id: id.into(),
        text: text.into(),
        payload: None,
        score,
        source_agent: String::new(),
        source_session: None,
        trust_level: 0.0,
    }
}

fn trait_of(kind: TraitKind, key: &str, value: &str, confidence: f32) -> UserTrait {
    // Sin depender de `chrono` en los tests: la fecha da igual, solo tiene que existir.
    let now = Fact::new("t", "t", "t").created_at;
    UserTrait {
        id: format!("t-{key}"),
        kind,
        key: key.into(),
        value: value.into(),
        confidence,
        observations: 1,
        contradictions: 0,
        evidence: vec!["e1".into()],
        source_agent: "extractor".into(),
        trust_level: 0.8,
        created_at: now,
        updated_at: now,
    }
}

/// **La regla 4, como invariante mecánico.** Personalizar reordena y nada más: los mismos
/// ids entran y salen. Si algún día alguien hace que el modelo aporte candidatos, esto
/// falla antes de que llegue a un usuario.
#[tokio::test]
async fn personalizar_reordena_pero_nunca_anade_ni_quita() {
    let hits = vec![
        hit("a", "algo sobre mnemos", 0.02),
        hit("b", "algo sobre otra cosa", 0.019),
        hit("c", "algo sobre Rust", 0.018),
    ];
    let traits = vec![
        trait_of(TraitKind::Entity, "mnemos", "mnemos", 1.0),
        trait_of(TraitKind::Preference, "lenguaje", "Rust", 1.0),
        // Un rasgo que no casa con ninguna memoria: no puede materializar nada.
        trait_of(TraitKind::Entity, "fantasma", "fantasma", 1.0),
    ];
    let out = personalize(&hits, &traits);

    let mut antes: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
    let mut despues: Vec<&str> = out.iter().map(|h| h.id.as_str()).collect();
    antes.sort();
    despues.sort();
    assert_eq!(
        antes, despues,
        "personalizar no puede cambiar el conjunto de resultados"
    );
    assert_eq!(out.len(), hits.len());
}

/// El pago concreto: entre resultados parecidos, gana el que habla de algo que está en el
/// modelo del usuario. Es el caso de la consulta ambigua — «el proyecto» —, que es donde
/// saber con quién hablas cambia la respuesta.
#[tokio::test]
async fn el_modelo_desempata_entre_resultados_parecidos() {
    let hits = vec![
        hit("otro", "el proyecto de la empresa vecina", 0.0165),
        hit("suyo", "el proyecto mnemos, motor de memoria", 0.0160),
    ];
    assert_eq!(
        personalize(&hits, &[])[0].id,
        "otro",
        "sin modelo, gana el score"
    );

    let traits = vec![trait_of(TraitKind::Entity, "mnemos", "mnemos", 0.9)];
    let out = personalize(&hits, &traits);
    assert_eq!(
        out[0].id, "suyo",
        "con el modelo, entre dos resultados casi iguales gana el que le importa"
    );
}

/// Y el límite, que es igual de importante: **la preferencia inclina, no decide**. Un
/// resultado claramente mejor no lo derriba un rasgo, por confiable que sea. Sin este
/// tope, personalizar dejaría de mejorar el recall para empezar a sustituirlo.
#[tokio::test]
async fn un_rasgo_no_derriba_a_un_ganador_claro() {
    let hits = vec![
        hit("clarisimo", "respuesta exacta a la consulta", 0.030),
        hit("flojo", "menciona mnemos de pasada", 0.012),
    ];
    let traits = vec![trait_of(TraitKind::Entity, "mnemos", "mnemos", 1.0)];
    let out = personalize(&hits, &traits);
    assert_eq!(
        out[0].id, "clarisimo",
        "un rasgo no puede tumbar a un resultado que gana por el doble"
    );
}

/// Un indicio no le cambia los resultados a nadie: por debajo del umbral de confianza el
/// rasgo no toca el ranking.
#[tokio::test]
async fn un_rasgo_poco_confiable_no_toca_el_ranking() {
    let hits = vec![
        hit("a", "el proyecto de la empresa vecina", 0.0165),
        hit("b", "el proyecto mnemos", 0.0160),
    ];
    let flojo = vec![trait_of(TraitKind::Entity, "mnemos", "mnemos", 0.3)];
    assert_eq!(personalize(&hits, &flojo)[0].id, "a");
}

/// Sin rasgos, personalizar es la identidad. Es lo que garantiza que activar la opción en
/// una instalación sin modelo no cambie absolutamente nada.
#[tokio::test]
async fn sin_modelo_el_ranking_no_se_toca() {
    let hits = vec![
        hit("a", "uno", 0.03),
        hit("b", "dos", 0.02),
        hit("c", "tres", 0.01),
    ];
    let out = personalize(&hits, &[]);
    let ids: Vec<&str> = out.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, vec!["a", "b", "c"]);
}

/// De punta a punta contra la base: con `personalize` apagado el recall es idéntico, y
/// encendido cambia el orden — sin cambiar el conjunto.
#[tokio::test]
async fn el_recall_personalizado_reordena_de_verdad() {
    let dir = TempDir::new().unwrap();
    let s = learning(&dir).await;
    s.upsert_fact(Fact::new(
        "proyecto_vecino",
        "es",
        "el proyecto de la empresa vecina",
    ))
    .await
    .unwrap();
    s.upsert_fact(Fact::new(
        "mnemos",
        "es",
        "el proyecto mnemos, un motor de memoria",
    ))
    .await
    .unwrap();
    s.user_model()
        .observe(
            TraitKind::Entity,
            "mnemos",
            "mnemos",
            &ev(&["e1"]),
            "extractor",
            0.9,
        )
        .await
        .unwrap();

    let plano = RecallOptions {
        k: 5,
        touch: false,
        ..Default::default()
    };
    let personal = RecallOptions {
        k: 5,
        touch: false,
        personalize: true,
        ..Default::default()
    };

    let a = s.recall_facts("el proyecto", &plano).await.unwrap().hits;
    let b = s.recall_facts("el proyecto", &personal).await.unwrap().hits;

    let mut ids_a: Vec<String> = a.iter().map(|h| h.id.clone()).collect();
    let mut ids_b: Vec<String> = b.iter().map(|h| h.id.clone()).collect();
    ids_a.sort();
    ids_b.sort();
    assert_eq!(
        ids_a, ids_b,
        "el conjunto recuperado tiene que ser el mismo"
    );
    assert!(
        b[0].text.contains("mnemos"),
        "con el modelo encendido, lo suyo va primero: {:?}",
        b.iter().map(|h| &h.text).collect::<Vec<_>>()
    );
}

/// Con el aprendizaje encendido, la consolidación alimenta el modelo sola. Antes, un
/// aprendizaje "encendido" no aprendía nada a menos que alguien ejecutara
/// `mnemos model learn` a mano.
#[tokio::test]
async fn la_consolidacion_alimenta_el_modelo_si_esta_encendido() {
    use mnemos::consolidator::{Consolidator, HeuristicSynthesizer};
    use mnemos::{Episode, Role};

    for encendido in [true, false] {
        let dir = TempDir::new().unwrap();
        let s = store(&dir).await;
        s.user_model()
            .set_learning_enabled(encendido)
            .await
            .unwrap();

        let mut ep = Episode::new("default", Role::User, "i prefer Rust over Python");
        ep.created_at = chrono::Utc::now() - chrono::Duration::days(30);
        ep.expires_at = Some(chrono::Utc::now() - chrono::Duration::days(23));
        s.hot().append(ep).await.unwrap();

        Consolidator::new(s.clone(), HeuristicSynthesizer)
            .run_once()
            .await
            .unwrap();

        let n = s.user_model().count().await.unwrap();
        if encendido {
            assert_eq!(
                n, 1,
                "encendido, el hecho destilado tiene que llegar al modelo"
            );
        } else {
            assert_eq!(
                n, 0,
                "apagado, la consolidación no puede aprender nada del usuario"
            );
        }
    }
}
