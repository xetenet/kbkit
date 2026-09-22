use serde_json::{json, Value};
use std::time::Duration;

pub const DEFAULT_BATCH: usize = 16;
pub const DEFAULT_BATCH_TOKENS: usize = 2048;
pub const CHARS_PER_TOKEN: usize = 4;
pub const PAIR_OVERHEAD_TOKENS: usize = 8;

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub ran: bool,
    pub failed: bool,
    pub reason: String,
    pub docs: usize,
    pub scored: usize,
    pub calls: usize,
    pub batches: usize,
    pub oversized: Vec<usize>,
}

pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() { 0 } else { std::cmp::max(1, text.len().div_ceil(CHARS_PER_TOKEN)) }
}

pub struct Reranker {
    pub url: String,
    pub model: Option<String>,
    pub batch: usize,
    pub max_batch_tokens: usize,
    agent: ureq::Agent,
}

impl Reranker {
    pub fn new(url: &str, model: Option<&str>) -> Self {
        Reranker {
            url: url.trim_end_matches('/').to_string(),
            model: model.map(|m| m.to_string()),
            batch: DEFAULT_BATCH,
            max_batch_tokens: DEFAULT_BATCH_TOKENS,
            agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(120)).build(),
        }
    }

    pub fn plan_batches(&self, query: &str, docs: &[String]) -> (Vec<Vec<usize>>, Vec<usize>) {
        let q = estimate_tokens(query);
        let mut batches: Vec<Vec<usize>> = Vec::new();
        let mut current: Vec<usize> = Vec::new();
        let mut current_tokens = 0usize;
        let mut oversized = Vec::new();
        for (i, d) in docs.iter().enumerate() {
            let cost = q + estimate_tokens(d) + PAIR_OVERHEAD_TOKENS;
            if cost > self.max_batch_tokens {
                oversized.push(i);
            }
            if !current.is_empty() && (current.len() >= self.batch || current_tokens + cost > self.max_batch_tokens) {
                batches.push(std::mem::take(&mut current));
                current_tokens = 0;
            }
            current.push(i);
            current_tokens += cost;
        }
        if !current.is_empty() {
            batches.push(current);
        }
        (batches, oversized)
    }

    fn score(&self, query: &str, docs: &[String]) -> Result<Vec<f64>, String> {
        if docs.is_empty() {
            return Ok(vec![]);
        }
        let mut payload = json!({ "query": query, "documents": docs, "top_n": docs.len() });
        if let Some(m) = &self.model {
            payload["model"] = json!(m);
        }
        let resp = self.agent.post(&format!("{}/v1/rerank", self.url)).set("Content-Type", "application/json").send_json(payload).map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("HTTP {code} from the rerank endpoint; a 500 is most often the batch exceeding the server's n_batch"),
            other => format!("rerank endpoint unreachable: {}", other.to_string().chars().take(120).collect::<String>()),
        })?;
        let body: Value = resp.into_json().map_err(|e| format!("rerank response is not JSON: {e}"))?;
        let results = body.get("results").and_then(|r| r.as_array()).ok_or_else(|| "rerank response has no results list".to_string())?;
        let mut out: Vec<Option<f64>> = vec![None; docs.len()];
        for item in results {
            let idx = item.get("index").and_then(|v| v.as_u64()).map(|v| v as usize).ok_or_else(|| "rerank result without a valid index".to_string())?;
            let val = item.get("relevance_score").or_else(|| item.get("score")).and_then(|v| v.as_f64()).ok_or_else(|| format!("no score for index {idx}"))?;
            if idx >= docs.len() {
                return Err(format!("rerank returned index {idx} for {} documents", docs.len()));
            }
            if !val.is_finite() {
                return Err(format!("non-finite score for index {idx}"));
            }
            out[idx] = Some(val);
        }
        let missing = out.iter().filter(|v| v.is_none()).count();
        if missing > 0 {
            return Err(format!("rerank scored {} of {} documents", docs.len() - missing, docs.len()));
        }
        Ok(out.into_iter().map(|v| v.unwrap()).collect())
    }

    pub fn rerank(&self, query: &str, docs: &[String]) -> (Vec<(usize, f64)>, Report) {
        let n = docs.len();
        if n == 0 {
            return (vec![], Report { ran: true, ..Default::default() });
        }
        let (batches, oversized) = self.plan_batches(query, docs);
        let mut scores: Vec<Option<f64>> = vec![None; n];
        let mut calls = 0;
        for indices in &batches {
            let batch: Vec<String> = indices.iter().map(|&i| docs[i].clone()).collect();
            match self.score(query, &batch) {
                Ok(vals) => {
                    calls += 1;
                    for (i, v) in indices.iter().zip(vals) {
                        scores[*i] = Some(v);
                    }
                }
                Err(reason) => {
                    let out: Vec<(usize, f64)> = (0..n).map(|i| (i, f64::NAN)).collect();
                    return (out, Report { ran: true, failed: true, reason, docs: n, scored: 0, calls, batches: batches.len(), oversized });
                }
            }
        }
        let mut order: Vec<(usize, f64)> = scores.iter().enumerate().map(|(i, s)| (i, s.unwrap_or(f64::NAN))).collect();
        order.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
        (order, Report { ran: true, failed: false, reason: String::new(), docs: n, scored: n, calls, batches: batches.len(), oversized })
    }
}
