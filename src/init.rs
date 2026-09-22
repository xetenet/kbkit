use anyhow::{Context, Result};
use std::fs;

use crate::gitrepo;
use crate::manifest;
use crate::paths::{to_slash, Root, FILE_ATTENTION, FILE_TOPIC};
use crate::selftest;
use crate::templates::{render, Vars, TEMPLATES};

pub struct Opts {
    pub owner: String,
    pub project: String,
    pub force: bool,
    pub selftest: bool,
}

pub fn write_record(root: &Root, owner: &str, project: &str, force: bool) -> Result<Vec<&'static str>> {
    for sub in ["", "roles", ".githooks", "archive", "registrar/reports", "registrar/rejected"] {
        fs::create_dir_all(root.path(sub))?;
    }
    let exe = std::env::current_exe().context("current exe")?;
    let vars = Vars {
        owner,
        project,
        date: &chrono::Local::now().format("%Y-%m-%d").to_string(),
        kb_exe: &to_slash(&exe),
    };
    let mut written = Vec::new();
    for t in TEMPLATES {
        let p = root.path(t.path);
        if p.exists() && !force {
            continue;
        }
        fs::write(&p, render(t.body, &vars)).with_context(|| format!("write {}", p.display()))?;
        if t.executable {
            gitrepo::set_executable(&p)?;
        }
        written.push(t.path);
    }
    let attention = root.path(FILE_ATTENTION);
    if !attention.exists() {
        fs::write(&attention, "")?;
    }
    Ok(written)
}

fn record_manifest_hash(root: &Root, hash: &str) -> Result<()> {
    let p = root.path(FILE_TOPIC);
    let text = fs::read_to_string(&p)?.replace("\r\n", "\n");
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let line = format!("- {date}: MANIFEST.json sha256 {hash} at install (`kb init`).");
    let mut out = Vec::new();
    let mut inserted = false;
    let mut in_c = false;
    for l in text.lines() {
        out.push(l.to_string());
        if l.starts_with("## C.") {
            in_c = true;
            continue;
        }
        if in_c && !inserted && l.starts_with("- ") {
            out.push(line.clone());
            inserted = true;
        }
    }
    if !inserted {
        out.push(line);
    }
    fs::write(&p, out.join("\n") + "\n")?;
    Ok(())
}

pub fn run(root: &Root, o: &Opts) -> Result<i32> {
    let written = write_record(root, &o.owner, &o.project, o.force)?;
    for w in &written {
        println!("wrote   {w}");
    }
    if written.is_empty() {
        println!("nothing written (all files present; use --force to overwrite)");
    }
    if gitrepo::available() {
        gitrepo::init(&root.dir)?;
        println!("git     repository ready, hooks in .githooks, no remote");
    } else {
        println!("git     NOT FOUND: rewind, pre-commit lint, and push refusal are UNVERIFIED until git is installed");
    }
    let m = manifest::build(root)?;
    let hash = manifest::save(root, &m)?;
    if written.contains(&FILE_TOPIC) {
        record_manifest_hash(root, &hash)?;
    }
    println!("manifest sha256 {hash}");
    if o.selftest {
        println!();
        let ok = selftest::run(false)?;
        if !ok {
            println!("init: selftest FAILED; this record is not trustworthy until every control has been seen red and green");
            return Ok(1);
        }
    } else {
        println!("selftest skipped (--no-selftest); controls are UNVERIFIED");
    }
    println!();
    println!("next: read WORKING_AGREEMENT.md, then ARCHIVAL_PROTOCOL.md and VERIFIER_PROTOCOL.md; file your first facts into STATE_BY_PROJECT.md §1; commit with `git add <files>` then `git commit`.");
    Ok(0)
}
