use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use walkdir::WalkDir;

use crate::bm25::Bm25;
use crate::chunk::chunk_blocks;
use crate::embed::Embedder;
use crate::ignore::{IgnoreRules, PRIVILEGE};
use crate::kbtypes::{chunk_id, digest_bytes, digest_text, doc_id};
use crate::mlog::{MerkleLog, LOG_FILE};
use crate::paths::{display_path, now_utc, to_slash};
use crate::reader::parse_text_bytes;
use crate::secrets;
use crate::store::{ChunkRec, Config, DocRec, Store, IGNORE_MANIFEST_FILE};
use crate::vindex::{embed_signature, VectorIndex};

pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;

pub struct Opts {
    pub embed_url: Option<String>,
    pub embed_model: String,
    pub query_instruct: String,
    pub rerank_url: Option<String>,
    pub retry_base_secs: u64,
    pub include_privileged: bool,
    pub key_file: Option<std::path::PathBuf>,
    pub settings: crate::settings::Settings,
    pub allow_remote: bool,
}

#[derive(Default, Serialize)]
pub struct Report {
    pub root: String,
    pub started: String,
    pub files_seen: usize,
    pub files_excluded: usize,
    pub files_unreadable: Vec<String>,
    pub files_too_large: Vec<String>,
    pub files_empty: Vec<String>,
    pub files_privileged: Vec<String>,
    pub symlinks_skipped: Vec<String>,
    pub files_quarantined: Vec<String>,
    pub files_marked_privileged: usize,
    pub review_groups: usize,
    pub guards: String,
    pub audit_checked: usize,
    pub audit_escalated: usize,
    pub audit_undecided: usize,
    pub audit_note: Option<String>,
    pub embed_launch_note: Option<String>,
    pub secret_lines_withheld: usize,
    pub docs: usize,
    pub docs_unchanged: usize,
    pub chunks: usize,
    pub chunks_duplicate: usize,
    pub chunks_by_tier: BTreeMap<String, usize>,
    pub doc_warnings: BTreeMap<String, Vec<String>>,
    pub excluded: Vec<(String, String)>,
    pub scope_rule_problems: Vec<String>,
    pub embedded: usize,
    pub embed_reused: usize,
    pub embed_failed: Vec<String>,
    pub embed_dim: Option<usize>,
    pub log_entries: usize,
    pub log_root: String,
    pub fatal: Option<String>,
    pub not_done: Vec<String>,
}

fn withhold_secrets(raw: Vec<u8>) -> (Vec<u8>, usize) {
    let text = String::from_utf8_lossy(&raw);
    let drop = secrets::withheld_lines(&text);
    if drop.is_empty() {
        return (raw, 0);
    }
    let kept: Vec<&[u8]> = raw.split(|&b| b == b'\n').enumerate().filter(|(i, _)| !drop.contains(&(i + 1))).map(|(_, l)| l).collect();
    (kept.join(&b'\n'), drop.len())
}

impl Report {
    pub fn clean(&self) -> bool {
        self.files_unreadable.is_empty() && self.files_too_large.is_empty() && self.embed_failed.is_empty() && self.fatal.is_none() && self.audit_undecided == 0
    }

    pub fn add_fatal(&mut self, f: String) {
        self.fatal = Some(match self.fatal.take() {
            Some(prev) => format!("{prev}; {f}"),
            None => f,
        });
    }
}

