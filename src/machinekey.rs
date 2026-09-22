use anyhow::{bail, Context, Result};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::path::{Path, PathBuf};

use crate::paths::{atomic_write_like, private_perms};

pub const KEY_BYTES: usize = 32;

pub fn default_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("KB_MACHINE_KEY") {
        return Some(PathBuf::from(p));
    }
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("kbkit").join("machine.key"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|d| d.join("kbkit").join("machine.key"))
    }
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() != KEY_BYTES * 2 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

pub fn load_existing(path: &Path) -> Option<Vec<u8>> {
    std::fs::read_to_string(path).ok().and_then(|t| from_hex(&t))
}

pub fn load_or_create(path: &Path) -> Result<Vec<u8>> {
    if path.exists() {
        let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        return match from_hex(&text) {
            Some(k) => Ok(k),
            None => bail!("{} is not a {KEY_BYTES}-byte hex key; delete it to have a new one made, which re-embeds every store on this machine once", path.display()),
        };
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    let mut key = vec![0u8; KEY_BYTES];
    getrandom::getrandom(&mut key).map_err(|e| anyhow::anyhow!("the operating system gave no random bytes: {e}"))?;
    atomic_write_like(path, format!("{}\n", to_hex(&key)).as_bytes(), private_perms())?;
    Ok(key)
}

pub fn sign(key: &[u8], message: &str) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(message.as_bytes());
    to_hex(&mac.finalize().into_bytes())[..32].to_string()
}
