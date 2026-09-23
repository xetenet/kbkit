use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

use crate::paths::{display_path, lf, parse_utc, to_slash, Root, FILE_ATTENTION, FILE_PROJECT, STATE_FILES};

pub const STALE_HOURS: f64 = 4.0;
pub const SKIP_MARKER: &str = ".kb-skip-until";
const EVENTS: [(&str, &str, &str); 4] = [
    ("SessionStart", "start", "Loading record quick-reference"),
    ("Stop", "stop", "Checking record cadence"),
    ("PreCompact", "compact --phase pre", "Marking unfiled record state"),
    ("PostCompact", "compact --phase post", "Re-injecting record guardrail"),
];

fn skip_active(root: &Root) -> bool {
    fs::read_to_string(root.path(SKIP_MARKER)).ok().and_then(|s| s.lines().next().map(|l| l.trim().to_string())).and_then(|l| parse_utc(&l)).map(|t| t > chrono::Utc::now()).unwrap_or(false)
}

pub fn newest_state_age_hours(root: &Root) -> Option<f64> {
    let mut newest: Option<std::time::SystemTime> = None;
    for f in STATE_FILES {
        if let Ok(t) = fs::metadata(root.path(f)).and_then(|m| m.modified()) {
            newest = Some(newest.map(|n| n.max(t)).unwrap_or(t));
        }
    }
    newest.map(|n| match n.elapsed() {
        Ok(d) => d.as_secs_f64() / 3600.0,
        Err(e) => -(e.duration().as_secs_f64() / 3600.0),
    })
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

pub const MAX_START_CHARS: usize = 9500;

pub fn start(root: &Root) -> Result<String> {
    root.require()?;
    let mut ctx = String::new();
    let attention = fs::read_to_string(root.path(FILE_ATTENTION)).map(|s| lf(&s).trim().to_string()).unwrap_or_default();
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
    let tail = format!("Working agreement: read {}/WORKING_AGREEMENT.md and ARCHIVAL_PROTOCOL.md before editing the record.", to_slash(&root.dir));
    let units = |s: &str| s.encode_utf16().count();
    if units(&ctx) + units(&tail) > MAX_START_CHARS {
        let budget = MAX_START_CHARS.saturating_sub(units(&tail) + 250);
        let mut used = 0usize;
        ctx = ctx.chars().take_while(|c| {
            used += c.len_utf16();
            used <= budget
        }).collect();
        ctx.push_str("\n[TRUNCATED: ATTENTION.md and §0 together exceed what the harness accepts at session start; read STATE_BY_PROJECT.md §0 and ATTENTION.md in full now.]\n");
    }
    ctx.push_str(&tail);
    Ok(json!({ "hookSpecificOutput": { "hookEventName": "SessionStart", "additionalContext": ctx } }).to_string())
}

fn block(reason: &str, short: &str) -> String {
    json!({ "decision": "block", "reason": reason, "systemMessage": short }).to_string()
}

fn stop_verdict(root: &Root) -> Option<(String, String)> {
    if let Err(e) = root.require() {
        return Some((format!("record check failed: {e}; the hook must point at a record root"), "record check failed".into()));
    }
    if skip_active(root) {
        return None;
    }
    match newest_state_age_hours(root) {
        Some(age) if age >= STALE_HOURS => {
            let h = (age * 10.0).round() / 10.0;
            Some((format!("state files {h}h stale: file this session's changes per ARCHIVAL_PROTOCOL.md, commit, then stop"), format!("state files {h}h stale - filing")))
        }
        Some(age) if age < 0.0 => Some(("the newest state file's modification time is in the future (clock skew, or a file copied from another machine); re-save it after filing so the cadence can be checked".into(), "state file dated in the future".into())),
        Some(_) => None,
        None => Some(("no state file could be read; the cadence cannot be checked".into(), "state files unreadable".into())),
    }
}

pub fn stop(root: &Root, already_blocked: bool) -> String {
    let blocking = crate::settings::Settings::load(&root.dir).ok().flatten().map(|s| s.guard("stop_hook_block")).unwrap_or(true);
    let already_blocked = already_blocked || !blocking;
    match stop_verdict(root) {
        None => String::new(),
        Some((reason, short)) if already_blocked => json!({ "systemMessage": format!("kb: {short}; blocked once already, not blocking again: {reason}") }).to_string(),
        Some((reason, short)) => block(&reason, &short),
    }
}

pub fn stop_hook_active_from(input: &str) -> bool {
    serde_json::from_str::<Value>(input).ok().and_then(|v| v["stop_hook_active"].as_bool()).unwrap_or(false)
}

pub fn compact(root: &Root, phase: &str) -> Result<String> {
    root.require()?;
    let age = newest_state_age_hours(root).map(|a| if a < 0.0 { "at a time in the future (clock skew)".to_string() } else { format!("{a:.1}h ago") }).unwrap_or_else(|| "unknown".into());
    Ok(match phase {
        "pre" => format!("RECORD COMPACTION GUARDRAIL: the state files were last updated {age}. In the summary, add a section headed UNFILED STATE listing, verbatim and specifically, everything from this session not yet filed into STATE_BY_PROJECT.md / STATE_BY_TOPIC.md / STATE_INDEX.md / STATE_LINEAGE.md: decisions, identifiers touched, commit state (repo, branch, hash, pushed or not), items blocked or found wrong, open questions. If everything is filed, write UNFILED STATE: none. Never drop an identifier or a branch name to save space."),
        "post" => json!({ "hookSpecificOutput": { "hookEventName": "PostCompact", "additionalContext": format!("CONTEXT WAS JUST COMPACTED (state files last updated {age}). Before continuing: (1) if the summary has an UNFILED STATE section, file those items per ARCHIVAL_PROTOCOL.md and commit the record; (2) re-open the relevant state file before acting on any identifier; do not act on a summarized one.") } }).to_string(),
        other => bail!("phase must be pre or post, got {other:?}"),
    })
}

pub fn canonical_root(root: &Root) -> Result<String> {
    Ok(display_path(&root.dir.canonicalize().with_context(|| format!("root {}", root.dir.display()))?))
}

pub fn hook_marker(root_canonical: &str) -> String {
    format!("--root \"{root_canonical}\" hook")
}

pub fn install_claude_code(root: &Root, settings: &Path) -> Result<(Vec<String>, Vec<String>)> {
    root.require()?;
    let exe = display_path(&std::env::current_exe().context("current exe")?);
    let rootp = canonical_root(root)?;
    for (what, v) in [("binary path", exe.as_str()), ("record path", rootp.as_str())] {
        if v.chars().any(|c| matches!(c, '"' | '$' | '`' | '\\') || c.is_control()) {
            bail!("the {what} {v:?} contains a character the harness shell would interpret; use a plainer path");
        }
    }
    let marker = hook_marker(&rootp);
    let settings = &fs::canonicalize(settings).unwrap_or_else(|_| settings.to_path_buf());
    let mode = fs::metadata(settings).ok().map(|m| m.permissions());
    let mut settings_json: Value = if settings.exists() { serde_json::from_slice(&fs::read(settings)?)? } else { json!({}) };
    if !settings_json.is_object() {
        bail!("{} is not a JSON object", settings.display());
    }
    let hooks = settings_json.as_object_mut().unwrap().entry("hooks").or_insert(json!({}));
    if !hooks.is_object() {
        bail!("{}: hooks is not an object", settings.display());
    }
    let mut added = Vec::new();
    let mut replaced = Vec::new();
    for (event, sub, status) in EVENTS {
        let cmd = format!("\"{exe}\" {marker} {sub}");
        let arr = hooks.as_object_mut().unwrap().entry(event).or_insert(json!([]));
        if !arr.is_array() {
            bail!("{}: hooks.{event} is not an array", settings.display());
        }
        let list = arr.as_array_mut().unwrap();
        let mine = |h: &Value| h["command"].as_str().map(|c| c.contains(&format!("{marker} {sub}"))).unwrap_or(false);
        let exact = list.iter().any(|e| e["hooks"].as_array().map(|hs| hs.iter().any(|h| h["command"] == json!(cmd))).unwrap_or(false));
        if exact {
            continue;
        }
        let mut removed = 0usize;
        let mut emptied: Vec<usize> = Vec::new();
        for (gi, group) in list.iter_mut().enumerate() {
            if let Some(hs) = group["hooks"].as_array_mut() {
                let n = hs.len();
                hs.retain(|h| !mine(h));
                removed += n - hs.len();
                if n > 0 && hs.is_empty() {
                    emptied.push(gi);
                }
            }
        }
        for gi in emptied.into_iter().rev() {
            list.remove(gi);
        }
        list.push(json!({ "hooks": [{ "type": "command", "command": cmd, "timeout": 15, "statusMessage": status }] }));
        if removed > 0 {
            replaced.push(event.to_string());
        } else {
            added.push(event.to_string());
        }
    }
    if settings.exists() {
        let backup = settings.with_file_name(format!("{}.before-kb-hooks", settings.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
        if !backup.exists() {
            fs::copy(settings, &backup)?;
        }
    }
    crate::paths::atomic_write_like(settings, &serde_json::to_vec_pretty(&settings_json)?, mode)?;
    let back: Value = serde_json::from_slice(&fs::read(settings)?)?;
    for (event, sub, _) in EVENTS {
        let ok = back["hooks"][event].as_array().map(|a| a.iter().any(|e| e.to_string().contains(&format!("{marker} {sub}").replace('"', "\\\"")))).unwrap_or(false);
        if !ok {
            bail!("readback failed: hooks.{event} does not contain the kb hook after writing {}", settings.display());
        }
    }
    Ok((added, replaced))
}

pub fn installed_for(root: &Root, settings: &Path) -> bool {
    let rootp = match canonical_root(root) {
        Ok(r) => r,
        Err(_) => return false,
    };
    let text = fs::read_to_string(settings).unwrap_or_default();
    text.contains(&hook_marker(&rootp).replace('"', "\\\""))
}

pub fn default_claude_settings() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".claude").join("settings.json"))
}
