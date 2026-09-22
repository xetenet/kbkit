use crate::reader::Block;

pub const CHUNK_TARGET: usize = 2800;
pub const CHUNK_MAX: usize = 3400;
pub const CHUNK_MIN: usize = 200;
pub const OVERLAP_SENTENCES: usize = 1;

const SENT_END: &[&str] = &[". ", "! ", "? ", ".\n", "!\n", "?\n", "\u{3002}", "\u{FF01}", "\u{FF1F}"];

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Structural,
    Sentence,
    Fixed,
}

impl Tier {
    pub fn name(&self) -> &'static str {
        match self {
            Tier::Structural => "structural",
            Tier::Sentence => "sentence",
            Tier::Fixed => "fixed",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ChunkMeta {
    pub block: usize,
    pub page: usize,
    pub section: Option<String>,
    pub block_kind: String,
}

#[derive(Clone, Debug)]
pub struct ChunkOut {
    pub text: String,
    pub meta: ChunkMeta,
    pub tier: Tier,
}

fn meta_of(b: &Block) -> ChunkMeta {
    ChunkMeta { block: b.i, page: b.page, section: b.section.clone(), block_kind: b.kind.clone() }
}

fn sentence_spans(chars: &[char]) -> Vec<(usize, usize)> {
    let ends: Vec<Vec<char>> = SENT_END.iter().map(|e| e.chars().collect()).collect();
    let mut spans = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        let mut matched = false;
        for e in &ends {
            if chars[i..].starts_with(e) {
                i += e.len();
                spans.push((start, i));
                start = i;
                matched = true;
                break;
            }
        }
        if !matched {
            i += 1;
        }
    }
    if start < chars.len() {
        spans.push((start, chars.len()));
    }
    spans
}

fn slice(chars: &[char], a: usize, z: usize) -> String {
    chars[a..z.min(chars.len())].iter().collect()
}

fn fixed_cuts(chars: &[char], meta: &ChunkMeta, out: &mut Vec<ChunkOut>) {
    let mut s = 0;
    while s < chars.len() {
        out.push(ChunkOut { text: slice(chars, s, s + CHUNK_MAX), meta: meta.clone(), tier: Tier::Fixed });
        s += CHUNK_TARGET;
    }
}

pub fn chunk_blocks(blocks: &[Block]) -> Vec<ChunkOut> {
    let mut out: Vec<ChunkOut> = Vec::new();
    let mut buf: Vec<String> = Vec::new();
    let mut buf_len = 0usize;
    let mut meta: Option<ChunkMeta> = None;
    let mut tier = Tier::Structural;
    for b in blocks {
        let chars: Vec<char> = b.text.chars().collect();
        if chars.len() > CHUNK_MAX {
            if !buf.is_empty() {
                out.push(ChunkOut { text: buf.join("\n\n"), meta: meta.clone().unwrap(), tier: tier.clone() });
                buf.clear();
                buf_len = 0;
            }
            meta = None;
            let spans = sentence_spans(&chars);
            if spans.len() <= 1 {
                tier = Tier::Fixed;
                fixed_cuts(&chars, &meta_of(b), &mut out);
                continue;
            }
            tier = std::cmp::max(tier, Tier::Sentence);
            let mut cur: Vec<String> = Vec::new();
            let mut cur_len = 0usize;
            let mut fresh = 0usize;
            for (a, z) in spans {
                let seg_len = z - a;
                if seg_len > CHUNK_MAX {
                    if fresh > 0 && cur_len >= CHUNK_MIN {
                        out.push(ChunkOut { text: cur.concat(), meta: meta_of(b), tier: Tier::Sentence });
                    }
                    cur.clear();
                    cur_len = 0;
                    fresh = 0;
                    tier = Tier::Fixed;
                    fixed_cuts(&chars[a..z], &meta_of(b), &mut out);
                    continue;
                }
                if !cur.is_empty() && cur_len + seg_len > CHUNK_MAX {
                    if fresh > 0 {
                        out.push(ChunkOut { text: cur.concat(), meta: meta_of(b), tier: Tier::Sentence });
                    }
                    let keep = cur.len().saturating_sub(OVERLAP_SENTENCES);
                    cur.drain(..keep);
                    cur_len = cur.iter().map(|s| s.chars().count()).sum();
                    fresh = 0;
                    if cur_len + seg_len > CHUNK_MAX {
                        let room = CHUNK_MAX - seg_len;
                        let kept: String = {
                            let all: Vec<char> = cur.concat().chars().collect();
                            all[all.len().saturating_sub(room)..].iter().collect()
                        };
                        cur = if kept.is_empty() { Vec::new() } else { vec![kept] };
                        cur_len = cur.iter().map(|s| s.chars().count()).sum();
                    }
                }
                cur.push(slice(&chars, a, z));
                cur_len += seg_len;
                fresh += 1;
                if cur_len >= CHUNK_TARGET {
                    out.push(ChunkOut { text: cur.concat(), meta: meta_of(b), tier: Tier::Sentence });
                    let keep = cur.len().saturating_sub(OVERLAP_SENTENCES);
                    cur.drain(..keep);
                    cur_len = cur.iter().map(|s| s.chars().count()).sum();
                    fresh = 0;
                }
            }
            if fresh > 0 && cur_len >= CHUNK_MIN {
                out.push(ChunkOut { text: cur.concat(), meta: meta_of(b), tier: Tier::Sentence });
            }
            continue;
        }
        if meta.is_none() {
            meta = Some(meta_of(b));
        }
        if buf_len + chars.len() > CHUNK_TARGET && !buf.is_empty() {
            out.push(ChunkOut { text: buf.join("\n\n"), meta: meta.clone().unwrap(), tier: tier.clone() });
            buf.clear();
            buf_len = 0;
            meta = Some(meta_of(b));
        }
        buf.push(b.text.clone());
        buf_len += chars.len();
    }
    if !buf.is_empty() {
        out.push(ChunkOut { text: buf.join("\n\n"), meta: meta.clone().unwrap(), tier: tier.clone() });
    }
    let kept: Vec<ChunkOut> = out.iter().filter(|c| c.text.trim().chars().count() >= CHUNK_MIN).cloned().collect();
    if kept.is_empty() && !out.is_empty() {
        let whole = out.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join("\n\n").trim().to_string();
        if !whole.is_empty() {
            return vec![ChunkOut { text: whole, meta: out[0].meta.clone(), tier: out[0].tier.clone() }];
        }
    }
    kept
}
