use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use walkdir::WalkDir;

use crate::gitrepo;
use crate::kbtypes::digest_bytes;
use crate::paths::{now_utc, to_slash, Root, FILE_MANIFEST, HOOK_FILES, RULE_FILES};

#[derive(Serialize, Deserialize, Default)]
pub struct Manifest {
    pub kbkit_version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub generated_at: String,
    pub files: BTreeMap<String, String>,
}

pub struct VerifyReport {
    pub manifest_hash: String,
    pub unchanged: Vec<String>,
    pub modified: Vec<String>,
    pub missing: Vec<String>,
    pub remotes: Vec<String>,
    pub hooks_not_executable: Vec<String>,
    pub repo: bool,
}

impl VerifyReport {
    pub fn clean(&self) -> bool {
        self.repo && self.modified.is_empty() && self.missing.is_empty() && self.remotes.is_empty() && self.hooks_not_executable.is_empty()
    }
}

pub fn sha256_path(p: &Path) -> Result<String> {
    Ok(digest_bytes(&fs::read(p).with_context(|| format!("read {}", p.display()))?))
}

pub fn build(root: &Root) -> Result<Manifest> {
    let mut m = Manifest { kbkit_version: env!("CARGO_PKG_VERSION").to_string(), generated_at: now_utc(), files: BTreeMap::new() };
    for rel in RULE_FILES {
        let p = root.path(rel);
        if !p.exists() {
            bail!("rule file {rel} is missing; a manifest cannot be built over an incomplete record");
        }
        m.files.insert(rel.to_string(), sha256_path(&p)?);
    }
    let settings = root.path(crate::settings::SETTINGS_FILE);
    if settings.is_file() {
        m.files.insert(crate::settings::SETTINGS_FILE.to_string(), sha256_path(&settings)?);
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
    crate::paths::atomic_write(&root.path(FILE_MANIFEST), &bytes)?;
    Ok(digest_bytes(&bytes))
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
    let mut report = VerifyReport { manifest_hash: digest_bytes(&bytes), unchanged: vec![], modified: vec![], missing: vec![], remotes: vec![], hooks_not_executable: vec![], repo: gitrepo::is_repo(&root.dir) };
    let mut names: Vec<String> = RULE_FILES.iter().map(|s| s.to_string()).collect();
    for k in m.files.keys() {
        if !names.contains(k) {
            names.push(k.clone());
        }
    }
    for rel in names {
        let fp = root.path(&rel);
        match (fp.exists(), m.files.get(&rel)) {
            (false, _) | (true, None) => report.missing.push(rel),
            (true, Some(expected)) => {
                if &sha256_path(&fp)? == expected {
                    report.unchanged.push(rel);
                } else {
                    report.modified.push(rel);
                }
            }
        }
    }
    if report.repo {
        report.remotes = gitrepo::remotes(&root.dir)?;
        let modes = gitrepo::index_modes(&root.dir, &HOOK_FILES)?;
        for rel in HOOK_FILES {
            let index_bad = modes.get(rel).map(|m| m != "100755").unwrap_or(false);
            let disk_bad = !gitrepo::is_executable_on_disk(&root.path(rel));
            if index_bad || disk_bad {
                report.hooks_not_executable.push(rel.to_string());
            }
        }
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
        println!("  REMOTE     {rmt}");
    }
    for h in &r.hooks_not_executable {
        println!("  HOOK-MODE  {h} is not executable in the git index or on disk");
    }
    if !r.repo {
        println!("verify: UNVERIFIED (not a git repository; the hook and no-remote controls do not exist here)");
    } else if r.clean() {
        println!("verify: clean");
    } else {
        println!("verify: DRIFT; if deliberate: kb manifest accept, then record the hash and reason in STATE_BY_TOPIC.md topic C");
    }
}

pub fn source_tree(dir: &Path) -> Result<Manifest> {
    let mut m = Manifest { kbkit_version: env!("CARGO_PKG_VERSION").to_string(), generated_at: String::new(), files: BTreeMap::new() };
    for top in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "LICENSE", "README.md", "SECURITY.md", ".gitignore", ".gitattributes"] {
        let p = dir.join(top);
        if p.exists() {
            m.files.insert(top.to_string(), sha256_path(&p)?);
        }
    }
    for sub in ["src", "templates", "tests", "packaging", "docs"] {
        let base = dir.join(sub);
        if !base.exists() {
            continue;
        }
        let walker = WalkDir::new(&base).sort_by_file_name().into_iter().filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !(name.starts_with('.') || name == "__pycache__" || (e.depth() == 1 && name == "dist"))
        });
        for entry in walker {
            let entry = entry?;
            if entry.file_type().is_file() {
                let rel = entry.path().strip_prefix(dir)?;
                m.files.insert(to_slash(rel), sha256_path(entry.path())?);
            }
        }
    }
    Ok(m)
}
