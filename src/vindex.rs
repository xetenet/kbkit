use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::fusion::by_score_then_id;
use crate::kbtypes::{digest_bytes, digest_text};
use crate::store::VINDEX_HEADER;

pub const NORM_TOLERANCE: f32 = 1e-3;
pub const VECTORS_FILE: &str = "vectors.f32";
const CONFIG_DOMAIN: &str = "kbkit/config/v1\n";

pub fn config_hash(parts: &serde_json::Value) -> String {
    let canonical = serde_json::to_string(parts).unwrap_or_default();
    digest_text(&format!("{CONFIG_DOMAIN}{canonical}"))
}

pub fn embed_signature(key: &[u8], config_hash: &str, text_digest: &str) -> String {
    crate::machinekey::sign(key, &format!("{config_hash}|{text_digest}"))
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
}

pub struct VectorIndex {
    pub dim: usize,
    ids: Vec<String>,
    mat: Vec<f32>,
    pos: HashMap<String, usize>,
    sigs: HashMap<String, String>,
}

pub fn unit(vec: &[f32]) -> Result<Vec<f32>> {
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
        VectorIndex { dim, ids: vec![], mat: vec![], pos: HashMap::new(), sigs: HashMap::new() }
    }

    pub fn has(&self, cid: &str) -> bool {
        self.pos.contains_key(cid)
    }

    pub fn signature(&self, cid: &str) -> Option<&str> {
        self.sigs.get(cid).map(|s| s.as_str())
    }

    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    pub fn vector(&self, cid: &str) -> Option<&[f32]> {
        let row = *self.pos.get(cid)?;
        Some(&self.mat[row * self.dim..(row + 1) * self.dim])
    }

    pub fn add(&mut self, cid: &str, vec: &[f32], sig: &str) -> Result<()> {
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
        true
    }

    pub fn search(&self, qvec: &[f32], k: usize) -> Result<Vec<(String, f64)>> {
        if qvec.len() != self.dim {
            bail!("query vector has dim {} not {}", qvec.len(), self.dim);
        }
        let q = unit(qvec)?;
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
        scored.sort_by(by_score_then_id);
        scored.truncate(k);
        Ok(scored)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        if std::fs::symlink_metadata(dir).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            bail!("{} is a symbolic link; the vector index must be a real directory", dir.display());
        }
        let mut bytes = Vec::with_capacity(self.mat.len() * 4);
        for v in &self.mat {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        crate::paths::atomic_write_like(&dir.join(VECTORS_FILE), &bytes, crate::paths::private_perms())?;
        let header = Header {
            format: "kbkit-vindex".into(),
            version: 1,
            dim: self.dim,
            rows: self.ids.len(),
            vectors_sha256: digest_bytes(&bytes),
            ids: self.ids.clone(),
            sigs: self.sigs.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        };
        crate::paths::atomic_write_like(&dir.join(VINDEX_HEADER), &serde_json::to_vec(&header)?, crate::paths::private_perms())
    }

    pub fn load(dir: &Path) -> Result<Self> {
        if std::fs::symlink_metadata(dir).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            bail!("{} is a symbolic link; refusing to load it", dir.display());
        }
        let hp = dir.join(VINDEX_HEADER);
        let header: Header = serde_json::from_slice(&std::fs::read(&hp).with_context(|| format!("read {}", hp.display()))?)?;
        if header.format != "kbkit-vindex" || header.version != 1 {
            bail!("{} is not a kbkit-vindex v1", hp.display());
        }
        let bytes = std::fs::read(dir.join(VECTORS_FILE))?;
        if digest_bytes(&bytes) != header.vectors_sha256 {
            bail!("{VECTORS_FILE} does not match the hash recorded in {VINDEX_HEADER}; the index is corrupt or was edited");
        }
        let expected = header.rows.checked_mul(header.dim).and_then(|n| n.checked_mul(4)).with_context(|| format!("{VINDEX_HEADER} declares rows and dim whose product overflows"))?;
        if bytes.len() != expected {
            bail!("{VECTORS_FILE} has {} bytes, expected {expected}", bytes.len());
        }
        if header.ids.len() != header.rows {
            bail!("{VINDEX_HEADER} lists {} ids for {} rows", header.ids.len(), header.rows);
        }
        let mat: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        for row in 0..header.rows {
            let r = &mat[row * header.dim..(row + 1) * header.dim];
            let norm = r.iter().map(|v| v * v).sum::<f32>().sqrt();
            if !norm.is_finite() || (norm - 1.0).abs() > NORM_TOLERANCE {
                bail!("row {row} ({}) is not a unit vector (norm {norm}); refusing to load", header.ids[row]);
            }
        }
        let pos = header.ids.iter().enumerate().map(|(i, id)| (id.clone(), i)).collect();
        Ok(VectorIndex { dim: header.dim, ids: header.ids, mat, pos, sigs: header.sigs.into_iter().collect() })
    }
}