pub fn run(root: &Path, opts: &Opts) -> Result<Report> {
    let root = root.canonicalize().with_context(|| format!("root {}", root.display()))?;
    let store = Store::at(&root);
    store.ensure()?;
    let mut report = Report { root: display_path(&root), started: now_utc(), ..Default::default() };

    let mut rules = IgnoreRules::load(&root, true)?;
    report.scope_rule_problems = rules.scope_problems.clone();
    let mut candidates: Vec<(String, std::path::PathBuf)> = Vec::new();
    {
        let walker = WalkDir::new(&root).follow_links(false).sort_by_file_name().into_iter().filter_entry(|e| {
            if e.depth() == 0 || !e.file_type().is_dir() {
                return true;
            }
            let rel = to_slash(e.path().strip_prefix(&root).unwrap_or(e.path()));
            let d = rules.decide_rel(&rel, true);
            !d.excluded || d.kind.as_deref() == Some(PRIVILEGE)
        });
        for entry in walker {
            match entry {
                Ok(e) if e.file_type().is_file() => {
                    let rel = to_slash(e.path().strip_prefix(&root).unwrap_or(e.path()));
                    candidates.push((rel, e.path().to_path_buf()));
                }
                Ok(e) if e.file_type().is_symlink() => {
                    let rel = to_slash(e.path().strip_prefix(&root).unwrap_or(e.path()));
                    let d = rules.decide_rel(&rel, false);
                    report.symlinks_skipped.push(if d.excluded && d.kind.as_deref() == Some(PRIVILEGE) { format!("<privileged {}>", &digest_text(&rel)[..16]) } else { rel });
                }
                Ok(_) => {}
                Err(e) => report.files_unreadable.push(format!("{}: {e}", e.path().map(display_path).unwrap_or_default())),
            }
        }
    }

    let s = &opts.settings;
    report.guards = s.guard_line();
    let include_privileged = opts.include_privileged || !s.guard("privilege_skip");
    let patterns_on = s.guard("privilege_patterns");
    let quarantine = s.guard("quarantine_suspects");
    let auditor = crate::audit::Auditor::start(&store.dir, s, opts.allow_remote)?;
    if s.guard("privilege_audit") && auditor.is_none() {
        report.not_done.push("privilege audit: on, but no audit model or server is configured in kbkit.toml; run kb settings to add one".into());
    }
    let pkey = crate::privilege::key()?;
    let mut suspects: BTreeMap<String, (String, Vec<crate::privilege::Hit>)> = BTreeMap::new();
    let mut audit_log: Vec<serde_json::Value> = Vec::new();
    let prior_docs = store.load_docs()?;
    let mut docs: BTreeMap<String, DocRec> = BTreeMap::new();
    let mut chunks: BTreeMap<String, ChunkRec> = BTreeMap::new();
    let mut seen_cids: BTreeSet<String> = BTreeSet::new();

    for (rel, path) in candidates {
        report.files_seen += 1;
        if Path::new(&rel).file_name().map(|n| n == crate::settings::SETTINGS_FILE).unwrap_or(false) {
            report.files_excluded += 1;
            report.excluded.push((rel.clone(), "<kbkit settings file>".into()));
            continue;
        }
        let d = rules.decide(&rel, false);
        if d.excluded && d.kind.as_deref() == Some(PRIVILEGE) {
            if !include_privileged {
                report.files_privileged.push(format!("<privileged {}>", &digest_text(&rel)[..16]));
                continue;
            }
        } else if d.excluded {
            report.files_excluded += 1;
            report.excluded.push((rel.clone(), d.rule.unwrap_or_default()));
            continue;
        }
        if fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > MAX_FILE_BYTES {
            report.files_too_large.push(rel.clone());
            continue;
        }
        let raw = match fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                report.files_unreadable.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let hash = digest_bytes(&raw);
        let did = doc_id(&raw);
        let (raw, withheld) = if s.guard("secrets_withhold") { withhold_secrets(raw) } else { (raw, 0) };
        report.secret_lines_withheld += withheld;
        let (blocks, mut stats) = match parse_text_bytes(&raw) {
            Ok(x) => x,
            Err(why) => {
                report.files_unreadable.push(format!("{rel}: {why}"));
                continue;
            }
        };
        if withheld > 0 {
            stats.warnings.push(format!("{withheld} key-shaped line(s) withheld from the index"));
        }
        if blocks.is_empty() {
            report.files_empty.push(rel.clone());
            continue;
        }
        let mut hits = if patterns_on { crate::privilege::scan(&String::from_utf8_lossy(&raw), &pkey) } else { BTreeSet::new() };
        let already_marked = matches!(crate::privilege::judge(&hits, s, &hash), crate::privilege::Verdict::Marked);
        if let (Some(a), false) = (&auditor, already_marked) {
            report.audit_checked += 1;
            let answer = a.ask(&String::from_utf8_lossy(&raw));
            let (escalate, said) = match &answer {
                Ok(true) => (true, "privileged".to_string()),
                Ok(false) => (false, "not privileged".to_string()),
                Err(e) => {
                    report.audit_undecided += 1;
                    (true, format!("undecided: {e}"))
                }
            };
            if escalate {
                report.audit_escalated += 1;
                hits.insert(crate::privilege::audit_hit(&pkey, &rel, &hash));
            }
            audit_log.push(serde_json::json!({ "path": format!("<held {}>", &digest_text(&rel)[..16]), "hash": hash, "model": a.model_id, "answer": said, "escalated": escalate, "truncated": String::from_utf8_lossy(&raw).chars().count() > crate::audit::MAX_AUDIT_CHARS }));
        }
        match crate::privilege::judge(&hits, s, &hash) {
            crate::privilege::Verdict::Marked if !include_privileged => {
                report.files_marked_privileged += 1;
                report.files_privileged.push(format!("<privileged {}>", &digest_text(&rel)[..16]));
                continue;
            }
            crate::privilege::Verdict::Suspect(open) => {
                suspects.insert(rel.clone(), (hash.clone(), open));
                if quarantine {
                    report.files_quarantined.push(rel.clone());
                    continue;
                }
            }
            _ => {}
        }
        if prior_docs.get(&rel).map(|p| p.hash == hash).unwrap_or(false) {
            report.docs_unchanged += 1;
        }
        let mut ids = Vec::new();
        for c in chunk_blocks(&blocks) {
            let cid = chunk_id(&c.text);
            if !seen_cids.insert(cid.clone()) {
                report.chunks_duplicate += 1;
                ids.push(cid);
                continue;
            }
            *report.chunks_by_tier.entry(c.tier.name().to_string()).or_insert(0) += 1;
            chunks.insert(cid.clone(), ChunkRec { doc: rel.clone(), text: c.text, block: c.meta.block, page: c.meta.page, section: c.meta.section, kind: c.meta.block_kind, tier: c.tier.name().to_string() });
            ids.push(cid);
        }
        if !stats.warnings.is_empty() {
            report.doc_warnings.insert(rel.clone(), stats.warnings.clone());
        }
        docs.insert(rel.clone(), DocRec { id: did, hash, display_name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), chunk_ids: ids, warnings: stats.warnings, withheld_lines: withheld, ingested: now_utc() });
    }
    report.docs = docs.len();
    report.chunks = chunks.len();
    if let Some(a) = auditor {
        match a.finish() {
            Ok(m) => report.audit_note = Some(m),
            Err(e) => report.add_fatal(e.to_string()),
        }
    }
    if report.audit_undecided > 0 {
        report.not_done.push(format!("privilege audit: {} document(s) got no usable answer from the audit model and are held on the review list; check the audit server", report.audit_undecided));
    }
    let review = crate::privilege::build_review(&suspects);
    report.review_groups = review.groups.len();
    let mut embed_url = opts.embed_url.clone();
    let mut embed_launched: Option<crate::models::Launched> = None;
    if embed_url.is_none() && !s.embed_launch.server_path.trim().is_empty() && !s.embed_launch.model_path.trim().is_empty() {
        let port = if s.embed_launch.port == 0 { 8094 } else { s.embed_launch.port };
        match crate::models::launch(&store.dir, Path::new(s.embed_launch.server_path.trim()), Path::new(s.embed_launch.model_path.trim()), port, &["--embedding"], std::time::Duration::from_secs(300)) {
            Ok(l) => {
                embed_url = Some(l.url.clone());
                embed_launched = Some(l);
            }
            Err(e) => report.add_fatal(format!("embedding model launch: {e}")),
        }
    }
    let launched_embedder = embed_launched.is_some();

    let mut bm = Bm25::default();
    for (cid, c) in &chunks {
        bm.add(cid, &c.text);
    }

    let recorded_url = if launched_embedder { None } else { embed_url.as_deref() };
    let config = Config::new(recorded_url, embed_url.as_ref().map(|_| opts.embed_model.as_str()), &opts.query_instruct, opts.rerank_url.as_deref());
    let mut vindex: Option<VectorIndex> = None;
    match &embed_url {
        None => {
            report.not_done.push("dense arm: no embedding endpoint given (--embed-url or KB_EMBED_URL); the index is lexical and literal only".into());
            if store.vindex_exists() {
                report.not_done.push("an earlier dense index exists and was left untouched; searches will not use it until an endpoint is configured".into());
            }
        }
        Some(url) => {
            let mut embedder = Embedder::new(url, &opts.embed_model, &opts.query_instruct);
            embedder.retry_base_secs = opts.retry_base_secs;
            match embedder.probe() {
                Err(e) => report.add_fatal(format!("dense arm: {e}; nothing was embedded and the dense index was left as it was; the lexical index, chunks, and document records were rewritten")),
                Ok(dim) => {
                    report.embed_dim = Some(dim);
                    let cfg_hash = config.embed_config_hash();
                    let key_path = opts.key_file.clone().or_else(crate::machinekey::default_path).context("no place for the machine key: set KB_MACHINE_KEY to a file path, or APPDATA on Windows, or HOME elsewhere")?;
                    let key = crate::machinekey::load_or_create(&key_path)?;
                    let mut vi = if store.vindex_exists() {
                        match VectorIndex::load(&store.vindex_dir()) {
                            Ok(v) if v.dim == dim => v,
                            Ok(v) => {
                                report.not_done.push(format!("dense arm: the existing index has dim {} and the endpoint now returns {dim}; every chunk is re-embedded", v.dim));
                                VectorIndex::new(dim)
                            }
                            Err(e) => {
                                report.not_done.push(format!("dense arm: the existing index was refused ({e}); every chunk is re-embedded"));
                                VectorIndex::new(dim)
                            }
                        }
                    } else {
                        VectorIndex::new(dim)
                    };
                    for stale in vi.ids().to_vec() {
                        if !chunks.contains_key(&stale) {
                            vi.remove(&stale);
                        }
                    }
                    let mut todo: Vec<(String, String, String)> = Vec::new();
                    for (cid, c) in &chunks {
                        let sig = embed_signature(&key, &cfg_hash, &digest_text(&c.text));
                        if vi.signature(cid) == Some(sig.as_str()) {
                            report.embed_reused += 1;
                        } else {
                            vi.remove(cid);
                            todo.push((cid.clone(), c.text.clone(), sig));
                        }
                    }
                    let texts: Vec<String> = todo.iter().map(|t| t.1.clone()).collect();
                    let (vectors, failed, fatal) = embedder.embed_bisect(&texts);
                    for (i, (cid, _, sig)) in todo.iter().enumerate() {
                        if let Some(v) = &vectors[i] {
                            match vi.add(cid, v, sig) {
                                Ok(()) => report.embedded += 1,
                                Err(e) => report.embed_failed.push(format!("{cid}: {e}")),
                            }
                        }
                    }
                    for i in failed {
                        report.embed_failed.push(format!("{}: rejected by the endpoint", todo[i].0));
                    }
                    if let Some(f) = fatal {
                        let left = texts.len() - vectors.iter().filter(|v| v.is_some()).count();
                        report.add_fatal(format!("dense arm: {f}; {left} chunk(s) not embedded this run"));
                    }
                    vindex = Some(vi);
                }
            }
        }
    }

    if let Some(mut l) = embed_launched.take() {
        let pid = l.pid;
        match l.stop() {
            Ok(true) => report.embed_launch_note = Some(format!("embedding model process {pid} started for this run, stopped, and confirmed gone; search and serve start it again when they need it")),
            Ok(false) => report.add_fatal(format!("embedding model process {pid} did not stop; run kb models stop")),
            Err(e) => report.add_fatal(format!("embedding model process {pid}: {e}")),
        }
    }
    crate::privilege::save_review(&store, &review)?;
    bm.save(&store.bm25_path())?;
    if let Some(vi) = &vindex {
        vi.save(&store.vindex_dir())?;
    }
    store.save_chunks(&chunks)?;
    store.save_docs(&docs)?;
    store.save_config(&config)?;
    let manifest: Vec<serde_json::Value> = rules
        .manifest()
        .into_iter()
        .map(|(p, d)| {
            let shown = if d.kind.as_deref() == Some(crate::ignore::PRIVILEGE) { format!("<privileged {}>", &digest_text(&p)[..16]) } else { p };
            serde_json::json!({ "path": shown, "rule": d.rule, "file": d.file, "line": d.line, "kind": d.kind })
        })
        .collect();
    store.write_json(IGNORE_MANIFEST_FILE, &manifest)?;
    let cfg_hash = config.embed_config_hash();
    let mut log = MerkleLog::open(&store.dir.join(LOG_FILE))?;
    log.append("config", &serde_json::json!({ "root": report.root, "started": report.started, "embed_model": config.embed_model, "embed_url": config.embed_url, "code_version": config.code_version, "guards": s.guard_hash() }), &cfg_hash)?;
    for (path, rule) in &report.excluded {
        log.append("ingest", &serde_json::json!({ "path": path, "excluded": true, "rule": rule }), &cfg_hash)?;
    }
    for u in &report.files_unreadable {
        log.append("ingest", &serde_json::json!({ "path": u.split(": ").next().unwrap_or(u), "unparsed": true }), &cfg_hash)?;
    }
    for e in &report.files_empty {
        log.append("ingest", &serde_json::json!({ "path": e, "chunks": 0 }), &cfg_hash)?;
    }
    for p in &report.files_privileged {
        log.append("ingest", &serde_json::json!({ "path": p, "privileged": true, "skipped": true }), &cfg_hash)?;
    }
    for q in &report.files_quarantined {
        log.append("ingest", &serde_json::json!({ "path": format!("<held {}>", &digest_text(q)[..16]), "quarantined": true, "rules": suspects.get(q).map(|(_, h)| h.iter().map(|x| x.rule.clone()).collect::<Vec<_>>()).unwrap_or_default() }), &cfg_hash)?;
    }
    for a in &audit_log {
        log.append("audit", a, &cfg_hash)?;
    }
    for (path, d) in &docs {
        log.append("ingest", &serde_json::json!({ "path": path, "doc_id": d.id, "hash": d.hash, "chunks": d.chunk_ids.len(), "withheld_lines": d.withheld_lines }), &cfg_hash)?;
    }
    let (n, r) = log.verify()?;
    report.log_entries = n;
    report.log_root = r;
    store.save_report(&report)?;
    Ok(report)
}

