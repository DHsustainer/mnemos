//! Tests the registry client against the repo-vendored sample registry.

use skills::RegistryClient;
use std::path::PathBuf;
use tempfile::TempDir;

fn sample_registry_path() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("skills-registry")
}

#[test]
fn lists_sample_registry() {
    let cache = TempDir::new().unwrap();
    let install = TempDir::new().unwrap();
    // Initialise cache by copying the sample registry into cache/repo/ so the
    // RegistryClient doesn't have to hit the network.
    let repo_dir = cache.path().join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    copy_dir(&sample_registry_path(), &repo_dir);

    let client = RegistryClient::new(
        "file:///unused".to_string(),
        cache.path().to_path_buf(),
        install.path().to_path_buf(),
    );
    let entries = client.list().unwrap();
    assert!(entries.iter().any(|e| e.id == "example/hello-world"));
}

#[test]
fn installs_and_validates_sha256() {
    let cache = TempDir::new().unwrap();
    let install = TempDir::new().unwrap();
    let repo_dir = cache.path().join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    copy_dir(&sample_registry_path(), &repo_dir);

    let client = RegistryClient::new(
        "file:///unused".to_string(),
        cache.path().to_path_buf(),
        install.path().to_path_buf(),
    );
    let path = client.install("example/hello-world").unwrap();
    assert!(path.join("SKILL.md").exists());

    let manifest = client.installed_manifest("example/hello-world").unwrap();
    assert_eq!(manifest.id, "example/hello-world");
}

fn copy_dir(src: &std::path::Path, dst: &std::path::Path) {
    if !dst.exists() {
        std::fs::create_dir_all(dst).unwrap();
    }
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let ft = entry.file_type().unwrap();
        let dst_path = dst.join(entry.file_name());
        if ft.is_dir() {
            copy_dir(&entry.path(), &dst_path);
        } else {
            std::fs::copy(entry.path(), &dst_path).unwrap();
        }
    }
}

/// Un id con `..` o absoluto no puede salir de la carpeta de skills: antes,
/// `uninstall("../..")` borraba el directorio de datos entero.
#[test]
fn an_id_cannot_escape_the_install_dir() {
    let root = tempfile::tempdir().unwrap();
    let install = root.path().join("data").join("skills");
    std::fs::create_dir_all(&install).unwrap();
    let outside = root.path().join("data").join("mnemos.db");
    std::fs::write(&outside, b"la memoria").unwrap();
    let victim = root.path().join("victima");
    std::fs::create_dir_all(&victim).unwrap();

    let reg = RegistryClient::new("unused", root.path().join("cache"), install.clone());
    for id in [
        "..",
        "../..",
        "../../victima",
        victim.to_str().unwrap(),
        "a/../b",
        "a//b",
        "/a",
        "a/b/c/d",
        "",
        ".oculto",
    ] {
        assert!(reg.uninstall(id).is_err(), "{id:?} debería rechazarse");
        assert!(reg.install(id).is_err(), "{id:?} debería rechazarse");
    }
    assert!(outside.exists() && victim.exists() && install.exists());

    // Un id normal sigue funcionando.
    std::fs::create_dir_all(install.join("yo").join("mi-skill_1.0")).unwrap();
    reg.uninstall("yo/mi-skill_1.0").unwrap();
    assert!(!install.join("yo").join("mi-skill_1.0").exists());
}
