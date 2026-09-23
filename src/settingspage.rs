use anyhow::{Context, Result};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use crate::httpsrv::{accept_loop, host_is_local, read_request, respond, respond_read_error};
use crate::settings::{Settings, GUARDS};

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

pub fn page(root: &Path, s: &Settings, token: &str) -> String {
    let mut rows = String::new();
    for g in GUARDS {
        let checked = if s.guard(g.key) { " checked" } else { "" };
        rows.push_str(&format!(
            "<label class=\"row\"><input type=\"checkbox\" name=\"g_{key}\" value=\"on\"{checked}><span>{label}</span><span class=\"i\" tabindex=\"0\" title=\"{tip}\">&#9432;</span></label>",
            key = g.key,
            label = esc(g.label),
            tip = esc(&format!("{} Turning it off frees {}.", g.explain, g.frees))
        ));
    }
    let field = |name: &str, label: &str, value: &str, tip: &str| {
        format!("<label class=\"field\"><span>{} <span class=\"i\" tabindex=\"0\" title=\"{}\">&#9432;</span></span><input name=\"{}\" value=\"{}\" autocomplete=\"off\" spellcheck=\"false\"></label>", esc(label), esc(tip), name, esc(value))
    };
    let fields = [
        field("embed_url", "Embedding endpoint", &s.endpoints.embed_url, "An OpenAI-compatible /v1/embeddings server. Empty means search is lexical and literal only."),
        field("rerank_url", "Rerank endpoint", &s.endpoints.rerank_url, "A llama.cpp /v1/rerank server. Optional."),
        field("audit_url", "Audit model server", &s.audit.url, "A chat server running a small model, used only to add documents to the privilege review list. Leave empty to have kb start one from the two paths below."),
        field("audit_server", "Path to llama-server", &s.audit.server_path, "kb starts this program for the length of an audit, then stops it and confirms it is gone."),
        field("audit_model", "Path to the audit model file", &s.audit.model_path, "A GGUF file. Its name and SHA-256 are recorded with every verdict."),
        field("embed_server", "Path to llama-server for embedding", &s.embed_launch.server_path, "Optional. With no embedding endpoint above, kb starts this program with --embedding for the length of an ingest, then stops it and confirms it is gone."),
        field("embed_model_file", "Path to the embedding model file", &s.embed_launch.model_path, "A GGUF embedding model for the program above."),
    ]
    .join("");
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>kbkit settings</title><style>\
:root{{--bg:#fafaf8;--fg:#1a1a1a;--mute:#666;--line:#e3e3df;--accent:#2f5d50}}\
@media(prefers-color-scheme:dark){{:root{{--bg:#141414;--fg:#ececec;--mute:#9a9a9a;--line:#2c2c2c;--accent:#7fb3a2}}}}\
body{{background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,sans-serif;margin:0;padding:40px 16px}}main{{max-width:620px;margin:0 auto}}\
h1{{font-size:20px;font-weight:600;margin:0 0 4px}}p{{color:var(--mute);margin:0 0 28px}}h2{{font-size:13px;font-weight:600;color:var(--mute);text-transform:uppercase;letter-spacing:.06em;margin:28px 0 8px}}\
.row{{display:flex;gap:12px;align-items:center;padding:10px 0;border-bottom:1px solid var(--line)}}.row span:nth-child(2){{flex:1}}\
.field{{display:block;padding:10px 0;border-bottom:1px solid var(--line)}}.field input{{display:block;width:100%;box-sizing:border-box;margin-top:6px;padding:8px;background:transparent;color:var(--fg);border:1px solid var(--line);border-radius:6px;font:13px ui-monospace,monospace}}\
.i{{color:var(--mute);cursor:help}}button{{margin-top:28px;padding:10px 20px;border:0;border-radius:6px;background:var(--accent);color:var(--bg);font:inherit;cursor:pointer}}\
</style></head><body><main><h1>kbkit settings</h1><p>{root}</p><form method=\"post\" action=\"/save\"><input type=\"hidden\" name=\"t\" value=\"{token}\">\
<h2>Guards</h2>{rows}<h2>Models</h2>{fields}<button type=\"submit\" autofocus>Save</button></form></main></body></html>",
        root = esc(&crate::paths::display_path(root)),
        token = token,
        rows = rows,
        fields = fields
    )
}

pub fn apply_form(s: &mut Settings, body: &[u8]) -> Result<()> {
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(body).map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let get = |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.trim().to_string()).unwrap_or_default();
    for (_, v) in &pairs {
        if v.chars().any(|c| c.is_control()) {
            anyhow::bail!("a field carries control characters");
        }
    }
    for g in GUARDS {
        s.guards.insert(g.key.to_string(), pairs.iter().any(|(n, v)| n == &format!("g_{}", g.key) && v == "on"));
    }
    s.endpoints.embed_url = get("embed_url");
    s.endpoints.rerank_url = get("rerank_url");
    s.audit.url = get("audit_url");
    s.audit.server_path = get("audit_server");
    s.audit.model_path = get("audit_model");
    s.embed_launch.server_path = get("embed_server");
    s.embed_launch.model_path = get("embed_model_file");
    Ok(())
}

pub struct Served {
    pub url: String,
    stop: Arc<AtomicBool>,
    saved: mpsc::Receiver<bool>,
}

fn handle(stream: &mut TcpStream, bound: &SocketAddr, root: &Path, token: &str, via: &str, done: &mpsc::Sender<bool>) -> std::io::Result<()> {
    let req = match read_request(stream) {
        Ok(r) => r,
        Err(e) => return respond_read_error(stream, &e),
    };
    let html = "text/html; charset=utf-8";
    if !host_is_local(req.host.as_deref(), bound) {
        return respond(stream, "421 Misdirected Request", html, b"wrong host");
    }
    let origin_ok = req.origin_value.as_deref().map(|o| o == format!("http://{bound}") || o == format!("http://localhost:{}", bound.port())).unwrap_or(false);
    let path_token = req.path.split_once("?t=").map(|(_, t)| t.to_string()).unwrap_or_default();
    match req.method.as_str() {
        "GET" if req.path.starts_with("/?t=") || req.path.starts_with("/index.html?t=") => {
            if path_token != token {
                return respond(stream, "403 Forbidden", html, b"this link has expired; run kb settings again");
            }
            let (s, unapproved) = match crate::settings::load_trusted(root) {
                Ok(crate::settings::Trust::Approved(s)) => (s, false),
                Ok(crate::settings::Trust::Unapproved(_)) => (Settings::defaults(), true),
                Ok(crate::settings::Trust::Missing) => (Settings::defaults(), false),
                Err(e) => return respond(stream, "500 Internal Server Error", html, esc(&format!("kbkit.toml cannot be read: {e}. Fix or remove it, then run kb settings again.")).as_bytes()),
            };
            let mut body = page(root, &s, token);
            if unapproved {
                body = body.replacen("<h2>Guards</h2>", "<p><strong>The kbkit.toml here was not saved on this machine, or was edited by hand, so this page shows the defaults.</strong> Saving replaces it.</p><h2>Guards</h2>", 1);
            }
            respond(stream, "200 OK", html, body.as_bytes())
        }
        "POST" if req.path == "/save" => {
            let form_token = url::form_urlencoded::parse(&req.body).find(|(k, _)| k == "t").map(|(_, v)| v.to_string()).unwrap_or_default();
            if form_token != token || !origin_ok {
                return respond(stream, "403 Forbidden", html, b"refused: this page only accepts its own form");
            }
            let before = match crate::settings::load_trusted(root) {
                Ok(crate::settings::Trust::Approved(s)) => s,
                Ok(_) => Settings::defaults(),
                Err(e) => return respond(stream, "500 Internal Server Error", html, esc(&format!("kbkit.toml cannot be read: {e}")).as_bytes()),
            };
            let mut s = before.clone();
            if let Err(e) = apply_form(&mut s, &req.body) {
                return respond(stream, "400 Bad Request", html, esc(&e.to_string()).as_bytes());
            }
            let lowered = crate::settings::lowers(&before, &s);
            let saved = if lowered { s.save_unapproved(root, &format!("{via}; lowers protection, awaiting approval at a terminal")) } else { s.save(root, via) };
            match saved {
                Ok(()) => {
                    let msg = if lowered { "Saved, but these settings lower protection, so kb keeps using the last approved settings until a person approves them at a terminal with kb settings --approve." } else { "Saved and in effect." };
                    let _ = respond(stream, "200 OK", html, format!("<!doctype html><meta charset=\"utf-8\"><title>kbkit settings saved</title><body style=\"font:15px system-ui;padding:40px\"><p>{msg}</p><p>{}</p><p>You can close this tab.</p>", esc(&s.guard_line())).as_bytes());
                    let _ = done.send(lowered);
                    Ok(())
                }
                Err(e) => respond(stream, "500 Internal Server Error", html, esc(&e.to_string()).as_bytes()),
            }
        }
        _ => respond(stream, "404 Not Found", html, b"not here"),
    }
}

pub fn start(root: &Path, via: &str) -> Result<Served> {
    let listener = TcpListener::bind("127.0.0.1:0").context("bind the settings page")?;
    let bound = listener.local_addr()?;
    let mut raw = [0u8; 16];
    getrandom::getrandom(&mut raw).map_err(|e| anyhow::anyhow!("no random bytes for the page token: {e}"))?;
    let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let url = format!("http://{bound}/?t={token}");
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let (root, via, stop2) = (PathBuf::from(root), via.to_string(), stop.clone());
    std::thread::spawn(move || accept_loop(listener, stop2, move |s| { let _ = handle(s, &bound, &root, &token, &via, &tx); }));
    Ok(Served { url, stop, saved: rx })
}

impl Served {
    pub fn wait(&self, timeout: Duration) -> Option<bool> {
        let saved = self.saved.recv_timeout(timeout).ok();
        self.stop.store(true, Ordering::SeqCst);
        saved
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

pub fn has_desktop() -> bool {
    if cfg!(windows) || cfg!(target_os = "macos") {
        return true;
    }
    std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

pub fn open_browser(url: &str) -> bool {
    let r = if cfg!(windows) {
        std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(url).spawn()
    };
    r.is_ok()
}
