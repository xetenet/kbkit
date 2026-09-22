use kbkit::chunk::{chunk_blocks, CHUNK_MAX};
use kbkit::reader::Block;

fn block(i: usize, text: String) -> Block {
    Block { i, text, page: 1, section: None, kind: "text".into() }
}

fn sentence(tag: &str, len: usize) -> String {
    let body = format!("{tag} ").repeat(len);
    let mut s: String = body.chars().take(len.saturating_sub(2)).collect();
    s.push_str(". ");
    s
}

fn every_sentence_kept(sentences: &[String], chunks: &[String]) {
    for s in sentences {
        let probe: String = s.trim().chars().take(30).collect();
        assert!(chunks.iter().any(|c| c.contains(&probe)), "a sentence starting {probe:?} is in no chunk");
    }
}

#[test]
fn short_tail_after_a_huge_sentence_is_kept() {
    let s = vec![sentence("alpha", 50), sentence("bravo", 3300), sentence("charlie", 150)];
    let out = chunk_blocks(&[block(0, s.concat())]);
    let texts: Vec<String> = out.iter().map(|c| c.text.clone()).collect();
    every_sentence_kept(&s, &texts);
    assert!(texts.iter().all(|t| t.chars().count() <= CHUNK_MAX));
}

#[test]
fn two_large_sentences_never_exceed_the_maximum() {
    let s = vec![sentence("delta", 1800), sentence("echo", 1800), sentence("foxtrot", 1800)];
    let out = chunk_blocks(&[block(0, s.concat())]);
    let texts: Vec<String> = out.iter().map(|c| c.text.clone()).collect();
    assert!(texts.iter().all(|t| t.chars().count() <= CHUNK_MAX), "{:?}", texts.iter().map(|t| t.chars().count()).collect::<Vec<_>>());
    every_sentence_kept(&s, &texts);
}

#[test]
fn no_chunk_is_only_the_overlap_sentence() {
    let s: Vec<String> = (0..9).map(|i| sentence(&format!("s{i}"), 400)).collect();
    let out = chunk_blocks(&[block(0, s.concat())]);
    let texts: Vec<String> = out.iter().map(|c| c.text.clone()).collect();
    for (a, b) in texts.iter().zip(texts.iter().skip(1)) {
        assert!(!a.contains(b.trim()), "a later chunk is wholly contained in the one before it");
    }
    every_sentence_kept(&s, &texts);
}

#[test]
fn packed_chunk_after_an_oversized_block_names_its_own_block() {
    let big = sentence("golf", 3500);
    let small = "A short paragraph that follows the oversized block and is long enough to be kept as its own passage in the index.".repeat(3);
    let out = chunk_blocks(&[block(0, "Intro paragraph that is long enough to stand on its own as a chunk of text in the index for this test.".repeat(3)), block(1, big), block(2, small.clone())]);
    let last = out.last().unwrap();
    assert!(last.text.starts_with(&small[..40]));
    assert_eq!(last.meta.block, 2);
}
