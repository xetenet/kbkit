use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::bm25::TOKENISER_VERSION;
use crate::chunk::{CHUNK_MAX, CHUNK_MIN, CHUNK_TARGET};
use crate::vindex::config_hash;

pub const STORE_DIR: &str = ".kb";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChunkRec {
    pub id: String,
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
    pub path: String,
    pub hash: String,
    pub display_name: String,
    pub chunk_ids: Vec<String>,
    pub blocks: usize,
    pub chars: usize,
    pub warnings: Vec<String>,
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
    pub embed_dim: Option<usize>,
}

impl Config {
    pub fn new(embed_url: Option<&str>, embed_model: Option<&str>, query_instruct: &str) -> Self {
        Config {
            code_version: env!("CARGO_PKG_VERSION").to_string(),
            tokeniser: TOKENISER_VERSION.to_string(),
            chunk_target: CHUNK_TARGET,
            chunk_max: CHUNK_MAX,
            chunk_min: CHUNK_MIN,
            embed_url: embed_url.map(|s| s.to_string()),
            embed_model: embed_model.map(|s| s.to_string()),
            query_instruct: query_instruct.to_string(),
            embed_dim: None,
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
        self.dir.join("chunks.json").exists()
    }

    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        Ok(())
    }

    fn read_json<T: for<'de> Deserialize<'de> + Default>(&self, name: &str) -> Result<T> {
        let p = self.dir.join(name);
        if !p.exists() {
            return Ok(T::default());
        }
        serde_json::from_slice(&fs::read(&p).with_context(|| format!("read {}", p.display()))?).with_context(|| format!("parse {}", p.display()))
    }

    fn write_json<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        let p = self.dir.join(name);
        let tmp = self.dir.join(format!("{name}.tmp"));
        fs::write(&tmp, serde_json::to_vec(value)?)?;
        fs::rename(&tmp, &p).with_context(|| format!("replace {}", p.display()))?;
        Ok(())
    }

    pub fn load_chunks(&self) -> Result<BTreeMap<String, ChunkRec>> {
        self.read_json("chunks.json")
    }

    pub fn save_chunks(&self, chunks: &BTreeMap<String, ChunkRec>) -> Result<()> {
        self.write_json("chunks.json", chunks)
    }

    pub fn load_docs(&self) -> Result<BTreeMap<String, DocRec>> {
        self.read_json("docs.json")
    }

    pub fn save_docs(&self, docs: &BTreeMap<String, DocRec>) -> Result<()> {
        self.write_json("docs.json", docs)
    }

    pub fn load_config(&self) -> Result<Config> {
        self.read_json("config.json")
    }

    pub fn save_config(&self, c: &Config) -> Result<()> {
        self.write_json("config.json", c)
    }

    pub fn save_report<T: Serialize>(&self, report: &T) -> Result<()> {
        self.write_json("ingest-report.json", report)
    }

    pub fn bm25_path(&self) -> PathBuf {
        self.dir.join("bm25.json")
    }

    pub fn vindex_dir(&self) -> PathBuf {
        self.dir.join("vindex")
    }

    pub fn floor_path(&self) -> PathBuf {
        self.dir.join("floor.json")
    }
}
