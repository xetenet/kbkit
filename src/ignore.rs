use anyhow::{bail, Result};
use regex::Regex;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use crate::paths::to_slash;

pub const IGNORE_FILENAME: &str = ".kbignore";
pub const SCOPE: &str = "scope";
pub const PRIVILEGE: &str = "privilege";
pub const BUILTIN_RULE_FILE: &str = "<built-in>";

pub const BUILTIN_SCOPE_PATTERNS: &[&str] = &[
    ".DS_Store", "._*", ".Spotlight-V100/", ".Trashes/", ".fseventsd/", ".TemporaryItems/",
    "__MACOSX/", ".localized",
    "Thumbs.db", "ehthumbs.db", "desktop.ini", "$RECYCLE.BIN/", "System Volume Information/",
    "*.zip", "*.tar", "*.tar.gz", "*.tgz", "*.tar.bz2", "*.tbz2", "*.tar.xz", "*.txz",
    "*.gz", "*.bz2", "*.xz", "*.7z", "*.rar", "*.iso", "*.dmg",
    "/Library/", "/Applications/", "/Movies/", "/Music/", "/Pictures/", "/Public/",
    ".Trash/",
    ".*",
    ".cache/", ".npm/", ".cargo/", ".rustup/", ".gradle/", ".m2/", ".pub-cache/",
    ".pyenv/", ".nvm/", ".bun/", ".deno/",
    "node_modules/", "site-packages/", "__pycache__/", ".venv/", "venv/", "target/debug/",
    "target/release/", ".next/", ".nuxt/", ".terraform/",
    ".git/", ".hg/", ".svn/",
    "*.dylib", "*.so", "*.a", "*.o", "*.pyc", "*.pyo", "*.class", "*.jar", "*.war",
    "*.exe", "*.dll", "*.bin", "*.app/", "*.framework/", "*.xcarchive/",
];

