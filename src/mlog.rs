use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::kbtypes::digest_text;

pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
pub const KINDS: [&str; 6] = ["ingest", "extract", "approve", "shred", "anchor", "config"];
pub const LOG_FILE: &str = "log.jsonl";

#[derive(Clone, Debug)]
pub struct Entry {
    pub seq: usize,
    pub prev: String,
    pub payload_hash: String,
    pub kind: String,
    pub wall_time: i64,
    pub mono: i64,
    pub config_hash: String,
    pub entry_hash: String,
}

fn canonical(v: &Value) -> String {
    match v {
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys.iter().map(|k| format!("{}:{}", serde_json::to_string(k).unwrap_or_default(), canonical(&o[*k]))).collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(canonical).collect::<Vec<_>>().join(",")),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

pub fn payload_digest(payload: &Value) -> String {
    digest_text(&canonical(payload))
}

pub fn compute_hash(prev: &str, payload_hash: &str, kind: &str, wall_time: i64, mono: i64, config_hash: &str) -> String {
    digest_text(&[prev, payload_hash, kind, &wall_time.to_string(), &mono.to_string(), config_hash].join("|"))
}

fn leaf(entry_hash: &str) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update([0u8]);
    h.update(hex_decode(entry_hash));
    h.finalize().to_vec()
}

fn node(l: &[u8], r: &[u8]) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update([1u8]);
    h.update(l);
    h.update(r);
    h.finalize().to_vec()
}

fn hex_decode(s: &str) -> Vec<u8> {
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()).collect()
}

fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn split(n: usize) -> usize {
    let mut k = 1;
    while k * 2 < n {
        k *= 2;
    }
    k
}

fn mth(leaves: &[Vec<u8>]) -> Vec<u8> {
    match leaves.len() {
        0 => Sha256::digest(b"").to_vec(),
        1 => leaves[0].clone(),
        n => {
            let k = split(n);
            node(&mth(&leaves[..k]), &mth(&leaves[k..]))
        }
    }
}

fn path(leaves: &[Vec<u8>], m: usize) -> Vec<Vec<u8>> {
    let n = leaves.len();
    if n <= 1 {
        return vec![];
    }
    let k = split(n);
    if m < k {
        let mut p = path(&leaves[..k], m);
        p.push(mth(&leaves[k..]));
        p
    } else {
        let mut p = path(&leaves[k..], m - k);
        p.push(mth(&leaves[..k]));
        p
    }
}

pub struct MerkleLog {
    path: PathBuf,
    records: Vec<Value>,
    entries: Vec<Entry>,
    leaves: Vec<Vec<u8>>,
    good_end: u64,
}

impl MerkleLog {
    pub fn open(path: &Path) -> Result<Self> {
        let mut me = MerkleLog { path: path.to_path_buf(), records: vec![], entries: vec![], leaves: vec![], good_end: 0 };
        if path.exists() {
            let data = fs::read(path)?;
            let cut = data.iter().rposition(|&b| b == b'\n').map(|p| p + 1).unwrap_or(0);
            me.good_end = cut as u64;
            for (i, line) in data[..cut].split(|&b| b == b'\n').enumerate() {
                if line.iter().all(|b| b.is_ascii_whitespace()) {
                    continue;
                }
                let rec: Value = serde_json::from_slice(line).with_context(|| format!("{}: line {} is not JSON", path.display(), i + 1))?;
                me.absorb(rec)?;
            }
        }
        Ok(me)
    }

    fn absorb(&mut self, rec: Value) -> Result<()> {
        let s = |k: &str| rec.get(k).and_then(|v| v.as_str()).map(|v| v.to_string()).with_context(|| format!("record missing {k}"));
        let n = |k: &str| rec.get(k).and_then(|v| v.as_i64()).with_context(|| format!("record missing {k}"));
        let e = Entry { seq: n("seq")? as usize, prev: s("prev")?, payload_hash: s("payload_hash")?, kind: s("kind")?, wall_time: n("wall_time")?, mono: n("mono")?, config_hash: s("config_hash")?, entry_hash: s("entry_hash")? };
        self.leaves.push(leaf(&e.entry_hash));
        self.entries.push(e);
        self.records.push(rec);
        Ok(())
    }

    pub fn size(&self) -> usize {
        self.entries.len()
    }

    pub fn root(&self) -> String {
        hex_encode(&mth(&self.leaves))
    }

