//! Nada de secretos en la memoria.
//!
//! Regla del producto: **Mnemos no guarda claves, contraseñas ni tokens.** Cuando hacen
//! falta, se piden. Una memoria que lo recuerda todo —y desde que los hooks graban cada
//! conversación, lo recuerda todo— se convierte en el sitio más valioso de la máquina
//! para robar, y guardar una contraseña ahí no le ahorra nada a nadie: la próxima vez se
//! pide y ya.
//!
//! Se aplica **en la frontera de escritura** de cada almacén (Hot, Warm, Cold, grafo,
//! modelo de usuario y vectores), no en quien llama. Así ningún camino —hooks, MCP, API
//! HTTP, segundo cerebro, consolidación, import— puede colar un secreto, incluidos los que
//! se escriban mañana.
//!
//! # Qué se considera secreto
//!
//! 1. **Formatos inconfundibles**, siempre: bloques de clave privada, JWT, claves de
//!    OpenAI/Anthropic, GitHub, AWS, Google, Slack, Stripe, SendGrid, tokens `Bearer`, y
//!    la contraseña dentro de una URL (`postgres://user:CONTRASEÑA@host`).
//! 2. **Asignaciones** (`password: …`, `API_KEY=…`, «la contraseña es …»), salvo que el
//!    valor sea claramente un marcador de posición: `$API_KEY`, `<tu-clave>`,
//!    `process.env.X`, `string`, `changeme`… Un marcador no es un secreto, y redactarlo
//!    destrozaría la documentación que lo explica.
//!
//! Lo redactado se sustituye por `[REDACTADO: tipo]`: se sigue sabiendo **que** había una
//! credencial —útil para pedirla cuando haga falta—, nunca **cuál**. La operación es
//! idempotente: redactar un texto ya redactado no cambia nada.

use regex::Regex;
use std::borrow::Cow;
use std::sync::LazyLock;

struct Rule {
    kind: &'static str,
    re: Regex,
    /// Grupo que se sustituye; 0 = la coincidencia entera. Permite conservar el contexto
    /// (`password: [REDACTADO]`) en vez de borrar también la etiqueta.
    group: usize,
    /// Si hay que mirar el valor antes de redactarlo (para descartar placeholders).
    check_value: bool,
    /// Si además el valor tiene que *parecer* una credencial (dígitos, símbolos o
    /// longitud). Para las reglas donde la palabra clave es ambigua en prosa.
    needs_shape: bool,
}

fn rule(kind: &'static str, re: &str, group: usize, check_value: bool) -> Rule {
    Rule {
        kind,
        re: Regex::new(re).expect("regex de redacción inválida"),
        group,
        check_value,
        needs_shape: false,
    }
}

