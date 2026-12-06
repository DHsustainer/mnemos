//! Receptor de hooks de agentes: convierte lo que pasa en una conversación en episodios.
//!
//! # Por qué existe
//!
//! Mnemos expone herramientas MCP para grabar (`mnemos_record_episode`), pero una
//! herramienta solo se usa si el modelo **decide** usarla. En la práctica eso significa
//! que no se usa: una instalación real pasó nueve días con cuatro servidores MCP
//! conectados y **cero episodios grabados**. Una memoria que depende de que alguien se
//! acuerde de alimentarla no es una memoria, es un cuaderno en un cajón.
//!
//! Los hooks de Claude Code son deterministas: se disparan en cada prompt y en cada fin de
//! turno, decida lo que decida el modelo. Este módulo traduce su payload a un episodio.
//!
//! # Lo que NO hace, a propósito
//!
//! - **No falla nunca hacia fuera.** Un hook de `UserPromptSubmit` que sale con código 2
//!   *bloquea el prompt del usuario*. Que Mnemos esté caído o la base bloqueada no puede
//!   costarle a nadie un mensaje: todo error va a stderr y el proceso sale con 0.
//! - **No graba comandos slash** (`/model`, `/clear`…): son manejo de la herramienta, no
//!   conocimiento.
//! - **No graba lo que hacen los subagentes** (`isSidechain`): es trabajo intermedio, y
//!   su resultado ya llega en la respuesta final del agente principal.

use serde_json::Value;

/// Techo por episodio. Una respuesta larga del asistente puede pasar de 30 000
/// caracteres; guardarla entera no aporta más al consolidador y engorda la capa Hot.
pub const MAX_EPISODE_CHARS: usize = 16_000;

/// Lo que hay que grabar, ya decidido.
#[derive(Debug, PartialEq, Eq)]
pub struct Capture {
    /// Sesión de Mnemos: una por conversación del agente, no la `default` compartida.
    /// Agrupar por conversación es lo que le da al consolidador contexto coherente.
    pub session: String,
    /// Etiqueta legible de la sesión: el directorio de trabajo, que dice de qué proyecto
    /// iba la conversación.
    pub label: Option<String>,
    pub role: &'static str,
    pub content: String,
}

/// Decide qué grabar a partir del payload JSON de un hook. `None` = nada que grabar, que
/// es una respuesta normal y no un error.
///
/// `read_transcript` se inyecta para poder probar sin ficheros reales.
pub fn capture_from_hook(
    payload: &Value,
    read_transcript: impl Fn(&str) -> Option<String>,
) -> Option<Capture> {
    let event = payload.get("hook_event_name")?.as_str()?;
    let session_id = payload.get("session_id")?.as_str()?;
    if session_id.is_empty() {
        return None;
    }
    let session = format!("claude-code:{session_id}");
    let label = payload
        .get("cwd")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let (role, raw) = match event {
        "UserPromptSubmit" => {
            let prompt = payload.get("prompt")?.as_str()?.trim();
            if prompt.starts_with('/') {
                return None;
            }
            ("user", prompt.to_string())
        }
        "Stop" => {
            // Versiones recientes mandan el último mensaje en el propio payload; las
            // anteriores solo dicen dónde está el transcript. Se aceptan las dos.
            let direct = payload
                .get("last_assistant_message")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let text = match direct {
                Some(t) => t,
                None => {
                    let path = payload.get("transcript_path")?.as_str()?;
                    last_assistant_turn(&read_transcript(path)?)?
                }
            };
            ("assistant", text)
        }
        _ => return None,
    };

    let content = clean(&raw)?;
    Some(Capture {
        session,
        label,
        role,
        content,
    })
}

