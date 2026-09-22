use anyhow::{bail, Result};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

use crate::paths::{atomic_write, now_utc, today};

pub const BOARD_FILE: &str = "board.json";
pub const STATUSES: [&str; 9] = ["idea", "design", "planned", "building", "built", "committed", "live", "done", "blocked"];
pub const DEFAULT_TTL_MIN: i64 = 120;

pub struct Board {
    path: PathBuf,
    data: Value,
}

#[derive(Default, Clone, Copy)]
pub struct Fields<'a> {
    pub title: Option<&'a str>,
    pub note: Option<&'a str>,
    pub decision: Option<&'a str>,
    pub rec: Option<&'a str>,
}

fn normalize_path(p: &str) -> String {
    p.replace('\\', "/").trim_start_matches("./").trim_end_matches('/').to_string()
}

fn parse_ts(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(s).map(|t| t.with_timezone(&chrono::Utc)).ok()
}

impl Board {
    pub fn open(root: &Path) -> Result<Self> {
        let path = root.join(BOARD_FILE);
        let data = if path.exists() { serde_json::from_slice(&fs::read(&path)?)? } else { json!({ "sessions": {}, "claims": {}, "captures": [] }) };
        if !data.is_object() {
            bail!("{} is not a JSON object", path.display());
        }
        let mut me = Board { path, data };
        me.prune_claims();
        Ok(me)
    }

    pub fn save(&mut self) -> Result<()> {
        self.data["updated_at"] = json!(now_utc());
        atomic_write(&self.path, &serde_json::to_vec_pretty(&self.data)?)
    }

    fn sessions(&mut self) -> &mut Map<String, Value> {
        if !self.data["sessions"].is_object() {
            self.data["sessions"] = json!({});
        }
        self.data["sessions"].as_object_mut().unwrap()
    }

    fn threads(&mut self, session: &str) -> &mut Vec<Value> {
        let s = self.sessions().entry(session.to_string()).or_insert(json!({ "name": session.to_uppercase(), "threads": [] }));
        if !s["threads"].is_array() {
            s["threads"] = json!([]);
        }
        s["threads"].as_array_mut().unwrap()
    }

    pub fn upsert(&mut self, session: &str, id: &str, status: Option<&str>, f: &Fields) -> Result<Value> {
        let (title, note, decision, rec) = (f.title, f.note, f.decision, f.rec);
        if let Some(s) = status {
            if !STATUSES.contains(&s) {
                bail!("status must be one of {}", STATUSES.join(", "));
            }
        }
        let threads = self.threads(session);
        let found = threads.iter_mut().find(|t| t["id"] == json!(id));
        let t = match found {
            Some(t) => t,
            None => {
                threads.push(json!({ "id": id, "title": title.unwrap_or(id), "status": status.unwrap_or("planned"), "note": note.unwrap_or(""), "decision": decision.unwrap_or(""), "recommendation": rec.unwrap_or(""), "updated_at": today() }));
                return Ok(threads.last().cloned().unwrap());
            }
        };
        let mut changed = false;
        if let Some(s) = status {
            if t["status"] != json!(s) {
                t["status"] = json!(s);
                changed = true;
            }
        }
        for (k, v) in [("title", title), ("note", note), ("decision", decision), ("recommendation", rec)] {
            if let Some(v) = v {
                if t[k] != json!(v) {
                    t[k] = json!(v);
                    changed = true;
                }
            }
        }
        if changed {
            t["updated_at"] = json!(today());
        }
        Ok(t.clone())
    }

    pub fn remove(&mut self, session: &str, id: &str) -> bool {
        let threads = self.threads(session);
        let before = threads.len();
        threads.retain(|t| t["id"] != json!(id));
        threads.len() != before
    }

    pub fn name_session(&mut self, session: &str, name: &str) {
        let s = self.sessions().entry(session.to_string()).or_insert(json!({ "name": session.to_uppercase(), "threads": [] }));
        s["name"] = json!(name);
    }

    fn prune_claims(&mut self) {
        if !self.data["claims"].is_object() {
            self.data["claims"] = json!({});
        }
        let now = chrono::Utc::now();
        let claims = self.data["claims"].as_object_mut().unwrap();
        let expired: Vec<String> = claims.iter().filter(|(_, c)| c["expires_at"].as_str().and_then(parse_ts).map(|t| now > t).unwrap_or(true)).map(|(k, _)| k.clone()).collect();
        for k in expired {
            claims.remove(&k);
        }
    }

