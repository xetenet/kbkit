use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

use crate::kbtypes::digest_bytes;
use crate::paths::{atomic_write, lf, today, Root};
use crate::reader::MIN_BLOCK;

pub const ARCHIVE_DIR: &str = "archive";
pub const FROZEN_FILE: &str = "archive/FROZEN.json";

pub struct Frozen {
    pub name: String,
    pub sha256: String,
    pub bytes: usize,
}

fn checked_name(name: &str) -> Result<()> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name == "." || name == ".." || name.eq_ignore_ascii_case("FROZEN.json") || name.contains(".sample-") {
        bail!("{name:?} is not a usable archive name");
    }
    Ok(())
}

pub fn freeze(root: &Root, source: &Path) -> Result<Frozen> {
    root.require()?;
    let bytes = fs::read(source).with_context(|| format!("read {}", source.display()))?;
    let name = source.file_name().map(|n| n.to_string_lossy().to_string()).context("source has no file name")?;
    checked_name(&name)?;
    let flagged = crate::secrets::withheld_lines(&String::from_utf8_lossy(&bytes));
    if !flagged.is_empty() {
        bail!("{} has {} key-shaped line(s); an archived original is committed, so remove the key material from a copy and freeze that", source.display(), flagged.len());
    }
    let dest = root.path(ARCHIVE_DIR).join(&name);
    let sha = digest_bytes(&bytes);
    let fp = root.path(FROZEN_FILE);
    let mut frozen: Value = if fp.exists() { serde_json::from_slice(&fs::read(&fp)?)? } else { json!({}) };
    if !frozen.is_object() {
        bail!("{} is not a JSON object", fp.display());
    }
    if dest.exists() {
        if fs::read(&dest)? != bytes {
            bail!("{} already exists with different content; a frozen original is never overwritten", dest.display());
        }
        if frozen[&name]["sha256"] == json!(sha) {
            return Ok(Frozen { name, sha256: sha, bytes: bytes.len() });
        }
    }
    atomic_write(&dest, &bytes)?;
    frozen[&name] = json!({ "sha256": sha, "bytes": bytes.len(), "frozen_on": today() });
    atomic_write(&fp, &serde_json::to_vec_pretty(&frozen)?)?;
    Ok(Frozen { name, sha256: sha, bytes: bytes.len() })
}

fn xorshift(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

pub fn sample(root: &Root, name: &str, n: usize, seed: u64) -> Result<Value> {
    root.require()?;
    checked_name(name)?;
    if seed == 0 {
        bail!("seed must be 1 or more");
    }
    if n == 0 {
        bail!("n must be 1 or more");
    }
    let src = root.path(ARCHIVE_DIR).join(name);
    let bytes = fs::read(&src).with_context(|| format!("{} is not frozen; run kb migrate freeze first", src.display()))?;
    let fp = root.path(FROZEN_FILE);
    let frozen: Value = if fp.exists() { serde_json::from_slice(&fs::read(&fp)?)? } else { json!({}) };
    if !frozen.is_object() {
        bail!("{} is not a JSON object", fp.display());
    }
    let sha = digest_bytes(&bytes);
    if frozen[name]["sha256"] != json!(sha) {
        bail!("{} does not match the hash recorded when it was frozen", src.display());
    }
    let text = lf(&String::from_utf8_lossy(&bytes));
    let mut passages: Vec<(usize, String)> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut cur_start = 1usize;
    for (idx, l) in text.lines().chain(std::iter::once("")).enumerate() {
        let line_no = idx + 1;
        if l.trim().is_empty() {
            if !cur.is_empty() {
                let t = cur.join("\n");
                if t.chars().count() >= MIN_BLOCK {
                    passages.push((cur_start, t));
                }
                cur.clear();
            }
        } else {
            if cur.is_empty() {
                cur_start = line_no;
            }
            cur.push(l);
        }
    }
    if passages.is_empty() {
        bail!("{} has no passage of {MIN_BLOCK} characters or more", src.display());
    }
    let mut state = seed;
    let mut picked: Vec<usize> = Vec::new();
    let want = n.min(passages.len());
    while picked.len() < want {
        let i = (xorshift(&mut state) % passages.len() as u64) as usize;
        if !picked.contains(&i) {
            picked.push(i);
        }
    }
    picked.sort();
    let rows: Vec<Value> = picked.iter().enumerate().map(|(k, &i)| json!({ "n": k + 1, "line": passages[i].0, "text": passages[i].1 })).collect();
    let out = json!({ "source": name, "sha256": sha, "seed": seed, "requested": n, "passages": rows, "verdict": Value::Null });
    let sp = root.path(ARCHIVE_DIR).join(format!("{name}.sample-{seed}.json"));
    if let Ok(prev) = fs::read(&sp) {
        let prev: Value = serde_json::from_slice(&prev).unwrap_or(Value::Null);
        if !prev["verdict"].is_null() {
            bail!("{} already carries a verdict; a new check draws a new seed", sp.display());
        }
    }
    atomic_write(&sp, &serde_json::to_vec_pretty(&out)?)?;
    Ok(out)
}

pub fn verdict(root: &Root, name: &str, seed: u64, misses: &[usize], checker: &str) -> Result<Value> {
    root.require()?;
    checked_name(name)?;
    let sp = root.path(ARCHIVE_DIR).join(format!("{name}.sample-{seed}.json"));
    let mut s: Value = serde_json::from_slice(&fs::read(&sp).with_context(|| format!("no sample {}; run kb migrate sample first", sp.display()))?)?;
    if !s.is_object() {
        bail!("{} is not a JSON object", sp.display());
    }
    let total = s["passages"].as_array().map(|a| a.len()).unwrap_or(0);
    if total == 0 {
        bail!("{} holds no passages; nothing to judge", sp.display());
    }
    if !s["verdict"].is_null() {
        bail!("{} already carries a verdict by {}; a second check draws a new seed", sp.display(), s["verdict"]["checker"].as_str().unwrap_or("?"));
    }
    for m in misses {
        if *m == 0 || *m > total {
            bail!("miss #{m} is outside 1..={total}");
        }
    }
    let mut sorted = misses.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    s["verdict"] = json!({ "checked_on": today(), "checker": checker, "passages": total, "misses": sorted, "miss_count": sorted.len() });
    atomic_write(&sp, &serde_json::to_vec_pretty(&s)?)?;
    Ok(s)
}
