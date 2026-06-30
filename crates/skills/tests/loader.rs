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
        "---\nid: test/example\nversion: 1.0.0\nauthor: gnostor\nlicense: MIT\ntrust: verified\ndescription: example\n---\n\n# Body\n\nHello.\n"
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
