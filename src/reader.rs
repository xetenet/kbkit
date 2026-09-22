use regex::Regex;
use std::sync::OnceLock;

pub const SNIFF_BYTES: usize = 8192;
pub const MIN_BLOCK: usize = 80;
pub const MIN_PROSE_WORDS: usize = 40;
pub const BLOCK_PROSE_MIN_WORDS: usize = 12;
pub const MIN_SENTENCE_DENSITY: f64 = 0.01;
pub const MAX_WORDS_PER_SENTENCE: f64 = 80.0;
pub const MAX_PAGES: usize = 10_000;

const BINARY_MAGIC: &[&[u8]] = &[
    b"%PDF", b"PK\x03\x04", b"\x7fELF", b"MZ", b"\x89PNG", b"GIF8", b"\xff\xd8\xff",
    b"\x1f\x8b", b"BZh", b"\xfd7zXZ", b"OggS", b"RIFF", b"SQLite format 3", b"\xd0\xcf\x11\xe0",
];

const CP1252_HIGH: [char; 32] = [
    '\u{20AC}', '\u{FFFD}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{FFFD}', '\u{017D}', '\u{FFFD}',
    '\u{FFFD}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{FFFD}', '\u{017E}', '\u{0178}',
];

#[derive(Clone, Debug)]
pub struct Block {
    pub i: usize,
    pub text: String,
    pub page: usize,
    pub section: Option<String>,
    pub kind: String,
}

#[derive(Clone, Debug, Default)]
pub struct ProseMetrics {
    pub words: usize,
    pub sentences: usize,
    pub density: f64,
    pub words_per_sentence: f64,
}

#[derive(Clone, Debug, Default)]
pub struct ParseStats {
    pub kind: String,
    pub pages: usize,
    pub blocks: usize,
    pub chars: usize,
    pub index_blocks_dropped: usize,
    pub short_blocks_dropped: usize,
    pub prose_blocks: usize,
    pub prose_ratio: f64,
    pub looks_like_prose: bool,
    pub warnings: Vec<String>,
    pub dropped_fragments: Vec<String>,
    pub prose_metrics: ProseMetrics,
}

macro_rules! static_re {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static CELL: OnceLock<Regex> = OnceLock::new();
            CELL.get_or_init(|| Regex::new($pat).unwrap())
        }
    };
}

static_re!(re_spaces, r"[ \t]+");
static_re!(re_hyphen_break, r"(\w)-\n(\w)");
static_re!(re_page_num, r"(?i)^\s*(?:page\s+)?[ivxlcdm\d]{1,6}\s*$");
static_re!(re_index_line, r"^.{3,60}?[.,]?\s+\d+(?:\s*[,\x{2013}-]\s*\d+)*\s*$");
static_re!(re_heading, r"^(#{1,3}) +(.+)$");
static_re!(re_sent_end, "[.!?][\"'\u{2019}\u{201D})\\]]?(?:\\s|$)");
static_re!(re_para_split, r"\n\s*\n");
static_re!(re_htmlish, r"(?i)<(?:!doctype\s+html|html|head|body|meta|title|div|p|span|a|script|link)\b");
static_re!(re_tag, r"(?s)<[^>]+>");
static_re!(re_script, r"(?is)<(?:script|style)\b.*?</(?:script|style)\s*>");
static_re!(re_html_heading, r"(?is)<h([1-6])\b[^>]*>(.*?)</h[1-6]\s*>");
static_re!(re_html_break, r"(?i)</(?:p|div|li|tr|blockquote|pre|section|article)\s*>|<br\s*/?>");

pub fn decode(raw: &[u8]) -> String {
    match std::str::from_utf8(raw) {
        Ok(s) => s.to_string(),
        Err(_) => raw
            .iter()
            .map(|&b| match b {
                0x80..=0x9F => CP1252_HIGH[(b - 0x80) as usize],
                _ => b as char,
            })
            .collect(),
    }
}

pub fn can_handle_text(sample: &[u8]) -> bool {
    if sample.is_empty() {
        return true;
    }
    if BINARY_MAGIC.iter().any(|m| sample.starts_with(m)) || sample.contains(&0u8) {
        return false;
    }
    let s = decode(sample);
    let bad = s.chars().filter(|&c| c == '\u{FFFD}' || ((c as u32) < 32 && !"\t\n\r\x0c".contains(c))).count();
    bad <= std::cmp::max(4, (s.chars().count() as f64 * 0.05) as usize)
}

pub fn looks_like_html(sample: &str) -> bool {
    let head: String = sample.chars().take(4000).collect();
    re_htmlish().is_match(&head) && head.matches('<').count() > 8
}

pub fn strip_html(h: &str) -> String {
    let s = re_script().replace_all(h, "");
    let s = re_html_heading().replace_all(&s, |c: &regex::Captures| {
        let level: usize = c[1].parse().unwrap_or(1);
        format!("\n\n{} {}\n\n", "#".repeat(level), &c[2])
    });
    let s = re_html_break().replace_all(&s, "\n\n");
    let s = re_tag().replace_all(&s, "");
    s.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'")
}

