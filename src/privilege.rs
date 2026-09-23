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

fn luhn(digits: &str) -> bool {
    let ds: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    if ds.len() < 13 || ds.len() > 19 {
        return false;
    }
    let sum: u32 = ds.iter().rev().enumerate().map(|(i, &d)| if i % 2 == 1 { let x = d * 2; if x > 9 { x - 9 } else { x } } else { d }).sum();
    sum.is_multiple_of(10)
}

pub fn normalise(m: &str) -> String {
    m.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn match_hash(m: &str) -> String {
    digest_text(&normalise(m))
}

pub fn group_id(rule: &str, match_sha: &str) -> String {
    digest_text(&format!("{rule}|{match_sha}"))[..12].to_string()
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub rule: String,
    pub match_sha256: String,
}

pub fn scan(text: &str) -> BTreeSet<Hit> {
    let mut out = BTreeSet::new();
    for (name, re) in patterns() {
        for m in re.find_iter(text) {
            if *name == "payment-card" && !luhn(m.as_str()) {
                continue;
            }
            out.insert(Hit { rule: name.to_string(), match_sha256: match_hash(m.as_str()) });
        }
    }
    out
}

pub fn audit_hit(rel: &str, doc_hash: &str) -> Hit {
    Hit { rule: AUDIT_RULE.to_string(), match_sha256: digest_text(&format!("{rel}|{doc_hash}")) }
}

pub enum Verdict {
    Marked,
    Suspect(Vec<Hit>),
    Clean,
}

pub fn judge(hits: &BTreeSet<Hit>, s: &Settings) -> Verdict {
    let is = |list: &[Ruling], h: &Hit| list.iter().any(|r| r.rule == h.rule && r.match_sha256 == h.match_sha256);
    if hits.iter().any(|h| is(&s.privilege.marked, h)) {
        return Verdict::Marked;
    }
    let open: Vec<Hit> = hits.iter().filter(|h| !is(&s.privilege.cleared, h)).cloned().collect();
    if open.is_empty() { Verdict::Clean } else { Verdict::Suspect(open) }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub rule: String,
    pub match_sha256: String,
    pub docs: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Review {
    pub generated: String,
    pub groups: Vec<Group>,
}

pub fn build_review(suspects: &BTreeMap<String, Vec<Hit>>) -> Review {
    let mut by: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for (doc, hits) in suspects {
        for h in hits {
            by.entry((h.rule.clone(), h.match_sha256.clone())).or_default().push(doc.clone());
        }
    }
    let groups = by.into_iter().map(|((rule, sha), docs)| Group { id: group_id(&rule, &sha), rule, match_sha256: sha, docs }).collect();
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
    Cleared,
    Marked,
}

pub fn rule(root: &Path, id: &str, how: Ruled) -> Result<Group> {
    let store = Store::at(root);
    let review = load_review(&store)?;
    let g = review.groups.into_iter().find(|g| g.id == id).with_context(|| format!("no review group {id}; run kb privilege review to list them"))?;
    let mut s = match crate::settings::load_trusted(root)? {
        crate::settings::Trust::Approved(s) => s,
        crate::settings::Trust::Unapproved(_) => bail!(crate::settings::unapproved_offer(root)),
        crate::settings::Trust::Missing => bail!("no kbkit.toml here; run kb setup first"),
    };
    let r = Ruling { id: g.id.clone(), rule: g.rule.clone(), match_sha256: g.match_sha256.clone(), on: today(), by: crate::settings::who() };
    s.privilege.cleared.retain(|x| x.id != r.id);
    s.privilege.marked.retain(|x| x.id != r.id);
    let via = match how {
        Ruled::Cleared => {
            s.privilege.cleared.push(r);
            format!("kb privilege clear {id}")
        }
        Ruled::Marked => {
            s.privilege.marked.push(r);
            format!("kb privilege mark {id}")
        }
    };
    s.save(root, &via)?;
    Ok(g)
}

pub fn unrule(root: &Path, id: &str, marked: bool) -> Result<()> {
    let mut s = match crate::settings::load_trusted(root)? {
        crate::settings::Trust::Approved(s) => s,
        crate::settings::Trust::Unapproved(_) => bail!(crate::settings::unapproved_offer(root)),
        crate::settings::Trust::Missing => bail!("no kbkit.toml here"),
    };
    let list = if marked { &mut s.privilege.marked } else { &mut s.privilege.cleared };
    let before = list.len();
    list.retain(|x| x.id != id);
    if list.len() == before {
        bail!("no {} ruling {id}", if marked { "marked" } else { "cleared" });
    }
    s.save(root, &format!("kb privilege {} {id}", if marked { "unmark" } else { "unclear" }))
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
    }
    let ids: Vec<&String> = chunks.keys().collect();
    let want = n.min(ids.len());
    let mut state = seed;
    let mut picked: Vec<usize> = Vec::new();
    while picked.len() < want {
        let i = (xorshift(&mut state) % ids.len() as u64) as usize;
        if !picked.contains(&i) {
            picked.push(i);
        }
    }
    picked.sort();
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
