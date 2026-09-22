use std::collections::HashMap;

pub const DEFAULT_RRF_K: usize = 60;

fn ordered(ranking: &[(String, f64)]) -> Vec<(String, f64)> {
    let mut v = ranking.to_vec();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.cmp(&b.0)));
    v
}

pub fn competition_ranks(ranking: &[(String, f64)]) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    let mut rank = 0;
    let mut prev: Option<f64> = None;
    for (i, (id, score)) in ordered(ranking).into_iter().enumerate() {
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
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.cmp(&b.0)));
    out
}

pub const MIN_LITERAL_WORDS: usize = 6;

pub fn literal_ids<'a, I>(query: &str, texts: I, k: usize) -> Vec<String>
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
    let mut out: Vec<String> = texts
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

#[derive(Clone, Debug, serde::Serialize)]
pub struct Hit {
    pub id: String,
    pub fused: f64,
    pub literal: bool,
    pub arm_scores: HashMap<String, f64>,
    pub arm_ranks: HashMap<String, usize>,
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
    let mut hits: Vec<Hit> = Vec::new();
    for (id, score) in &fused {
        if literal.contains(id) {
            hits.push(Hit { id: id.clone(), fused: *score, literal: true, arm_scores: HashMap::new(), arm_ranks: HashMap::new() });
        }
    }
    for id in literal {
        if !fused.iter().any(|(f, _)| f == id) {
            hits.push(Hit { id: id.clone(), fused: 0.0, literal: true, arm_scores: HashMap::new(), arm_ranks: HashMap::new() });
        }
    }
    for (id, score) in fused {
        if !literal.contains(&id) {
            hits.push(Hit { id, fused: score, literal: false, arm_scores: HashMap::new(), arm_ranks: HashMap::new() });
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
