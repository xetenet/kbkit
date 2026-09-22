use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use walkdir::WalkDir;

use crate::bm25::Bm25;
use crate::chunk::chunk_blocks;
use crate::embed::Embedder;
use crate::ignore::IgnoreRules;
use crate::kbtypes::{chunk_id, digest_bytes, digest_text, doc_id};
use crate::paths::to_slash;
use crate::reader::parse_text_bytes;
use crate::store::{ChunkRec, Config, DocRec, Store};
use crate::vindex::{embed_signature, VectorIndex};

pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;

pub struct Opts {
    pub embed_url: Option<String>,
    pub embed_model: String,
    pub query_instruct: String,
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
    pub docs: usize,
    pub docs_unchanged: usize,
    pub chunks: usize,
    pub chunks_duplicate: usize,
    pub chunks_by_tier: BTreeMap<String, usize>,
    pub doc_warnings: BTreeMap<String, Vec<String>>,
    pub excluded: Vec<(String, String)>,
    pub scope_rule_problems: usize,
    pub embedded: usize,
    pub embed_reused: usize,
    pub embed_failed: Vec<String>,
    pub embed_dim: Option<usize>,
    pub not_done: Vec<String>,
}

fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn run(root: &Path, opts: &Opts) -> Result<Report> {
    let root = root.canonicalize().with_context(|| format!("root {}", root.display()))?;
    let store = Store::at(&root);
    store.ensure()?;
    let mut report = Report { root: to_slash(&root), started: now(), ..Default::default() };

    let mut rules = IgnoreRules::load(&root, true)?;
    report.scope_rule_problems = rules.scope_problems.len();
    let mut candidates: Vec<(String, std::path::PathBuf)> = Vec::new();
    {
        let filter_rules = IgnoreRules::load(&root, true)?;
        let walker = WalkDir::new(&root).follow_links(false).sort_by_file_name().into_iter().filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            let rel = to_slash(e.path().strip_prefix(&root).unwrap_or(e.path()));
            if e.file_type().is_dir() {
                return !filter_rules.decide_rel(&rel, true).excluded;
            }
            true
        });
        for entry in walker {
            let entry = entry?;
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = to_slash(entry.path().strip_prefix(&root).unwrap_or(entry.path()));
            candidates.push((rel, entry.path().to_path_buf()));
        }
    }

    let prior_docs = store.load_docs()?;
    let mut docs: BTreeMap<String, DocRec> = BTreeMap::new();
    let mut chunks: BTreeMap<String, ChunkRec> = BTreeMap::new();
    let mut seen_cids: BTreeSet<String> = BTreeSet::new();

    for (rel, path) in candidates {
        report.files_seen += 1;
        let d = rules.decide(&rel, false);
        if d.excluded {
            report.files_excluded += 1;
            report.excluded.push((rel.clone(), d.rule.unwrap_or_default()));
            continue;
        }
        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if size > MAX_FILE_BYTES {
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
        let (blocks, stats) = match parse_text_bytes(&raw) {
            Ok(x) => x,
            Err(why) => {
                report.files_unreadable.push(format!("{rel}: {why}"));
                continue;
            }
        };
        if blocks.is_empty() {
            report.files_empty.push(rel.clone());
            continue;
        }
        if let Some(prev) = prior_docs.get(&rel) {
            if prev.hash == hash {
                report.docs_unchanged += 1;
            }
        }
        let outs = chunk_blocks(&blocks);
        let mut ids = Vec::new();
        for c in outs {
            let cid = chunk_id(&c.text);
            if !seen_cids.insert(cid.clone()) {
                report.chunks_duplicate += 1;
                ids.push(cid);
                continue;
            }
            *report.chunks_by_tier.entry(c.tier.name().to_string()).or_insert(0) += 1;
            chunks.insert(
                cid.clone(),
                ChunkRec {
                    id: cid.clone(),
                    doc: rel.clone(),
                    text: c.text,
                    block: c.meta.block,
                    page: c.meta.page,
                    section: c.meta.section,
                    kind: c.meta.block_kind,
                    tier: c.tier.name().to_string(),
                },
            );
            ids.push(cid);
        }
        if !stats.warnings.is_empty() {
            report.doc_warnings.insert(rel.clone(), stats.warnings.clone());
        }
        docs.insert(
            rel.clone(),
            DocRec {
                id: did,
                path: rel.clone(),
                hash,
                display_name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                chunk_ids: ids,
                blocks: stats.blocks,
                chars: stats.chars,
                warnings: stats.warnings,
                ingested: now(),
            },
        );
    }
    report.docs = docs.len();
    report.chunks = chunks.len();

    let mut bm = Bm25::default();
    for (cid, c) in &chunks {
        bm.add(cid, &c.text);
    }
    bm.save(&store.bm25_path())?;

    let mut config = Config::new(opts.embed_url.as_deref(), opts.embed_url.as_ref().map(|_| opts.embed_model.as_str()), &opts.query_instruct);
    match &opts.embed_url {
        None => {
            report.not_done.push("dense arm: no embedding endpoint given (--embed-url or KB_EMBED_URL); the index is lexical and literal only".into());
            let vdir = store.vindex_dir();
            if vdir.exists() {
                report.not_done.push("an earlier dense index exists and was left untouched; searches will not use it until an endpoint is configured".into());
            }
        }
        Some(url) => {
            let embedder = Embedder::new(url, &opts.embed_model, &opts.query_instruct);
            let dim = embedder.probe().context("embedding endpoint probe")?;
            config.embed_dim = Some(dim);
            report.embed_dim = Some(dim);
            let cfg_hash = config.embed_config_hash();
            let mut vindex = match VectorIndex::load(&store.vindex_dir()) {
                Ok(v) if v.dim == dim => v,
                _ => VectorIndex::new(dim),
            };
            for stale in vindex.ids().to_vec() {
                if !chunks.contains_key(&stale) {
                    vindex.remove(&stale);
                }
            }
            let mut todo: Vec<(String, String, String)> = Vec::new();
            for (cid, c) in &chunks {
                let sig = embed_signature(&cfg_hash, &digest_text(&c.text));
                if vindex.signature(cid) == Some(sig.as_str()) {
                    report.embed_reused += 1;
                } else {
                    todo.push((cid.clone(), c.text.clone(), sig));
                }
            }
            let texts: Vec<String> = todo.iter().map(|t| t.1.clone()).collect();
            let (vectors, failed, fatal) = embedder.embed_bisect(&texts);
            if let Some(f) = fatal {
                report.not_done.push(format!("dense arm: embedding stopped ({f}); {} chunk(s) not embedded this run", texts.len() - vectors.iter().filter(|v| v.is_some()).count()));
            }
            for (i, (cid, _, sig)) in todo.iter().enumerate() {
                if let Some(v) = &vectors[i] {
                    let meta = serde_json::json!({ "doc": chunks[cid].doc, "section": chunks[cid].section, "tier": chunks[cid].tier });
                    vindex.add(cid, v, sig, meta)?;
                    report.embedded += 1;
                }
            }
            for i in failed {
                report.embed_failed.push(todo[i].0.clone());
            }
            vindex.save(&store.vindex_dir())?;
        }
    }

    store.save_chunks(&chunks)?;
    store.save_docs(&docs)?;
    store.save_config(&config)?;
    let manifest: Vec<serde_json::Value> = rules.manifest().into_iter().map(|(p, d)| serde_json::json!({ "path": p, "rule": d.rule, "file": d.file, "line": d.line, "kind": d.kind })).collect();
    fs::write(store.dir.join("ignore-manifest.json"), serde_json::to_vec_pretty(&manifest)?)?;
    store.save_report(&report)?;
    Ok(report)
}

