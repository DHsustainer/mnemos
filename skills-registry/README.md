# Gnostor Skills Registry

Trusted registry of skills for Gnostor. Each skill lives under `skills/<id>/`
and is described by a `SKILL.md` file with YAML frontmatter.

## Layout

```
skills-registry/
├── index.json              # generated index (id, version, sha256, description, tags)
├── skills/
│   ├── example/hello-world/SKILL.md
│   ├── coding/rust-reviewer/SKILL.md
│   └── life/daily-journal/SKILL.md
```

## Adding a skill

1. Create `skills/<your-id>/SKILL.md` with proper frontmatter (see existing skills).
2. Compute its SHA256: `sha256sum skills/<your-id>/SKILL.md`.
3. Append an entry to `index.json` with that hash.
4. Open a PR. Maintainers will mark verified ones with `trust: verified`.

## Trust levels

| Level     | Meaning                                       |
|-----------|-----------------------------------------------|
| verified  | Reviewed by maintainers                       |
| community | Public contribution, unaudited                |
| local     | User-authored, never published                |
