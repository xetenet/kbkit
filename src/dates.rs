use regex::Regex;
use std::sync::OnceLock;

const MONTHS: &[(&str, u32)] = &[
    ("january", 1), ("february", 2), ("march", 3), ("april", 4), ("may", 5), ("june", 6), ("july", 7),
    ("august", 8), ("september", 9), ("october", 10), ("november", 11), ("december", 12),
    ("jan", 1), ("feb", 2), ("mar", 3), ("apr", 4), ("jun", 6), ("jul", 7), ("aug", 8), ("sep", 9), ("sept", 9),
    ("oct", 10), ("nov", 11), ("dec", 12),
];

fn month_alt() -> String {
    let mut names: Vec<&str> = MONTHS.iter().map(|(n, _)| *n).collect();
    names.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    names.join("|")
}

fn month_num(name: &str) -> Option<u32> {
    let l = name.to_lowercase();
    MONTHS.iter().find(|(n, _)| *n == l).map(|(_, m)| *m)
}

fn re_iso() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"(\d{4})-(\d{1,2})-(\d{1,2})").unwrap())
}

fn re_numeric() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"(\d{1,2})([/.\-])(\d{1,2})([/.\-])(\d{4})").unwrap())
}

fn re_versionish() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"(?i)\b(?:v|ver|version|release|build|rev|revision)\.?\s*$").unwrap())
}

fn re_month_first() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(&format!(r"(?i)\b({})\.?\s+(\d{{1,2}})(?:st|nd|rd|th)?\s*,?\s+(\d{{4}})\b", month_alt())).unwrap())
}

fn re_day_first() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(&format!(r"(?i)\b(\d{{1,2}})(?:st|nd|rd|th)?\s+(?:of\s+)?({})\.?,?\s+(\d{{4}})\b", month_alt())).unwrap())
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn valid(year: i32, month: u32, day: u32) -> Option<String> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || year < 1000 {
        return None;
    }
    chrono::NaiveDate::from_ymd_opt(year, month, day).map(|d| d.format("%Y-%m-%d").to_string())
}

fn bounded(text: &str, s: usize, e: usize, seps: &[char]) -> bool {
    if let Some(b) = text[..s].chars().next_back() {
        if is_word(b) || seps.contains(&b) {
            return false;
        }
    }
    let mut after = text[e..].chars();
    if let Some(a) = after.next() {
        if is_word(a) {
            return false;
        }
        if seps.contains(&a) && after.next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
            return false;
        }
    }
    true
}

pub fn extract_date(text: &str) -> Option<(String, (usize, usize))> {
    if text.is_empty() {
        return None;
    }
    let mut candidates: Vec<(usize, usize, String)> = Vec::new();
    for m in re_iso().captures_iter(text) {
        let whole = m.get(0).unwrap();
        let (s, e) = (whole.start(), whole.end());
        if !bounded(text, s, e, &['.', '-']) {
            continue;
        }
        if let Some(d) = valid(m[1].parse().unwrap_or(0), m[2].parse().unwrap_or(0), m[3].parse().unwrap_or(0)) {
            candidates.push((s, e, d));
        }
    }
    for m in re_numeric().captures_iter(text) {
        if m[2] != m[4] {
            continue;
        }
        let whole = m.get(0).unwrap();
        let (s, e) = (whole.start(), whole.end());
        if !bounded(text, s, e, &['.', '/', '-']) || re_versionish().is_match(&text[..s]) {
            continue;
        }
        let a: u32 = m[1].parse().unwrap_or(0);
        let b: u32 = m[3].parse().unwrap_or(0);
        let (month, day) = if a > 12 { (b, a) } else { (a, b) };
        if let Some(d) = valid(m[5].parse().unwrap_or(0), month, day) {
            candidates.push((s, e, d));
        }
    }
    for m in re_month_first().captures_iter(text) {
        let whole = m.get(0).unwrap();
        if let (Some(mo), Ok(day), Ok(year)) = (month_num(&m[1]), m[2].parse::<u32>(), m[3].parse::<i32>()) {
            if let Some(d) = valid(year, mo, day) {
                candidates.push((whole.start(), whole.end(), d));
            }
        }
    }
    for m in re_day_first().captures_iter(text) {
        let whole = m.get(0).unwrap();
        if let (Ok(day), Some(mo), Ok(year)) = (m[1].parse::<u32>(), month_num(&m[2]), m[3].parse::<i32>()) {
            if let Some(d) = valid(year, mo, day) {
                candidates.push((whole.start(), whole.end(), d));
            }
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    candidates.into_iter().next().map(|(s, e, d)| (d, (s, e)))
}
