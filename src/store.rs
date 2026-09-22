use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::bm25::TOKENISER_VERSION;
use crate::chunk::{CHUNK_MAX, CHUNK_MIN, CHUNK_TARGET};
use crate::paths::{atomic_write_like, private_perms};
use crate::vindex::config_hash;

pub const STORE_DIR: &str = ".kb";
pub const CHUNKS_FILE: &str = "chunks.json";
pub const DOCS_FILE: &str = "docs.json";
pub const CONFIG_FILE: &str = "config.json";
pub const REPORT_FILE: &str = "ingest-report.json";
pub const BM25_FILE: &str = "bm25.json";
pub const VINDEX_DIR: &str = "vindex";
pub const VINDEX_HEADER: &str = "vindex.json";
pub const FLOOR_FILE: &str = "floor.json";
pub const IGNORE_MANIFEST_FILE: &str = "ignore-manifest.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChunkRec {
    pub doc: String,
    pub text: String,
    pub block: usize,
    pub page: usize,
    pub section: Option<String>,
    pub kind: String,
    pub tier: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DocRec {
    pub id: String,
    pub hash: String,
    pub display_name: String,
    pub chunk_ids: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub withheld_lines: usize,
    pub ingested: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Config {
    pub code_version: String,
    pub tokeniser: String,
    pub chunk_target: usize,
    pub chunk_max: usize,
    pub chunk_min: usize,
    pub embed_url: Option<String>,
    pub embed_model: Option<String>,
    #[serde(default)]
    pub query_instruct: String,
    #[serde(default)]
    pub rerank_url: Option<String>,
}

impl Config {
    pub fn new(embed_url: Option<&str>, embed_model: Option<&str>, query_instruct: &str, rerank_url: Option<&str>) -> Self {
        Config {
            code_version: env!("CARGO_PKG_VERSION").to_string(),
            tokeniser: TOKENISER_VERSION.to_string(),
            chunk_target: CHUNK_TARGET,
            chunk_max: CHUNK_MAX,
            chunk_min: CHUNK_MIN,
            embed_url: embed_url.map(|s| s.to_string()),
            embed_model: embed_model.map(|s| s.to_string()),
            query_instruct: query_instruct.to_string(),
            rerank_url: rerank_url.map(|s| s.to_string()),
        }
    }

    pub fn embed_config_hash(&self) -> String {
        config_hash(&serde_json::json!({
            "code_version": self.code_version,
            "embed_model": self.embed_model,
            "query_instruct": self.query_instruct,
            "chunk": [self.chunk_target, self.chunk_max, self.chunk_min],
        }))
    }
}

pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn at(root: &Path) -> Self {
        Store { dir: root.join(STORE_DIR) }
    }

    pub fn exists(&self) -> bool {
        self.dir.join(CHUNKS_FILE).exists()
    }

    pub fn ensure(&self) -> Result<()> {
        if fs::symlink_metadata(&self.dir).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            anyhow::bail!("{} is a symbolic link; the store must be a real directory under the root", self.dir.display());
        }
        fs::create_dir_all(&self.dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    fn read_json<T: for<'de> Deserialize<'de> + Default>(&self, name: &str) -> Result<T> {
        let p = self.dir.join(name);
        if !p.exists() {
            return Ok(T::default());
        }
        serde_json::from_slice(&fs::read(&p).with_context(|| format!("read {}", p.display()))?).with_context(|| format!("parse {}", p.display()))
    }

    pub fn write_json<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        atomic_write_like(&self.dir.join(name), &serde_json::to_vec(value)?, private_perms())
    }

    pub fn load_chunks(&self) -> Result<BTreeMap<String, ChunkRec>> {
        self.read_json(CHUNKS_FILE)
    }

    pub fn save_chunks(&self, chunks: &BTreeMap<String, ChunkRec>) -> Result<()> {
        self.write_json(CHUNKS_FILE, chunks)
    }

    pub fn load_docs(&self) -> Result<BTreeMap<String, DocRec>> {
        self.read_json(DOCS_FILE)
    }

    pub fn docs_bytes(&self) -> Vec<u8> {
        fs::read(self.dir.join(DOCS_FILE)).unwrap_or_default()
    }

    pub fn save_docs(&self, docs: &BTreeMap<String, DocRec>) -> Result<()> {
        self.write_json(DOCS_FILE, docs)
    }

    pub fn load_config(&self) -> Result<Config> {
        self.read_json(CONFIG_FILE)
    }

    pub fn save_config(&self, c: &Config) -> Result<()> {
        self.write_json(CONFIG_FILE, c)
    }

    pub fn load_report(&self) -> Option<serde_json::Value> {
        fs::read(self.dir.join(REPORT_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok())
    }

    pub fn save_report<T: Serialize>(&self, report: &T) -> Result<()> {
        self.write_json(REPORT_FILE, report)
    }

    pub fn bm25_path(&self) -> PathBuf {
        self.dir.join(BM25_FILE)
    }

    pub fn vindex_dir(&self) -> PathBuf {
        self.dir.join(VINDEX_DIR)
    }

    pub fn vindex_exists(&self) -> bool {
        self.vindex_dir().join(VINDEX_HEADER).exists()
    }

    pub fn floor_path(&self) -> PathBuf {
        self.dir.join(FLOOR_FILE)
    }
}