pub fn print(r: &Report) {
    println!("ingest {}", r.root);
    println!("  files      seen {}  excluded {}  unreadable {}  too-large {}  empty {}", r.files_seen, r.files_excluded, r.files_unreadable.len(), r.files_too_large.len(), r.files_empty.len());
    println!("  documents  {}  (unchanged since last run: {})", r.docs, r.docs_unchanged);
    let tiers: Vec<String> = r.chunks_by_tier.iter().map(|(k, v)| format!("{k} {v}")).collect();
    println!("  chunks     {}  duplicates {}  by tier: {}", r.chunks, r.chunks_duplicate, if tiers.is_empty() { "none".into() } else { tiers.join(", ") });
    match r.embed_dim {
        Some(d) => println!("  dense      dim {d}  embedded {}  reused {}  failed {}", r.embedded, r.embed_reused, r.embed_failed.len()),
        None => println!("  dense      not built"),
    }
    if !r.doc_warnings.is_empty() {
        println!("  warnings   {} document(s):", r.doc_warnings.len());
        for (doc, ws) in r.doc_warnings.iter().take(20) {
            for w in ws {
                println!("    {doc}: {}", w.split(':').next().unwrap_or(w));
            }
        }
    }
    for u in r.files_unreadable.iter().take(20) {
        println!("  unreadable {u}");
    }
    if r.scope_rule_problems > 0 {
        println!("  {} malformed scope rule(s) ignored; see stderr", r.scope_rule_problems);
    }
    println!("NOT done this run:");
    if r.not_done.is_empty() {
        println!("  none");
    }
    for n in &r.not_done {
        println!("  {n}");
    }
    println!("report written to .kb/ingest-report.json; exclusions with their rules in .kb/ignore-manifest.json");
}
