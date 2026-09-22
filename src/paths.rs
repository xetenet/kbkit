use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

pub const FILE_PROJECT: &str = "STATE_BY_PROJECT.md";
pub const FILE_TOPIC: &str = "STATE_BY_TOPIC.md";
pub const FILE_INDEX: &str = "STATE_INDEX.md";
pub const FILE_LINEAGE: &str = "STATE_LINEAGE.md";
pub const FILE_OTHER: &str = "OTHER_PROJECTS.md";
pub const FILE_MANIFEST: &str = "MANIFEST.json";
pub const FILE_ATTENTION: &str = "ATTENTION.md";

pub const STATE_FILES: [&str; 4] = [FILE_PROJECT, FILE_TOPIC, FILE_INDEX, FILE_LINEAGE];

pub const RULE_FILES: [&str; 8] = [
    "ARCHIVAL_PROTOCOL.md",
    "VERIFIER_PROTOCOL.md",
    "SUNSET_PROTOCOL.md",
    "WORKING_AGREEMENT.md",
    "roles/registrar.md",
    ".gitignore",
    ".githooks/pre-commit",
    ".githooks/pre-push",
];

pub fn tracked_files() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = STATE_FILES.to_vec();
    v.push(FILE_OTHER);
    v.push(FILE_MANIFEST);
    v.extend(RULE_FILES.iter().copied());
    v
}

pub struct Root {
    pub dir: PathBuf,
}

impl Root {
    pub fn resolve(explicit: Option<PathBuf>) -> Result<Self> {
        let dir = match explicit {
            Some(p) => p,
            None => std::env::current_dir()?,
        };
        Ok(Root { dir })
    }

    pub fn require(&self) -> Result<()> {
        if !self.dir.join("ARCHIVAL_PROTOCOL.md").exists() {
            bail!(
                "{} is not a kb record (no ARCHIVAL_PROTOCOL.md); run `kb init --owner .. --project ..`",
                self.dir.display()
            );
        }
        Ok(())
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }
}

pub fn to_slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}
