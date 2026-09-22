use sha2::{Digest, Sha256};

pub fn normalise(s: &str) -> String {
    let mut folded = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{2018}' | '\u{2019}' => folded.push('\''),
            '\u{201C}' | '\u{201D}' => folded.push('"'),
            '\u{2013}' | '\u{2014}' | '\u{2212}' => folded.push('-'),
            '\u{2026}' => folded.push_str("..."),
            '\u{00A0}' => folded.push(' '),
            _ => folded.push(c),
        }
    }
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn digest_bytes(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}

pub fn digest_text(t: &str) -> String {
    digest_bytes(t.as_bytes())
}

pub fn chunk_id(text: &str) -> String {
    digest_text(&normalise(text))[..16].to_string()
}

pub fn doc_id(bytes: &[u8]) -> String {
    digest_bytes(bytes)[..16].to_string()
}
