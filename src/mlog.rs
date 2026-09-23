use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};

use crate::kbtypes::digest_text;

pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
pub const KINDS: [&str; 7] = ["ingest", "extract", "approve", "shred", "anchor", "config", "audit"];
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

pub fn canonical(v: &Value) -> String {
    serde_json::to_string(v).expect("a serde_json::Value always serializes")
}

fn has_fraction(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.is_f64(),
        Value::Array(a) => a.iter().any(has_fraction),
        Value::Object(o) => o.values().any(has_fraction),
        _ => false,
    }
}

pub fn payload_digest(payload: &Value) -> String {
    digest_text(&canonical(payload))
}

pub fn compute_hash(prev: &str, payload_hash: &str, kind: &str, wall_time: i64, mono: i64, config_hash: &str) -> String {
    digest_text(&[prev, payload_hash, kind, &wall_time.to_string(), &mono.to_string(), config_hash].join("|"))
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn hex_decode(s: &str) -> Result<Vec<u8>> {
    if !is_hex64(s) {
        bail!("{:?} is not a 64-character lowercase hex digest", s.chars().take(20).collect::<String>());
    }
    Ok((0..32).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap_or(0)).collect())
}

fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn leaf(entry_hash: &str) -> Result<Vec<u8>> {
    let mut h = Sha256::new();
    h.update([0u8]);
    h.update(hex_decode(entry_hash)?);
    Ok(h.finalize().to_vec())
}

fn node(l: &[u8], r: &[u8]) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update([1u8]);
    h.update(l);
    h.update(r);
    h.finalize().to_vec()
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
    pub partial_tail_bytes: usize,
}

impl MerkleLog {
    pub fn open(path: &Path) -> Result<Self> {
        let mut me = MerkleLog { path: path.to_path_buf(), records: vec![], entries: vec![], leaves: vec![], good_end: 0, partial_tail_bytes: 0 };
        if path.exists() {
            let data = fs::read(path)?;
            let cut = data.iter().rposition(|&b| b == b'\n').map(|p| p + 1).unwrap_or(0);
            me.good_end = cut as u64;
            me.partial_tail_bytes = data.len() - cut;
            for (i, line) in data[..cut].split(|&b| b == b'\n').enumerate() {
                if line.iter().all(|b| b.is_ascii_whitespace()) {
                    continue;
                }
                let rec: Value = serde_json::from_slice(line).with_context(|| format!("{}: line {} is not JSON", path.display(), i + 1))?;
                me.absorb(rec).with_context(|| format!("{}: line {}", path.display(), i + 1))?;
            }
        }
        Ok(me)
    }

    fn absorb(&mut self, rec: Value) -> Result<()> {
        let s = |k: &str| -> Result<String> {
            let v = rec.get(k).and_then(|v| v.as_str()).with_context(|| format!("record missing {k}"))?;
            if k != "kind" && !is_hex64(v) {
                bail!("{k} is not a 64-character lowercase hex digest");
            }
            Ok(v.to_string())
        };
        let n = |k: &str| rec.get(k).and_then(|v| v.as_i64()).with_context(|| format!("record missing {k}"));
        let e = Entry { seq: n("seq")? as usize, prev: s("prev")?, payload_hash: s("payload_hash")?, kind: s("kind")?, wall_time: n("wall_time")?, mono: n("mono")?, config_hash: s("config_hash")?, entry_hash: s("entry_hash")? };
        self.leaves.push(leaf(&e.entry_hash)?);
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

    pub fn entries(&self) -> &[Entry] {
        &self.entries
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
            match self.records[i].get("payload") {
                None => {}
                Some(p) if payload_digest(p) == e.payload_hash => {}
                Some(p) if has_fraction(p) => bail!("entry {i}: payload holds a non-integer number whose text form this implementation cannot reproduce; verify this log with the writer that produced it"),
                Some(_) => bail!("entry {i}: payload was edited"),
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
        if !is_hex64(root) {
            bail!("root is not a 64-character lowercase hex digest");
        }
        let mut fn_ = seq;
        let mut sn = size - 1;
        let mut r = leaf(entry_hash)?;
        for p in proof {
            let p = hex_decode(p)?;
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
        if !is_hex64(config_hash) {
            bail!("config_hash must be a 64-character lowercase hex digest");
        }
        if !payload.is_object() {
            bail!("payload must be a JSON object");
        }
        if has_fraction(payload) {
            bail!("payload must not contain non-integer numbers; their text form differs between implementations");
        }
        if let Some(h) = self.entries.last() {
            if compute_hash(&h.prev, &h.payload_hash, &h.kind, h.wall_time, h.mono, &h.config_hash) != h.entry_hash {
                bail!("refusing to append onto an unverifiable head");
            }
            if mono <= h.mono {
                bail!("mono {mono} does not advance past {}", h.mono);
            }
        }
        let ph = payload_digest(payload);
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
        rec.insert("payload".into(), payload.clone());
        let rec = Value::Object(rec);
        let line = format!("{}\n", canonical(&rec));
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let expected = self.good_end + self.partial_tail_bytes as u64;
        let on_disk = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        if on_disk != expected {
            bail!("{} is {on_disk} bytes on disk but was {expected} when opened; another writer appended, reopen before appending", self.path.display());
        }
        if fs::symlink_metadata(&self.path).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            bail!("{} is a symbolic link; the log is only written in place", self.path.display());
        }
        let mut opts = OpenOptions::new();
        opts.create(true).truncate(false).write(true).read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&self.path)?;
        f.set_len(self.good_end)?;
        f.seek(std::io::SeekFrom::End(0))?;
        f.write_all(line.as_bytes())?;
        f.sync_all()?;
        self.good_end += line.len() as u64;
        self.partial_tail_bytes = 0;
        self.absorb(rec)?;
        Ok(self.entries.last().unwrap().clone())
    }

    pub fn append(&mut self, kind: &str, payload: &Value, config_hash: &str) -> Result<Entry> {
        let wall = chrono::Utc::now().timestamp();
        let now_ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0);
        let mono = self.entries.last().map(|e| e.mono + 1).unwrap_or(0).max(now_ns);
        self.append_with(kind, payload, config_hash, wall, mono)
    }
}
