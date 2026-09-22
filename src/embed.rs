use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub const BATCH: usize = 32;
pub const MAX_ATTEMPTS: u32 = 6;

#[derive(Clone, Debug)]
pub struct Embedder {
    pub url: String,
    pub model: String,
    pub query_instruct: String,
    pub timeout: Duration,
    pub retry_base_secs: u64,
}

impl Embedder {
    pub fn new(url: &str, model: &str, query_instruct: &str) -> Self {
        Embedder {
            url: url.trim_end_matches('/').to_string(),
            model: model.to_string(),
            query_instruct: query_instruct.to_string(),
            timeout: Duration::from_secs(600),
            retry_base_secs: 5,
        }
    }

    fn query_prefix(&self) -> String {
        if self.query_instruct.is_empty() {
            String::new()
        } else {
            format!("Instruct: {}\nQuery: ", self.query_instruct)
        }
    }

    fn post_window(&self, window: &[String]) -> Result<Vec<Vec<f32>>> {
        let payload = json!({ "input": window, "model": self.model });
        let mut last: Option<String> = None;
        for attempt in 0..MAX_ATTEMPTS {
            let agent = ureq::AgentBuilder::new().timeout(self.timeout).build();
            let resp = agent.post(&format!("{}/v1/embeddings", self.url)).set("Content-Type", "application/json").send_json(payload.clone());
            match resp {
                Ok(r) => {
                    let body: Value = r.into_json().context("embedding response is not JSON")?;
                    let mut data: Vec<(usize, Vec<f32>)> = body["data"]
                        .as_array()
                        .context("embedding response has no data array")?
                        .iter()
                        .enumerate()
                        .map(|(i, d)| {
                            let idx = d["index"].as_u64().map(|v| v as usize).unwrap_or(i);
                            let v: Vec<f32> = d["embedding"].as_array().map(|a| a.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect()).unwrap_or_default();
                            (idx, v)
                        })
                        .collect();
                    data.sort_by_key(|(i, _)| *i);
                    if data.len() != window.len() {
                        bail!("embedding server returned {} vectors for {} inputs", data.len(), window.len());
                    }
                    return Ok(data.into_iter().map(|(_, v)| v).collect());
                }
                Err(ureq::Error::Status(code, _)) if code < 500 => {
                    bail!("embedding server rejected the input with HTTP {code}");
                }
                Err(e) => {
                    last = Some(e.to_string());
                }
            }
            let wait = std::cmp::min(60, self.retry_base_secs * 2u64.pow(attempt));
            eprintln!("kb: embed transient failure ({}), retry {} in {wait}s", last.as_deref().unwrap_or("?"), attempt + 1);
            std::thread::sleep(Duration::from_secs(wait));
        }
        bail!("embedding server unreachable after {MAX_ATTEMPTS} attempts: {}", last.unwrap_or_default())
    }

    pub fn embed(&self, texts: &[String], is_query: bool) -> Result<Vec<Vec<f32>>> {
        let prefix = self.query_prefix();
        let mut out = Vec::with_capacity(texts.len());
        for window in texts.chunks(BATCH) {
            let w: Vec<String> = window.iter().map(|t| if is_query { format!("{prefix}{t}") } else { t.clone() }).collect();
            out.extend(self.post_window(&w)?);
        }
        Ok(out)
    }

    pub fn embed_bisect(&self, texts: &[String]) -> (Vec<Option<Vec<f32>>>, Vec<usize>, Option<String>) {
        let mut vectors: Vec<Option<Vec<f32>>> = vec![None; texts.len()];
        let mut failed: Vec<usize> = Vec::new();
        let mut fatal: Option<String> = None;
        let mut stack: Vec<Vec<usize>> = vec![(0..texts.len()).collect()];
        while let Some(idx) = stack.pop() {
            if idx.is_empty() || fatal.is_some() {
                continue;
            }
            let batch: Vec<String> = idx.iter().map(|&i| texts[i].clone()).collect();
            match self.embed(&batch, false) {
                Ok(vs) => {
                    for (i, v) in idx.iter().zip(vs) {
                        vectors[*i] = Some(v);
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    if msg.contains("unreachable") {
                        fatal = Some(msg);
                        continue;
                    }
                    if idx.len() == 1 {
                        failed.push(idx[0]);
                    } else {
                        let mid = idx.len() / 2;
                        stack.push(idx[mid..].to_vec());
                        stack.push(idx[..mid].to_vec());
                    }
                }
            }
        }
        failed.sort_unstable();
        (vectors, failed, fatal)
    }

    pub fn probe(&self) -> Result<usize> {
        let v = self.embed(&["probe".to_string()], false)?;
        Ok(v.first().map(|x| x.len()).unwrap_or(0))
    }
}
