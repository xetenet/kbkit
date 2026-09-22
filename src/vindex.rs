use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::kbtypes::{digest_bytes, digest_text};

pub const NORM_TOLERANCE: f32 = 1e-3;
const CONFIG_DOMAIN: &str = "kbkit/config/v1\n";

pub fn config_hash(parts: &serde_json::Value) -> String {
    let canonical = serde_json::to_string(parts).unwrap_or_default();
    digest_text(&format!("{CONFIG_DOMAIN}{canonical}"))
}

pub fn embed_signature(config_hash: &str, text_digest: &str) -> String {
    digest_text(&format!("{config_hash}|{text_digest}"))[..16].to_string()
}

#[derive(Serialize, Deserialize)]
struct Header {
    format: String,
    version: u32,
    dim: usize,
    rows: usize,
    vectors_sha256: String,
    ids: Vec<String>,
    sigs: BTreeMap<String, String>,
    meta: BTreeMap<String, serde_json::Value>,
}

pub struct VectorIndex {
    pub dim: usize,
    ids: Vec<String>,
    mat: Vec<f32>,
    pos: HashMap<String, usize>,
    sigs: HashMap<String, String>,
    meta: HashMap<String, serde_json::Value>,
    pub last_scored: usize,
}

fn unit(vec: &[f32]) -> Result<Vec<f32>> {
    if vec.iter().any(|v| !v.is_finite()) {
        bail!("vector contains NaN or infinity");
    }
    let norm = vec.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>().sqrt();
    if norm == 0.0 {
        bail!("zero vector cannot be normalised");
    }
    Ok(vec.iter().map(|v| (*v as f64 / norm) as f32).collect())
}

impl VectorIndex {
    pub fn new(dim: usize) -> Self {
        VectorIndex { dim, ids: vec![], mat: vec![], pos: HashMap::new(), sigs: HashMap::new(), meta: HashMap::new(), last_scored: 0 }
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn has(&self, cid: &str) -> bool {
        self.pos.contains_key(cid)
    }

    pub fn signature(&self, cid: &str) -> Option<&str> {
        self.sigs.get(cid).map(|s| s.as_str())
    }

    pub fn meta_for(&self, cid: &str) -> Option<&serde_json::Value> {
        self.meta.get(cid)
    }

    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    pub fn vector(&self, cid: &str) -> Option<Vec<f32>> {
        let row = *self.pos.get(cid)?;
        Some(self.mat[row * self.dim..(row + 1) * self.dim].to_vec())
    }

    pub fn add(&mut self, cid: &str, vec: &[f32], sig: &str, meta: serde_json::Value) -> Result<()> {
        if vec.len() != self.dim {
            bail!("vector for {cid} has dim {} not {}", vec.len(), self.dim);
        }
        let u = unit(vec)?;
        if let Some(&row) = self.pos.get(cid) {
            self.mat[row * self.dim..(row + 1) * self.dim].copy_from_slice(&u);
        } else {
            self.pos.insert(cid.to_string(), self.ids.len());
            self.ids.push(cid.to_string());
            self.mat.extend_from_slice(&u);
        }
        self.sigs.insert(cid.to_string(), sig.to_string());
        self.meta.insert(cid.to_string(), meta);
        Ok(())
    }

    pub fn remove(&mut self, cid: &str) -> bool {
        let row = match self.pos.remove(cid) {
            Some(r) => r,
            None => return false,
        };
        let last = self.ids.len() - 1;
        if row != last {
            let moved = self.ids[last].clone();
            let (a, b) = (row * self.dim, last * self.dim);
            for i in 0..self.dim {
                self.mat[a + i] = self.mat[b + i];
            }
            self.ids[row] = moved.clone();
            self.pos.insert(moved, row);
        }
        self.ids.pop();
        self.mat.truncate(last * self.dim);
        self.sigs.remove(cid);
        self.meta.remove(cid);
        true
    }

    pub fn search(&mut self, qvec: &[f32], k: usize) -> Result<Vec<(String, f64)>> {
        if qvec.len() != self.dim {
            bail!("query vector has dim {} not {}", qvec.len(), self.dim);
        }
        let q = unit(qvec)?;
        self.last_scored = self.ids.len();
        let mut scored: Vec<(String, f64)> = self
            .ids
            .iter()
            .enumerate()
            .map(|(row, id)| {
                let r = &self.mat[row * self.dim..(row + 1) * self.dim];
                let dot: f64 = r.iter().zip(&q).map(|(a, b)| (*a as f64) * (*b as f64)).sum();
                (id.clone(), dot.clamp(-1.0, 1.0))
            })
            .collect();
        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.cmp(&b.0)));
        scored.truncate(k);
        Ok(scored)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut bytes = Vec::with_capacity(self.mat.len() * 4);
        for v in &self.mat {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        let vec_path = dir.join("vectors.f32");
        std::fs::write(&vec_path, &bytes).with_context(|| format!("write {}", vec_path.display()))?;
        let header = Header {
            format: "kbkit-vindex".into(),
            version: 1,
            dim: self.dim,
            rows: self.ids.len(),
            vectors_sha256: digest_bytes(&bytes),
            ids: self.ids.clone(),
            sigs: self.sigs.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            meta: self.meta.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        };
        std::fs::write(dir.join("vindex.json"), serde_json::to_vec(&header)?)?;
        Ok(())
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let hp = dir.join("vindex.json");
        let header: Header = serde_json::from_slice(&std::fs::read(&hp).with_context(|| format!("read {}", hp.display()))?)?;
        if header.format != "kbkit-vindex" || header.version != 1 {
            bail!("{} is not a kbkit-vindex v1", hp.display());
        }
        let bytes = std::fs::read(dir.join("vectors.f32"))?;
        if digest_bytes(&bytes) != header.vectors_sha256 {
            bail!("vectors.f32 does not match the hash recorded in vindex.json; the index is corrupt or was edited");
        }
        if bytes.len() != header.rows * header.dim * 4 {
            bail!("vectors.f32 has {} bytes, expected {}", bytes.len(), header.rows * header.dim * 4);
        }
        let mat: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        for row in 0..header.rows {
            let r = &mat[row * header.dim..(row + 1) * header.dim];
            let norm = r.iter().map(|v| v * v).sum::<f32>().sqrt();
            if (norm - 1.0).abs() > NORM_TOLERANCE {
                bail!("row {row} ({}) is not a unit vector (norm {norm}); refusing to load", header.ids[row]);
            }
        }
        let pos = header.ids.iter().enumerate().map(|(i, id)| (id.clone(), i)).collect();
        Ok(VectorIndex {
            dim: header.dim,
            ids: header.ids,
            mat,
            pos,
            sigs: header.sigs.into_iter().collect(),
            meta: header.meta.into_iter().collect(),
            last_scored: 0,
        })
    }
}
