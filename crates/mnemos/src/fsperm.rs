//! Permisos de los ficheros de la memoria: solo los lee su dueño.
//!
//! La base, sus copias y el config (que puede llevar la clave de cifrado) se creaban
//! con los permisos por defecto del proceso: `644` y `775` en una instalación real. En
//! una máquina con más de un usuario, o al copiar el directorio a otro sitio, cualquiera
//! podía leer la memoria entera. En sistemas sin permisos Unix no hace nada.

use std::path::Path;

/// Deja `dir` accesible solo para su dueño (`700`).
pub fn private_dir(dir: &Path) {
    set(dir, 0o700);
}

/// Deja `file` legible solo para su dueño (`600`). No falla si no existe.
pub fn private_file(file: &Path) {
    set(file, 0o600);
}

#[cfg(unix)]
fn set(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.permissions().mode() & 0o777 != mode {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
        }
    }
}

#[cfg(not(unix))]
fn set(_path: &Path, _mode: u32) {}

/// Escribe `contents` en `path` de forma atómica y privada: a un temporal al lado, con
/// `600`, y renombrado encima. Quien lee nunca ve medio fichero, y el contenido no pasa
/// ni un instante con permisos abiertos.
pub fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp-{}", std::process::id()));
    let tmp = std::path::PathBuf::from(tmp);
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        use std::io::Write;
        let mut f = opts.open(&tmp)?;
        f.write_all(contents)?;
        f.sync_all()?;
    }
    private_file(&tmp);
    std::fs::rename(&tmp, path)
}
