use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::{Command, Output};

pub fn git(dir: &Path, args: &[&str]) -> Result<Output> {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("git not found on PATH")
}

pub fn git_ok(dir: &Path, args: &[&str]) -> Result<String> {
    let out = git(dir, args)?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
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
    let out = git_ok(dir, &["remote"])?;
    Ok(out.lines().filter(|l| !l.is_empty()).map(|l| l.to_string()).collect())
}

pub fn staged_files(dir: &Path) -> Result<Vec<String>> {
    let out = git_ok(dir, &["diff", "--cached", "--name-only", "--diff-filter=ACM"])?;
    Ok(out.lines().filter(|l| !l.is_empty()).map(|l| l.to_string()).collect())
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
    let tag = format!("state-{}", chrono::Local::now().format("%Y-%m-%d"));
    git_ok(dir, &["tag", "-f", &tag])?;
    Ok(tag)
}

pub fn rewind(dir: &Path, tag: &str, files: &[String]) -> Result<()> {
    let mut args = vec!["checkout", tag, "--"];
    for f in files {
        args.push(f.as_str());
    }
    git_ok(dir, &args)?;
    let mut add_args = vec!["add", "--"];
    for f in files {
        add_args.push(f.as_str());
    }
    git_ok(dir, &add_args)?;
    let msg = format!("rewind: restore {} to {tag}", files.join(", "));
    let out = commit(dir, &msg)?;
    if !out.status.success() {
        bail!("commit failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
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