/// Como `rule`, pero el valor además tiene que parecer una credencial.
fn shaped(kind: &'static str, re: &str) -> Rule {
    Rule {
        needs_shape: true,
        ..rule(kind, re, 1, true)
    }
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    vec![
        // ── Formatos inconfundibles ────────────────────────────────────────────
        rule(
            "clave privada",
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)",
            0,
            false,
        ),
        rule(
            "jwt",
            r"\beyJ[A-Za-z0-9_\-]{8,}\.eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}",
            0,
            false,
        ),
        rule(
            "api key",
            r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_\-]{20,}",
            0,
            false,
        ),
        rule(
            "token github",
            r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,})",
            0,
            false,
        ),
        rule("clave aws", r"\bAKIA[0-9A-Z]{16}\b", 0, false),
        rule("clave google", r"\bAIza[0-9A-Za-z_\-]{35}\b", 0, false),
        rule("token slack", r"\bxox[baprs]-[A-Za-z0-9\-]{10,}", 0, false),
        rule(
            "clave stripe",
            r"\b[rs]k_(?:live|test)_[A-Za-z0-9]{16,}",
            0,
            false,
        ),
        rule(
            "clave sendgrid",
            r"\bSG\.[A-Za-z0-9_\-]{16,}\.[A-Za-z0-9_\-]{16,}",
            0,
            false,
        ),
        rule(
            "token",
            r"(?i)\bbearer\s+([A-Za-z0-9._~+/\-]{20,}=*)",
            1,
            false,
        ),
        // La contraseña dentro de una URL: se redacta solo ella, el resto de la URL
        // (esquema, usuario, host) es información útil y no es secreta.
        rule(
            "contraseña",
            r"\b[a-zA-Z][a-zA-Z0-9+.\-]*://[^\s/:@]+:([^\s/@]{3,})@",
            1,
            true,
        ),
        // Claves con prefijo de servicio, al estilo `sk_live_…`/`ghp_…` pero de cualquier
        // proveedor: `dsa_` + 64 hex, pegada suelta en una conversación, se colaba entera.
        // 32+ caracteres sin separadores tras el prefijo no los tiene un identificador.
        rule(
            "token",
            r"\b[a-z][a-z0-9]{1,9}_[A-Za-z0-9]{32,}\b",
            0,
            false,
        ),
        // ── Asignaciones ───────────────────────────────────────────────────────
        // Flags de línea de comandos: `--api-key X`, `--api-secret=X`, `--token X`.
        // Tras un flag así el valor es una credencial siempre: no se le exige «forma»
        // (la API key de LiveKit son 15 letras sin dígitos y se colaba).
        rule(
            "credencial",
            r#"(?i)--(?:api[-_]?key|api[-_]?secret|client[-_]?secret|secret|auth[-_]?token|access[-_]?token|token|password|passwd)(?:\s+|=)["']?([^\s"'\\]{6,})"#,
            1,
            true,
        ),
        // Variables de entorno: `OPENAI_API_KEY=…`, `DB_PASSWORD="…"`, `MNEMOS_KEY=…`.
        rule(
            "credencial",
            r#"\b[A-Z][A-Z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD|PASSWD|PWD|PASS)\s*=\s*["']?([^\s"'`]{4,})"#,
            1,
            true,
        ),
        // `password: x`, `"apiKey": "x"`, `client_secret = x`… en config, código o prosa.
        rule(
            "credencial",
            // Admite el nombre como sufijo (`ZonaPago_Password`, `dbPassword`), la comilla
            // de cierre de una clave JSON (`"password": "x"`) y el marcado de Markdown
            // entre la etiqueta y el valor (`**Contraseña:** \`x\``): los tres se colaban.
            r#"(?i)["']?(?:\b|[_a-z0-9])(?:password|passwd|pwd|contrase(?:ñ|n)a|secret|client[_-]?secret|api[_-]?key|access[_-]?key|secret[_-]?key|private[_-]?key|auth[_-]?token|access[_-]?token|refresh[_-]?token|token|encryption[_-]?key)["']?\s*[:=][ \t*_]{0,4}["'`]?([^\s"',;`]{4,})"#,
            1,
            true,
        ),
        // Lenguaje natural: «la contraseña es X», «my password is X».
        // «la contraseña es segura» no es una contraseña: aquí el valor tiene que
        // parecerlo.
        shaped(
            "contraseña",
            // Hasta cinco palabras entre medias: «la contraseña de la base de datos es X»,
            // «the password for prod is X». Así es como lo dice una persona.
            // «la clave de producción es X», «el token de la API es X» también: con la
            // exigencia de forma, «la clave es usar SQLite» sigue sin tocarse.
            r"(?i)\b(?:contrase(?:ñ|n)a|password|passwd|clave|token|api[ _-]?key|secreto|secret|pin)(?:\s+[^\s,;.:]+){0,5}?\s+(?:es|era|is|was)\s+([^\s,;]{4,})",
        ),
        // «clave»/«key» son ambiguas en prosa («la clave es usar SQLite»): solo cuentan
        // con sintaxis de asignación y un valor que parezca una credencial.
        shaped(
            "clave",
            r#"(?i)\b(?:clave|key)["']?\s*[:=][ \t*_]{0,4}["'`]?([^\s"',;`]{6,})"#,
        ),
    ]
});

