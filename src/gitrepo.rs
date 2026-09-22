use anyhow::{bail, Result};
use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Output};

use crate::paths::today;

pub fn git(dir: &Path, args: &[&str]) -> Result<Output> {
    Command::new("git").arg("-C").arg(dir).args(args).output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            anyhow::anyhow!("git not found on PATH")
        } else {
            anyhow::anyhow!("cannot run git: {e}")
        }
    })
}

pub fn git_ok(dir: &Path, args: &[&str]) -> Result<String> {
    let out = git(dir, args)?;
    if !out.status.success() {
        bail!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn available() -> bool {
    Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

pub fn is_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
}

pub fn init(dir: &Path) -> Result<()> {
    if !is_repo(dir) {
        git_ok(dir, &["init", "-q"])?;
    }
    git_ok(dir, &["config", "core.hooksPath", ".githooks"])?;
    git_ok(dir, &["config", "core.autocrlf", "false"])?;
    Ok(())
}

pub fn set_local_identity(dir: &Path, name: &str, email: &str) -> Result<()> {
    git_ok(dir, &["config", "user.name", name])?;
    git_ok(dir, &["config", "user.email", email])?;
    Ok(())
}

pub fn remotes(dir: &Path) -> Result<Vec<String>> {
    Ok(git_ok(dir, &["remote"])?.lines().filter(|l| !l.is_empty()).map(|l| l.to_string()).collect())
}

pub fn staged_files(dir: &Path) -> Result<Vec<String>> {
    Ok(git_ok(dir, &["diff", "--cached", "--name-only", "--diff-filter=ACM"])?.lines().filter(|l| !l.is_empty()).map(|l| l.to_string()).collect())
}

pub fn staged_content(dir: &Path, rel: &str) -> Result<String> {
    let out = git(dir, &["show", &format!(":{rel}")])?;
    if !out.status.success() {
        bail!("git show :{rel} failed");
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn add(dir: &Path, files: &[&str]) -> Result<()> {
    let mut args = vec!["add", "--"];
    args.extend(files);
    git_ok(dir, &args)?;
    Ok(())
}

pub fn commit(dir: &Path, msg: &str) -> Result<Output> {
    git(dir, &["commit", "-q", "-m", msg])
}

pub fn tag_today(dir: &Path) -> Result<String> {
    let tag = format!("state-{}", today());
    git_ok(dir, &["tag", "-f", &tag])?;
    Ok(tag)
}

pub fn rewind(dir: &Path, tag: &str, files: &[String], discard_uncommitted: bool) -> Result<bool> {
    let refs: Vec<&str> = files.iter().map(String::as_str).collect();
    if !discard_uncommitted {
        let mut st = vec!["status", "--porcelain", "--"];
        st.extend(&refs);
        let dirty = git_ok(dir, &st)?;
        if !dirty.trim().is_empty() {
            bail!("uncommitted changes would be lost: {}; commit them first, or pass --discard-uncommitted", dirty.lines().map(|l| l.trim()).collect::<Vec<_>>().join("; "));
        }
    }
    let mut same = vec!["diff", "--quiet", tag, "HEAD", "--"];
    same.extend(&refs);
    let unchanged_since_tag = git(dir, &same)?.status.success();
    let mut args = vec!["checkout", tag, "--"];
    args.extend(&refs);
    git_ok(dir, &args)?;
    if unchanged_since_tag {
        return Ok(false);
    }
    add(dir, &refs)?;
    let out = commit(dir, &format!("rewind: restore {} to {tag}", files.join(", ")))?;
    if !out.status.success() {
        let mut back = vec!["checkout", "HEAD", "--"];
        back.extend(&refs);
        let why = format!("{} {}", String::from_utf8_lossy(&out.stdout).trim(), String::from_utf8_lossy(&out.stderr).trim());
        match git_ok(dir, &back) {
            Ok(_) => bail!("the rewind commit was refused ({}); the files were put back to HEAD", why.trim()),
            Err(e) => bail!("the rewind commit was refused ({}), and putting the files back to HEAD also failed ({e}); they hold the tagged content, staged", why.trim()),
        }
    }
    Ok(true)
}

pub fn stage_executable(dir: &Path, files: &[&str]) -> Result<()> {
    add(dir, files)?;
    let mut args = vec!["update-index", "--chmod=+x", "--"];
    args.extend(files);
    git_ok(dir, &args)?;
    Ok(())
}

pub fn index_modes(dir: &Path, files: &[&str]) -> Result<HashMap<String, String>> {
    let mut args = vec!["ls-files", "-s", "--"];
    args.extend(files);
    let out = git_ok(dir, &args)?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let mode = parts.next()?.to_string();
            let path = l.split('\t').nth(1)?.to_string();
            Some((path, mode))
        })
        .collect())
}

pub fn last_commit_time(dir: &Path, rel: &str) -> Option<u64> {
    git_ok(dir, &["log", "-1", "--format=%ct", "--", rel]).ok().and_then(|s| s.trim().parse().ok())
}

pub fn is_executable_on_disk(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.exists()
    }
}

pub fn set_executable(p: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = std::fs::metadata(p)?.permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(p, perm)?;
    }
    #[cfg(not(unix))]
    {
        let _ = p;
    }
    Ok(())
}
