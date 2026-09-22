use anyhow::Result;
use regex::Regex;
use std::collections::BTreeSet;
use std::fs;
use std::time::SystemTime;

use crate::gitrepo;
use crate::paths::{
    tracked_files, Root, FILE_INDEX, FILE_LINEAGE, FILE_OTHER, FILE_PROJECT, FILE_TOPIC, STATE_FILES,
};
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

fn read(root: &Root, rel: &str, report: &mut Report) -> Option<String> {
    match fs::read_to_string(root.path(rel)) {
        Ok(s) => Some(s.replace("\r\n", "\n")),
        Err(_) => {
            report.errors.push(Finding { file: rel.into(), line: 0, msg: "missing file".into() });
            None
        }
    }
}

fn section_headings(text: &str) -> BTreeSet<String> {
    let re = Regex::new(&format!(r"(?m)^#{{1,4}}\s*§?\s*{SECTION_TOKEN}\b")).unwrap();
    re.captures_iter(text).map(|c| c[1].to_string()).collect()
}

fn resolves(tok: &str, headings: &BTreeSet<String>) -> bool {
    if headings.contains(tok) {
        return true;
    }
    let dotted = format!("{tok}.");
    headings.iter().any(|h| h.starts_with(&dotted) || h.split('-').next() == Some(tok))
}

fn check_section_refs(text: &str, file: &str, headings: &BTreeSet<String>, report: &mut Report) {
    let re = Regex::new(&format!(r"§\s*{SECTION_TOKEN}")).unwrap();
    for (i, line) in text.lines().enumerate() {
        for c in re.captures_iter(line) {
            let tok = &c[1];
            if !resolves(tok, headings) {
                report.errors.push(Finding {
                    file: file.into(),
                    line: i + 1,
                    msg: format!("§{tok} does not resolve to a heading in {FILE_PROJECT}"),
                });
            }
        }
    }
}

fn lineage_headings(text: &str) -> BTreeSet<String> {
    let re = Regex::new(r"(?m)^##\s*L(\d+)\b").unwrap();
    re.captures_iter(text).map(|c| c[1].to_string()).collect()
}

fn check_lineage_refs(text: &str, file: &str, headings: &BTreeSet<String>, report: &mut Report) {
    let re = Regex::new(r"\bL(\d+)\b").unwrap();
    for (i, line) in text.lines().enumerate() {
        for m in re.find_iter(line) {
            let before = line[..m.start()].chars().last();
            let after = line[m.end()..].chars().next();
            if before == Some('[') || after == Some('-') || after == Some('<') {
                continue;
            }
            let n = &line[m.start() + 1..m.end()];
            if !headings.contains(n) {
                report.errors.push(Finding {
                    file: file.into(),
                    line: i + 1,
                    msg: format!("L{n} does not resolve to a heading in {FILE_LINEAGE}"),
                });
            }
        }
    }
}

fn check_dates(text: &str, file: &str, report: &mut Report) {
    let date = Regex::new(r"\b20\d{2}-\d{2}-\d{2}\b").unwrap();
    let relative = Regex::new(
        r"(?i)\b(yesterday|tomorrow|last week|next week|last session|this morning|tonight|earlier today|last night)\b",
    )
    .unwrap();
    for (i, line) in text.lines().enumerate() {
        let is_bullet = line.starts_with("- ") || line.starts_with("* ") || Regex::new(r"^\d+[a-z]?\. ").unwrap().is_match(line);
        if is_bullet && !line.contains("(none yet)") && !date.is_match(line) {
            report.warnings.push(Finding { file: file.into(), line: i + 1, msg: "entry has no absolute date".into() });
        }
        if relative.is_match(line) {
            report.warnings.push(Finding { file: file.into(), line: i + 1, msg: "relative date word; convert to an absolute date".into() });
        }
    }
}

fn mtime(root: &Root, rel: &str) -> Option<SystemTime> {
    fs::metadata(root.path(rel)).ok()?.modified().ok()
}

fn check_index_coherence(root: &Root, report: &mut Report) {
    let index = match mtime(root, FILE_INDEX) {
        Some(t) => t,
        None => return,
    };
    for rel in [FILE_PROJECT, FILE_TOPIC] {
        if let Some(t) = mtime(root, rel) {
            if let Ok(d) = t.duration_since(index) {
                if d.as_secs() > 60 {
                    report.warnings.push(Finding {
                        file: FILE_INDEX.into(),
                        line: 0,
                        msg: format!("{rel} is newer than the index by {}s; confirm no new concept went unindexed", d.as_secs()),
                    });
                }
            }
        }
    }
}

fn check_secrets(text: &str, file: &str, report: &mut Report) {
    for hit in secrets::scan(text) {
        report.errors.push(Finding {
            file: file.into(),
            line: hit.line,
            msg: format!("key-shaped string ({}); the record never holds secret material", hit.pattern),
        });
    }
}

pub fn run(root: &Root, staged: bool) -> Result<Report> {
    let mut report = Report::default();
    let project = read(root, FILE_PROJECT, &mut report);
    let topic = read(root, FILE_TOPIC, &mut report);
    let index = read(root, FILE_INDEX, &mut report);
    let lineage = read(root, FILE_LINEAGE, &mut report);
    let other = read(root, FILE_OTHER, &mut report);

    let headings = project.as_deref().map(section_headings).unwrap_or_default();
    let lheadings = lineage.as_deref().map(lineage_headings).unwrap_or_default();

    for (rel, text) in [
        (FILE_PROJECT, &project),
        (FILE_TOPIC, &topic),
        (FILE_INDEX, &index),
        (FILE_LINEAGE, &lineage),
        (FILE_OTHER, &other),
    ] {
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
    check_index_coherence(root, &mut report);

    for rel in tracked_files() {
        if let Ok(t) = fs::read_to_string(root.path(rel)) {
            check_secrets(&t, rel, &mut report);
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