pub fn print(r: &Report) {
    println!("ingest {}", r.root);
    println!("  files      seen {}  excluded {}  unreadable {}  too-large {}  empty {}", r.files_seen, r.files_excluded, r.files_unreadable.len(), r.files_too_large.len(), r.files_empty.len());
    println!("  documents  {}  (unchanged since last run: {})", r.docs, r.docs_unchanged);
    println!("  {}", r.guards);
    println!("  withheld   {} key-shaped line(s) kept out of the index; {} privileged file(s) skipped{}", r.secret_lines_withheld, r.files_privileged.len(), if r.files_privileged.is_empty() { "" } else { " (--include-privileged to index them)" });
    println!("  review     {} group(s) on the privilege review list; {} file(s) held out until you rule{}", r.review_groups, r.files_quarantined.len(), if r.review_groups > 0 { " (kb privilege review)" } else { "" });
    if r.audit_checked > 0 {
        println!("  audit      {} document(s) checked, {} escalated, {} undecided", r.audit_checked, r.audit_escalated, r.audit_undecided);
    }
    for n in r.audit_note.iter().chain(r.embed_launch_note.iter()) {
        println!("  model      {}", crate::paths::printable_line(n));
    }
    let tiers: Vec<String> = r.chunks_by_tier.iter().map(|(k, v)| format!("{k} {v}")).collect();
    println!("  chunks     {}  duplicates {}  by tier: {}", r.chunks, r.chunks_duplicate, if tiers.is_empty() { "none".into() } else { tiers.join(", ") });
    match r.embed_dim {
        Some(d) => println!("  dense      dim {d}  embedded {}  reused {}  failed {}", r.embedded, r.embed_reused, r.embed_failed.len()),
        None => println!("  dense      not built"),
    }
    println!("  log        {} entries, root {}", r.log_entries, &r.log_root[..16.min(r.log_root.len())]);
    for (doc, ws) in r.doc_warnings.iter().take(20) {
        for w in ws {
            println!("  warning    {}: {}", crate::paths::printable_line(doc), crate::paths::printable_line(w.split(':').next().unwrap_or(w)));
        }
    }
    for u in r.files_unreadable.iter().take(20) {
        println!("  unreadable {}", crate::paths::printable_line(u));
    }
    for p in &r.scope_rule_problems {
        println!("  rule       {}", crate::paths::printable_line(p));
    }
    for f in r.embed_failed.iter().take(20) {
        println!("  embed-fail {}", crate::paths::printable_line(f));
    }
    for l in r.symlinks_skipped.iter().take(20) {
        println!("  symlink    {} (not followed, not read)", crate::paths::printable_line(l));
    }
    if let Some(f) = &r.fatal {
        println!("  FATAL      {}", crate::paths::printable_line(f));
    }
    println!("NOT done this run:");
    if r.not_done.is_empty() && r.fatal.is_none() {
        println!("  none");
    }
    for n in &r.not_done {
        println!("  {}", crate::paths::printable_line(n));
    }
    println!("report: .kb/ingest-report.json; exclusions with rules: .kb/ignore-manifest.json");
}
