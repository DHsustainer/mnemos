//! Skills — loader + marketplace client.
//!
//! A skill is a directory containing `SKILL.md` (YAML frontmatter + body) plus
//! optional assets. Skills are discovered from `~/.gnostor/skills/installed/`
//! and from a Git-based registry.

pub mod error;
pub mod loader;
pub mod manifest;
pub mod registry;

pub use error::{Error, Result};
pub use loader::{load_skill, load_skill_dir};
pub use manifest::{Skill, SkillManifest, SkillRequires, Trust};
pub use registry::{RegistryClient, RegistryEntry, RegistryIndex};
