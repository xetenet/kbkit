use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const FILE_PROJECT: &str = "STATE_BY_PROJECT.md";
pub const FILE_TOPIC: &str = "STATE_BY_TOPIC.md";
pub const FILE_INDEX: &str = "STATE_INDEX.md";
pub const FILE_LINEAGE: &str = "STATE_LINEAGE.md";
pub const FILE_OTHER: &str = "OTHER_PROJECTS.md";
pub const FILE_MANIFEST: &str = "MANIFEST.json";
pub const FILE_ATTENTION: &str = "ATTENTION.md";
pub const FILE_ARCHIVAL: &str = "ARCHIVAL_PROTOCOL.md";

pub const STATE_FILES: [&str; 4] = [FILE_PROJECT, FILE_TOPIC, FILE_INDEX, FILE_LINEAGE];

pub const RULE_FILES: [&str; 8] = [
    FILE_ARCHIVAL,
    "VERIFIER_PROTOCOL.md",
    "SUNSET_PROTOCOL.md",
    "WORKING_AGREEMENT.md",
    "roles/registrar.md",
    ".gitignore",
    ".githooks/pre-commit",
    ".githooks/pre-push",
];

pub const HOOK_FILES: [&str; 2] = [".githooks/pre-commit", ".githooks/pre-push"];

pub fn tracked_files() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = STATE_FILES.to_vec();
    v.push(FILE_OTHER);
    v.push(FILE_MANIFEST);
    v.push(FILE_ATTENTION);
    v.push("kbkit.toml");
    v.extend(RULE_FILES.iter().copied());
    v
}

pub struct Root {
    pub dir: PathBuf,
}

impl Root {
    pub fn resolve(explicit: Option<PathBuf>) -> Result<Self> {
        let dir = match explicit {
            Some(p) => p,
            None => std::env::current_dir()?,
        };
        Ok(Root { dir })
    }

    pub fn require(&self) -> Result<()> {
        if !self.dir.join(FILE_ARCHIVAL).exists() {
            bail!("{} is not a kb record (no {FILE_ARCHIVAL}); run `kb init --owner .. --project ..`", self.dir.display());
        }
        Ok(())
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }
}

pub fn to_slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

pub fn display_path(p: &Path) -> String {
    let s = to_slash(p);
    s.strip_prefix("//?/").map(|x| x.to_string()).unwrap_or(s)
}

pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

pub fn now_utc() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn printable(s: &str) -> String {
    s.chars().map(|c| if c.is_control() && c != '\n' && c != '\t' { '\u{FFFD}' } else { c }).collect()
}

pub fn printable_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { '\u{FFFD}' } else { c }).collect()
}

pub fn lf(s: &str) -> String {
    s.replace("\r\n", "\n")
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write_like(path, bytes, None)
}

pub fn atomic_write_like(path: &Path, bytes: &[u8], perms: Option<std::fs::Permissions>) -> Result<()> {
    let parent = path.parent().context("atomic_write: path has no parent")?;
    std::fs::create_dir_all(parent)?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut nonce = [0u8; 8];
    getrandom::getrandom(&mut nonce).map_err(|e| anyhow::anyhow!("no random bytes for a temp name: {e}"))?;
    let suffix: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
    let tmp = parent.join(format!(".{name}.{suffix}.tmp"));
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            if perms.is_some() {
                opts.mode(0o600);
            }
        }
        let mut f = opts.open(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        if let Some(p) = perms {
            f.set_permissions(p).with_context(|| format!("set permissions on {}", tmp.display()))?;
        }
    }
    std::fs::rename(&tmp, path).with_context(|| format!("replace {}", path.display()))?;
    Ok(())
}

pub fn private_perms() -> Option<std::fs::Permissions> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

pub fn fmt_utc(t: &chrono::DateTime<chrono::Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub fn parse_utc(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(s).map(|t| t.with_timezone(&chrono::Utc)).ok()
}
