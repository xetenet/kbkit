use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use crate::paths::{lf, to_slash, Root, FILE_ATTENTION, FILE_PROJECT, STATE_FILES};

pub const STALE_HOURS: f64 = 4.0;
pub const SKIP_MARKER: &str = ".kb-skip-until";
pub const HARNESSES: [&str; 2] = ["claude-code", "git"];

fn skip_active(root: &Root) -> bool {
    let p = root.path(SKIP_MARKER);
    let first = match fs::read_to_string(&p) {
        Ok(s) => s.lines().next().unwrap_or("").trim().to_string(),
        Err(_) => return false,
    };
    chrono::DateTime::parse_from_rfc3339(&first).map(|t| t.with_timezone(&chrono::Utc) > chrono::Utc::now()).unwrap_or(false)
}

pub fn newest_state_age_hours(root: &Root) -> Option<f64> {
    let mut newest: Option<std::time::SystemTime> = None;
    for f in STATE_FILES {
        if let Ok(m) = fs::metadata(root.path(f)) {
            if let Ok(t) = m.modified() {
                newest = Some(newest.map(|n| n.max(t)).unwrap_or(t));
            }
        }
    }
    newest.and_then(|n| n.elapsed().ok()).map(|d| d.as_secs_f64() / 3600.0)
}

pub fn section_zero(root: &Root) -> String {
    let text = fs::read_to_string(root.path(FILE_PROJECT)).map(|s| lf(&s)).unwrap_or_default();
    let mut out = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with("## ") {
            if inside {
                break;
            }
            inside = line.starts_with("## §0");
        }
        if inside {
            out.push(line);
        }
    }
    out.join("\n")
}

pub fn start(root: &Root) -> Result<String> {
    root.require()?;
    let mut ctx = String::new();
    let attention = fs::read_to_string(root.path(FILE_ATTENTION)).map(|s| s.trim().to_string()).unwrap_or_default();
    if !attention.is_empty() {
        ctx.push_str("ATTENTION (from the record's ATTENTION.md; act on it before other work):\n");
        ctx.push_str(&attention);
        ctx.push_str("\n\n");
    }
    let zero = section_zero(root);
    if !zero.is_empty() {
        ctx.push_str("RECORD QUICK-REFERENCE (STATE_BY_PROJECT.md §0, verbatim; verify against the live system before acting on any identifier):\n");
        ctx.push_str(&zero);
        ctx.push('\n');
    }
    ctx.push_str(&format!("Working agreement: read {}/WORKING_AGREEMENT.md and ARCHIVAL_PROTOCOL.md before editing the record.", to_slash(&root.dir)));
    Ok(json!({ "hookSpecificOutput": { "hookEventName": "SessionStart", "additionalContext": ctx } }).to_string())
}

pub fn stop(root: &Root) -> Result<Option<String>> {
    root.require()?;
    if skip_active(root) {
        return Ok(None);
    }
    match newest_state_age_hours(root) {
        Some(age) if age >= STALE_HOURS => {
            let h = (age * 10.0).round() / 10.0;
            Ok(Some(json!({ "decision": "block", "reason": format!("state files {h}h stale: file this session's changes per ARCHIVAL_PROTOCOL.md, commit, then stop"), "systemMessage": format!("state files {h}h stale - filing") }).to_string()))
        }
        _ => Ok(None),
    }
}

pub fn compact(root: &Root, phase: &str) -> Result<String> {
    root.require()?;
    if skip_active(root) {
        return Ok(String::new());
    }
    let age = newest_state_age_hours(root).map(|a| format!("{:.1}h ago", a)).unwrap_or_else(|| "unknown".into());
    Ok(match phase {
        "pre" => format!("RECORD COMPACTION GUARDRAIL: the state files were last updated {age}. In the summary, add a section headed UNFILED STATE listing, verbatim and specifically, everything from this session not yet filed into STATE_BY_PROJECT.md / STATE_BY_TOPIC.md / STATE_INDEX.md / STATE_LINEAGE.md: decisions, identifiers touched, commit state (repo, branch, hash, pushed or not), items blocked or found wrong, open questions. If everything is filed, write UNFILED STATE: none. Never drop an identifier or a branch name to save space."),
        "post" => json!({ "hookSpecificOutput": { "hookEventName": "PostCompact", "additionalContext": format!("CONTEXT WAS JUST COMPACTED (state files last updated {age}). Before continuing: (1) if the summary has an UNFILED STATE section, file those items per ARCHIVAL_PROTOCOL.md and commit the record; (2) re-open the relevant state file before acting on any identifier; do not act on a summarized one.") } }).to_string(),
        other => bail!("phase must be pre or post, got {other:?}"),
    })
}

fn hook_entry(cmd: &str, status: &str) -> Value {
    json!({ "hooks": [{ "type": "command", "command": cmd, "timeout": 15, "statusMessage": status }] })
}

pub fn install_claude_code(root: &Root, settings: &Path) -> Result<Vec<String>> {
    root.require()?;
    let exe = to_slash(&std::env::current_exe().context("current exe")?);
    let rootp = to_slash(&root.dir);
    let base = format!("\"{exe}\" --root \"{rootp}\" hook");
    let mut settings_json: Value = if settings.exists() { serde_json::from_slice(&fs::read(settings)?)? } else { json!({}) };
    if !settings_json.is_object() {
        bail!("{} is not a JSON object", settings.display());
    }
    let hooks = settings_json.as_object_mut().unwrap().entry("hooks").or_insert(json!({}));
    if !hooks.is_object() {
        bail!("{}: hooks is not an object", settings.display());
    }
    let wanted = [
        ("SessionStart", format!("{base} start"), "Loading record quick-reference"),
        ("Stop", format!("{base} stop"), "Checking record cadence"),
        ("PreCompact", format!("{base} compact --phase pre"), "Marking unfiled record state"),
        ("PostCompact", format!("{base} compact --phase post"), "Re-injecting record guardrail"),
    ];
    let mut added = Vec::new();
    for (event, cmd, status) in wanted {
        let arr = hooks.as_object_mut().unwrap().entry(event).or_insert(json!([]));
        if !arr.is_array() {
            bail!("{}: hooks.{event} is not an array", settings.display());
        }
        let present = arr.as_array().unwrap().iter().any(|e| e.to_string().contains(&format!("--root \\\"{rootp}\\\" hook")) && e.to_string().contains(cmd.rsplit(' ').next().unwrap_or("")));
        if !present {
            arr.as_array_mut().unwrap().push(hook_entry(&cmd, status));
            added.push(event.to_string());
        }
    }
    let bytes = serde_json::to_vec_pretty(&settings_json)?;
    crate::paths::atomic_write(settings, &bytes)?;
    let back: Value = serde_json::from_slice(&fs::read(settings)?)?;
    for (event, _, _) in [("SessionStart", "", ""), ("Stop", "", ""), ("PreCompact", "", ""), ("PostCompact", "", "")] {
        let ok = back["hooks"][event].as_array().map(|a| a.iter().any(|e| e.to_string().contains(&format!("--root \\\"{rootp}\\\" hook")))).unwrap_or(false);
        if !ok {
            bail!("readback failed: hooks.{event} does not contain the kb hook after writing {}", settings.display());
        }
    }
    Ok(added)
}

pub fn default_claude_settings() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".claude").join("settings.json"))
}