    pub fn claim(&mut self, session: &str, paths: &[String], note: &str, ttl_min: i64) -> Vec<(String, String, Vec<String>)> {
        let mut norm: Vec<String> = paths.iter().map(|p| normalize_path(p)).collect();
        norm.sort();
        norm.dedup();
        let mut conflicts = Vec::new();
        for (other, c) in self.data["claims"].as_object().unwrap() {
            if other == session {
                continue;
            }
            let theirs: Vec<String> = c["paths"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
            let overlap: Vec<String> = norm.iter().filter(|p| theirs.contains(p)).cloned().collect();
            if !overlap.is_empty() {
                conflicts.push((other.clone(), c["note"].as_str().unwrap_or("").to_string(), overlap));
            }
        }
        let now = chrono::Utc::now();
        let expires = now + chrono::Duration::minutes(ttl_min);
        self.data["claims"][session] = json!({ "paths": norm, "note": note, "claimed_at": now.format("%Y-%m-%dT%H:%M:%SZ").to_string(), "expires_at": expires.format("%Y-%m-%dT%H:%M:%SZ").to_string() });
        conflicts
    }

    pub fn release(&mut self, session: &str, paths: &[String]) {
        let claims = self.data["claims"].as_object_mut().unwrap();
        if paths.is_empty() {
            claims.remove(session);
            return;
        }
        let norm: Vec<String> = paths.iter().map(|p| normalize_path(p)).collect();
        if let Some(c) = claims.get_mut(session) {
            let kept: Vec<Value> = c["paths"].as_array().map(|a| a.iter().filter(|v| !norm.contains(&v.as_str().unwrap_or("").to_string())).cloned().collect()).unwrap_or_default();
            if kept.is_empty() {
                claims.remove(session);
            } else {
                c["paths"] = json!(kept);
            }
        }
    }

    pub fn claims(&self) -> Vec<(String, Value)> {
        self.data["claims"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default()
    }

    pub fn session_claims(&self, session: &str) -> Vec<String> {
        self.data["claims"][session]["paths"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect()).unwrap_or_default()
    }

    pub fn session_threads(&self, session: &str) -> Vec<Value> {
        self.data["sessions"][session]["threads"].as_array().cloned().unwrap_or_default()
    }

    pub fn inbox(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(sessions) = self.data["sessions"].as_object() {
            for (sk, s) in sessions {
                for t in s["threads"].as_array().unwrap_or(&vec![]) {
                    let unread: Vec<&Value> = t["responses"].as_array().map(|a| a.iter().filter(|r| r["seen"] != json!(true)).collect()).unwrap_or_default();
                    let chat = t["chat_requested"] == json!(true);
                    if !unread.is_empty() || chat {
                        out.push(format!("[{sk}] {} — {} ({}){}", t["id"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""), t["status"].as_str().unwrap_or(""), if chat { "   *** CHAT REQUESTED ***" } else { "" }));
                        for r in unread {
                            out.push(format!("    > {}   ({})", r["text"].as_str().unwrap_or(""), r["ts"].as_str().unwrap_or("")));
                        }
                    }
                }
            }
        }
        for (i, c) in self.data["captures"].as_array().unwrap_or(&vec![]).iter().enumerate() {
            if c["handled"] != json!(true) {
                out.push(format!("[idea #{i}] {}   ({})", c["text"].as_str().unwrap_or(""), c["ts"].as_str().unwrap_or("")));
            }
        }
        out
    }

    pub fn reply(&mut self, session: &str, id: &str, text: &str) -> bool {
        let ts = now_utc();
        for t in self.threads(session).iter_mut() {
            if t["id"] == json!(id) {
                let status = t["status"].clone();
                t["claude_response"] = json!({ "text": text, "ts": ts, "status_at": status });
                return true;
            }
        }
        false
    }

    pub fn seen(&mut self, session: &str, id: &str) -> bool {
        for t in self.threads(session).iter_mut() {
            if t["id"] == json!(id) {
                if let Some(rs) = t["responses"].as_array_mut() {
                    for r in rs {
                        r["seen"] = json!(true);
                    }
                }
                t.as_object_mut().map(|o| o.remove("chat_requested"));
                return true;
            }
        }
        false
    }

    pub fn show(&self) -> String {
        serde_json::to_string_pretty(&self.data).unwrap_or_default()
    }

    pub fn render_html(&self) -> String {
        let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let mut rows = String::new();
        if let Some(sessions) = self.data["sessions"].as_object() {
            for (sk, s) in sessions {
                for t in s["threads"].as_array().unwrap_or(&vec![]) {
                    let g = |k: &str| esc(t[k].as_str().unwrap_or(""));
                    rows.push_str(&format!("<tr><td>{}</td><td>{}</td><td class=\"s-{}\">{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n", esc(sk), g("id"), g("status"), g("status"), g("title"), g("note"), g("decision"), g("updated_at")));
                }
            }
        }
        let mut claims = String::new();
        for (sess, c) in self.claims() {
            let paths: Vec<String> = c["paths"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(&esc)).collect()).unwrap_or_default();
            claims.push_str(&format!("<li><b>{}</b> until {}: {}</li>\n", esc(&sess), esc(c["expires_at"].as_str().unwrap_or("")), paths.join(", ")));
        }
        format!("<!doctype html><html><head><meta charset=\"utf-8\"><title>Board</title><style>body{{font-family:system-ui,sans-serif;margin:24px;background:#fff;color:#111}}table{{border-collapse:collapse;width:100%}}td,th{{border-bottom:1px solid #ddd;padding:6px 8px;text-align:left;vertical-align:top;font-size:14px}}.s-blocked{{color:#b00}}.s-done,.s-live{{color:#070}}.s-building{{color:#850}}@media(prefers-color-scheme:dark){{body{{background:#111;color:#eee}}td,th{{border-color:#333}}}}</style></head><body><h1>Board</h1><p>updated {}</p><table><thead><tr><th>session</th><th>id</th><th>status</th><th>title</th><th>note</th><th>decision</th><th>updated</th></tr></thead><tbody>{}</tbody></table><h2>Claims</h2><ul>{}</ul></body></html>", esc(self.data["updated_at"].as_str().unwrap_or("")), rows, claims)
    }
}