fn clean(text: &str) -> String {
    let t = text.replace("\r\n", "\n").replace('\r', "\n").replace('\u{00AD}', "");
    re_spaces().replace_all(&t, " ").into_owned()
}

fn dehyphenate(text: &str) -> String {
    re_hyphen_break().replace_all(text, "$1$2").into_owned()
}

fn looks_like_index(block: &str) -> bool {
    let lines: Vec<&str> = block.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    if lines.len() < 3 {
        return false;
    }
    let hits = lines.iter().filter(|l| re_index_line().is_match(l)).count();
    hits >= std::cmp::max(3, (lines.len() as f64 * 0.6) as usize)
}

pub fn prose_metrics(text: &str) -> ProseMetrics {
    let words = text.split_whitespace().count();
    let sentences = re_sent_end().find_iter(text).count();
    ProseMetrics {
        words,
        sentences,
        density: if words > 0 { sentences as f64 / words as f64 } else { 0.0 },
        words_per_sentence: if sentences > 0 { words as f64 / sentences as f64 } else { f64::INFINITY },
    }
}

pub fn looks_like_prose(text: &str, min_words: usize) -> bool {
    let m = prose_metrics(text);
    m.words >= min_words && m.sentences >= 1 && m.density >= MIN_SENTENCE_DENSITY && m.words_per_sentence <= MAX_WORDS_PER_SENTENCE
}

pub fn blocks_from_pages(pages: &[String], kind: &str) -> (Vec<Block>, ParseStats) {
    let pages: Vec<String> = pages.iter().map(|p| clean(p)).collect();
    let mut out: Vec<Block> = Vec::new();
    let mut stats = ParseStats { kind: kind.to_string(), pages: pages.len(), ..Default::default() };
    let mut section: Option<String> = None;
    let mut short_kept: Vec<(String, usize)> = Vec::new();
    for (idx, page) in pages.iter().enumerate() {
        let pno = idx + 1;
        let page = dehyphenate(page);
        for para in re_para_split().split(&page) {
            let t = para.trim();
            if t.is_empty() {
                continue;
            }
            if re_page_num().is_match(t) {
                stats.short_blocks_dropped += 1;
                continue;
            }
            if looks_like_index(t) {
                stats.index_blocks_dropped += 1;
                continue;
            }
            if !t.contains('\n') {
                if let Some(c) = re_heading().captures(t) {
                    section = Some(c[2].trim().chars().take(90).collect());
                }
            }
            if t.chars().count() < MIN_BLOCK && !t.trim_start().starts_with('#') {
                stats.short_blocks_dropped += 1;
                short_kept.push((t.to_string(), pno));
                continue;
            }
            stats.chars += t.chars().count();
            if looks_like_prose(t, BLOCK_PROSE_MIN_WORDS) {
                stats.prose_blocks += 1;
            }
            out.push(Block { i: out.len(), text: t.to_string(), page: pno, section: section.clone(), kind: kind.to_string() });
        }
    }
    if out.is_empty() && !short_kept.is_empty() {
        let joined = short_kept.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("\n\n").trim().to_string();
        if !joined.is_empty() {
            out.push(Block { i: 0, text: joined, page: short_kept[0].1, section: None, kind: kind.to_string() });
            stats.short_blocks_dropped = 0;
            stats.warnings.push("whole_document_below_min_block".into());
        }
    }
    stats.dropped_fragments = short_kept.iter().map(|(t, _)| t.clone()).collect();
    stats.blocks = out.len();
    stats.prose_ratio = if out.is_empty() { 0.0 } else { stats.prose_blocks as f64 / out.len() as f64 };
    let joined = out.iter().map(|b| b.text.as_str()).collect::<Vec<_>>().join("\n\n");
    stats.looks_like_prose = looks_like_prose(&joined, MIN_PROSE_WORDS);
    stats.prose_metrics = prose_metrics(&joined);
    if out.is_empty() {
        stats.warnings.push("no_text_extracted".into());
    } else if !stats.looks_like_prose {
        stats.warnings.push(format!("not_prose: {} blocks, {:.0}% prose, {} sentence endings in {} words", out.len(), 100.0 * stats.prose_ratio, stats.prose_metrics.sentences, stats.prose_metrics.words));
    }
    (out, stats)
}

pub fn parse_text_bytes(raw: &[u8]) -> Result<(Vec<Block>, ParseStats), String> {
    let sample = &raw[..raw.len().min(SNIFF_BYTES)];
    if !can_handle_text(sample) {
        return Err("not text: binary magic, NUL bytes, or undecodable".into());
    }
    let text = decode(raw);
    if looks_like_html(&text) {
        return Ok(blocks_from_pages(&[strip_html(&text)], "html"));
    }
    if text.matches('\x0c').count() >= MAX_PAGES {
        return Err(format!("more than {MAX_PAGES} form-feed pages; not a document"));
    }
    let pages: Vec<String> = text.split('\x0c').map(|s| s.to_string()).collect();
    Ok(blocks_from_pages(&pages, "text"))
}
