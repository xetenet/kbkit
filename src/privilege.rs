use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::OnceLock;

use crate::kbtypes::digest_text;
use crate::paths::{atomic_write_like, private_perms, today};
use crate::settings::{Ruling, Settings};
use crate::store::Store;

pub const REVIEW_FILE: &str = "privilege-review.json";
pub const SAMPLES_DIR: &str = "privilege-samples";
pub const AUDIT_RULE: &str = "audit";

const PATTERNS: &[(&str, &str)] = &[
    ("legal-privilege", r"(?i)attorney[- ]client|legally privileged|privileged\s+(?:and|&)\s+confidential|attorney work[- ]product|work[- ]product doctrine"),
    ("under-seal", r"(?i)filed under seal|\bunder seal\b|sealed by (?:the )?court"),
    ("confidential-marking", r"(?i)\bconfidential\b[^\n]{0,40}\b(?:do not (?:distribute|forward|copy)|not for distribution)|\bprivate\s+(?:and|&)\s+confidential\b"),
    ("health-record", r"(?i)protected health information|\bHIPAA\b|medical record number|\bICD-10\b"),
    ("personnel", r"(?i)performance improvement plan|disciplinary action|termination letter|salary (?:review|adjustment|band)"),
    ("national-id", r"\b\d{3}-\d{2}-\d{4}\b"),
    ("payment-card", r"\b(?:\d[ -]?){13,19}\b"),
];

fn patterns() -> &'static Vec<(&'static str, Regex)> {
    static CELL: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    CELL.get_or_init(|| PATTERNS.iter().map(|(n, r)| (*n, Regex::new(r).expect(n))).collect())
}

fn card_prefix(ds: &[u32]) -> bool {
    let n = |k: usize| ds.iter().take(k).fold(0u32, |a, d| a * 10 + d);
    let len = ds.len();
    match ds.first() {
        Some(4) => matches!(len, 13 | 16 | 19),
        Some(5) => (51..=55).contains(&n(2)) && len == 16,
        Some(2) => (2221..=2720).contains(&n(4)) && len == 16,
        Some(3) => (matches!(n(2), 34 | 37) && len == 15) || ((3528..=3589).contains(&n(4)) && (16..=19).contains(&len)) || ((matches!(n(2), 36 | 38) || (300..=305).contains(&n(3))) && len == 14),
        Some(6) => (n(4) == 6011 || n(2) == 65 || (644..=649).contains(&n(3))) && (16..=19).contains(&len),
        _ => false,
    }
}

fn luhn(digits: &str) -> bool {
    let ds: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    if ds.len() < 13 || ds.len() > 19 || !card_prefix(&ds) {
        return false;
    }
    let sum: u32 = ds.iter().rev().enumerate().map(|(i, &d)| if i % 2 == 1 { let x = d * 2; if x > 9 { x - 9 } else { x } } else { d }).sum();
    sum.is_multiple_of(10)
}

