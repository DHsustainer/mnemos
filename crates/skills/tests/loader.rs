use skills::{load_skill, Trust};
use std::io::Write;
use tempfile::TempDir;

#[test]
fn parses_valid_skill_md() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("SKILL.md");
    let mut f = std::fs::File::create(&path).unwrap();
    writeln!(
        f,
        "---\nid: test/example\nversion: 1.0.0\nauthor: mnemos\nlicense: MIT\ntrust: verified\ndescription: example\n---\n\n# Body\n\nHello.\n"
    )
    .unwrap();
    let s = load_skill(&path).unwrap();
    assert_eq!(s.manifest.id, "test/example");
    assert_eq!(s.manifest.version, "1.0.0");
    assert_eq!(s.manifest.trust, Trust::Verified);
    assert!(s.body.contains("Hello"));
}

#[test]
fn rejects_missing_frontmatter() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("SKILL.md");
    std::fs::write(&path, "no frontmatter here").unwrap();
    assert!(load_skill(&path).is_err());
}

/// El formato comunitario Agent Skills (Claude Code, Gentleman-Skills, etc.) no
/// tiene `id` ni `version` — solo `name` + `description`. Debe cargar igual, con
/// `name` haciendo de `id` y una versión centinela en vez de fallar con "missing
/// field `id`".
#[test]
fn parses_agent_skills_frontmatter_without_id_or_version() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("SKILL.md");
    let mut f = std::fs::File::create(&path).unwrap();
    writeln!(
        f,
        "---\nname: pdf-processing\ndescription: Extrae texto y tablas de PDFs\n---\n\n# Body\n\nHello.\n"
    )
    .unwrap();
    let s = load_skill(&path).unwrap();
    assert_eq!(s.manifest.id, "pdf-processing");
    assert_eq!(s.manifest.version, "0.0.0");
    assert_eq!(
        s.manifest.description.as_deref(),
        Some("Extrae texto y tablas de PDFs")
    );
    // Sin `trust` en el frontmatter: cae al default (Local), como cualquier skill
    // que no viene de nuestro registry verificado.
    assert_eq!(s.manifest.trust, Trust::Local);
    assert!(s.body.contains("Hello"));
}

/// Si el frontmatter trae `id` explícito, gana sobre `name` aunque los dos estén
/// presentes — nuestro esquema nativo no se deja pisar por el ajeno.
#[test]
fn native_id_wins_over_agent_skills_name_when_both_are_present() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("SKILL.md");
    let mut f = std::fs::File::create(&path).unwrap();
    writeln!(
        f,
        "---\nid: mnemos/real-id\nname: some-other-name\nversion: 2.0.0\n---\n\nBody.\n"
    )
    .unwrap();
    let s = load_skill(&path).unwrap();
    assert_eq!(s.manifest.id, "mnemos/real-id");
    assert_eq!(s.manifest.version, "2.0.0");
}
