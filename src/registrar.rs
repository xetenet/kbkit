use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::lint;
use crate::paths::{atomic_write, lf, now_utc, to_slash, today, Root, STATE_FILES};
use crate::reader::can_handle_text;

pub const REGISTRAR_DIR: &str = "registrar";
pub const REPORTS_DIR: &str = "registrar/reports";
pub const REJECTED_DIR: &str = "registrar/rejected";
pub const MAX_HARVEST_BYTES: usize = 160 * 1024;
pub const MAX_PROPOSALS: usize = 40;

pub struct Opts {
    pub deep: bool,
    pub model_url: Option<String>,
    pub model: String,
    pub transcripts: Vec<PathBuf>,
    pub window_hours: f64,
}

pub struct RunOutcome {
    pub report_path: PathBuf,
    pub proposals_path: Option<PathBuf>,
    pub proposals: usize,
    pub not_done: Vec<String>,
    pub lint_errors: usize,
}

fn harvest(dirs: &[PathBuf], window_hours: f64) -> (String, usize, usize) {
    let cutoff = std::time::SystemTime::now() - Duration::from_secs_f64(window_hours * 3600.0);
    let mut text = String::new();
    let mut files = 0usize;
    let mut skipped = 0usize;
    for d in dirs {
        for entry in walkdir::WalkDir::new(d).follow_links(false).sort_by_file_name().into_iter().flatten() {
            if !entry.file_type().is_file() {
                continue;
            }
            let fresh = entry.metadata().ok().and_then(|m| m.modified().ok()).map(|t| t > cutoff).unwrap_or(false);
            if !fresh {
                continue;
            }
            let raw = match fs::read(entry.path()) {
                Ok(b) => b,
                Err(_) => continue,
            };
            if !can_handle_text(&raw[..raw.len().min(8192)]) {
                skipped += 1;
                continue;
            }
            files += 1;
            let body = String::from_utf8_lossy(&raw);
            let piece = format!("\n\n===== {} =====\n{}", to_slash(entry.path()), body);
            if text.len() + piece.len() > MAX_HARVEST_BYTES {
                let room = MAX_HARVEST_BYTES.saturating_sub(text.len());
                text.push_str(&piece.chars().take(room).collect::<String>());
                return (text, files, skipped);
            }
            text.push_str(&piece);
        }
    }
    (text, files, skipped)
}