/// El texto de la última respuesta del asistente en un transcript JSONL de Claude Code.
///
/// Una respuesta llega partida en varias entradas —pensamiento, llamadas a herramientas,
/// resultados, texto—, así que se recoge **todo el texto visible desde el último mensaje
/// real del usuario**: eso es lo que el usuario leyó como respuesta. Se descartan el
/// pensamiento (no es lo que se dijo), las llamadas a herramientas y todo lo de los
/// subagentes.
pub fn last_assistant_turn(transcript: &str) -> Option<String> {
    let mut texts: Vec<String> = Vec::new();
    for line in transcript.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry.get("isSidechain").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        let kind = entry.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let content = entry.get("message").and_then(|m| m.get("content"));
        match kind {
            "user" => {
                // Un resultado de herramienta también viaja como mensaje `user`, pero no
                // abre un turno nuevo: solo lo hace lo que escribió la persona.
                let is_real_prompt = match content {
                    Some(Value::String(_)) => true,
                    Some(Value::Array(blocks)) => blocks
                        .iter()
                        .any(|b| b.get("type").and_then(|t| t.as_str()) == Some("text")),
                    _ => false,
                };
                if is_real_prompt {
                    texts.clear();
                }
            }
            "assistant" => {
                if let Some(Value::Array(blocks)) = content {
                    for b in blocks {
                        if b.get("type").and_then(|t| t.as_str()) == Some("text") {
                            if let Some(t) = b.get("text").and_then(|t| t.as_str()) {
                                if !t.trim().is_empty() {
                                    texts.push(t.trim().to_string());
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if texts.is_empty() {
        None
    } else {
        Some(texts.join("\n\n"))
    }
}

/// Limpia y acota. `None` si no queda nada que merezca un episodio.
fn clean(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if t.chars().count() <= MAX_EPISODE_CHARS {
        return Some(t.to_string());
    }
    let mut cut: String = t.chars().take(MAX_EPISODE_CHARS).collect();
    cut.push_str("\n\n[… recortado por Mnemos]");
    Some(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn no_transcript(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn graba_el_prompt_del_usuario_en_su_propia_sesion() {
        let p = json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": "abc",
            "cwd": "/home/u/proyecto",
            "prompt": "  Decidimos usar SQLite en vez de Postgres  "
        });
        let c = capture_from_hook(&p, no_transcript).unwrap();
        assert_eq!(c.session, "claude-code:abc");
        assert_eq!(c.label.as_deref(), Some("/home/u/proyecto"));
        assert_eq!(c.role, "user");
        assert_eq!(c.content, "Decidimos usar SQLite en vez de Postgres");
    }

    #[test]
    fn los_comandos_slash_no_son_conocimiento() {
        let p = json!({"hook_event_name":"UserPromptSubmit","session_id":"a","prompt":"/model"});
        assert_eq!(capture_from_hook(&p, no_transcript), None);
    }

    #[test]
    fn un_prompt_vacio_no_graba_nada() {
        let p = json!({"hook_event_name":"UserPromptSubmit","session_id":"a","prompt":"   "});
        assert_eq!(capture_from_hook(&p, no_transcript), None);
    }

    #[test]
    fn stop_usa_el_mensaje_del_payload_si_viene() {
        let p = json!({
            "hook_event_name":"Stop","session_id":"a",
            "last_assistant_message":"Hecho: migrado a SQLite.",
            "transcript_path":"/no/se/lee"
        });
        let c = capture_from_hook(&p, |_| panic!("no debería leer el transcript")).unwrap();
        assert_eq!(c.role, "assistant");
        assert_eq!(c.content, "Hecho: migrado a SQLite.");
    }

    /// Una respuesta real, partida como la parte Claude Code: pensamiento, herramienta,
    /// resultado y dos bloques de texto. Solo el texto visible del último turno cuenta.
    #[test]
    fn stop_reconstruye_la_ultima_respuesta_desde_el_transcript() {
        let transcript = [
            json!({"type":"user","message":{"content":"primera pregunta"}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"respuesta vieja"}]}}),
            json!({"type":"user","message":{"content":[{"type":"text","text":"segunda pregunta"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"pienso…"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"Miro el código."}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash"}]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","content":"ok"}]}}),
            json!({"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"ruido de subagente"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"Listo: arreglado."}]}}),
        ]
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");

        let p = json!({"hook_event_name":"Stop","session_id":"a","transcript_path":"/t.jsonl"});
        let c = capture_from_hook(&p, |_| Some(transcript.clone())).unwrap();
        assert_eq!(c.content, "Miro el código.\n\nListo: arreglado.");
        assert!(
            !c.content.contains("respuesta vieja"),
            "solo el último turno"
        );
        assert!(
            !c.content.contains("pienso"),
            "el pensamiento no es lo que se dijo"
        );
        assert!(
            !c.content.contains("subagente"),
            "lo de los subagentes no cuenta"
        );
    }

    #[test]
    fn un_turno_sin_texto_visible_no_graba() {
        let t =
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Edit"}]}})
                .to_string();
        let p = json!({"hook_event_name":"Stop","session_id":"a","transcript_path":"/t"});
        assert_eq!(capture_from_hook(&p, |_| Some(t.clone())), None);
    }

    #[test]
    fn eventos_desconocidos_o_sin_sesion_se_ignoran() {
        assert_eq!(
            capture_from_hook(
                &json!({"hook_event_name":"PreToolUse","session_id":"a"}),
                no_transcript
            ),
            None
        );
        assert_eq!(
            capture_from_hook(
                &json!({"hook_event_name":"UserPromptSubmit","prompt":"hola"}),
                no_transcript
            ),
            None
        );
        assert_eq!(capture_from_hook(&json!("basura"), no_transcript), None);
    }

    #[test]
    fn un_mensaje_enorme_se_recorta_y_lo_dice() {
        let largo = "x".repeat(MAX_EPISODE_CHARS + 500);
        let p = json!({"hook_event_name":"UserPromptSubmit","session_id":"a","prompt":largo});
        let c = capture_from_hook(&p, no_transcript).unwrap();
        assert!(c.content.ends_with("[… recortado por Mnemos]"));
        assert!(c.content.chars().count() < MAX_EPISODE_CHARS + 50);
    }
}

/// `<cliente>:<sesión>`. Si la sesión ya trae ese prefijo no se duplica, y sin cliente se
/// deja tal cual.
pub fn qualified_session(client: Option<&str>, session: &str) -> String {
    match client.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) if !session.starts_with(&format!("{c}:")) => format!("{c}:{session}"),
        _ => session.to_string(),
    }
}

#[cfg(test)]
mod qualified_session_tests {
    use super::qualified_session;

    #[test]
    fn each_agent_gets_its_own_sessions() {
        assert_eq!(
            qualified_session(Some("opencode"), "ses_1"),
            "opencode:ses_1"
        );
        assert_eq!(
            qualified_session(Some("hermes"), "hermes:abc"),
            "hermes:abc"
        );
        assert_eq!(qualified_session(None, "default"), "default");
        assert_eq!(qualified_session(Some(" "), "x"), "x");
    }
}
