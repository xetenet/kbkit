use anyhow::Result;
use serde::Serialize;
use std::path::Path;
use std::process::Command;

use crate::embed::{Embedder, DEFAULT_MODEL};
use crate::gitrepo;
use crate::hooks;
use crate::manifest;
use crate::mlog::{MerkleLog, LOG_FILE};
use crate::paths::{display_path, Root, FILE_ARCHIVAL};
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
    pub allow_remote_endpoints: bool,
}

fn line(out: &mut Vec<Line>, check: &str, status: &str, detail: impl Into<String>) {
    out.push(Line { check: check.into(), status: status.into(), detail: detail.into() });
}

fn run_cmd(cmd: &str, args: &[&str]) -> Option<String> {
    Command::new(cmd).args(args).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn machine(path: &Path) -> (Option<f64>, Option<f64>) {
    if cfg!(windows) {
        let drive: String = display_path(&path.canonicalize().unwrap_or_else(|_| path.to_path_buf())).chars().take(1).collect();
        let script = format!("$d=(Get-PSDrive -Name '{drive}' -ErrorAction SilentlyContinue).Free; $m=(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory; \"$d|$m\"");
        let out = run_cmd("powershell.exe", &["-NoProfile", "-Command", &script]).unwrap_or_default();
        let mut it = out.trim().split('|');
        let disk = it.next().and_then(|s| s.parse::<f64>().ok()).map(|b| b / 1_073_741_824.0);
        let ram = it.next().and_then(|s| s.parse::<f64>().ok()).map(|b| b / 1_073_741_824.0);
        (disk, ram)
    } else {
        let disk = run_cmd("df", &["-k", &path.to_string_lossy()]).and_then(|o| o.lines().last().and_then(|l| l.split_whitespace().nth(3)).and_then(|s| s.parse::<f64>().ok())).map(|k| k / 1_048_576.0);
        let ram = if cfg!(target_os = "macos") {
            run_cmd("sysctl", &["-n", "hw.memsize"]).and_then(|s| s.parse::<f64>().ok()).map(|b| b / 1_073_741_824.0)
        } else {
            std::fs::read_to_string("/proc/meminfo").ok().and_then(|s| s.lines().find(|l| l.starts_with("MemTotal:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<f64>().ok())).map(|k| k / 1_048_576.0)
        };
        (disk, ram)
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
            Ok(v) if v.clean() => line(&mut out, "record.verify", "OK", format!("manifest {}, no remote, hooks executable", &v.manifest_hash[..16])),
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
            Some(a) if a < 0.0 => line(&mut out, "record.cadence", "WARN", "newest state file's modification time is in the future; clock skew or a copied file"),
            Some(a) if a < hooks::STALE_HOURS => line(&mut out, "record.cadence", "OK", format!("newest state file {a:.1}h old")),
            Some(a) => line(&mut out, "record.cadence", "WARN", format!("newest state file {a:.1}h old")),
            None => line(&mut out, "record.cadence", "WARN", "no state files"),
        }
    } else {
        line(&mut out, "record", "INFO", "no ARCHIVAL_PROTOCOL.md here; this root is index-only");
        if gitrepo::is_repo(&root.dir) {
            match gitrepo::remotes(&root.dir) {
                Ok(r) if !r.is_empty() => line(&mut out, "root.remote", "INFO", format!("remotes present: {}", r.join(", "))),
                _ => {}
            }
        }
    }
    match crate::settings::load_trusted(&root.dir) {
        Ok(crate::settings::Trust::Approved(st)) => line(&mut out, "settings", "OK", st.guard_line()),
        Ok(crate::settings::Trust::Unapproved(_)) => line(&mut out, "settings", "WARN", "kbkit.toml was not saved on this machine or was edited by hand; kb will not act on it until a person runs kb settings --approve"),
        Ok(crate::settings::Trust::Missing) => line(&mut out, "settings", "MISSING", "no kbkit.toml; the first command that needs it asks, or run kb setup or kb settings"),
        Err(e) => {
            line(&mut out, "settings", "FAIL", e.to_string());
            fail = true;
        }
    }
    if root.path(FILE_ARCHIVAL).exists() && crate::settings::Settings::exists(&root.dir) {
        let gi = std::fs::read_to_string(root.path(".gitignore")).unwrap_or_default();
        if !gi.lines().any(|l| l.trim() == "!kbkit.toml") {
            line(&mut out, "record.settings-tracked", "WARN", "this record's .gitignore predates kbkit.toml, so the settings are not committed; kb init --force rewrites the rule files, .gitignore included, and keeps copies of the old ones");
        }
    }
    let resident = crate::models::resident(&Store::at(&root.dir).dir);
    if resident.is_empty() {
        line(&mut out, "models.resident", "OK", "no model server started by kb is running");
    } else {
        line(&mut out, "models.resident", "WARN", format!("{} still running: {}; kb models stop ends them", resident.len(), resident.iter().map(|e| format!("pid {} {} port {}", e.pid, e.exe, e.port)).collect::<Vec<_>>().join(", ")));
    }
    let store = Store::at(&root.dir);
    if store.exists() {
        match store.load_docs() {
            Ok(docs) => {
                let mut changed = 0usize;
                let mut missing = 0usize;
                for (rel, d) in &docs {
                    let p = Path::new(rel);
                    if p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                        changed += 1;
                        continue;
                    }
                    match std::fs::read(root.dir.join(rel)) {
                        Ok(b) if crate::kbtypes::digest_bytes(&b) == d.hash => {}
                        Ok(_) => changed += 1,
                        Err(_) => missing += 1,
                    }
                }
                if changed == 0 && missing == 0 {
                    line(&mut out, "store.sources", "OK", format!("{} document(s) still match the hashes recorded at ingest", docs.len()));
                } else {
                    line(&mut out, "store.sources", "DRIFT", format!("{changed} changed and {missing} missing of {} document(s); the store no longer describes these files: run kb ingest, and never serve a store you did not build", docs.len()));
                }
            }
            Err(e) => {
                line(&mut out, "store.sources", "FAIL", e.to_string());
                fail = true;
            }
        }
        match store.load_chunks() {
            Err(e) => {
                line(&mut out, "store.chunks", "FAIL", e.to_string());
                fail = true;
            }
            Ok(chunks) => {
                line(&mut out, "store.chunks", "OK", format!("{} chunk(s)", chunks.len()));
                if store.bm25_path().exists() {
                    match crate::bm25::Bm25::load(&store.bm25_path()) {
                        Ok(b) => {
                            let n = b.stats().n;
                            line(&mut out, "store.lexical", if n == chunks.len() { "OK" } else { "DRIFT" }, format!("{n} indexed of {} chunks", chunks.len()));
                            fail |= n != chunks.len();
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
            }
        }
        let lp = store.dir.join(LOG_FILE);
        if lp.exists() {
            match MerkleLog::open(&lp).and_then(|l| l.verify().map(|(n, r)| (n, r, l.partial_tail_bytes))) {
                Ok((n, r, 0)) => line(&mut out, "store.log", "OK", format!("{n} entries, root {}", &r[..16])),
                Ok((n, r, tail)) => line(&mut out, "store.log", "WARN", format!("{n} entries, root {}, {tail} uncommitted byte(s) after the last entry", &r[..16])),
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
            Ok(_) => line(&mut out, "store.floor", "UNCALIBRATED", if store.floor_path().exists() { "floor.json holds no arm useful enough to judge by; relevance verdicts are uncalibrated" } else { "no floor.json; relevance verdicts are uncalibrated" }),
            Err(e) => {
                line(&mut out, "store.floor", "FAIL", e.to_string());
                fail = true;
            }
        }
    } else {
        line(&mut out, "store", "MISSING", "no .kb/ index here; run kb ingest");
    }
    let config = match store.load_config() {
        Ok(c) => c,
        Err(e) => {
            line(&mut out, "store.config", "FAIL", e.to_string());
            fail = true;
            Default::default()
        }
    };
    let local_ok = match crate::netclient::require_local(&[o.embed_url.clone().or(config.embed_url.clone()).as_deref(), o.rerank_url.clone().or(config.rerank_url.clone()).as_deref()], o.allow_remote_endpoints) {
        Ok(()) => true,
        Err(e) => {
            line(&mut out, "endpoints", "FAIL", format!("{e}; neither endpoint was contacted"));
            fail = true;
            false
        }
    };
    match o.embed_url.clone().or(config.embed_url.clone()) {
        Some(url) if !local_ok => line(&mut out, "embed.endpoint", "UNVERIFIED", format!("{url}: not contacted")),
        Some(url) => {
            let e = Embedder::new(&url, config.embed_model.as_deref().unwrap_or(DEFAULT_MODEL), &config.query_instruct).for_queries();
            match e.probe() {
                Ok(dim) => line(&mut out, "embed.endpoint", "OK", format!("{url} model {} dim {dim}", e.model)),
                Err(err) => line(&mut out, "embed.endpoint", "MISSING", format!("{url}: {err}")),
            }
        }
        None => line(&mut out, "embed.endpoint", "NOT CONFIGURED", "no --embed-url and none recorded at ingest"),
    }
    match o.rerank_url.clone().or(config.rerank_url.clone()) {
        Some(url) if !local_ok => line(&mut out, "rerank.endpoint", "UNVERIFIED", format!("{url}: not contacted")),
        Some(url) => {
            let (_, rep) = Reranker::new(&url).rerank("probe", &["one".into(), "two".into()]);
            if rep.failed { line(&mut out, "rerank.endpoint", "MISSING", format!("{url}: {}", rep.reason)) } else { line(&mut out, "rerank.endpoint", "OK", url) }
        }
        None => line(&mut out, "rerank.endpoint", "NOT CONFIGURED", "no --rerank-url and none recorded at ingest"),
    }
    let (disk, ram) = machine(&root.dir);
    match disk {
        Some(g) => line(&mut out, "disk.free", if g < 2.0 { "WARN" } else { "OK" }, format!("{g:.1} GiB free at the root")),
        None => line(&mut out, "disk.free", "UNVERIFIED", "could not measure"),
    }
    match ram {
        Some(g) => line(&mut out, "ram.total", if g < 8.0 { "WARN" } else { "OK" }, format!("{g:.1} GiB")),
        None => line(&mut out, "ram.total", "UNVERIFIED", "could not measure"),
    }
    match o.settings.clone().or_else(hooks::default_claude_settings) {
        Some(p) if p.exists() => {
            let installed = hooks::installed_for(root, &p);
            line(&mut out, "harness.claude-code", if installed { "OK" } else { "MISSING" }, if installed { format!("hooks installed in {}", p.display()) } else { format!("no kb hooks for this root in {}; run kb hooks install --harness claude-code", p.display()) });
        }
        Some(p) => line(&mut out, "harness.claude-code", "MISSING", format!("{} does not exist", p.display())),
        None => line(&mut out, "harness.claude-code", "UNVERIFIED", "no home directory found"),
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