fn ask_model(url: &str, model: &str, system: &str, user: &str) -> Result<Vec<Value>> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(600)).build();
    let resp = agent
        .post(&format!("{}/v1/chat/completions", url.trim_end_matches('/')))
        .set("Content-Type", "application/json")
        .send_json(json!({ "model": model, "temperature": 0, "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }] }))
        .map_err(|e| anyhow::anyhow!("model endpoint: {}", e.to_string().chars().take(160).collect::<String>()))?;
    let body: Value = resp.into_json().context("model response is not JSON")?;
    let content = body["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string();
    let start = content.find('[').context("model reply contains no JSON array")?;
    let end = content.rfind(']').context("model reply contains no closing bracket")?;
    let arr: Value = serde_json::from_str(&content[start..=end]).context("model reply is not a JSON array")?;
    Ok(arr.as_array().cloned().unwrap_or_default())
}

const SYSTEM: &str = "You are the registrar of a project record. You keep records; you never decide. From the harvested session text, list durable facts NOT already in the record: decisions attributed to the owner, deploys with identifiers, security findings with status words, deliberately deferred ideas. Reply with ONLY a JSON array. Each element: {\"file\": one of STATE_BY_PROJECT.md | STATE_BY_TOPIC.md | STATE_INDEX.md | STATE_LINEAGE.md, \"after\": the exact existing line in that file to insert after (copy it verbatim from the RECORD section), \"bullet\": one Markdown bullet beginning with \"- YYYY-MM-DD: \", \"why\": one sentence}. Copy identifiers byte for byte. Never paraphrase a status word. If nothing durable is new, reply [].";

pub fn run(root: &Root, o: &Opts) -> Result<RunOutcome> {
    root.require()?;
    fs::create_dir_all(root.path(REPORTS_DIR))?;
    fs::create_dir_all(root.path(REJECTED_DIR))?;
    let mut not_done: Vec<String> = Vec::new();
    let mut lines: Vec<String> = vec![format!("# Registrar report {}", today()), String::new(), format!("Run started {} ({}).", now_utc(), if o.deep { "deep pass" } else { "daily" }), String::new(), "## Coherence".into()];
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
        let (text, files, skipped) = harvest(&o.transcripts, if o.deep { 7.0 * 24.0 } else { o.window_hours });
        lines.push(format!("- {files} text file(s) newer than {:.0}h harvested ({} bytes), {skipped} non-text skipped.", if o.deep { 168.0 } else { o.window_hours }, text.len()));
        match &o.model_url {
            None => not_done.push("harvest: no --model-url; nothing was proposed".into()),
            Some(url) if text.trim().is_empty() => {
                lines.push(format!("- nothing to harvest; model {url} not called."));
            }
            Some(url) => {
                let mut record = String::new();
                for f in STATE_FILES {
                    if let Ok(t) = fs::read_to_string(root.path(f)) {
                        record.push_str(&format!("\n\n===== RECORD {f} =====\n{}", lf(&t).chars().take(40_000).collect::<String>()));
                    }
                }
                let user = format!("RECORD (current state files, possibly truncated):{record}\n\nHARVEST (session text):{text}");
                match ask_model(url, &o.model, SYSTEM, &user) {
                    Ok(arr) => {
                        let arr: Vec<Value> = arr.into_iter().take(MAX_PROPOSALS).collect();
                        proposals = arr.len();
                        let pp = root.path(REGISTRAR_DIR).join(format!("proposals-{}.json", today()));
                        atomic_write(&pp, &serde_json::to_vec_pretty(&json!({ "generated": now_utc(), "model": o.model, "proposals": arr }))?)?;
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
    lines.push("- lineage candidates are proposals whose bullet targets STATE_LINEAGE.md; the owner rules on them at apply time.".into());
    lines.push(String::new());
    if o.deep {
        lines.push("## Deep pass".into());
        lines.push("- staleness hunt, contradiction sweep, index audit: the mechanical half is `kb lint` above; the reading half is yours and is NOT done by this tool.".into());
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
    let report_path = root.path(REPORTS_DIR).join(format!("{}.md", today()));
    atomic_write(&report_path, (lines.join("\n") + "\n").as_bytes())?;
    Ok(RunOutcome { report_path, proposals_path, proposals, not_done, lint_errors: l.errors.len() })
}

pub struct ApplyOutcome {
    pub applied: Vec<String>,
    pub rejected: Vec<(String, String)>,
    pub rejected_path: Option<PathBuf>,
}

pub fn apply(root: &Root, proposals: &Path) -> Result<ApplyOutcome> {
    root.require()?;
    let canon = proposals.canonicalize().with_context(|| format!("{}", proposals.display()))?;
    let rejected_dir = root.path(REJECTED_DIR).canonicalize().unwrap_or_else(|_| root.path(REJECTED_DIR));
    if canon.starts_with(&rejected_dir) {
        bail!("refusing to read {}: files under registrar/rejected are never applied", proposals.display());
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
        let label = format!("{file}: {}", bullet.chars().take(60).collect::<String>());
        let reason = (|| -> Result<()> {
            if !STATE_FILES.contains(&file) {
                bail!("file must be one of the four state files");
            }
            if !bullet.starts_with("- ") {
                bail!("bullet must begin with '- '");
            }
            if bullet.contains('\n') {
                bail!("bullet must be one line");
            }
            let path = root.path(file);
            let original = fs::read(&path)?;
            let text = lf(&String::from_utf8_lossy(&original));
            let hits: Vec<usize> = text.lines().enumerate().filter(|(_, l)| *l == after).map(|(i, _)| i).collect();
            if hits.len() != 1 {
                bail!("anchor line matches {} line(s); it must match exactly one", hits.len());
            }
            let mut out: Vec<&str> = text.lines().collect();
            out.insert(hits[0] + 1, &bullet);
            fs::write(&path, out.join("\n") + "\n")?;
            let l = lint::run(root, false)?;
            if !l.errors.is_empty() {
                fs::write(&path, &original)?;
                bail!("lint after insert: {}", l.errors.iter().map(|f| format!("{}:{} {}", f.file, f.line, f.msg)).collect::<Vec<_>>().join("; "));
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
        let rp = root.path(REJECTED_DIR).join(format!("{}-{}.json", today(), now_utc().replace(':', "")));
        atomic_write(&rp, &serde_json::to_vec_pretty(&json!({ "source": to_slash(&canon), "rejected": rejected_records }))?)?;
        Some(rp)
    };
    Ok(ApplyOutcome { applied, rejected, rejected_path })
}
