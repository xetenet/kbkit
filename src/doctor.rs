use anyhow::Result;
use serde::Serialize;
use std::path::Path;
use std::process::Command;

use crate::embed::{Embedder, DEFAULT_MODEL};
use crate::gitrepo;
use crate::hooks;
use crate::manifest;
use crate::mlog::{MerkleLog, LOG_FILE};
use crate::paths::{Root, FILE_ARCHIVAL};
use crate::rerank::Reranker;
use crate::store::Store;
use crate::vindex::VectorIndex;

#[derive(Serialize)]
pub struct Line {
    pub check: String,
    pub status: String,
    pub detail: String,
}

pub struct Opts {
    pub embed_url: Option<String>,
    pub rerank_url: Option<String>,
    pub settings: Option<std::path::PathBuf>,
}

fn line(out: &mut Vec<Line>, check: &str, status: &str, detail: impl Into<String>) {
    out.push(Line { check: check.into(), status: status.into(), detail: detail.into() });
}

fn run_cmd(cmd: &str, args: &[&str]) -> Option<String> {
    Command::new(cmd).args(args).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn free_disk_gib(path: &Path) -> Option<f64> {
    if cfg!(windows) {
        let drive = path.to_string_lossy().chars().take(2).collect::<String>();
        let out = run_cmd("powershell.exe", &["-NoProfile", "-Command", &format!("(Get-PSDrive -Name '{}').Free", drive.trim_end_matches(':'))])?;
        out.parse::<f64>().ok().map(|b| b / 1_073_741_824.0)
    } else {
        let out = run_cmd("df", &["-k", &path.to_string_lossy()])?;
        let last = out.lines().last()?;
        last.split_whitespace().nth(3)?.parse::<f64>().ok().map(|k| k / 1_048_576.0)
    }
}

fn total_ram_gib() -> Option<f64> {
    if cfg!(windows) {
        run_cmd("powershell.exe", &["-NoProfile", "-Command", "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory"])?.parse::<f64>().ok().map(|b| b / 1_073_741_824.0)
    } else if cfg!(target_os = "macos") {
        run_cmd("sysctl", &["-n", "hw.memsize"])?.parse::<f64>().ok().map(|b| b / 1_073_741_824.0)
    } else {
        let s = std::fs::read_to_string("/proc/meminfo").ok()?;
        s.lines().find(|l| l.starts_with("MemTotal:"))?.split_whitespace().nth(1)?.parse::<f64>().ok().map(|k| k / 1_048_576.0)
    }
}

pub fn run(root: &Root, o: &Opts) -> Result<(Vec<Line>, bool)> {
    let mut out = Vec::new();
    let mut fail = false;
    match run_cmd("git", &["--version"]) {
        Some(v) => line(&mut out, "git", "OK", v),
        None => {
            line(&mut out, "git", "MISSING", "git is not on PATH; rewind, hooks, and push refusal cannot exist");
            fail = true;
        }
    }
    let is_record = root.path(FILE_ARCHIVAL).exists();
    if is_record {
        match manifest::verify(root) {
            Ok(v) if v.clean() => line(&mut out, "record.verify", "OK", format!("manifest {}", &v.manifest_hash[..16])),
            Ok(v) => {
                line(&mut out, "record.verify", "DRIFT", format!("modified {:?} missing {:?} remotes {:?} hook-modes {:?} repo={}", v.modified, v.missing, v.remotes, v.hooks_not_executable, v.repo));
                fail = true;
            }
            Err(e) => {
                line(&mut out, "record.verify", "FAIL", e.to_string());
                fail = true;
            }
        }
        match hooks::newest_state_age_hours(root) {
            Some(a) if a < hooks::STALE_HOURS => line(&mut out, "record.cadence", "OK", format!("newest state file {a:.1}h old")),
            Some(a) => line(&mut out, "record.cadence", "WARN", format!("newest state file {a:.1}h old")),
            None => line(&mut out, "record.cadence", "WARN", "no state files"),
        }
    } else {
        line(&mut out, "record", "INFO", "no ARCHIVAL_PROTOCOL.md here; this root is index-only");
    }
    let store = Store::at(&root.dir);
    if store.exists() {
        let chunks = store.load_chunks()?;
        line(&mut out, "store.chunks", "OK", format!("{} chunk(s)", chunks.len()));
        if store.bm25_path().exists() {
            match crate::bm25::Bm25::load(&store.bm25_path()) {
                Ok(b) => {
                    let s = b.stats();
                    line(&mut out, "store.lexical", if s.n == chunks.len() { "OK" } else { "DRIFT" }, format!("{} indexed of {} chunks", s.n, chunks.len()));
                    if s.n != chunks.len() {
                        fail = true;
                    }
                }
                Err(e) => {
                    line(&mut out, "store.lexical", "FAIL", e.to_string());
                    fail = true;
                }
            }
        } else {
            line(&mut out, "store.lexical", "MISSING", "no bm25.json; run kb ingest");
        }
        if store.vindex_exists() {
            match VectorIndex::load(&store.vindex_dir()) {
                Ok(v) => {
                    let orphans = v.ids().iter().filter(|id| !chunks.contains_key(*id)).count();
                    line(&mut out, "store.dense", if orphans == 0 { "OK" } else { "DRIFT" }, format!("dim {} rows {} orphans {orphans}", v.dim, v.ids().len()));
                }
                Err(e) => {
                    line(&mut out, "store.dense", "FAIL", e.to_string());
                    fail = true;
                }
            }
        } else {
            line(&mut out, "store.dense", "MISSING", "no vector index; searches are lexical and literal only");
        }
        let lp = store.dir.join(LOG_FILE);
        if lp.exists() {
            match MerkleLog::open(&lp).and_then(|l| l.verify()) {
                Ok((n, r)) => line(&mut out, "store.log", "OK", format!("{n} entries, root {}", &r[..16])),
                Err(e) => {
                    line(&mut out, "store.log", "FAIL", e.to_string());
                    fail = true;
                }
            }
        } else {
            line(&mut out, "store.log", "MISSING", "no ingest log; run kb ingest");
        }
        match crate::floor::Floor::load(&store.floor_path()) {
            Ok(f) if f.calibrated() => line(&mut out, "store.floor", "OK", format!("{} calibrated arm(s)", f.arms.len())),
            Ok(_) => line(&mut out, "store.floor", "UNCALIBRATED", "no floor.json; relevance verdicts are uncalibrated"),
            Err(e) => {
                line(&mut out, "store.floor", "FAIL", e.to_string());
                fail = true;
            }
        }
    } else {
        line(&mut out, "store", "MISSING", "no .kb/ index here; run kb ingest");
    }
    let config = store.load_config().unwrap_or_default();
    match o.embed_url.clone().or(config.embed_url.clone()) {
        Some(url) => {
            let e = Embedder::new(&url, config.embed_model.as_deref().unwrap_or(DEFAULT_MODEL), &config.query_instruct).for_queries();
            match e.probe() {
                Ok(dim) => line(&mut out, "embed.endpoint", "OK", format!("{url} model {} dim {dim}", e.model)),
                Err(err) => line(&mut out, "embed.endpoint", "MISSING", format!("{url}: {err}")),
            }
        }
        None => line(&mut out, "embed.endpoint", "NOT CONFIGURED", "no --embed-url and none recorded at ingest"),
    }
    match &o.rerank_url {
        Some(url) => {
            let r = Reranker::new(url, None);
            let (_, rep) = r.rerank("probe", &["one".into(), "two".into()]);
            if rep.failed { line(&mut out, "rerank.endpoint", "MISSING", format!("{url}: {}", rep.reason)) } else { line(&mut out, "rerank.endpoint", "OK", url.clone()) }
        }
        None => line(&mut out, "rerank.endpoint", "NOT CONFIGURED", "no --rerank-url; the floor's preferred arm is absent"),
    }
    match free_disk_gib(&root.dir) {
        Some(g) => line(&mut out, "disk.free", if g < 2.0 { "WARN" } else { "OK" }, format!("{g:.1} GiB free at the root")),
        None => line(&mut out, "disk.free", "UNVERIFIED", "could not measure"),
    }
    match total_ram_gib() {
        Some(g) => line(&mut out, "ram.total", if g < 8.0 { "WARN" } else { "OK" }, format!("{g:.1} GiB")),
        None => line(&mut out, "ram.total", "UNVERIFIED", "could not measure"),
    }
    let settings = o.settings.clone().or_else(hooks::default_claude_settings);
    match settings {
        Some(p) if p.exists() => {
            let text = std::fs::read_to_string(&p).unwrap_or_default();
            let rootp = crate::paths::to_slash(&root.dir);
            let installed = text.contains(&format!("--root \\\"{rootp}\\\" hook")) || text.contains(&format!("--root \"{rootp}\" hook"));
            line(&mut out, "harness.claude-code", if installed { "OK" } else { "MISSING" }, if installed { format!("hooks installed in {}", p.display()) } else { format!("no kb hooks for this root in {}; run kb hooks install --harness claude-code", p.display()) });
        }
        Some(p) => line(&mut out, "harness.claude-code", "MISSING", format!("{} does not exist", p.display())),
        None => line(&mut out, "harness.claude-code", "UNVERIFIED", "no home directory found"),
    }
    if gitrepo::is_repo(&root.dir) {
        match gitrepo::remotes(&root.dir) {
            Ok(r) if r.is_empty() => line(&mut out, "record.remote", "OK", "no remote"),
            Ok(r) => {
                line(&mut out, "record.remote", "FAIL", format!("remotes present: {}", r.join(", ")));
                fail = true;
            }
            Err(e) => line(&mut out, "record.remote", "UNVERIFIED", e.to_string()),
        }
    }
    Ok((out, !fail))
}

pub fn print(lines: &[Line], ok: bool, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({ "ok": ok, "checks": lines }))?);
        return Ok(());
    }
    for l in lines {
        println!("  {:<15} {:<22} {}", l.status, l.check, l.detail);
    }
    println!("doctor: {}", if ok { "no failing check" } else { "FAIL; fix the failing checks above before relying on this root" });
    Ok(())
}