pub fn normalise(m: &str) -> String {
    m.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn key() -> Result<Vec<u8>> {
    let p = crate::machinekey::default_path().context("no place for the machine key: set KB_MACHINE_KEY, or APPDATA on Windows, or HOME elsewhere")?;
    crate::machinekey::load_or_create(&p)
}

pub fn match_hash(key: &[u8], m: &str) -> String {
    crate::machinekey::sign(key, &format!("match|{}", normalise(m)))
}

pub fn group_id(rule: &str, match_sha: &str) -> String {
    digest_text(&format!("{rule}|{match_sha}"))[..12].to_string()
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub rule: String,
    pub match_sha256: String,
}

pub fn scan(text: &str, key: &[u8]) -> BTreeSet<Hit> {
    let mut out = BTreeSet::new();
    for (name, re) in patterns() {
        for m in re.find_iter(text) {
            if *name == "payment-card" && !luhn(m.as_str()) {
                continue;
            }
            out.insert(Hit { rule: name.to_string(), match_sha256: match_hash(key, m.as_str()) });
        }
    }
    out
}

pub fn audit_hit(key: &[u8], rel: &str, doc_hash: &str) -> Hit {
    Hit { rule: AUDIT_RULE.to_string(), match_sha256: crate::machinekey::sign(key, &format!("audit|{rel}|{doc_hash}")) }
}

pub enum Verdict {
    Marked,
    Suspect(Vec<Hit>),
    Clean,
}

pub fn judge(hits: &BTreeSet<Hit>, s: &Settings, doc_hash: &str) -> Verdict {
    let same = |r: &Ruling, h: &Hit| r.rule == h.rule && r.match_sha256 == h.match_sha256;
    if hits.iter().any(|h| s.privilege.marked.iter().any(|r| same(r, h))) {
        return Verdict::Marked;
    }
    let cleared = |h: &Hit| s.privilege.cleared.iter().any(|r| same(r, h) && (r.all_future || r.docs.iter().any(|d| d == doc_hash)));
    let open: Vec<Hit> = hits.iter().filter(|h| !cleared(h)).cloned().collect();
    if open.is_empty() { Verdict::Clean } else { Verdict::Suspect(open) }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub rule: String,
    pub match_sha256: String,
    pub docs: Vec<String>,
    #[serde(default)]
    pub doc_hashes: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Review {
    pub generated: String,
    pub groups: Vec<Group>,
}

pub fn build_review(suspects: &BTreeMap<String, (String, Vec<Hit>)>) -> Review {
    let mut by: BTreeMap<(String, String), (Vec<String>, Vec<String>)> = BTreeMap::new();
    for (doc, (hash, hits)) in suspects {
        for h in hits {
            let e = by.entry((h.rule.clone(), h.match_sha256.clone())).or_default();
            e.0.push(doc.clone());
            e.1.push(hash.clone());
        }
    }
    let groups = by.into_iter().map(|((rule, sha), (docs, doc_hashes))| Group { id: group_id(&rule, &sha), rule, match_sha256: sha, docs, doc_hashes }).collect();
    Review { generated: crate::paths::now_utc(), groups }
}

pub fn save_review(store: &Store, r: &Review) -> Result<()> {
    atomic_write_like(&store.dir.join(REVIEW_FILE), &serde_json::to_vec_pretty(r)?, private_perms())
}

pub fn load_review(store: &Store) -> Result<Review> {
    let p = store.dir.join(REVIEW_FILE);
    if !p.exists() {
        return Ok(Review::default());
    }
    serde_json::from_slice(&std::fs::read(&p)?).with_context(|| format!("{} is not a review list", p.display()))
}

pub enum Ruled {
    Cleared { all_future: bool },
    Marked,
}

pub fn rule(root: &Path, id: &str, how: Ruled) -> Result<Group> {
    let store = Store::at(root);
    let review = load_review(&store)?;
    let g = review.groups.into_iter().find(|g| g.id == id).with_context(|| format!("no review group {id}; run kb privilege review to list them"))?;
    let mut s = Settings { privilege: crate::settings::load_rulings(root), ..Settings::default() };
    let mut r = Ruling { id: g.id.clone(), rule: g.rule.clone(), match_sha256: g.match_sha256.clone(), on: today(), by: crate::settings::who(), docs: Vec::new(), all_future: false };
    s.privilege.cleared.retain(|x| x.id != r.id);
    s.privilege.marked.retain(|x| x.id != r.id);
    let via = match how {
        Ruled::Cleared { all_future } => {
            r.docs = g.doc_hashes.clone();
            r.all_future = all_future;
            s.privilege.cleared.push(r);
            format!("kb privilege clear {id}{}", if all_future { " --all-future" } else { "" })
        }
        Ruled::Marked => {
            s.privilege.marked.push(r);
            format!("kb privilege mark {id}")
        }
    };
    let _ = via;
    crate::settings::save_rulings(root, &s.privilege)?;
    Ok(g)
}

pub fn unrule(root: &Path, id: &str, marked: bool) -> Result<()> {
    let mut s = Settings { privilege: crate::settings::load_rulings(root), ..Settings::default() };
    let list = if marked { &mut s.privilege.marked } else { &mut s.privilege.cleared };
    let before = list.len();
    list.retain(|x| x.id != id);
    if list.len() == before {
        bail!("no {} ruling {id}", if marked { "marked" } else { "cleared" });
    }
    crate::settings::save_rulings(root, &s.privilege)
}

fn xorshift(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

pub fn sample(root: &Path, n: usize, seed: u64) -> Result<Value> {
    if seed == 0 || n == 0 {
        bail!("n and seed must both be 1 or more");
    }
    let store = Store::at(root);
    let chunks = store.load_chunks()?;
    if chunks.is_empty() {
        bail!("the index is empty; run kb ingest first");
    }
    let dir = store.dir.join(SAMPLES_DIR);
    let sp = dir.join(format!("sample-{seed}.json"));
    if let Ok(prev) = std::fs::read(&sp) {
        let prev: Value = serde_json::from_slice(&prev).unwrap_or(Value::Null);
        if !prev["verdict"].is_null() {
            bail!("{} already carries a verdict; a new check draws a new seed", sp.display());
        }
        if prev["passages"].is_array() {
            return Ok(prev);
        }
    }
    let ids: Vec<&String> = chunks.keys().collect();
    let want = n.min(ids.len());
    let mut state = seed;
    let mut chosen: BTreeSet<usize> = BTreeSet::new();
    while chosen.len() < want {
        chosen.insert((xorshift(&mut state) % ids.len() as u64) as usize);
    }
    let picked: Vec<usize> = chosen.into_iter().collect();
    let rows: Vec<Value> = picked.iter().enumerate().map(|(k, &i)| json!({ "n": k + 1, "chunk_id": ids[i], "doc": chunks[ids[i]].doc, "text": chunks[ids[i]].text })).collect();
    let out = json!({ "seed": seed, "requested": n, "drawn_on": today(), "passages": rows, "verdict": Value::Null });
    std::fs::create_dir_all(&dir)?;
    atomic_write_like(&sp, &serde_json::to_vec_pretty(&out)?, private_perms())?;
    Ok(out)
}

pub fn verdict(root: &Path, seed: u64, misses: &[usize], checker: &str) -> Result<Value> {
    if checker.trim().is_empty() {
        bail!("a verdict names its checker");
    }
    let store = Store::at(root);
    let sp = store.dir.join(SAMPLES_DIR).join(format!("sample-{seed}.json"));
    let mut s: Value = serde_json::from_slice(&std::fs::read(&sp).with_context(|| format!("no sample {}; run kb privilege sample first", sp.display()))?)?;
    if !s.is_object() {
        bail!("{} is not a sample", sp.display());
    }
    if !s["verdict"].is_null() {
        bail!("{} already carries a verdict", sp.display());
    }
    let total = s["passages"].as_array().map(|a| a.len()).unwrap_or(0);
    if total == 0 {
        bail!("{} holds no passages", sp.display());
    }
    let mut sorted = misses.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    if let Some(m) = sorted.iter().find(|m| **m == 0 || **m > total) {
        bail!("miss #{m} is outside 1..={total}");
    }
    s["verdict"] = json!({ "checked_on": today(), "checker": checker, "passages": total, "should_have_been_privileged": sorted, "miss_count": sorted.len() });
    atomic_write_like(&sp, &serde_json::to_vec_pretty(&s)?, private_perms())?;
    Ok(s)
}