#[derive(Clone, Debug)]
pub struct Rule {
    pub base: String,
    pub regex: Regex,
    pub negate: bool,
    pub dir_only: bool,
    pub kind: &'static str,
    pub raw: String,
    pub file: String,
    pub line: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Decision {
    pub excluded: bool,
    pub kind: Option<String>,
    pub rule: Option<String>,
    pub file: Option<String>,
    pub line: Option<usize>,
}


pub struct IgnoreRules {
    rules: Vec<Rule>,
    pub scope_problems: Vec<String>,
    manifest: BTreeMap<String, Decision>,
    manifest_order: Vec<String>,
}

enum Parsed {
    Rule(Rule),
    Section(&'static str),
    Skip,
}

fn seg_to_regex(seg: &str) -> Result<String> {
    let chars: Vec<char> = seg.chars().collect();
    let n = chars.len();
    let mut out = String::new();
    let mut i = 0;
    while i < n {
        let c = chars[i];
        if c == '\\' {
            i += 1;
            if i >= n {
                bail!("trailing backslash, nothing to escape");
            }
            out.push_str(&regex::escape(&chars[i].to_string()));
            i += 1;
        } else if c == '*' {
            while i < n && chars[i] == '*' {
                i += 1;
            }
            out.push_str("[^/]*");
        } else if c == '?' {
            out.push_str("[^/]");
            i += 1;
        } else if c == '[' {
            let mut j = i + 1;
            if j < n && (chars[j] == '!' || chars[j] == '^') {
                j += 1;
            }
            if j < n && chars[j] == ']' {
                j += 1;
            }
            while j < n && chars[j] != ']' {
                if chars[j] == '\\' {
                    j += 1;
                }
                j += 1;
            }
            if j >= n {
                bail!("unterminated character class '['");
            }
            let mut body: String = chars[i + 1..j].iter().collect();
            if let Some(rest) = body.strip_prefix('!') {
                body = format!("^{rest}");
            }
            out.push('[');
            out.push_str(&body);
            out.push(']');
            i = j + 1;
        } else {
            out.push_str(&regex::escape(&c.to_string()));
            i += 1;
        }
    }
    Ok(out)
}

fn pattern_to_regex(pat: &str, anchored: bool) -> Result<Regex> {
    let parts: Vec<&str> = pat.split('/').collect();
    if parts.iter().any(|p| p.is_empty()) {
        bail!("empty path segment (a stray or doubled '/')");
    }
    let n = parts.len();
    let mut frags: Vec<String> = Vec::new();
    for (i, seg) in parts.iter().enumerate() {
        let last = i == n - 1;
        if seg.contains("**") && *seg != "**" {
            bail!("'**' must be a whole path segment; '{seg}' does not mean recursive");
        }
        if *seg == "**" {
            frags.push(if last { ".*".into() } else { "(?:[^/]+/)*".into() });
            continue;
        }
        frags.push(seg_to_regex(seg)?);
        if !last {
            frags.push("/".into());
        }
    }
    let mut body = frags.concat();
    if !anchored {
        body = format!("(?:.*/)?{body}");
    }
    Ok(Regex::new(&format!("^{body}\\z"))?)
}

fn strip_trailing_ws(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut i = chars.len();
    while i > 0 && (chars[i - 1] == ' ' || chars[i - 1] == '\t') {
        let mut bs = 0;
        let mut j = i as isize - 2;
        while j >= 0 && chars[j as usize] == '\\' {
            bs += 1;
            j -= 1;
        }
        if bs % 2 == 1 {
            break;
        }
        i -= 1;
    }
    chars[..i].iter().collect()
}

fn parse_line(raw: &str, kind: &'static str, file: &str, lineno: usize, base: &str) -> Result<Parsed> {
    let line = raw.trim_end_matches('\n').trim_end_matches('\r');
    if line.trim().is_empty() {
        return Ok(Parsed::Skip);
    }
    let stripped = line.trim();
    if let Some(inner) = stripped.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let ok = inner.chars().next().map(|c| c.is_ascii_alphabetic() || c == '_').unwrap_or(false)
            && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if ok {
            return match inner.to_ascii_lowercase().as_str() {
                "scope" => Ok(Parsed::Section(SCOPE)),
                "privilege" => Ok(Parsed::Section(PRIVILEGE)),
                _ => bail!("SECTION:unknown section '[{inner}]'; expected [scope] or [privilege]"),
            };
        }
    }
    if line.starts_with('#') {
        return Ok(Parsed::Skip);
    }
    let mut line = strip_trailing_ws(line);
    if line.is_empty() {
        return Ok(Parsed::Skip);
    }
    let mut negate = false;
    if let Some(rest) = line.strip_prefix('!') {
        negate = true;
        line = rest.to_string();
    } else if line.starts_with("\\!") || line.starts_with("\\#") {
        line = line[1..].to_string();
    }
    if line.is_empty() {
        bail!("'!' with no pattern after it");
    }
    let dir_only = line.ends_with('/');
    if dir_only {
        line.pop();
    }
    if line.is_empty() {
        bail!("pattern is just '/'");
    }
    let mut anchored = false;
    if let Some(rest) = line.strip_prefix('/') {
        anchored = true;
        line = rest.to_string();
    } else if line.contains('/') {
        anchored = true;
    }
    if line.is_empty() {
        bail!("empty pattern");
    }
    let regex = pattern_to_regex(&line, anchored)?;
    Ok(Parsed::Rule(Rule {
        base: base.to_string(),
        regex,
        negate,
        dir_only,
        kind,
        raw: raw.trim().to_string(),
        file: file.to_string(),
        line: lineno,
    }))
}

fn rel_of(root: &Path, p: &Path) -> String {
    let rel = p.strip_prefix(root).unwrap_or(p);
    let s = to_slash(rel);
    if s == "." { String::new() } else { s }
}

impl IgnoreRules {
    pub fn builtin() -> Self {
        let mut rules = Vec::new();
        for (i, pat) in BUILTIN_SCOPE_PATTERNS.iter().enumerate() {
            if let Ok(Parsed::Rule(r)) = parse_line(pat, SCOPE, BUILTIN_RULE_FILE, i + 1, "") {
                rules.push(r);
            }
        }
        IgnoreRules {
            rules,
            scope_problems: vec![],
            manifest: BTreeMap::new(),
            manifest_order: vec![],
        }
    }