    pub fn head(&self) -> (i64, String) {
        (self.entries.last().map(|e| e.seq as i64).unwrap_or(-1), self.root())
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn payload(&self, seq: usize) -> Option<&Value> {
        self.records.get(seq).and_then(|r| r.get("payload"))
    }

    pub fn verify(&self) -> Result<(usize, String)> {
        let mut prev = GENESIS.to_string();
        let mut prev_mono: Option<i64> = None;
        for (i, e) in self.entries.iter().enumerate() {
            if e.seq != i {
                bail!("seq {} at position {i}", e.seq);
            }
            if e.prev != prev {
                bail!("entry {i}: prev does not chain");
            }
            if let Some(p) = self.records[i].get("payload") {
                if payload_digest(p) != e.payload_hash {
                    bail!("entry {i}: payload was edited");
                }
            }
            if compute_hash(&e.prev, &e.payload_hash, &e.kind, e.wall_time, e.mono, &e.config_hash) != e.entry_hash {
                bail!("entry {i}: entry_hash mismatch");
            }
            if let Some(pm) = prev_mono {
                if e.mono <= pm {
                    bail!("entry {i}: mono did not advance");
                }
            }
            prev = e.entry_hash.clone();
            prev_mono = Some(e.mono);
        }
        Ok((self.size(), self.root()))
    }

    pub fn inclusion_proof(&self, seq: usize) -> Result<Vec<String>> {
        if seq >= self.size() {
            bail!("seq {seq} is outside a log of {} entries", self.size());
        }
        Ok(path(&self.leaves, seq).iter().map(|p| hex_encode(p)).collect())
    }

    pub fn verify_inclusion(seq: usize, size: usize, entry_hash: &str, proof: &[String], root: &str) -> Result<bool> {
        if size == 0 || seq >= size {
            bail!("seq {seq} is not inside a tree of size {size}");
        }
        let mut fn_ = seq;
        let mut sn = size - 1;
        let mut r = leaf(entry_hash);
        for p in proof {
            let p = hex_decode(p);
            if sn == 0 {
                bail!("proof is longer than the tree height");
            }
            if !fn_.is_multiple_of(2) || fn_ == sn {
                r = node(&p, &r);
                while fn_.is_multiple_of(2) && fn_ != 0 {
                    fn_ >>= 1;
                    sn >>= 1;
                }
            } else {
                r = node(&r, &p);
            }
            fn_ >>= 1;
            sn >>= 1;
        }
        if sn != 0 {
            bail!("proof is shorter than the tree height");
        }
        Ok(hex_encode(&r) == root)
    }

    pub fn append_with(&mut self, kind: &str, payload: &Value, config_hash: &str, wall_time: i64, mono: i64) -> Result<Entry> {
        if !KINDS.contains(&kind) {
            bail!("unknown kind {kind:?}");
        }
        if config_hash.len() != 64 {
            bail!("config_hash must be 64 hex characters");
        }
        if let Some(h) = self.entries.last() {
            if compute_hash(&h.prev, &h.payload_hash, &h.kind, h.wall_time, h.mono, &h.config_hash) != h.entry_hash {
                bail!("refusing to append onto an unverifiable head");
            }
            if mono <= h.mono {
                bail!("mono {mono} does not advance past {}", h.mono);
            }
        }
        let canon = canonical(payload);
        let ph = digest_text(&canon);
        let prev = self.entries.last().map(|e| e.entry_hash.clone()).unwrap_or_else(|| GENESIS.to_string());
        let seq = self.entries.len();
        let eh = compute_hash(&prev, &ph, kind, wall_time, mono, config_hash);
        let mut rec = Map::new();
        rec.insert("seq".into(), json!(seq));
        rec.insert("prev".into(), json!(prev));
        rec.insert("payload_hash".into(), json!(ph));
        rec.insert("kind".into(), json!(kind));
        rec.insert("wall_time".into(), json!(wall_time));
        rec.insert("mono".into(), json!(mono));
        rec.insert("config_hash".into(), json!(config_hash));
        rec.insert("entry_hash".into(), json!(eh));
        rec.insert("payload".into(), serde_json::from_str(&canon)?);
        let rec = Value::Object(rec);
        let line = format!("{}\n", canonical(&rec));
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut f = OpenOptions::new().create(true).truncate(false).write(true).read(true).open(&self.path)?;
        f.set_len(self.good_end)?;
        use std::io::Seek;
        f.seek(std::io::SeekFrom::End(0))?;
        f.write_all(line.as_bytes())?;
        f.sync_all()?;
        self.good_end += line.len() as u64;
        self.absorb(rec)?;
        Ok(self.entries.last().unwrap().clone())
    }

    pub fn append(&mut self, kind: &str, payload: &Value, config_hash: &str) -> Result<Entry> {
        let wall = chrono::Utc::now().timestamp();
        let mono = self.entries.last().map(|e| e.mono + 1).unwrap_or(0).max(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0));
        self.append_with(kind, payload, config_hash, wall, mono)
    }
}
