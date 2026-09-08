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
    observe(&s, "lenguaje", "Rust", &["ep2"]).await; // repetida: no debe duplicarse

    let t = s
        .user_model()
        .get(TraitKind::Preference, "lenguaje")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(t.evidence, vec!["ep1", "ep2", "ep3"]);
    assert_eq!(t.observations, 3);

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
