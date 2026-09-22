use anyhow::Result;
use regex::Regex;
use std::collections::BTreeSet;
use std::fs;
use std::sync::OnceLock;

use crate::gitrepo;
use crate::paths::{lf, tracked_files, Root, FILE_INDEX, FILE_LINEAGE, FILE_OTHER, FILE_PROJECT, FILE_TOPIC, STATE_FILES};
use crate::secrets;

pub struct Finding {
    pub file: String,
    pub line: usize,
    pub msg: String,
}

#[derive(Default)]
pub struct Report {
    pub errors: Vec<Finding>,
    pub warnings: Vec<Finding>,
}

const SECTION_TOKEN: &str = r"(\d+(?:\.\d+)?(?:-\d+(?:\.\d+)?)?)";

macro_rules! static_re {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static CELL: OnceLock<Regex> = OnceLock::new();
            CELL.get_or_init(|| Regex::new($pat.as_ref()).unwrap())
        }
    };
}

static_re!(re_section_heading, format!(r"(?m)^#{{1,4}}\s*§?\s*{SECTION_TOKEN}\b"));
static_re!(re_section_ref, format!(r"§\s*{SECTION_TOKEN}"));
static_re!(re_lineage_heading, r"(?m)^##\s*L(\d+)\b");
static_re!(re_lineage_ref, r"\bL(\d+)\b");
static_re!(re_date, r"\b\d{4}-\d{2}-\d{2}\b");
static_re!(re_relative, r"(?i)\b(yesterday|tomorrow|last week|next week|last session|this morning|tonight|earlier today|last night)\b");
static_re!(re_bullet, r"^(?:- |\* |\d+[a-z]?\. )");

fn read(root: &Root, rel: &str, report: &mut Report) -> Option<String> {
    match fs::read(root.path(rel)) {
        Ok(b) => Some(lf(&String::from_utf8_lossy(&b))),
        Err(e) => {
            report.errors.push(Finding { file: rel.into(), line: 0, msg: format!("unreadable: {e}") });
            None
        }
    }
}

fn section_headings(text: &str) -> BTreeSet<String> {
    re_section_heading().captures_iter(text).map(|c| c[1].to_string()).collect()
}

fn resolves(tok: &str, headings: &BTreeSet<String>) -> bool {
    if headings.contains(tok) {
        return true;
    }
    let dotted = format!("{tok}.");
    headings.iter().any(|h| h.starts_with(&dotted) || h.split('-').next() == Some(tok))
}

fn check_section_refs(text: &str, file: &str, headings: &BTreeSet<String>, report: &mut Report) {
    for (i, line) in text.lines().enumerate() {
        for c in re_section_ref().captures_iter(line) {
            if !resolves(&c[1], headings) {
                report.errors.push(Finding { file: file.into(), line: i + 1, msg: format!("§{} does not resolve to a heading in {FILE_PROJECT}", &c[1]) });
            }
        }
    }
}

fn citation_tail(line: &str) -> &str {
    line.rsplit_once(" — ").map(|(_, t)| t).unwrap_or("")
}

fn check_lineage_refs(text: &str, file: &str, headings: &BTreeSet<String>, report: &mut Report) {
    for (i, line) in text.lines().enumerate() {
        for c in re_lineage_ref().captures_iter(citation_tail(line)) {
            if !headings.contains(&c[1]) {
                report.errors.push(Finding { file: file.into(), line: i + 1, msg: format!("L{} does not resolve to a heading in {FILE_LINEAGE}", &c[1]) });
            }
        }
    }
}

fn has_calendar_date(line: &str) -> bool {
    re_date().find_iter(line).any(|m| chrono::NaiveDate::parse_from_str(m.as_str(), "%Y-%m-%d").is_ok())
}

fn check_dates(text: &str, file: &str, report: &mut Report) {
    for (i, line) in text.lines().enumerate() {
        if re_bullet().is_match(line) && !line.contains("(none yet)") && !has_calendar_date(line) {
            report.warnings.push(Finding { file: file.into(), line: i + 1, msg: "entry has no calendar date".into() });
        }
        if re_relative().is_match(line) {
            report.warnings.push(Finding { file: file.into(), line: i + 1, msg: "relative date word; use an absolute date".into() });
        }
    }
}

