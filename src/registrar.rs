use anyhow::{bail, Context, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crate::lint;
use crate::netclient;
use crate::paths::{atomic_write, lf, now_utc, to_slash, today, Root, FILE_PROJECT, STATE_FILES};
use crate::reader::can_handle_text;
use crate::secrets;

pub const REGISTRAR_DIR: &str = "registrar";
pub const REPORTS_DIR: &str = "registrar/reports";
pub const REJECTED_DIR: &str = "registrar/rejected";
pub const MAX_HARVEST_BYTES: usize = 160 * 1024;
pub const MAX_PROPOSALS: usize = 40;
pub const MAX_PROPOSALS_BYTES: usize = 1024 * 1024;

pub struct Opts {
    pub deep: bool,
    pub model_url: Option<String>,
    pub model: String,
    pub transcripts: Vec<PathBuf>,
    pub window_hours: Option<f64>,
}

pub struct RunOutcome {
    pub report_path: PathBuf,
    pub proposals_path: Option<PathBuf>,
    pub proposals: usize,
    pub not_done: Vec<String>,
    pub lint_errors: usize,
}

pub struct Harvest {
    pub text: String,
    pub files: usize,
    pub skipped: usize,
    pub secret_lines: usize,
    pub truncated: bool,
    pub errors: Vec<String>,
}

fn stamp() -> String {
    now_utc().replace([':', '-'], "")
}

pub fn harvest(dirs: &[PathBuf], window_hours: f64) -> Harvest {
    let mut h = Harvest { text: String::new(), files: 0, skipped: 0, secret_lines: 0, truncated: false, errors: vec![] };
    if !(window_hours.is_finite() && window_hours > 0.0 && window_hours <= 24.0 * 3660.0) {
        h.errors.push(format!("window of {window_hours} hours is not usable; it must be a positive number of hours up to ten years"));
        return h;
    }
    let cutoff = std::time::SystemTime::now() - Duration::from_secs_f64(window_hours * 3600.0);
    for d in dirs {
        if !d.is_dir() {
            h.errors.push(format!("{} is not a directory", d.display()));
            continue;
        }
        for entry in walkdir::WalkDir::new(d).follow_links(false).sort_by_file_name() {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    h.errors.push(e.to_string());
                    continue;
                }
            };
            if !entry.file_type().is_file() || !entry.metadata().ok().and_then(|m| m.modified().ok()).map(|t| t > cutoff).unwrap_or(false) {
                continue;
            }
            let raw = match fs::read(entry.path()) {
                Ok(b) => b,
                Err(e) => {
                    h.errors.push(format!("{}: {e}", entry.path().display()));
                    continue;
                }
            };
            if !can_handle_text(&raw[..raw.len().min(8192)]) {
                h.skipped += 1;
                continue;
            }
            h.files += 1;
            let body = String::from_utf8_lossy(&raw);
            let (kept, dropped) = secrets::withhold(&body);
            h.secret_lines += dropped;
            let piece = format!("\n\n===== {} =====\n{}", to_slash(entry.path()), kept);
            if h.text.len() + piece.len() > MAX_HARVEST_BYTES {
                let room = MAX_HARVEST_BYTES.saturating_sub(h.text.len());
                let mut cut = room;
                while cut > 0 && !piece.is_char_boundary(cut) {
                    cut -= 1;
                }
                h.text.push_str(&piece[..cut]);
                h.truncated = true;
                return h;
            }
            h.text.push_str(&piece);
        }
    }
    h
}

