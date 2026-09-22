use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

use crate::fusion::by_score_then_id;

pub const FORMAT_KIND: &str = "kbkit-bm25";
pub const FORMAT_VERSION: u32 = 1;
pub const TOKENISER_VERSION: &str = "kbforge-bm25-tok/1";
pub const DEFAULT_K1: f64 = 1.5;
pub const DEFAULT_B: f64 = 0.75;

fn token_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"[a-z0-9]+(?:[-_./][a-z0-9]+)*").unwrap())
}

pub fn tokenise(text: &str) -> Vec<String> {
    let folded: String = text.nfkc().collect::<String>().to_lowercase();
    let mut translated = String::with_capacity(folded.len());
    for c in folded.chars() {
        match c {
            '\u{2010}' | '\u{2011}' | '\u{2212}' => translated.push('-'),
            '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}' => translated.push(' '),
            '\u{2018}' | '\u{2019}' | '\'' | '\u{02BC}' => {}
            _ => translated.push(c),
        }
    }
    token_re().find_iter(&translated).map(|m| m.as_str().to_string()).collect()
}

#[derive(Serialize, Deserialize)]
struct Saved {
    format: String,
    version: u32,
    tokeniser: String,
    k1: f64,
    b: f64,
    docs: BTreeMap<String, SavedDoc>,
}

#[derive(Serialize, Deserialize)]
struct SavedDoc {
    len: usize,
    terms: BTreeMap<String, u32>,
}

pub struct Stats {
    pub n: usize,
    pub avgdl: f64,
    pub vocab: usize,
    pub tokens: usize,
    pub postings: usize,
}

pub struct Bm25 {
    pub k1: f64,
    pub b: f64,
    postings: HashMap<String, BTreeMap<String, u32>>,
    lens: BTreeMap<String, usize>,
    doc_terms: HashMap<String, Vec<String>>,
    total_len: usize,
}

impl Default for Bm25 {
    fn default() -> Self {
        Self::new(DEFAULT_K1, DEFAULT_B).unwrap()
    }
}

impl Bm25 {
    pub fn new(k1: f64, b: f64) -> Result<Self> {
        if !k1.is_finite() || k1 < 0.0 {
            bail!("k1 must be >= 0, got {k1}");
        }
        if !b.is_finite() || !(0.0..=1.0).contains(&b) {
            bail!("b must be in [0, 1], got {b}");
        }
        Ok(Bm25 { k1, b, postings: HashMap::new(), lens: BTreeMap::new(), doc_terms: HashMap::new(), total_len: 0 })
    }

    pub fn add(&mut self, cid: &str, text: &str) {
        let tokens = tokenise(text);
        if self.lens.contains_key(cid) {
            self.remove(cid);
        }
        let mut freqs: BTreeMap<String, u32> = BTreeMap::new();
        for t in &tokens {
            *freqs.entry(t.clone()).or_insert(0) += 1;
        }
        for (term, tf) in &freqs {
            self.postings.entry(term.clone()).or_default().insert(cid.to_string(), *tf);
        }
        self.lens.insert(cid.to_string(), tokens.len());
        self.doc_terms.insert(cid.to_string(), freqs.keys().cloned().collect());
        self.total_len += tokens.len();
    }

    pub fn remove(&mut self, cid: &str) -> bool {
        let len = match self.lens.remove(cid) {
            Some(l) => l,
            None => return false,
        };
        self.total_len -= len;
        if let Some(terms) = self.doc_terms.remove(cid) {
            for t in terms {
                let empty = if let Some(p) = self.postings.get_mut(&t) {
                    p.remove(cid);
                    p.is_empty()
                } else {
                    false
                };
                if empty {
                    self.postings.remove(&t);
                }
            }
        }
        true
    }

    pub fn df(&self, term: &str) -> usize {
        self.postings.get(term).map(|p| p.len()).unwrap_or(0)
    }