fn changed_at(root: &Root, rel: &str) -> Option<u64> {
    if gitrepo::is_repo(&root.dir) {
        if let Some(t) = gitrepo::last_commit_time(&root.dir, rel) {
            return Some(t);
        }
    }
    fs::metadata(root.path(rel)).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn check_index_freshness(root: &Root, report: &mut Report) {
    let index = match changed_at(root, FILE_INDEX) {
        Some(t) => t,
        None => return,
    };
    for rel in [FILE_PROJECT, FILE_TOPIC] {
        if let Some(t) = changed_at(root, rel) {
            if t > index + 60 {
                report.warnings.push(Finding { file: FILE_INDEX.into(), line: 0, msg: format!("{rel} changed {}s after the index; confirm no new concept went unindexed", t - index) });
            }
        }
    }
}

fn check_secrets(text: &str, file: &str, report: &mut Report) {
    for hit in secrets::scan(text) {
        report.errors.push(Finding { file: file.into(), line: hit.line, msg: format!("key-shaped string ({})", hit.pattern) });
    }
}

fn scan_targets(root: &Root) -> Vec<String> {
    let mut v: Vec<String> = tracked_files().iter().map(|s| s.to_string()).collect();
    if !v.iter().any(|f| f == crate::paths::FILE_ATTENTION) {
        v.push(crate::paths::FILE_ATTENTION.to_string());
    }
    if let Ok(rd) = fs::read_dir(root.path("archive")) {
        for e in rd.flatten() {
            if e.file_type().map(|t| t.is_file()).unwrap_or(false) {
                v.push(format!("archive/{}", e.file_name().to_string_lossy()));
            }
        }
    }
    v
}

pub fn run(root: &Root, staged: bool) -> Result<Report> {
    let mut report = Report::default();
    let project = read(root, FILE_PROJECT, &mut report);
    let topic = read(root, FILE_TOPIC, &mut report);
    let index = read(root, FILE_INDEX, &mut report);
    let lineage = read(root, FILE_LINEAGE, &mut report);
    let other = read(root, FILE_OTHER, &mut report);
    let headings = project.as_deref().map(section_headings).unwrap_or_default();
    let lheadings: BTreeSet<String> = lineage.as_deref().map(|t| re_lineage_heading().captures_iter(t).map(|c| c[1].to_string()).collect()).unwrap_or_default();
    for (rel, text) in [(FILE_PROJECT, &project), (FILE_TOPIC, &topic), (FILE_INDEX, &index), (FILE_LINEAGE, &lineage), (FILE_OTHER, &other)] {
        if let Some(t) = text {
            check_section_refs(t, rel, &headings, &mut report);
            if STATE_FILES.contains(&rel) {
                check_dates(t, rel, &mut report);
            }
        }
    }
    if let Some(t) = &index {
        check_lineage_refs(t, FILE_INDEX, &lheadings, &mut report);
    }
    check_index_freshness(root, &mut report);
    for rel in scan_targets(root) {
        let p = root.path(&rel);
        if !p.exists() {
            continue;
        }
        match fs::read(&p) {
            Ok(b) => check_secrets(&String::from_utf8_lossy(&b), &rel, &mut report),
            Err(e) => report.errors.push(Finding { file: rel.clone(), line: 0, msg: format!("unreadable, not scanned for secrets: {e}") }),
        }
    }
    if staged && gitrepo::is_repo(&root.dir) {
        for rel in gitrepo::staged_files(&root.dir)? {
            if let Ok(t) = gitrepo::staged_content(&root.dir, &rel) {
                check_secrets(&t, &format!("staged:{rel}"), &mut report);
            }
        }
    }
    Ok(report)
}

pub fn print(r: &Report) {
    for f in &r.errors {
        println!("ERROR   {}:{}  {}", f.file, f.line, f.msg);
    }
    let cap = 40usize;
    for f in r.warnings.iter().take(cap) {
        println!("warning {}:{}  {}", f.file, f.line, f.msg);
    }
    if r.warnings.len() > cap {
        println!("warning ... {} more", r.warnings.len() - cap);
    }
    println!("lint: {} error(s), {} warning(s)", r.errors.len(), r.warnings.len());
}