/// Marcadores de posición: aparecen donde iría un secreto, pero no lo son.
fn is_placeholder(v: &str) -> bool {
    let v = v.trim_matches(|c| c == '"' || c == '\'' || c == '`' || c == ')' || c == '.');
    let l = v.to_lowercase();
    if v.is_empty() || v.starts_with("[REDACT") {
        return true; // vacío, o ya redactado
    }
    if is_reference(v) || v.chars().all(|c| c == '*' || c == 'x' || c == 'X') {
        return true;
    }
    const PREFIXES: &[&str] = &[
        "process.env",
        "os.environ",
        "os.getenv",
        "env.",
        "import.meta.env",
        "config.",
        "settings.",
        "self.",
        "this.",
        "req.",
        "request.",
        "args.",
        "options.",
        "props.",
    ];
    if PREFIXES.iter().any(|p| l.starts_with(p)) {
        return true;
    }
    const WORDS: &[&str] = &[
        "string",
        "str",
        "number",
        "int",
        "integer",
        "boolean",
        "bool",
        "null",
        "none",
        "nil",
        "undefined",
        "true",
        "false",
        "required",
        "optional",
        "any",
        "secret",
        "password",
        "token",
        "changeme",
        "change-me",
        "example",
        "placeholder",
        "redacted",
        "hidden",
        "value",
        "default",
        "empty",
    ];
    if WORDS.contains(&l.as_str()) {
        return true;
    }
    const MARKERS: &[&str] = &[
        "your",
        "xxxx",
        "example",
        "changeme",
        "placeholder",
        "dummy",
        "<",
        "...",
    ];
    // Una contraseña de verdad puede contener «example» o un `<`: `MyExample#2024` no
    // es un marcador. Lo es si además no lleva dígitos (`your-api-key`), o si es una
    // máscara (`sk-xxxx…`), o si es un hueco entre ángulos (`<tu-clave>`).
    let has_digit = v.chars().any(|c| c.is_ascii_digit());
    MARKERS.iter().any(|m| match *m {
        "xxxx" | "..." => l.contains(m),
        "<" => l.contains('<') && l.contains('>'),
        _ => l.contains(m) && !has_digit,
    })
}

/// Una referencia a un valor que vive en otro sitio, no el valor: `$VAR`, `${VAR}`,
/// `$(cmd)`, `{{var}}`, `{var}`, `<hueco>`, `%VAR%`, `(expr)`, `["a", "b"]`.
///
/// Antes bastaba con **empezar** por `$`, `{`, `<`, `%`, `(` o `[`, y las contraseñas
/// empiezan por esos caracteres: `$uper$ecret9`, `[Hunter2xyz]` y `<Tr0ub4dor&3` se
/// guardaban tal cual.
fn is_reference(v: &str) -> bool {
    let ident = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ':' | ' '))
            && s.chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    };
    if let Some(rest) = v.strip_prefix('$') {
        let inner = rest
            .strip_prefix('{')
            .map_or(rest, |r| r.trim_end_matches('}'));
        return rest.starts_with('(') || ident(inner);
    }
    if let Some(rest) = v.strip_prefix("{{") {
        return rest.ends_with("}}") || ident(rest.trim_end_matches('}').trim());
    }
    if let Some(rest) = v.strip_prefix('{') {
        return rest.strip_suffix('}').is_some_and(|i| ident(i.trim()));
    }
    if let Some(rest) = v.strip_prefix('<') {
        return rest.ends_with('>');
    }
    if let Some(rest) = v.strip_prefix('%') {
        return rest.strip_suffix('%').is_some_and(ident);
    }
    if v.starts_with('(') {
        return true;
    }
    // Una lista literal o un índice, no un valor: `["a", "b"]`, `[0]`, `[]`.
    v.starts_with("[\"") || v.starts_with("['") || v == "[" || v == "[]"
}

/// «clave» y «key» necesitan que el valor parezca una credencial: con dígitos o
/// símbolos, o largo. «la clave: velocidad» no es un secreto.
fn looks_like_credential(v: &str) -> bool {
    let has_digit = v.chars().any(|c| c.is_ascii_digit());
    let has_symbol = v.chars().any(|c| !c.is_alphanumeric());
    has_digit || has_symbol || v.chars().count() >= 16
}

/// Redacta los secretos de un texto. Devuelve el texto tal cual (sin copiar) si no hay
/// ninguno, que es el caso normal.
pub fn redact(text: &str) -> Cow<'_, str> {
    let mut out: Cow<'_, str> = Cow::Borrowed(text);
    for rule in RULES.iter() {
        if !rule.re.is_match(&out) {
            continue;
        }
        let replaced = rule.re.replace_all(&out, |caps: &regex::Captures| {
            let whole = caps.get(0).unwrap();
            let target = caps.get(rule.group).unwrap_or(whole);
            let value = target.as_str();
            if rule.check_value {
                if is_placeholder(value) {
                    return whole.as_str().to_string();
                }
                if rule.needs_shape && !looks_like_credential(value) {
                    return whole.as_str().to_string();
                }
            }
            // Se sustituye solo el grupo del valor, conservando la etiqueta alrededor.
            let start = target.start() - whole.start();
            let end = target.end() - whole.start();
            let w = whole.as_str();
            format!("{}[REDACTADO: {}]{}", &w[..start], rule.kind, &w[end..])
        });
        if let Cow::Owned(s) = replaced {
            out = Cow::Owned(s);
        }
    }
    // `replace_all` devuelve una copia en cuanto hay **coincidencia**, aunque la
    // sustitución deje el texto igual (un placeholder, algo ya redactado). Sin esta
    // comprobación, "¿cambió algo?" respondía que sí sobre texto ya limpio, y la segunda
    // pasada de `redact_stored` reescribía filas que no tenían nada.
    if out.as_ref() == text {
        Cow::Borrowed(text)
    } else {
        out
    }
}

