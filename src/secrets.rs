use regex::Regex;
use std::sync::OnceLock;

pub struct Hit {
    pub pattern: &'static str,
    pub line: usize,
    pub end_line: usize,
}

const LINE_PATTERNS: &[(&str, &str)] = &[
    ("pem-private-key", r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----"),
    ("base58-secret-key", r"\b[1-9A-HJ-NP-Za-km-z]{80,90}\b"),
    ("hex-private-key", r"\b0x[0-9a-fA-F]{64}\b"),
    ("sk-token", r"\bsk-[A-Za-z0-9_\-]{20,}\b"),
    ("github-token", r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,}\b"),
    ("aws-access-key", r"\bAKIA[0-9A-Z]{16}\b"),
    ("slack-token", r"\bxox[baprs]-[A-Za-z0-9\-]{10,}\b"),
    ("google-api-key", r"\bAIza[0-9A-Za-z\-_]{35}\b"),
    ("jwt", r"\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\b"),
];

const BYTE_ARRAY_KEY: &str = r"\[\s*(?:\d{1,3}\s*,\s*){63}\d{1,3}\s*\]";

fn line_patterns() -> &'static Vec<(&'static str, Regex)> {
    static CELL: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    CELL.get_or_init(|| LINE_PATTERNS.iter().map(|(name, re)| (*name, Regex::new(re).expect(name))).collect())
}

fn byte_array() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(BYTE_ARRAY_KEY).unwrap())
}

fn looks_like_seed_phrase(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    (words.len() == 12 || words.len() == 24) && words.iter().all(|w| (3..=8).contains(&w.len()) && w.chars().all(|c| c.is_ascii_lowercase()))
}

pub const MAX_PEM_LINES: usize = 100;

pub fn withheld_lines(text: &str) -> std::collections::BTreeSet<usize> {
    let mut out = std::collections::BTreeSet::new();
    for h in scan(text) {
        out.extend(h.line..=h.end_line);
    }
    let lines: Vec<&str> = text.lines().collect();
    let starts: Vec<usize> = out.iter().copied().filter(|n| lines.get(n - 1).map(|l| l.contains("-----BEGIN ")).unwrap_or(false)).collect();
    for s in starts {
        let mut n = s + 1;
        while n <= lines.len() && n <= s + MAX_PEM_LINES {
            out.insert(n);
            if lines[n - 1].contains("-----END ") {
                break;
            }
            n += 1;
        }
    }
    out
}

pub fn withhold(text: &str) -> (String, usize) {
    let drop = withheld_lines(text);
    let kept: Vec<&str> = text.lines().enumerate().filter(|(i, _)| !drop.contains(&(i + 1))).map(|(_, l)| l).collect();
    (kept.join("\n"), drop.len())
}

pub fn scan(text: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    for (i, line) in text.lines().enumerate() {
        for (name, re) in line_patterns() {
            if re.is_match(line) {
                hits.push(Hit { pattern: name, line: i + 1, end_line: i + 1 });
            }
        }
        if looks_like_seed_phrase(line) {
            hits.push(Hit { pattern: "seed-phrase", line: i + 1, end_line: i + 1 });
        }
    }
    for m in byte_array().find_iter(text) {
        let line = text[..m.start()].matches('\n').count() + 1;
        let end_line = line + m.as_str().matches('\n').count();
        hits.push(Hit { pattern: "byte-array-key", line, end_line });
    }
    hits.sort_by_key(|h| h.line);
    hits
}