fn ask_model(url: &str, model: &str, system: &str, user: &str) -> Result<Vec<Value>> {
    let agent = netclient::agent(600);
    let resp = agent
        .post(&format!("{}/v1/chat/completions", url.trim_end_matches('/')))
        .set("Content-Type", "application/json")
        .send_json(json!({ "model": model, "temperature": 0, "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }] }))
        .map_err(|e| anyhow::anyhow!("model endpoint: {}", e.to_string().chars().take(160).collect::<String>()))?;
    let body: Value = netclient::json_body(resp).map_err(|e| anyhow::anyhow!("model {e}"))?;
    let content = body["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string();
    let start = content.find('[').context("model reply contains no JSON array")?;
    let end = content[start..].rfind(']').map(|e| start + e).context("model reply contains no closing bracket")?;
    let arr: Value = serde_json::from_str(&content[start..=end]).context("model reply is not a JSON array")?;
    Ok(arr.as_array().cloned().unwrap_or_default())
}

const SYSTEM: &str = "You are the registrar of a project record. You keep records; you never decide. From the harvested session text, list durable facts NOT already in the record: decisions attributed to the owner, deploys with identifiers, security findings with status words, deliberately deferred ideas, and one-line lineage candidates. Reply with ONLY a JSON array. Each element: {\"file\": one of STATE_BY_PROJECT.md | STATE_BY_TOPIC.md | STATE_INDEX.md | STATE_LINEAGE.md, \"after\": the exact existing line in that file to insert after (copy it verbatim from the RECORD section; never a line inside section §0), \"bullet\": one Markdown bullet beginning with \"- YYYY-MM-DD: \", \"why\": one sentence}. Copy identifiers byte for byte. Never paraphrase a status word. If nothing durable is new, reply [].";

pub fn run(root: &Root, o: &Opts) -> Result<RunOutcome> {
    root.require()?;
    fs::create_dir_all(root.path(REPORTS_DIR))?;
    fs::create_dir_all(root.path(REJECTED_DIR))?;
    let mut not_done: Vec<String> = Vec::new();
    let window = match (o.deep, o.window_hours) {
        (true, Some(_)) => bail!("--deep harvests the last seven days; drop --window-hours or drop --deep"),
        (true, None) => 7.0 * 24.0,
        (false, w) => w.unwrap_or(24.0),
    };
    let mut lines: Vec<String> = vec![format!("# Registrar report {}", today()), String::new(), format!("Run started {} ({}, window {window:.0}h).", now_utc(), if o.deep { "deep pass" } else { "daily" }), String::new(), "## Coherence".into()];
    let l = lint::run(root, false)?;
    lines.push(format!("- `kb lint`: {} error(s), {} warning(s).", l.errors.len(), l.warnings.len()));
    for f in l.errors.iter().take(20) {
        lines.push(format!("  - ERROR {}:{} {}", f.file, f.line, f.msg));
    }
    for f in l.warnings.iter().filter(|w| w.msg.contains("index")).take(5) {
        lines.push(format!("  - {}", f.msg));
    }
    lines.push(String::new());
    lines.push("## Harvest".into());
    let mut proposals_path = None;
    let mut proposals = 0usize;
    if o.transcripts.is_empty() {
        not_done.push("harvest: no --transcripts directory given".into());
    } else {
        let h = harvest(&o.transcripts, window);
        lines.push(format!("- {} text file(s) newer than {window:.0}h harvested ({} bytes), {} non-text skipped, {} key-shaped line(s) withheld.", h.files, h.text.len(), h.skipped, h.secret_lines));
        for e in &h.errors {
            not_done.push(format!("harvest: {e}"));
        }
        if h.truncated {
            not_done.push(format!("harvest: bundle truncated at {MAX_HARVEST_BYTES} bytes; later files were not read"));
        }
        match &o.model_url {
            None => not_done.push("harvest: no --model-url; nothing was proposed".into()),
            Some(url) if h.text.trim().is_empty() => lines.push(format!("- nothing to harvest; model {url} not called.")),
            Some(url) => {
                let mut record = String::new();
                for f in STATE_FILES {
                    if let Ok(t) = fs::read_to_string(root.path(f)) {
                        record.push_str(&format!("\n\n===== RECORD {f} =====\n{}", lf(&t).chars().take(40_000).collect::<String>()));
                    }
                }
                let user = format!("RECORD (current state files, possibly truncated):{record}\n\nHARVEST (session text):{}", h.text);
                match ask_model(url, &o.model, SYSTEM, &user) {
                    Ok(arr) => {
                        let arr: Vec<Value> = arr.into_iter().take(MAX_PROPOSALS).collect();
                        proposals = arr.len();
                        let pp = root.path(REGISTRAR_DIR).join(format!("proposals-{}.json", stamp()));
                        let body = serde_json::to_vec_pretty(&json!({ "generated": now_utc(), "model": o.model, "proposals": arr }))?;
                        if body.len() > MAX_PROPOSALS_BYTES {
                            bail!("the model's reply is {} bytes; a proposals file is capped at {MAX_PROPOSALS_BYTES} bytes and nothing was written", body.len());
                        }
                        atomic_write(&pp, &body)?;
                        lines.push(format!("- {proposals} proposal(s) written to {}; apply with `kb registrar apply {}`.", to_slash(&pp), to_slash(&pp)));
                        proposals_path = Some(pp);
                    }
                    Err(e) => not_done.push(format!("harvest: model call failed ({e})")),
                }
            }
        }
    }
    lines.push(String::new());
    lines.push("## Lineage".into());
    lines.push("- lineage candidates arrive as one-line proposals targeting STATE_LINEAGE.md; only the owner writes an `## L<n>` entry from one.".into());
    lines.push(String::new());
    if o.deep {
        lines.push("## Deep pass".into());
        lines.push("- staleness hunt, contradiction sweep, index audit: the mechanical half is `kb lint` above; the reading half is the owner's or a reviewing session's and is NOT done by this tool.".into());
        not_done.push("deep pass: staleness hunt and contradiction sweep need a reader".into());
        lines.push(String::new());
    } else {
        not_done.push("deep pass: not requested (--deep)".into());
    }
    lines.push("## NOT checked this run".into());
    if not_done.is_empty() {
        lines.push("- none".into());
    }
    for n in &not_done {
        lines.push(format!("- {n}"));
    }
    let report_path = root.path(REPORTS_DIR).join(format!("{}.md", stamp()));
    atomic_write(&report_path, (lines.join("\n") + "\n").as_bytes())?;
    Ok(RunOutcome { report_path, proposals_path, proposals, not_done, lint_errors: l.errors.len() })
}

pub struct ApplyOutcome {
    pub applied: Vec<String>,
    pub rejected: Vec<(String, String)>,
    pub rejected_path: Option<PathBuf>,
}

fn bullet_re() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"^- \d{4}-\d{2}-\d{2}: \S").unwrap())
}

fn inside_section_zero(lines: &[&str], idx: usize) -> bool {
    lines[..=idx].iter().rev().find(|l| l.starts_with("## ")).map(|h| h.starts_with("## §0")).unwrap_or(false)
}

pub fn apply(root: &Root, proposals: &Path) -> Result<ApplyOutcome> {
    root.require()?;
    let canon = proposals.canonicalize().with_context(|| format!("{}", proposals.display()))?;
    let rejected_dir = root.path(REJECTED_DIR).canonicalize().unwrap_or_else(|_| root.path(REJECTED_DIR));
    if canon.starts_with(&rejected_dir) {
        bail!("refusing to read {}: files under registrar/rejected are never applied", proposals.display());
    }
    if fs::metadata(&canon)?.len() > MAX_PROPOSALS_BYTES as u64 {
        bail!("{} is larger than {MAX_PROPOSALS_BYTES} bytes; a proposals file is never that large", proposals.display());
    }
    let doc: Value = serde_json::from_slice(&fs::read(&canon)?)?;
    let list = doc["proposals"].as_array().cloned().or_else(|| doc.as_array().cloned()).context("proposals file has no array")?;
    let mut applied = Vec::new();
    let mut rejected: Vec<(String, String)> = Vec::new();
    let mut rejected_records: Vec<Value> = Vec::new();
    for p in list {
        let file = p["file"].as_str().unwrap_or("");
        let after = p["after"].as_str().unwrap_or("");
        let bullet = p["bullet"].as_str().unwrap_or("").trim().to_string();
        let label = format!("{file}: {bullet}");
        let reason = (|| -> Result<()> {
            if !STATE_FILES.contains(&file) {
                bail!("file must be one of the four state files");
            }
            if bullet.chars().any(|c| c.is_control()) || file.chars().any(|c| c.is_control()) {
                bail!("the proposal carries control characters; it is never filed");
            }
            if !bullet_re().is_match(&bullet) || bullet.contains('\n') {
                bail!("bullet must be one line beginning with '- YYYY-MM-DD: '");
            }
            let path = root.path(file);
            let original = fs::read(&path)?;
            let crlf = original.windows(2).any(|w| w == b"\r\n");
            let text = lf(&String::from_utf8_lossy(&original));
            let all: Vec<&str> = text.lines().collect();
            let hits: Vec<usize> = all.iter().enumerate().filter(|(_, l)| **l == after).map(|(i, _)| i).collect();
            if hits.len() != 1 {
                bail!("anchor line matches {} line(s); it must match exactly one", hits.len());
            }
            if file == FILE_PROJECT && inside_section_zero(&all, hits[0]) {
                bail!("anchor is inside §0, which the session-start hook injects verbatim; proposals never land there");
            }
            if !secrets::scan(&bullet).is_empty() {
                bail!("the bullet carries a key-shaped string; it is never filed");
            }
            let tally = |errs: &[lint::Finding]| {
                let mut m: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
                for f in errs {
                    *m.entry(format!("{}|{}", f.file, f.msg)).or_insert(0) += 1;
                }
                m
            };
            let before = tally(&lint::run(root, false)?.errors);
            let mut out: Vec<&str> = all.clone();
            out.insert(hits[0] + 1, &bullet);
            let nl = if crlf { "\r\n" } else { "\n" };
            atomic_write(&path, (out.join(nl) + nl).as_bytes())?;
            let l = match lint::run(root, false) {
                Ok(l) => l,
                Err(e) => {
                    atomic_write(&path, &original)?;
                    bail!("lint could not run after insert: {e}");
                }
            };
            let after = tally(&l.errors);
            let new: Vec<String> = after.iter().filter(|(k, n)| **n > before.get(*k).copied().unwrap_or(0)).map(|(k, n)| format!("{} (now {n})", k.replace('|', ": "))).collect();
            if !new.is_empty() {
                atomic_write(&path, &original)?;
                bail!("lint after insert: {}", new.join("; "));
            }
            Ok(())
        })();
        match reason {
            Ok(()) => applied.push(label),
            Err(e) => {
                rejected.push((label, e.to_string()));
                let mut rec = p.clone();
                rec["rejected_reason"] = json!(e.to_string());
                rejected_records.push(rec);
            }
        }
    }
    let rejected_path = if rejected_records.is_empty() {
        None
    } else {
        let rp = root.path(REJECTED_DIR).join(format!("{}.json", stamp()));
        atomic_write(&rp, &serde_json::to_vec_pretty(&json!({ "source": to_slash(&canon), "rejected": rejected_records }))?)?;
        Some(rp)
    };
    Ok(ApplyOutcome { applied, rejected, rejected_path })
}
