use anyhow::{bail, Context, Result};
use std::fs;

use crate::gitrepo;
use crate::manifest;
use crate::paths::{atomic_write, display_path, lf, to_slash, today, Root, FILE_ATTENTION, FILE_TOPIC, HOOK_FILES, RULE_FILES};
use crate::selftest;
use crate::templates::{render, Vars, TEMPLATES};

pub struct Opts {
    pub owner: String,
    pub project: String,
    pub force: bool,
    pub selftest: bool,
    pub quiet: bool,
    pub settings: Option<crate::settings::Settings>,
}

pub fn write_record(root: &Root, owner: &str, project: &str, force: bool) -> Result<Vec<&'static str>> {
    for sub in ["", "roles", ".githooks"] {
        fs::create_dir_all(root.path(sub))?;
    }
    let exe = std::env::current_exe().context("current exe")?;
    let vars = Vars { owner, project, date: &today(), kb_exe: &to_slash(&exe).replace('\'', "'\\''") };
    let mut written = Vec::new();
    for t in TEMPLATES {
        let p = root.path(t.path);
        let is_rule = RULE_FILES.contains(&t.path);
        if p.exists() && !(force && is_rule) {
            continue;
        }
        let body = render(t.body, &vars);
        if p.exists() {
            let old = fs::read(&p)?;
            if old != body.as_bytes() {
                let keep = p.with_file_name(format!("{}.before-force-{}", t.path.rsplit('/').next().unwrap_or(t.path), today()));
                if !keep.exists() {
                    fs::write(&keep, &old)?;
                }
            }
        }
        crate::paths::atomic_write(&p, body.as_bytes()).with_context(|| format!("write {}", p.display()))?;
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
    let text = lf(&fs::read_to_string(&p)?);
    let line = format!("- {}: rule documents hashed; MANIFEST.json sha256 {hash} (`kb init`).", today());
    let mut out = Vec::new();
    let mut inserted = false;
    let mut in_c = false;
    for l in text.lines() {
        if l.starts_with("## ") {
            in_c = l.starts_with("## C.");
        }
        if in_c && !inserted && l.starts_with("- ") {
            if !l.contains("(none yet)") {
                out.push(l.to_string());
            }
            out.push(line.clone());
            inserted = true;
            continue;
        }
        out.push(l.to_string());
    }
    if !inserted {
        out.push(line);
    }
    atomic_write(&p, (out.join("\n") + "\n").as_bytes())?;
    Ok(())
}

fn refuse_foreign(root: &Root, force: bool) -> Result<()> {
    if gitrepo::is_repo(&root.dir) {
        let remotes = gitrepo::remotes(&root.dir)?;
        if !remotes.is_empty() {
            bail!("{} is a git repository with remote(s) {}; a record never has a remote. Initialise the record in its own directory", display_path(&root.dir), remotes.join(", "));
        }
    }
    let gi = root.path(".gitignore");
    if gi.exists() {
        let ours = fs::read_to_string(&gi).map(|s| s.starts_with("# Allowlist-only")).unwrap_or(false);
        if !ours {
            if !force {
                bail!("{} already has a .gitignore that kb did not write; the allowlist rule cannot hold beside it. Pass --force to replace it (a copy is kept as .gitignore.before-kb-init)", display_path(&root.dir));
            }
            let keep = root.path(".gitignore.before-kb-init");
            if !keep.exists() {
                fs::copy(&gi, &keep)?;
            }
        }
    }
    if gitrepo::is_repo(&root.dir) {
        let hp = gitrepo::git_ok(&root.dir, &["config", "--get", "core.hooksPath"]).unwrap_or_default();
        let hp = hp.trim();
        if !hp.is_empty() && hp != ".githooks" && !force {
            bail!("{} is already a git repository with core.hooksPath = {hp}; kb init would rewire its hooks. Pass --force to accept that", display_path(&root.dir));
        }
        let hooks_dir = gitrepo::git_ok(&root.dir, &["rev-parse", "--git-path", "hooks"]).map(|s| root.dir.join(s.trim())).unwrap_or_else(|_| root.path(".git/hooks"));
        let live_hooks: Vec<String> = fs::read_dir(&hooks_dir).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| !n.ends_with(".sample")).collect()).unwrap_or_default();
        if !live_hooks.is_empty() && hp != ".githooks" && !force {
            bail!("{} has active hooks in .git/hooks ({}); kb init points git at .githooks and they would stop running. Pass --force to accept that", display_path(&root.dir), live_hooks.join(", "));
        }
    }
    Ok(())
}

pub fn run(root: &Root, o: &Opts) -> Result<i32> {
    let say = |s: &str| {
        if !o.quiet {
            println!("{s}");
        }
    };
    refuse_foreign(root, o.force)?;
    let written = write_record(root, &o.owner, &o.project, o.force)?;
    match (&o.settings, crate::settings::Settings::exists(&root.dir)) {
        (Some(s), _) => {
            let mut s = s.clone();
            s.save(&root.dir, "kb setup")?;
            say(&format!("wrote   kbkit.toml ({})", s.guard_line()));
        }
        (None, false) => {
            let mut s = crate::settings::Settings::defaults();
            s.save(&root.dir, "kb init defaults")?;
            say(&format!("wrote   kbkit.toml with every guard on; change them with kb settings ({})", s.guard_line()));
        }
        (None, true) => {}
    }
    for w in &written {
        say(&format!("wrote   {w}"));
    }
    if gitrepo::available() {
        gitrepo::init(&root.dir)?;
        gitrepo::stage_executable(&root.dir, &HOOK_FILES)?;
        let remotes = gitrepo::remotes(&root.dir).unwrap_or_default();
        say(&format!("git     repository ready: core.hooksPath=.githooks and core.autocrlf=false set, hooks in .githooks staged executable, {}", if remotes.is_empty() { "no remote".to_string() } else { format!("REMOTE PRESENT: {}", remotes.join(", ")) }));
    } else {
        say("git     NOT FOUND: rewind, pre-commit lint, and push refusal are UNVERIFIED until git is installed");
    }
    let rules_written = written.iter().any(|w| RULE_FILES.contains(w));
    if rules_written || !root.path(crate::paths::FILE_MANIFEST).exists() {
        let hash = manifest::save(root, &manifest::build(root)?)?;
        record_manifest_hash(root, &hash)?;
        say(&format!("manifest sha256 {hash}; recorded in STATE_BY_TOPIC.md topic C"));
    } else {
        say("nothing written (all files present; --force rewrites the rule files only)");
        let report = manifest::verify(root)?;
        if !o.quiet {
            manifest::print_verify(&report);
        }
        if !report.clean() {
            return Ok(1);
        }
    }
    if o.selftest {
        say("");
        if !selftest::run(false)? {
            say("init: selftest FAILED");
            return Ok(1);
        }
    } else {
        say("selftest skipped (--no-selftest); controls are UNVERIFIED");
    }
    say("");
    say("next: read WORKING_AGREEMENT.md, then ARCHIVAL_PROTOCOL.md and VERIFIER_PROTOCOL.md; file your first facts into STATE_BY_PROJECT.md §1; commit with `git add <files>` then `git commit`.");
    Ok(0)
}
