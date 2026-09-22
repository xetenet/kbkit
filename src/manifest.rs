use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use walkdir::WalkDir;

use crate::gitrepo;
use crate::paths::{to_slash, Root, FILE_MANIFEST, RULE_FILES};

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Manifest {
    pub kbkit_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub generated_at: String,
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub frozen: BTreeMap<String, String>,
}

pub struct VerifyReport {
    pub manifest_hash: String,
    pub unchanged: Vec<String>,
    pub modified: Vec<String>,
    pub missing: Vec<String>,
    pub remotes: Vec<String>,
}

impl VerifyReport {
    pub fn clean(&self) -> bool {
        self.modified.is_empty() && self.missing.is_empty() && self.remotes.is_empty()
    }
}

pub fn sha256_bytes(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

pub fn sha256_path(p: &Path) -> Result<String> {
    let bytes = fs::read(p).with_context(|| format!("read {}", p.display()))?;
    Ok(sha256_bytes(&bytes))
}

fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn build(root: &Root) -> Result<Manifest> {
    let mut m = Manifest {
        kbkit_version: env!("CARGO_PKG_VERSION").to_string(),
        generated_at: now(),
        files: BTreeMap::new(),
        frozen: BTreeMap::new(),
    };
    if let Ok(prev) = load(root) {
        m.frozen = prev.frozen;
    }
    for rel in RULE_FILES {
        let p = root.path(rel);
        if p.exists() {
            m.files.insert(rel.to_string(), sha256_path(&p)?);
        }
    }
    Ok(m)
}

pub fn to_bytes(m: &Manifest) -> Result<Vec<u8>> {
    let mut v = serde_json::to_vec_pretty(m)?;
    v.push(b'\n');
    Ok(v)
}

pub fn save(root: &Root, m: &Manifest) -> Result<String> {
    let bytes = to_bytes(m)?;
    fs::write(root.path(FILE_MANIFEST), &bytes)?;
    Ok(sha256_bytes(&bytes))
}

pub fn load(root: &Root) -> Result<Manifest> {
    let p = root.path(FILE_MANIFEST);
    let bytes = fs::read(&p).with_context(|| format!("read {}", p.display()))?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn verify(root: &Root) -> Result<VerifyReport> {
    let p = root.path(FILE_MANIFEST);
    let bytes = fs::read(&p).with_context(|| format!("read {}", p.display()))?;
    let m: Manifest = serde_json::from_slice(&bytes)?;
    let mut report = VerifyReport {
        manifest_hash: sha256_bytes(&bytes),
        unchanged: vec![],
        modified: vec![],
        missing: vec![],
        remotes: vec![],
    };
    for (rel, expected) in &m.files {
        let fp = root.path(rel);
        if !fp.exists() {
            report.missing.push(rel.clone());
            continue;
        }
        if &sha256_path(&fp)? == expected {
            report.unchanged.push(rel.clone());
        } else {
            report.modified.push(rel.clone());
        }
    }
    for (rel, expected) in &m.frozen {
        let fp = root.path(rel);
        if !fp.exists() {
            report.missing.push(rel.clone());
        } else if &sha256_path(&fp)? != expected {
            report.modified.push(rel.clone());
        }
    }
    if gitrepo::is_repo(&root.dir) {
        report.remotes = gitrepo::remotes(&root.dir)?;
    }
    Ok(report)
}

pub fn print_verify(r: &VerifyReport) {
    println!("manifest sha256 {}", r.manifest_hash);
    for f in &r.unchanged {
        println!("  unchanged  {f}");
    }
    for f in &r.modified {
        println!("  MODIFIED   {f}");
    }
    for f in &r.missing {
        println!("  MISSING    {f}");
    }
    for rmt in &r.remotes {
        println!("  REMOTE     {rmt}  (the record repository must have no remote)");
    }
    if r.clean() {
        println!("verify: clean");
    } else {
        println!("verify: DRIFT. Rule files changed since the last accept, or a remote exists. If the change was deliberate: kb manifest accept, then record the hash and reason in STATE_BY_TOPIC.md topic C.");
    }
}

pub fn source_tree(dir: &Path) -> Result<Manifest> {
    let mut m = Manifest {
        kbkit_version: env!("CARGO_PKG_VERSION").to_string(),
        generated_at: String::new(),
        files: BTreeMap::new(),
        frozen: BTreeMap::new(),
    };
    for top in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "LICENSE", "README.md"] {
        let p = dir.join(top);
        if p.exists() {
            m.files.insert(top.to_string(), sha256_path(&p)?);
        }
    }
    for sub in ["src", "templates", "tests"] {
        let base = dir.join(sub);
        if !base.exists() {
            continue;
        }
        for entry in WalkDir::new(&base).sort_by_file_name() {
            let entry = entry?;
            if entry.file_type().is_file() {
                let rel = entry.path().strip_prefix(dir)?;
                m.files.insert(to_slash(rel), sha256_path(entry.path())?);
            }
        }
    }
    Ok(m)
}