    pub fn load(root: &Path, include_subfolders: bool) -> Result<Self> {
        let mut me = Self::builtin();
        let mut builtins = Self::builtin();
        let root_file = root.join(IGNORE_FILENAME);
        if root_file.is_file() {
            let mut scratch = Vec::new();
            if let Ok(rules) = Self::parse_file(&root_file, "", &mut scratch) {
                builtins.rules.extend(rules);
            }
        }
        let mut found: Vec<PathBuf> = Vec::new();
        let walker = WalkDir::new(root).follow_links(false).into_iter().filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            if !include_subfolders && e.file_type().is_dir() {
                return false;
            }
            if e.file_type().is_dir() {
                let rel = rel_of(root, e.path());
                return !builtins.decide_rel(&rel, true).excluded;
            }
            true
        });
        for entry in walker {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    me.scope_problems.push(format!("{}: {e} (skipped)", e.path().map(to_slash).unwrap_or_default()));
                    continue;
                }
            };
            if entry.file_type().is_file() && entry.file_name() == IGNORE_FILENAME {
                found.push(entry.path().to_path_buf());
            }
        }
        found.sort_by_key(|p| {
            let rel = rel_of(root, p);
            (rel.split('/').count(), rel.to_lowercase())
        });
        for path in found {
            let base = path.parent().map(|b| rel_of(root, b)).unwrap_or_default();
            let parsed = Self::parse_file(&path, &base, &mut me.scope_problems)?;
            me.rules.extend(parsed);
        }
        Ok(me)
    }

    fn parse_file(path: &Path, base: &str, problems: &mut Vec<String>) -> Result<Vec<Rule>> {
        let text = match fs::read(path) {
            Ok(b) => match String::from_utf8(b) {
                Ok(s) => s,
                Err(e) => bail!("PRIVILEGE: cannot read {} ({e}); refusing to start, an unreadable ignore file may contain privilege rules", path.display()),
            },
            Err(e) => bail!("PRIVILEGE: cannot read {} ({e}); refusing to start, an unreadable ignore file may contain privilege rules", path.display()),
        };
        let file = to_slash(path);
        let mut kind = SCOPE;
        let mut out = Vec::new();
        for (idx, raw) in text.lines().enumerate() {
            let lineno = idx + 1;
            match parse_line(raw, kind, &file, lineno, base) {
                Ok(Parsed::Section(k)) => kind = k,
                Ok(Parsed::Rule(r)) => out.push(r),
                Ok(Parsed::Skip) => {}
                Err(e) => {
                    let msg = e.to_string();
                    if let Some(m) = msg.strip_prefix("SECTION:") {
                        bail!("PRIVILEGE: unusable section header at line {lineno} of {file}: {:?}: {m}. The run refuses to start.", raw.trim());
                    }
                    if kind == PRIVILEGE {
                        bail!("PRIVILEGE: malformed privilege rule at line {lineno} of {file}: {:?}: {msg}. The run refuses to start.", raw.trim());
                    }
                    problems.push(format!("{file}:{lineno}: {:?}: {msg} (scope rule ignored)", raw.trim()));
                }
            }
        }
        Ok(out)
    }

    fn matching<'a>(&'a self, rel: &str, is_dir: bool, privilege_only: bool) -> Option<&'a Rule> {
        let mut best = None;
        let mut protected = false;
        for r in &self.rules {
            if privilege_only && r.kind != PRIVILEGE {
                continue;
            }
            let sub = if r.base.is_empty() {
                rel
            } else {
                let prefix = format!("{}/", r.base);
                match rel.strip_prefix(&prefix) {
                    Some(s) => s,
                    None => continue,
                }
            };
            if r.dir_only && !is_dir {
                continue;
            }
            if r.regex.is_match(sub) {
                if r.negate && !r.base.is_empty() && protected {
                    continue;
                }
                if r.negate {
                    protected = false;
                } else if r.file == BUILTIN_RULE_FILE || r.kind == PRIVILEGE {
                    protected = true;
                }
                best = Some(r);
            }
        }
        best
    }

    fn decide_full(&self, rel: &str, is_dir: bool) -> (Decision, Option<String>) {
        if rel.is_empty() || rel == "." {
            return (Decision::default(), None);
        }
        let parts: Vec<&str> = rel.split('/').collect();
        for i in 1..parts.len() {
            let anc = parts[..i].join("/");
            if let Some(r) = self.matching(&anc, true, false) {
                if !r.negate {
                    return (decision_of(r, true), Some(anc));
                }
            }
        }
        match self.matching(rel, is_dir, false) {
            None => (Decision::default(), None),
            Some(r) => (decision_of(r, !r.negate), None),
        }
    }

    pub fn decide_rel(&self, rel: &str, is_dir: bool) -> Decision {
        self.decide_full(rel, is_dir).0
    }

    pub fn decide(&mut self, rel: &str, is_dir: bool) -> Decision {
        let rel = rel.trim_end_matches('/').to_string();
        let d = self.decide_rel(&rel, is_dir);
        if d.excluded && !self.manifest.contains_key(&rel) {
            self.manifest.insert(rel.clone(), d.clone());
            self.manifest_order.push(rel);
        }
        d
    }

    pub fn explain(&self, rel: &str, is_dir: bool) -> String {
        let rel = rel.trim_end_matches('/');
        let (d, anc) = self.decide_full(rel, is_dir);
        let (rule, file, line) = match (&d.rule, &d.file, d.line) {
            (Some(r), Some(f), Some(l)) => (r, f, l),
            _ => return format!("not excluded: no rule in any {IGNORE_FILENAME} matched {rel:?}"),
        };
        let where_ = format!("line {line} of {file}: {rule}");
        if !d.excluded {
            return format!("not excluded: re-included by {where_}");
        }
        let note = if d.kind.as_deref() == Some(PRIVILEGE) { " (privilege)" } else { "" };
        match anc {
            Some(a) => format!("excluded by {where_}{note}; its parent directory {a:?} is excluded, and a later negation cannot re-include a file inside an excluded directory"),
            None => format!("excluded by {where_}{note}"),
        }
    }

    pub fn is_privileged(&mut self, rel: &str, is_dir: bool) -> bool {
        let rel = rel.trim_end_matches('/').to_string();
        if rel.is_empty() {
            return false;
        }
        let parts: Vec<&str> = rel.split('/').collect();
        let mut targets: Vec<(String, bool)> = (1..parts.len()).map(|i| (parts[..i].join("/"), true)).collect();
        targets.push((rel.clone(), is_dir));
        for (t, d) in targets {
            if let Some(r) = self.matching(&t, d, true) {
                if !r.negate {
                    if !self.manifest.contains_key(&rel) {
                        self.manifest.insert(rel.clone(), decision_of(r, true));
                        self.manifest_order.push(rel.clone());
                    }
                    return true;
                }
            }
        }
        false
    }

    pub fn manifest(&self) -> Vec<(String, Decision)> {
        self.manifest_order.iter().map(|k| (k.clone(), self.manifest[k].clone())).collect()
    }

}

fn decision_of(r: &Rule, excluded: bool) -> Decision {
    Decision {
        excluded,
        kind: Some(r.kind.to_string()),
        rule: Some(r.raw.clone()),
        file: Some(r.file.clone()),
        line: Some(r.line),
    }
}
