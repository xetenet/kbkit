use anyhow::{bail, Result};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

use crate::bm25::Bm25;
use crate::embed::Embedder;
use crate::floor::{Floor, Verdict};
use crate::fusion::{fuse, literal_ids, Hit};
use crate::store::Store;
use crate::vindex::VectorIndex;

pub struct Opts {
    pub k: usize,
    pub json: bool,
    pub full: bool,
}

#[derive(Serialize)]
pub struct Passage {
    pub id: String,
    pub doc: String,
    pub section: Option<String>,
    pub tier: String,
    pub literal: bool,
    pub arm_ranks: HashMap<String, usize>,
    pub arm_scores: HashMap<String, f64>,
    pub text: String,
}

#[derive(Serialize)]
pub struct Answer {
    pub query: String,
    pub relevance: String,
    pub calibration: Option<String>,
    pub arms: Vec<String>,
    pub corpus_chunks: usize,
    pub corpus_docs: usize,
    pub passages: Vec<Passage>,
    pub notes: Vec<String>,
}

pub fn run(root: &Path, query: &str, opts: &Opts) -> Result<Answer> {
    let store = Store::at(root);
    if !store.exists() {
        bail!("no index under {}; run `kb ingest` first", store.dir.display());
    }
    let chunks = store.load_chunks()?;
    let docs = store.load_docs()?;
    let config = store.load_config()?;
    let mut notes: Vec<String> = Vec::new();
    let mut arms: Vec<String> = Vec::new();
    let over = opts.k.max(1) * 3;

    let lexical: Option<Vec<(String, f64)>> = if store.bm25_path().exists() {
        let mut bm = Bm25::load(&store.bm25_path())?;
        arms.push("lexical".into());
        Some(bm.search(query, over))
    } else {
        notes.push("lexical arm absent: no bm25.json".into());
        None
    };

    let dense: Option<Vec<(String, f64)>> = match (&config.embed_url, store.vindex_dir().join("vindex.json").exists()) {
        (Some(url), true) => {
            let embedder = Embedder::new(url, config.embed_model.as_deref().unwrap_or("qwen3-embed"), &config.query_instruct);
            match embedder.embed(&[query.to_string()], true) {
                Ok(v) => {
                    let mut vi = VectorIndex::load(&store.vindex_dir())?;
                    arms.push("dense".into());
                    Some(vi.search(&v[0], over)?)
                }
                Err(e) => {
                    notes.push(format!("dense arm skipped: embedding endpoint failed ({e}); results are lexical and literal only"));
                    None
                }
            }
        }
        (None, true) => {
            notes.push("dense arm skipped: an index exists but no embedding endpoint is configured".into());
            None
        }
        _ => {
            notes.push("dense arm absent: the index was built lexical-only".into());
            None
        }
    };

    let texts: Vec<(&String, &String)> = chunks.iter().map(|(id, c)| (id, &c.text)).collect();
    let literal = literal_ids(query, texts.into_iter(), opts.k);
    if !literal.is_empty() {
        arms.push("literal".into());
    }

    let hits: Vec<Hit> = fuse(dense.as_deref(), lexical.as_deref(), &literal, opts.k);
    let floor = Floor::load(&store.floor_path())?;
    let (verdict, cal) = floor.judge_results(hits.iter().map(|h| &h.arm_scores));
    let relevance = if !literal.is_empty() { "literal".to_string() } else { verdict.name().to_string() };
    if verdict == Verdict::Uncalibrated && literal.is_empty() {
        notes.push("relevance is uncalibrated: no floor.json in the store, so weak and strong cannot be told apart; results are shown unlabelled".into());
    }

    let passages = hits
        .into_iter()
        .filter_map(|h| {
            let c = chunks.get(&h.id)?;
            let text = if opts.full { c.text.clone() } else { c.text.chars().take(400).collect::<String>() };
            Some(Passage { id: h.id, doc: c.doc.clone(), section: c.section.clone(), tier: c.tier.clone(), literal: h.literal, arm_ranks: h.arm_ranks, arm_scores: h.arm_scores, text })
        })
        .collect();

    Ok(Answer {
        query: query.to_string(),
        relevance,
        calibration: cal.map(|c| c.describe()),
        arms,
        corpus_chunks: chunks.len(),
        corpus_docs: docs.len(),
        passages,
        notes,
    })
}

pub fn print(a: &Answer, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(a)?);
        return Ok(());
    }
    println!("query      {}", a.query);
    println!("relevance  {}{}", a.relevance, a.calibration.as_ref().map(|c| format!("  ({c})")).unwrap_or_default());
    println!("arms       {}   corpus {} chunks / {} docs", if a.arms.is_empty() { "none".into() } else { a.arms.join(", ") }, a.corpus_chunks, a.corpus_docs);
    for n in &a.notes {
        println!("note       {n}");
    }
    if a.passages.is_empty() {
        println!("no chunk matched");
        return Ok(());
    }
    for (i, p) in a.passages.iter().enumerate() {
        let ranks: Vec<String> = p.arm_ranks.iter().map(|(k, v)| format!("{k}#{v}")).collect();
        println!();
        println!("[{}] {}{}  {}  {}{}", i + 1, p.doc, p.section.as_ref().map(|s| format!(" › {s}")).unwrap_or_default(), p.id, if p.literal { "LITERAL " } else { "" }, ranks.join(" "));
        println!("{}", p.text.trim());
    }
    Ok(())
}
