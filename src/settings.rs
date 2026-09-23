use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

use crate::kbtypes::digest_text;
use crate::paths::{atomic_write, display_path, now_utc};

pub const SETTINGS_FILE: &str = "kbkit.toml";

pub struct Guard {
    pub key: &'static str,
    pub label: &'static str,
    pub explain: &'static str,
    pub frees: &'static str,
}

pub const GUARDS: [Guard; 8] = [
    Guard {
        key: "secrets_withhold",
        label: "Withhold key-shaped lines from the index",
        explain: "Private keys, API tokens, key arrays, and PGP or PEM key blocks found in a document are left out of the index and counted, so search never hands one to a model.",
        frees: "nothing measurable",
    },
    Guard {
        key: "privilege_skip",
        label: "Skip files a [privilege] rule marks",
        explain: "A file matched by a [privilege] rule in .kbignore, or by a match you marked privileged, is not indexed and is named only by a hash of its path. The --include-privileged flag overrides this for one run.",
        frees: "nothing measurable",
    },
    Guard {
        key: "privilege_patterns",
        label: "List unmarked files that look privileged",
        explain: "Legal-privilege markings, sealed filings, health-record terms, personnel matters, national ID numbers, and payment card numbers put a file on the review list, where you clear or mark every identical case at once.",
        frees: "nothing measurable",
    },
    Guard {
        key: "quarantine_suspects",
        label: "Hold review-listed files out of the index until you rule",
        explain: "A file on the review list is not indexed until you clear it. Off, it is indexed and still listed.",
        frees: "nothing measurable",
    },
    Guard {
        key: "privilege_audit",
        label: "Ask a second, separate model about every document",
        explain: "A small classifier model, different from the embedder, reads each document and may add it to the review list. It can never clear anything a person marked. It runs only when a model or a server is configured below.",
        frees: "the audit model's memory: when off, the model is never launched",
    },
    Guard {
        key: "endpoint_locality",
        label: "Refuse endpoints that are not on this machine",
        explain: "Query text, and at ingest document text, goes to the embedding and rerank endpoints. With this on, an endpoint whose host is not localhost or a loopback address is refused. The --allow-remote-endpoints flag overrides this for one run.",
        frees: "nothing measurable",
    },
    Guard {
        key: "http_loopback",
        label: "Serve the HTTP API on this machine only",
        explain: "kb serve --http refuses any address but a loopback one, because the API has no authentication. The --http-allow-remote flag overrides this for one run.",
        frees: "nothing measurable",
    },
    Guard {
        key: "stop_hook_block",
        label: "Block the first stop when the state files are stale",
        explain: "The harness stop hook blocks once when the record has not been filed for four hours, then warns. Off, it only warns.",
        frees: "nothing measurable",
    },
];

pub const ALWAYS_ON: [&str; 3] = [
    "the secrets scan on record commits",
    "the registrar never writes section 0 or ATTENTION.md",
    "vectors are used only when signed on this machine",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Meta {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub saved_on: String,
    #[serde(default)]
    pub saved_by: String,
    #[serde(default)]
    pub saved_via: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Endpoints {
    #[serde(default)]
    pub embed_url: String,
    #[serde(default)]
    pub embed_model: String,
    #[serde(default)]
    pub rerank_url: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Launch {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub server_path: String,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub port: u16,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Ruling {
    pub id: String,
    pub rule: String,
    pub match_sha256: String,
    pub on: String,
    pub by: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Rulings {
    #[serde(default)]
    pub cleared: Vec<Ruling>,
    #[serde(default)]
    pub marked: Vec<Ruling>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub kbkit: Meta,
    #[serde(default)]
    pub guards: BTreeMap<String, bool>,
    #[serde(default)]
    pub endpoints: Endpoints,
    #[serde(default)]
    pub audit: Launch,
    #[serde(default)]
    pub embed_launch: Launch,
    #[serde(default)]
    pub privilege: Rulings,
}

pub fn who() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "unknown".into())
}

pub fn is_interactive() -> bool {
    std::io::IsTerminal::is_terminal(&std::io::stdin()) && std::io::IsTerminal::is_terminal(&std::io::stdout())
}

impl Settings {
    pub fn defaults() -> Settings {
        let mut s = Settings::default();
        for g in GUARDS {
            s.guards.insert(g.key.to_string(), true);
        }
        s.audit.port = 8093;
        s.embed_launch.port = 8094;
        s
    }

    pub fn path(root: &Path) -> std::path::PathBuf {
        root.join(SETTINGS_FILE)
    }

    pub fn exists(root: &Path) -> bool {
        Self::path(root).is_file()
    }

    pub fn load(root: &Path) -> Result<Option<Settings>> {
        let p = Self::path(root);
        if !p.is_file() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
        let mut s: Settings = toml::from_str(&text).with_context(|| format!("{} is not valid settings", p.display()))?;
        for k in s.guards.keys() {
            if !GUARDS.iter().any(|g| g.key == k) {
                bail!("{}: unknown guard {k:?}; the guards are {}", p.display(), GUARDS.iter().map(|g| g.key).collect::<Vec<_>>().join(", "));
            }
        }
        for g in GUARDS {
            s.guards.entry(g.key.to_string()).or_insert(true);
        }
        Ok(Some(s))
    }

    pub fn load_or_defaults(root: &Path) -> Result<Settings> {
        Ok(Self::load(root)?.unwrap_or_else(Settings::defaults))
    }

    pub fn guard(&self, key: &str) -> bool {
        self.guards.get(key).copied().unwrap_or(true)
    }

    pub fn save(&mut self, root: &Path, via: &str) -> Result<()> {
        self.kbkit.version = 1;
        self.kbkit.saved_on = now_utc();
        self.kbkit.saved_by = who();
        self.kbkit.saved_via = via.to_string();
        let body = format!("# kbkit settings. Every guard is on unless set to false here. Change with `kb settings` or `kb setup`.\n{}", toml::to_string_pretty(self)?);
        atomic_write(&Self::path(root), body.as_bytes())
    }

    pub fn guard_hash(&self) -> String {
        let canonical: Vec<String> = GUARDS.iter().map(|g| format!("{}={}", g.key, self.guard(g.key))).collect();
        digest_text(&canonical.join("\n"))
    }

    pub fn guard_line(&self) -> String {
        let off: Vec<&str> = GUARDS.iter().filter(|g| !self.guard(g.key)).map(|g| g.key).collect();
        if off.is_empty() {
            format!("guards: all {} on (hash {})", GUARDS.len(), &self.guard_hash()[..12])
        } else {
            format!("guards: OFF {}; the other {} on (hash {})", off.join(", "), GUARDS.len() - off.len(), &self.guard_hash()[..12])
        }
    }

    pub fn embed_url(&self) -> Option<String> {
        Some(self.endpoints.embed_url.trim().to_string()).filter(|s| !s.is_empty())
    }

    pub fn rerank_url(&self) -> Option<String> {
        Some(self.endpoints.rerank_url.trim().to_string()).filter(|s| !s.is_empty())
    }
}

pub fn first_run_offer(root: &Path) -> String {
    format!(
        "first run: settings have not been chosen for {}; run `kb settings --for-user` to open them for the person you work for, then retry",
        display_path(root)
    )
}