/// Atajo para quien necesita un `String` propio.
pub fn redact_owned(text: &str) -> String {
    redact(text).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> String {
        redact(s).into_owned()
    }

    // ── Lo que se redacta ─────────────────────────────────────────────────────

    #[test]
    fn formatos_conocidos() {
        let casos = [
            "mi clave de openai es sk-proj-Ab3dEf6hIj9kLm2nOp5qRs8tUv1wXy4z",
            "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
            "token ghp_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AB",
            "AKIAIOSFODNN7EXAMPLE",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
            "xoxb-1234567890-abcdefghij",
            "sk_live_AbCdEfGhIjKlMnOpQr",
            "AIzaSyA1234567890abcdefghijklmnopqrstuv",
            // Prefijo de un proveedor cualquiera, pegada suelta.
            "dsa_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            // Flags de CLI.
            "lk load-test --api-key APIab12CdEf34 --api-secret oeGSx9Yq2LmN",
            "curl --token=ab12cd34ef56",
            "lk egress start --api-key APIxYzAbCdEfGhQ \\\n  --api-secret x",
            // Frases.
            "la clave de producción es k8Hq2mZx9Lp",
            "el token de la API es 12ab34cd56ef",
            // JSON con la comilla de cierre, nombres compuestos, Markdown.
            r#"{"usuario": "demo", "clave": "Rx7kPq2mWz9L"}"#,
            r#""ZonaPago_Password": "Hq3xZ8vLm2Pk""#,
            "KNOWLEDGE_DB_PASSWORD=Cb7Jk2Lm9Qx",
            "**Usuario:** `europcar`   **Contraseña:** `m7Mx2Lq9Rt4Zp8Kw3Yv`",
            r#"{"api_key": "NJa8Kq2Lm9Xw3Pz7Rt"}"#,
        ];
        for c in casos {
            let out = r(c);
            assert!(out.contains("[REDACTADO"), "no se redactó: {c:?} → {out:?}");
        }
    }

    #[test]
    fn clave_privada_entera() {
        let pem = "antes\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAA\nAAAAAAAB\n-----END OPENSSH PRIVATE KEY-----\ndespués";
        let out = r(pem);
        assert!(!out.contains("b3BlbnNzaC1rZXktdjEAAAA"), "{out}");
        assert!(
            out.starts_with("antes") && out.ends_with("después"),
            "{out}"
        );
    }

    #[test]
    fn la_contrasena_de_una_url_pero_no_el_resto() {
        let out = r("DATABASE_URL=postgres://admin:S3cr3t!pass@db.example.com:5432/app");
        assert!(!out.contains("S3cr3t!pass"), "{out}");
        let out = r("conecta a postgres://admin:S3cr3t!pass@db.interno:5432/app");
        assert!(
            out.contains("postgres://admin:[REDACTADO"),
            "el usuario y el host se conservan: {out}"
        );
        assert!(out.contains("@db.interno:5432/app"), "{out}");
    }

    #[test]
    fn asignaciones_con_valor_real() {
        for c in [
            "password: Password12@*",
            "\"apiKey\": \"a1b2c3d4e5f6g7h8\"",
            "DB_PASSWORD=hunter22",
            "OPENAI_API_KEY=abc123def456",
            "MNEMOS_KEY=0123456789abcdef0123456789abcdef",
            "encryption_key: \"0123456789abcdef0123456789abcdef\"",
            "client_secret = 9f8e7d6c5b4a",
            "clave: miClave99999*",
            "la contraseña es Tr0mp3t4!",
            "la contraseña de la base de datos es hunter2024x",
            "the password for prod is S3cr3t!pass",
            "my password is hunter2024",
            "Authorization: Bearer abcdefghijklmnopqrstuvwxyz123456",
        ] {
            let out = r(c);
            assert!(out.contains("[REDACTADO"), "no se redactó: {c:?} → {out:?}");
        }
    }

    #[test]
    fn se_conserva_la_etiqueta_y_se_quita_solo_el_valor() {
        assert_eq!(
            r("password: Password12@*"),
            "password: [REDACTADO: credencial]"
        );
        assert_eq!(
            r("DB_PASSWORD=hunter22"),
            "DB_PASSWORD=[REDACTADO: credencial]"
        );
    }

    // ── Lo que NO se redacta ──────────────────────────────────────────────────

    #[test]
    fn los_placeholders_no_son_secretos() {
        for c in [
            "OPENAI_API_KEY=$OPENAI_API_KEY",
            "api-key: <tu-clave-aqui>",
            "apiKey: process.env.API_KEY",
            "password: string",
            "token: ${GITHUB_TOKEN}",
            "password: changeme",
            "secret: your-secret-here",
            "api_key = os.environ[\"KEY\"]",
            "PASSWORD=********",
        ] {
            assert_eq!(r(c), c, "un marcador de posición no es un secreto: {c:?}");
        }
    }

    #[test]
    fn la_prosa_con_la_palabra_clave_no_se_toca() {
        for c in [
            "la clave es usar SQLite en vez de Postgres",
            "Palabra clave: rendimiento",
            "la contraseña es segura", // sin dígitos ni símbolos: no es una contraseña
            "la contraseña de la base es demasiado corta",
            "el token de acceso caduca en una hora",
            "Decidimos usar SQLite embebido por el coste",
            "commit 3f2886b4e9a1c7d0e5b8f2a6c9d1e4b7a0c3f5e8",
            "id 76ef5a1c-8cc3-404f-8404-ad8ace924ba0",
            "la PWA de Acme solo en develop",
            "el token es importante para la sesión",
            "la clave del diseño es la simplicidad",
            "fn build_embedder_local() y test_indexer_restart",
            "mnemos_search devuelve demasiado texto",
            "--token-file ruta/al/fichero no lleva el secreto",
            "**Key facts:** - el daemon suelta el modelo",
            "passwordless: true",
            r#"{"password": "string"}"#,
        ] {
            assert_eq!(r(c), c, "texto normal alterado: {c:?}");
        }
    }

    #[test]
    fn es_idempotente() {
        let una = r("password: Password12@* y sk-proj-Ab3dEf6hIj9kLm2nOp5qRs8tUv1wXy4z");
        assert_eq!(r(&una), una);
    }

    #[test]
    fn sin_secretos_no_copia() {
        assert!(matches!(redact("nada que ver aquí"), Cow::Borrowed(_)));
        // Tampoco cuando hay coincidencias que no cambian nada: placeholders o texto ya
        // redactado. Es lo que permite contar filas de verdad afectadas.
        assert!(matches!(
            redact("OPENAI_API_KEY=$OPENAI_API_KEY"),
            Cow::Borrowed(_)
        ));
        assert!(matches!(
            redact("DB_PASSWORD=[REDACTADO: credencial]"),
            Cow::Borrowed(_)
        ));
    }

    /// Contraseñas que se guardaban tal cual porque empiezan como un marcador o
    /// contienen una palabra de relleno.
    #[test]
    fn las_contrasenas_que_parecen_marcadores_se_redactan() {
        for secreto in [
            "$uper$ecret9",
            "[Hunter2xyz]",
            "<Tr0ub4dor&3",
            "MyExample#2024",
            "{abc123!x",
            "%percent9!",
            "your2ndSecret!9",
        ] {
            let texto = format!("password: {secreto}");
            let out = redact(&texto);
            assert!(
                !out.contains(secreto),
                "{secreto} se guardó tal cual: {out}"
            );
        }
    }

    #[test]
    fn las_referencias_a_un_valor_siguen_sin_redactarse() {
        for referencia in [
            "$DB_PASSWORD",
            "${DB_PASSWORD}",
            "$(cat secreto.txt)",
            "{{ secrets.token }}",
            "{password}",
            "<tu-contraseña>",
            "%PASSWORD%",
            "your-api-key",
            "sk-xxxxxxxx",
            "[REDACTADO: contraseña]",
        ] {
            let texto = format!("password: {referencia}");
            assert_eq!(redact(&texto), texto, "{referencia}");
        }
    }
}
