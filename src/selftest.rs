use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

use crate::gitrepo;
use crate::init;
use crate::lint;
use crate::manifest;
use crate::paths::{tracked_files, Root, FILE_INDEX, FILE_PROJECT, FILE_TOPIC};

struct Check {
    name: &'static str,
    red: bool,
    green: bool,
    note: String,
}

fn temp_root() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("kbkit-selftest-{}-{}", std::process::id(), nanos))
}

fn append(p: &Path, s: &str) -> Result<String> {
    let orig = fs::read_to_string(p)?;
    fs::write(p, format!("{orig}{s}"))?;
    Ok(orig)
}

fn restore(p: &Path, orig: &str) -> Result<()> {
    fs::write(p, orig)?;
    Ok(())
}

fn fake_pem() -> String {
    format!("{}{}{}", "-----BEGIN ", "PRIVATE KEY", "-----")
}

fn lint_errors(root: &Root) -> Result<usize> {
    Ok(lint::run(root, false)?.errors.len())
}

fn check_lint_mutation(root: &Root, name: &'static str, rel: &str, mutation: &str) -> Result<Check> {
    let p = root.path(rel);
    let orig = append(&p, mutation)?;
    let red = lint_errors(root)? > 0;
    restore(&p, &orig)?;
    let green = lint_errors(root)? == 0;
    Ok(Check { name, red, green, note: format!("mutation in {rel}") })
}

fn commit_all(root: &Root, msg: &str) -> Result<bool> {
    let files: Vec<&str> = tracked_files().into_iter().filter(|f| root.path(f).exists()).collect();
    gitrepo::add(&root.dir, &files)?;
    let out = gitrepo::commit(&root.dir, msg)?;
    Ok(out.status.success())
}

fn check_pre_commit(root: &Root) -> Result<Check> {
    let p = root.path(FILE_PROJECT);
    let orig = append(&p, &format!("\n- 2026-01-01: {}\n", fake_pem()))?;
    let refused = !commit_all(root, "selftest: must be refused")?;
    restore(&p, &orig)?;
    append(&p, "\n- 2026-01-01: selftest clean entry.\n")?;
    let accepted = commit_all(root, "selftest: clean commit")?;
    Ok(Check { name: "git.pre-commit", red: refused, green: accepted, note: "commit with key-shaped line refused; clean commit accepted".into() })
}

fn check_pre_push(root: &Root, tmp: &Path) -> Result<Check> {
    let bare = tmp.join("remote.git");
    gitrepo::git_ok(tmp, &["init", "-q", "--bare", "remote.git"])?;
    gitrepo::git_ok(&root.dir, &["remote", "add", "origin", &crate::paths::to_slash(&bare)])?;
    let push = gitrepo::git(&root.dir, &["push", "-q", "origin", "HEAD"])?;
    let refused = !push.status.success();
    let verify_with_remote = manifest::verify(root)?;
    let red = refused && !verify_with_remote.remotes.is_empty();
    gitrepo::git_ok(&root.dir, &["remote", "remove", "origin"])?;
    let green = manifest::verify(root)?.remotes.is_empty();
    Ok(Check { name: "git.pre-push+verify.remote", red, green, note: "push refused and verify flags the remote; clean after removal".into() })
}

fn check_manifest(root: &Root) -> Result<Check> {
    let p = root.path("ARCHIVAL_PROTOCOL.md");
    let orig = append(&p, "\nsoftened rule\n")?;
    let red = !manifest::verify(root)?.modified.is_empty();
    restore(&p, &orig)?;
    let green = manifest::verify(root)?.clean();
    Ok(Check { name: "manifest.verify", red, green, note: "edited rule doc detected; clean after restore".into() })
}

pub fn run(keep: bool) -> Result<bool> {
    let tmp = temp_root();
    fs::create_dir_all(&tmp)?;
    let root = Root { dir: tmp.join("record") };
    let mut checks: Vec<Check> = Vec::new();
    let mut ok = true;

    if !gitrepo::available() {
        println!("selftest: git not found; every git-backed control is UNVERIFIED");
        return Ok(false);
    }

    init::write_record(&root, "selftest", "selftest", true)?;
    gitrepo::init(&root.dir)?;
    gitrepo::set_local_identity(&root.dir, "kb selftest", "selftest@localhost")?;
    let m = manifest::build(&root)?;
    manifest::save(&root, &m)?;

    let baseline = lint::run(&root, false)?;
    checks.push(Check {
        name: "lint.baseline",
        red: true,
        green: baseline.errors.is_empty(),
        note: format!("{} warning(s) on a fresh record", baseline.warnings.len()),
    });

    checks.push(check_lint_mutation(&root, "lint.section-ref", FILE_TOPIC, "\n- 2026-01-01: see §99.9 for detail\n")?);
    checks.push(check_lint_mutation(&root, "lint.lineage-ref", FILE_INDEX, "\n- 2026-01-01: **Bogus** — L999\n")?);
    checks.push(check_lint_mutation(&root, "lint.secrets", FILE_PROJECT, &format!("\n- 2026-01-01: {}\n", fake_pem()))?);

    let initial = commit_all(&root, "selftest: initial")?;
    checks.push(Check { name: "git.initial-commit", red: true, green: initial, note: "clean record commits through the pre-commit hook".into() });
    if initial {
        checks.push(check_pre_commit(&root)?);
        checks.push(check_pre_push(&root, &tmp)?);
    }
    checks.push(check_manifest(&root)?);

    println!("{:<28} {:<6} {:<6} note", "control", "red", "green");
    for c in &checks {
        let pass = c.red && c.green;
        ok &= pass;
        println!(
            "{:<28} {:<6} {:<6} {}{}",
            c.name,
            if c.red { "yes" } else { "NO" },
            if c.green { "yes" } else { "NO" },
            c.note,
            if pass { "" } else { "  <-- FAIL" }
        );
    }
    println!("selftest: {}", if ok { "PASS (every control seen red and green)" } else { "FAIL" });

    if keep {
        println!("kept {}", tmp.display());
    } else {
        fs::remove_dir_all(&tmp).with_context(|| format!("remove {}", tmp.display()))?;
    }
    Ok(ok)
}
