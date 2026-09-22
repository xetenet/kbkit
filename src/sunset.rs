use anyhow::Result;
use serde::Serialize;
use std::path::Path;

use crate::board::Board;
use crate::gitrepo;
use crate::hooks::{newest_state_age_hours, STALE_HOURS};
use crate::lint;
use crate::manifest;
use crate::paths::{display_path, Root};

#[derive(Serialize)]
pub struct Step {
    pub step: String,
    pub status: String,
    pub detail: String,
}

#[derive(Serialize)]
pub struct Report {
    pub session: String,
    pub steps: Vec<Step>,
    pub judgment: Vec<String>,
    pub ok: bool,
}

fn step(steps: &mut Vec<Step>, name: &str, ok: bool, detail: impl Into<String>) {
    steps.push(Step { step: name.into(), status: if ok { "PASS".into() } else { "FAIL".into() }, detail: detail.into() });
}

pub fn run(root: &Root, session: &str, repos: &[String]) -> Result<Report> {
    root.require()?;
    let mut steps = Vec::new();
    let l = lint::run(root, false)?;
    step(&mut steps, "record.lint", l.errors.is_empty(), format!("{} error(s), {} warning(s)", l.errors.len(), l.warnings.len()));
    match newest_state_age_hours(root) {
        Some(a) if a < 0.0 => step(&mut steps, "record.filed", false, "newest state file's modification time is in the future; re-save it after filing"),
        Some(a) => step(&mut steps, "record.filed", a < STALE_HOURS, format!("newest state file updated {a:.1}h ago")),
        None => step(&mut steps, "record.filed", false, "no state file found"),
    }
    if gitrepo::is_repo(&root.dir) {
        let dirty = gitrepo::git_ok(&root.dir, &["status", "--porcelain"])?;
        step(&mut steps, "record.committed", dirty.trim().is_empty(), if dirty.trim().is_empty() { "clean".to_string() } else { format!("uncommitted: {}", dirty.lines().map(|l| l.trim()).collect::<Vec<_>>().join("; ")) });
        let v = manifest::verify(root)?;
        step(&mut steps, "record.verify", v.clean(), if v.clean() { "clean".to_string() } else { format!("modified {:?} missing {:?} remotes {:?}", v.modified, v.missing, v.remotes) });
        let head = gitrepo::git_ok(&root.dir, &["rev-parse", "--short", "HEAD"]).unwrap_or_else(|_| "none".into());
        steps.push(Step { step: "record.head".into(), status: "INFO".into(), detail: head });
    } else {
        step(&mut steps, "record.committed", false, "the record is not a git repository");
    }
    for r in repos {
        let dir = Path::new(r);
        let label = display_path(dir);
        if !gitrepo::is_repo(dir) {
            step(&mut steps, &format!("repo.{label}"), false, "not a git repository");
            continue;
        }
        let dirty = gitrepo::git_ok(dir, &["status", "--porcelain"])?;
        let branch = gitrepo::git_ok(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_else(|_| "?".into());
        let head = gitrepo::git_ok(dir, &["rev-parse", "--short", "HEAD"]).unwrap_or_else(|_| "?".into());
        step(&mut steps, &format!("repo.{label}.committed"), dirty.trim().is_empty(), format!("branch {branch} @ {head}{}", if dirty.trim().is_empty() { "" } else { "; working tree dirty" }));
        match gitrepo::git_ok(dir, &["rev-list", "--left-right", "--count", "HEAD...@{u}"]) {
            Ok(counts) => {
                let ahead: u64 = counts.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
                step(&mut steps, &format!("repo.{label}.pushed"), ahead == 0, format!("branch {branch}: {ahead} commit(s) ahead of upstream"));
            }
            Err(_) => step(&mut steps, &format!("repo.{label}.pushed"), false, format!("branch {branch} has no upstream; push it, or record the branch name and why it stays local, then re-run without --repo for it")),
        }
    }
    let board = Board::open(&root.dir)?;
    let known = board.has_session(session);
    step(&mut steps, "board.session", known, if known { format!("session {session} is on the board") } else { format!("session {session} is not on the board; the id is misspelled or the session never registered a thread") });
    let building: Vec<String> = board.session_threads(session).iter().filter(|t| t["status"] == serde_json::json!("building")).filter_map(|t| t["id"].as_str().map(|s| s.to_string())).collect();
    step(&mut steps, "board.threads", building.is_empty(), if building.is_empty() { "no thread left at building".to_string() } else { format!("still building: {}", building.join(", ")) });
    let held = board.session_claims(session);
    step(&mut steps, "board.claims", held.is_empty(), if held.is_empty() { "no claims held".to_string() } else { format!("held: {}", held.join(", ")) });
    let ok = steps.iter().all(|s| s.status != "FAIL");
    let judgment = vec![
        "Record the unfinished and the ugly: half-built, uncommitted with its path, blocked and on whom, tried and failed.".to_string(),
        "Retract in place, with a dated note, anything filed this session that proved wrong.".to_string(),
        "Name every branch you pushed, and where, in STATE_BY_PROJECT.md.".to_string(),
        "Stop what should not outlive the session; note what is deliberately left running.".to_string(),
        "Report: what landed with hashes, what did not and why, what keeps running, the single next thing.".to_string(),
    ];
    Ok(Report { session: session.to_string(), steps, judgment, ok })
}

pub fn print(r: &Report, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(r)?);
        return Ok(());
    }
    println!("sunset {}", r.session);
    for s in &r.steps {
        println!("  {:<6} {:<28} {}", s.status, s.step, s.detail);
    }
    println!("YOU, before closing (no tool can check these):");
    for j in &r.judgment {
        println!("  - {j}");
    }
    println!("sunset: {}", if r.ok { "mechanical steps PASS" } else { "BLOCKED by a failing step above" });
    Ok(())
}