    fn idf_of(df: usize, n: usize) -> f64 {
        (1.0 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln()
    }

    pub fn idf(&self, term: &str) -> f64 {
        Self::idf_of(self.df(term), self.lens.len())
    }

    pub fn stats(&self) -> Stats {
        let n = self.lens.len();
        Stats {
            n,
            avgdl: if n > 0 { self.total_len as f64 / n as f64 } else { 0.0 },
            vocab: self.postings.len(),
            tokens: self.total_len,
            postings: self.postings.values().map(|p| p.len()).sum(),
        }
    }

    pub fn containing(&self, terms: &[String]) -> Vec<String> {
        if terms.is_empty() {
            return vec![];
        }
        let mut lists: Vec<&BTreeMap<String, u32>> = Vec::with_capacity(terms.len());
        for t in terms {
            match self.postings.get(t) {
                Some(p) => lists.push(p),
                None => return vec![],
            }
        }
        lists.sort_by_key(|p| p.len());
        let mut out: Vec<String> = lists[0].keys().filter(|cid| lists[1..].iter().all(|p| p.contains_key(*cid))).cloned().collect();
        out.sort();
        out
    }

    pub fn search(&self, query: &str, k: usize) -> Vec<(String, f64)> {
        let terms = tokenise(query);
        let n = self.lens.len();
        if terms.is_empty() || n == 0 || k == 0 {
            return vec![];
        }
        let avgdl = self.total_len as f64 / n as f64;
        let mut scores: HashMap<&str, f64> = HashMap::new();
        let mut seen: Vec<&str> = Vec::new();
        for t in &terms {
            if seen.contains(&t.as_str()) {
                continue;
            }
            seen.push(t);
            let postings = match self.postings.get(t) {
                Some(p) => p,
                None => continue,
            };
            let idf = Self::idf_of(postings.len(), n);
            for (cid, tf) in postings {
                let tf = *tf as f64;
                let norm = 1.0 - self.b + self.b * (self.lens[cid] as f64 / avgdl);
                *scores.entry(cid.as_str()).or_insert(0.0) += idf * (tf * (self.k1 + 1.0)) / (tf + self.k1 * norm);
            }
        }
        let mut ranked: Vec<(String, f64)> = scores.into_iter().map(|(c, s)| (c.to_string(), s)).collect();
        ranked.sort_by(by_score_then_id);
        ranked.truncate(k);
        ranked
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let mut docs = BTreeMap::new();
        for (cid, len) in &self.lens {
            let mut terms = BTreeMap::new();
            if let Some(ts) = self.doc_terms.get(cid) {
                for t in ts {
                    terms.insert(t.clone(), self.postings[t][cid]);
                }
            }
            docs.insert(cid.clone(), SavedDoc { len: *len, terms });
        }
        let saved = Saved { format: FORMAT_KIND.into(), version: FORMAT_VERSION, tokeniser: TOKENISER_VERSION.into(), k1: self.k1, b: self.b, docs };
        crate::paths::atomic_write_like(path, &serde_json::to_vec(&saved)?, crate::paths::private_perms())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let saved: Saved = serde_json::from_slice(&bytes)?;
        if saved.format != FORMAT_KIND || saved.version != FORMAT_VERSION {
            bail!("{} is {}/{} not {FORMAT_KIND}/{FORMAT_VERSION}; refusing to load", path.display(), saved.format, saved.version);
        }
        if saved.tokeniser != TOKENISER_VERSION {
            bail!("{} was built with tokeniser {} not {TOKENISER_VERSION}; rebuild the index", path.display(), saved.tokeniser);
        }
        let mut me = Bm25::new(saved.k1, saved.b).with_context(|| format!("{}: invalid parameters", path.display()))?;
        for (cid, d) in saved.docs {
            for (term, tf) in &d.terms {
                me.postings.entry(term.clone()).or_default().insert(cid.clone(), *tf);
            }
            me.doc_terms.insert(cid.clone(), d.terms.keys().cloned().collect());
            me.total_len += d.len;
            me.lens.insert(cid, d.len);
        }
        Ok(me)
    }
}
