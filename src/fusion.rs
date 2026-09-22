use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

pub const DEFAULT_RRF_K: usize = 60;
pub const MIN_LITERAL_WORDS: usize = 6;

pub fn by_score_then_id(a: &(String, f64), b: &(String, f64)) -> Ordering {
    b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal).then_with(|| a.0.cmp(&b.0))
}

pub fn competition_ranks(ranking: &[(String, f64)]) -> HashMap<String, usize> {
    let mut v = ranking.to_vec();
    v.sort_by(by_score_then_id);
    let mut out = HashMap::new();
    let mut rank = 0;
    let mut prev: Option<f64> = None;
    for (i, (id, score)) in v.into_iter().enumerate() {
        if prev.map(|p| p != score).unwrap_or(true) {
            rank = i + 1;
            prev = Some(score);
        }
        out.insert(id, rank);
    }
    out
}

pub fn rrf(rankings: &[Vec<(String, f64)>], k: usize, weights: Option<&[f64]>) -> Vec<(String, f64)> {
    let ws: Vec<f64> = match weights {
        Some(w) => w.to_vec(),
        None => vec![1.0; rankings.len()],
    };
    let mut fused: HashMap<String, f64> = HashMap::new();
    for (ranking, w) in rankings.iter().zip(ws) {
        for (id, rank) in competition_ranks(ranking) {
            *fused.entry(id).or_insert(0.0) += w / (k as f64 + rank as f64);
        }
    }
    let mut out: Vec<(String, f64)> = fused.into_iter().collect();
    out.sort_by(by_score_then_id);
    out
}

pub fn literal_ids<'a, I>(query: &str, candidates: I, k: usize) -> Vec<String>
where
    I: IntoIterator<Item = (&'a String, &'a String)>,
{
    if query.split_whitespace().count() < MIN_LITERAL_WORDS {
        return vec![];
    }
    let terms = crate::bm25::tokenise(query);
    if terms.is_empty() {
        return vec![];
    }
    let mut out: Vec<String> = candidates
        .into_iter()
        .filter(|(_, t)| {
            let hay = crate::bm25::tokenise(t);
            hay.len() >= terms.len() && hay.windows(terms.len()).any(|w| w == terms.as_slice())
        })
        .map(|(id, _)| id.clone())
        .collect();
    if out.len() > k {
        return vec![];
    }
    out.sort();
    out
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub id: String,
    pub fused: f64,
    pub literal: bool,
    pub arm_scores: BTreeMap<String, f64>,
    pub arm_ranks: BTreeMap<String, usize>,
}

pub fn fuse(dense: Option<&[(String, f64)]>, lexical: Option<&[(String, f64)]>, literal: &[String], k: usize) -> Vec<Hit> {
    let mut arms: Vec<(&str, &[(String, f64)])> = Vec::new();
    if let Some(d) = dense {
        arms.push(("dense", d));
    }
    if let Some(l) = lexical {
        arms.push(("lexical", l));
    }
    let rankings: Vec<Vec<(String, f64)>> = arms.iter().map(|(_, r)| r.to_vec()).collect();
    let fused = rrf(&rankings, DEFAULT_RRF_K, None);
    let ranks: Vec<HashMap<String, usize>> = rankings.iter().map(|r| competition_ranks(r)).collect();
    let blank = |id: &str, score: f64, literal: bool| Hit { id: id.to_string(), fused: score, literal, arm_scores: BTreeMap::new(), arm_ranks: BTreeMap::new() };
    let mut hits: Vec<Hit> = Vec::new();
    for (id, score) in &fused {
        if literal.contains(id) {
            hits.push(blank(id, *score, true));
        }
    }
    for id in literal {
        if !fused.iter().any(|(f, _)| f == id) {
            hits.push(blank(id, 0.0, true));
        }
    }
    for (id, score) in &fused {
        if !literal.contains(id) {
            hits.push(blank(id, *score, false));
        }
    }
    let n_literal = hits.iter().filter(|h| h.literal).count();
    for (i, h) in hits.iter_mut().take(n_literal).enumerate() {
        h.arm_ranks.insert("literal".into(), i + 1);
    }
    for h in hits.iter_mut() {
        for (i, (name, r)) in arms.iter().enumerate() {
            if let Some((_, s)) = r.iter().find(|(id, _)| id == &h.id) {
                h.arm_scores.insert(name.to_string(), *s);
            }
            if let Some(rk) = ranks[i].get(&h.id) {
                h.arm_ranks.insert(name.to_string(), *rk);
            }
        }
    }
    hits.truncate(k);
    hits
}
