//! La clave de cifrado en el llavero del sistema.
//!
//! Una clave en `config.yaml` o en la unit de systemd vive en un fichero al lado de la
//! base que protege: quien se lleve uno se lleva el otro. El llavero del sistema (GNOME
//! Keyring / KWallet vía Secret Service en Linux, el Llavero en macOS) la guarda cifrada
//! con la sesión del usuario y la entrega solo con la sesión abierta.
//!
//! Se usan las herramientas del propio sistema (`secret-tool`, `security`) en vez de una
//! biblioteca de D-Bus: no añaden dependencias de compilación y son las mismas que el
//! usuario puede usar para comprobar o borrar la clave a mano.
//!
//! Solo se consulta si el config lo pide (`encryption_keyring: true`). Así los tests, y
//! cualquier base que no lo pida, nunca leen el llavero real del usuario.

use std::io::Write;
use std::process::{Command, Stdio};

const SERVICE: &str = "mnemos";
const ACCOUNT: &str = "encryption-key";
const LABEL: &str = "Mnemos: clave de cifrado de la memoria";

/// La clave guardada, si hay una y el llavero está disponible y abierto.
pub fn load() -> Option<String> {
    let out = if cfg!(target_os = "macos") {
        Command::new("security")
            .args(["find-generic-password", "-s", SERVICE, "-a", ACCOUNT, "-w"])
            .stderr(Stdio::null())
            .output()
            .ok()?
    } else if cfg!(unix) {
        Command::new("secret-tool")
            .args(["lookup", "service", SERVICE, "account", ACCOUNT])
            .stderr(Stdio::null())
            .output()
            .ok()?
    } else {
        return None;
    };
    if !out.status.success() {
        return None;
    }
    let key = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!key.is_empty()).then_some(key)
}

/// Guarda `key` en el llavero. En Linux la clave va por stdin, nunca en los argumentos
/// (que cualquier proceso puede leer en `/proc`).
pub fn store(key: &str) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        // `security` solo la acepta como argumento; `-U` actualiza si ya existe.
        let ok = Command::new("security")
            .args([
                "add-generic-password",
                "-U",
                "-s",
                SERVICE,
                "-a",
                ACCOUNT,
                "-l",
                LABEL,
                "-w",
                key,
            ])
            .status()
            .map_err(|e| format!("no se pudo ejecutar `security`: {e}"))?
            .success();
        return ok
            .then_some(())
            .ok_or_else(|| "el Llavero rechazó la clave".into());
    }
    if !cfg!(unix) {
        return Err("no hay llavero compatible en este sistema".into());
    }
    let mut child = Command::new("secret-tool")
        .args([
            "store", "--label", LABEL, "service", SERVICE, "account", ACCOUNT,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar `secret-tool` (¿falta libsecret-tools?): {e}"))?;
    child
        .stdin
        .take()
        .ok_or("sin stdin para secret-tool")?
        .write_all(key.as_bytes())
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "el llavero rechazó la clave: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}
