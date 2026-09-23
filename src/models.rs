use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::paths::{atomic_write_like, now_utc, private_perms};

pub const MODELS_FILE: &str = "models.json";
pub const HASHES_FILE: &str = "model-hashes.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    #[serde(default)]
    pub root: String,
    pub pid: u32,
    pub exe: String,
    pub port: u16,
    pub model: String,
    pub started: String,
}

fn machine_dir() -> Option<PathBuf> {
    crate::machinekey::default_path().and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

fn root_key(store_dir: &Path) -> String {
    crate::paths::display_path(&store_dir.canonicalize().unwrap_or_else(|_| store_dir.to_path_buf()))
}

fn all_records() -> Vec<Entry> {
    machine_dir().and_then(|d| std::fs::read(d.join(MODELS_FILE)).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn records(store_dir: &Path) -> Vec<Entry> {
    let k = root_key(store_dir);
    all_records().into_iter().filter(|e| e.root == k).collect()
}

fn write_records(store_dir: &Path, v: &[Entry]) -> Result<()> {
    let dir = machine_dir().context("no place for the model registry: set KB_MACHINE_KEY, or APPDATA on Windows, or HOME elsewhere")?;
    std::fs::create_dir_all(&dir)?;
    let k = root_key(store_dir);
    let mut all: Vec<Entry> = all_records().into_iter().filter(|e| e.root != k).collect();
    all.extend(v.iter().cloned().map(|mut e| {
        e.root = k.clone();
        e
    }));
    atomic_write_like(&dir.join(MODELS_FILE), &serde_json::to_vec_pretty(&all)?, private_perms())
}

pub fn alive(pid: u32, exe: &str) -> bool {
    let name = Path::new(exe).file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name.is_empty() {
        return false;
    }
    if cfg!(windows) {
        let out = match Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]).output() {
            Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
            Err(_) => return false,
        };
        out.lines().any(|l| {
            let mut cols = l.split("\",\"").map(|c| c.trim_matches('"').to_lowercase());
            let image = cols.next().unwrap_or_default();
            let p = cols.next().unwrap_or_default();
            image == name && p == pid.to_string()
        })
    } else {
        // Linux prints the name cut to 15 characters; macOS prints the full path.
        let out = match Command::new("ps").args(["-p", &pid.to_string(), "-o", "comm="]).output() {
            Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_lowercase(),
            Err(_) => return false,
        };
        let base = Path::new(&out).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        !base.is_empty() && (base == name || (cfg!(target_os = "linux") && base == name.chars().take(15).collect::<String>()))
    }
}

fn kill(pid: u32) {
    if cfg!(windows) {
        let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).output();
    } else {
        let _ = Command::new("kill").arg(pid.to_string()).output();
    }
}

pub fn resident(store_dir: &Path) -> Vec<Entry> {
    records(store_dir).into_iter().filter(|e| alive(e.pid, &e.exe)).collect()
}

pub fn stop_all(store_dir: &Path) -> Result<Vec<(Entry, bool)>> {
    let mut out = Vec::new();
    for e in records(store_dir) {
        if alive(e.pid, &e.exe) {
            kill(e.pid);
            let deadline = Instant::now() + Duration::from_secs(10);
            while alive(e.pid, &e.exe) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(200));
            }
            let gone = !alive(e.pid, &e.exe);
            out.push((e, gone));
        }
    }
    let left: Vec<Entry> = out.iter().filter(|(_, gone)| !gone).map(|(e, _)| e.clone()).collect();
    write_records(store_dir, &left)?;
    Ok(out)
}

pub fn model_id(model: &Path) -> Result<String> {
    let meta = std::fs::metadata(model).with_context(|| format!("model file {}", model.display()))?;
    let stamp = format!("{}|{}|{:?}", model.display(), meta.len(), meta.modified().ok());
    let store_dir = machine_dir().context("no place for the model hash cache")?;
    let hp = store_dir.join(HASHES_FILE);
    let mut cache: std::collections::BTreeMap<String, String> = std::fs::read(&hp).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let digest = match cache.get(&stamp) {
        Some(d) => d.clone(),
        None => {
            let d = crate::manifest::sha256_path(model)?;
            cache.insert(stamp, d.clone());
            std::fs::create_dir_all(&store_dir)?;
            atomic_write_like(&hp, &serde_json::to_vec_pretty(&cache)?, private_perms())?;
            d
        }
    };
    let name = model.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    Ok(format!("{name} sha256 {}", &digest[..16]))
}

pub struct Launched {
    child: Option<Child>,
    pub pid: u32,
    pub url: String,
    pub model_id: String,
    exe: String,
    store_dir: PathBuf,
}

fn healthy(url: &str) -> bool {
    crate::netclient::agent(2).get(&format!("{url}/health")).call().map(|r| r.status() == 200).unwrap_or(false)
}

pub fn launch(store_dir: &Path, server: &Path, model: &Path, port: u16, extra: &[&str], wait: Duration) -> Result<Launched> {
    launch_with(store_dir, server, &[], model, port, extra, wait)
}

pub fn launch_with(store_dir: &Path, server: &Path, prefix: &[&str], model: &Path, port: u16, extra: &[&str], wait: Duration) -> Result<Launched> {
    if !server.is_absolute() || !model.is_absolute() {
        bail!("model server and model file must be absolute paths; got {} and {}", server.display(), model.display());
    }
    if !server.is_file() {
        bail!("model server {} does not exist", server.display());
    }
    let url = format!("http://127.0.0.1:{port}");
    if healthy(&url) {
        bail!("something already answers on {url}; point the settings at it as a url, or choose another port");
    }
    let model_id = model_id(model)?;
    let port_s = port.to_string();
    let model_s = model.to_string_lossy().to_string();
    let mut args: Vec<&str> = prefix.to_vec();
    args.extend_from_slice(&["-m", &model_s, "--host", "127.0.0.1", "--port", &port_s]);
    args.extend_from_slice(extra);
    let child = Command::new(server).args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().with_context(|| format!("start {}", server.display()))?;
    let pid = child.id();
    let exe = server.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut rec = records(store_dir);
    rec.push(Entry { root: root_key(store_dir), pid, exe: exe.clone(), port, model: model_id.clone(), started: now_utc() });
    write_records(store_dir, &rec)?;
    let mut me = Launched { child: Some(child), pid, url, model_id, exe, store_dir: store_dir.to_path_buf() };
    let deadline = Instant::now() + wait;
    loop {
        if healthy(&me.url) {
            return Ok(me);
        }
        if let Some(c) = me.child.as_mut() {
            if let Ok(Some(status)) = c.try_wait() {
                let _ = me.stop();
                bail!("the model server exited before it answered ({status})");
            }
        }
        if Instant::now() > deadline {
            let _ = me.stop();
            bail!("the model server did not answer on http://127.0.0.1:{port} within {}s", wait.as_secs());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

impl Launched {
    pub fn stop(&mut self) -> Result<bool> {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while (alive(self.pid, &self.exe) || healthy(&self.url)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(200));
        }
        let gone = !alive(self.pid, &self.exe) && !healthy(&self.url);
        let rec: Vec<Entry> = records(&self.store_dir).into_iter().filter(|e| e.pid != self.pid).collect();
        write_records(&self.store_dir, &rec)?;
        Ok(gone)
    }
}

impl Drop for Launched {
    fn drop(&mut self) {
        if self.child.is_some() {
            let _ = self.stop();
        }
    }
}
