use serde_json::{json, Value};
use std::fmt;
use std::time::Duration;

use crate::netclient;

pub const BATCH: usize = 32;
pub const DEFAULT_MODEL: &str = "qwen3-embed";
pub const MAX_DIM: usize = 16384;
pub const INGEST_ATTEMPTS: u32 = 6;
pub const QUERY_ATTEMPTS: u32 = 1;

#[derive(Debug)]
pub enum EmbedError {
    Rejected(u16),
    Endpoint(String),
}

impl fmt::Display for EmbedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EmbedError::Rejected(code) => write!(f, "embedding server rejected the input with HTTP {code}"),
            EmbedError::Endpoint(msg) => write!(f, "embedding endpoint unavailable: {msg}"),
        }
    }
}

impl std::error::Error for EmbedError {}

#[derive(Clone)]
pub struct Embedder {
    pub url: String,
    pub model: String,
    pub query_instruct: String,
    pub attempts: u32,
    pub retry_base_secs: u64,
    agent: ureq::Agent,
}

impl Embedder {
    pub fn new(url: &str, model: &str, query_instruct: &str) -> Self {
        Embedder {
            url: url.trim_end_matches('/').to_string(),
            model: model.to_string(),
            query_instruct: query_instruct.to_string(),
            attempts: INGEST_ATTEMPTS,
            retry_base_secs: 5,
            agent: netclient::agent(600),
        }
    }

    pub fn for_queries(mut self) -> Self {
        self.attempts = QUERY_ATTEMPTS;
        self.agent = netclient::agent(60);
        self
    }

    fn query_prefix(&self) -> String {
        if self.query_instruct.is_empty() {
            String::new()
        } else {
            format!("Instruct: {}\nQuery: ", self.query_instruct)
        }
    }

    fn parse(body: Value, n: usize) -> Result<Vec<Vec<f32>>, EmbedError> {
        let arr = body["data"].as_array().ok_or_else(|| EmbedError::Endpoint("response has no data array".into()))?;
        let mut data: Vec<(usize, Vec<f32>)> = arr
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let idx = d["index"].as_u64().map(|v| v as usize).unwrap_or(i);
                let v: Vec<f32> = d["embedding"].as_array().map(|a| a.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect()).unwrap_or_default();
                (idx, v)
            })
            .collect();
        data.sort_by_key(|(i, _)| *i);
        if data.len() != n {
            return Err(EmbedError::Endpoint(format!("returned {} vectors for {n} inputs", data.len())));
        }
        if data.iter().enumerate().any(|(i, (idx, _))| *idx != i) {
            return Err(EmbedError::Endpoint("returned indices are not exactly 0..n; vectors cannot be matched to inputs".into()));
        }
        if let Some(big) = data.iter().map(|(_, v)| v.len()).find(|d| *d > MAX_DIM) {
            return Err(EmbedError::Endpoint(format!("vector of {big} dimensions exceeds the {MAX_DIM} cap")));
        }
        Ok(data.into_iter().map(|(_, v)| v).collect())
    }

    fn post_window(&self, window: &[String]) -> Result<Vec<Vec<f32>>, EmbedError> {
        let payload = json!({ "input": window, "model": self.model });
        let mut last = String::new();
        for attempt in 0..self.attempts {
            let resp = self.agent.post(&format!("{}/v1/embeddings", self.url)).set("Content-Type", "application/json").send_json(payload.clone());
            match resp {
                Ok(r) => {
                    let body: Value = netclient::json_body(r).map_err(EmbedError::Endpoint)?;
                    return Self::parse(body, window.len());
                }
                Err(ureq::Error::Status(code, _)) if matches!(code, 400 | 413 | 422) => return Err(EmbedError::Rejected(code)),
                Err(ureq::Error::Status(code, _)) if code < 500 => return Err(EmbedError::Endpoint(format!("HTTP {code} from the endpoint; check the URL, model name, and credentials"))),
                Err(e) => last = e.to_string().chars().take(200).collect(),
            }
            if attempt + 1 < self.attempts {
                let wait = std::cmp::min(60, self.retry_base_secs * 2u64.pow(attempt));
                eprintln!("kb: embed transient failure, retry {} of {} in {wait}s", attempt + 1, self.attempts - 1);
                std::thread::sleep(Duration::from_secs(wait));
            }
        }
        Err(EmbedError::Endpoint(format!("no response after {} attempt(s): {last}", self.attempts)))
    }

    pub fn embed(&self, texts: &[String], is_query: bool) -> Result<Vec<Vec<f32>>, EmbedError> {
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
                Err(EmbedError::Endpoint(msg)) => fatal = Some(msg),
                Err(EmbedError::Rejected(_)) => {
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
        if fatal.is_none() && !texts.is_empty() && failed.len() == texts.len() {
            fatal = Some("every chunk was rejected; the endpoint or model is misconfigured, not the data".into());
        }
        (vectors, failed, fatal)
    }

    pub fn probe(&self) -> Result<usize, EmbedError> {
        let v = self.embed(&["probe".to_string()], false)?;
        let dim = v.first().map(|x| x.len()).unwrap_or(0);
        if dim == 0 {
            return Err(EmbedError::Endpoint("probe returned an empty vector".into()));
        }
        Ok(dim)
    }
}
