use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

use kbkit::bm25::{tokenise, Bm25};
use kbkit::chunk::chunk_blocks;
use kbkit::fusion::rrf;
use kbkit::ignore::IgnoreRules;
use kbkit::kbtypes::{chunk_id, normalise};
use kbkit::reader::{blocks_from_pages, can_handle_text, decode, Block};

const TOL: f64 = 1e-9;

fn golden(name: &str) -> Value {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let prov: Value = fs::read(dir.join("PROVENANCE.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let p = dir.join(name);
    serde_json::from_slice(&fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap_or_else(|e| panic!("{} (fixtures from kbforge {} generated {}): {e}", p.display(), prov["kbforge_commit"], prov["generated"]))
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

fn ranking(v: &Value) -> Vec<(String, f64)> {
    v.as_array().unwrap().iter().map(|p| (p[0].as_str().unwrap().to_string(), p[1].as_f64().unwrap())).collect()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= TOL * (1.0 + a.abs().max(b.abs()))
}

#[test]
fn tokenise_matches_kbforge() {
    for case in golden("tokenise.json").as_array().unwrap() {
        let input = case["in"].as_str().unwrap();
        assert_eq!(tokenise(input), strs(&case["out"]), "tokenise({input:?})");
    }
}

#[test]
fn normalise_and_chunk_id_match_kbforge() {
    for case in golden("normalise.json").as_array().unwrap() {
        let input = case["in"].as_str().unwrap();
        assert_eq!(normalise(input), case["norm"].as_str().unwrap(), "normalise({input:?})");
        assert_eq!(chunk_id(input), case["chunk_id"].as_str().unwrap(), "chunk_id({input:?})");
    }
}

#[test]
fn bm25_matches_kbforge() {
    let g = golden("bm25.json");
    let mut b = Bm25::default();
    for pair in g["corpus"].as_array().unwrap() {
        b.add(pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
    }
    let s = b.stats();
    assert_eq!(s.n as u64, g["stats"]["N"].as_u64().unwrap());
    assert!(close(s.avgdl, g["stats"]["avgdl"].as_f64().unwrap()));
    assert_eq!(s.vocab as u64, g["stats"]["vocab"].as_u64().unwrap());
    assert_eq!(s.tokens as u64, g["stats"]["tokens"].as_u64().unwrap());
    assert_eq!(s.postings as u64, g["stats"]["postings"].as_u64().unwrap());
    for (term, idf) in g["idf"].as_object().unwrap() {
        assert!(close(b.idf(term), idf.as_f64().unwrap()), "idf({term})");
    }
    for q in g["queries"].as_array().unwrap() {
        let query = q["q"].as_str().unwrap();
        let got = b.search(query, q["k"].as_u64().unwrap() as usize);
        let want = ranking(&q["out"]);
        assert_eq!(got.len(), want.len(), "search({query:?}) length");
        for (g, w) in got.iter().zip(&want) {
            assert_eq!(g.0, w.0, "search({query:?}) order");
            assert!(close(g.1, w.1), "search({query:?}) score {} vs {}", g.1, w.1);
        }
    }
}

#[test]
fn rrf_matches_kbforge() {
    for case in golden("rrf.json").as_array().unwrap() {
        let rankings: Vec<Vec<(String, f64)>> = case["rankings"].as_array().unwrap().iter().map(ranking).collect();
        let k = case["k"].as_u64().unwrap() as usize;
        let weights: Option<Vec<f64>> = case["weights"].as_array().map(|a| a.iter().map(|x| x.as_f64().unwrap()).collect());
        let got = rrf(&rankings, k, weights.as_deref());
        let want = ranking(&case["out"]);
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(&want) {
            assert_eq!(g.0, w.0, "rrf order for {case}");
            assert!(close(g.1, w.1), "rrf score {} vs {}", g.1, w.1);
        }
    }
}

fn block_from(v: &Value) -> Block {
    Block {
        i: v["i"].as_u64().unwrap() as usize,
        text: v["text"].as_str().unwrap().to_string(),
        page: v["page"].as_u64().unwrap() as usize,
        section: v["section"].as_str().map(|s| s.to_string()),
        kind: v["kind"].as_str().unwrap_or("text").to_string(),
    }
}

#[test]
fn chunker_matches_kbforge() {
    let g = golden("chunk.json");
    assert_eq!(kbkit::chunk::CHUNK_TARGET as u64, g["constants"]["target"].as_u64().unwrap());
    assert_eq!(kbkit::chunk::CHUNK_MAX as u64, g["constants"]["max"].as_u64().unwrap());
    assert_eq!(kbkit::chunk::CHUNK_MIN as u64, g["constants"]["min"].as_u64().unwrap());
    for (name, case) in g["cases"].as_object().unwrap() {
        let blocks: Vec<Block> = case["blocks"].as_array().unwrap().iter().map(block_from).collect();
        let got = chunk_blocks(&blocks);
        let want = case["out"].as_array().unwrap();
        assert_eq!(got.len(), want.len(), "case {name}: chunk count");
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            assert_eq!(g.text, w["text"].as_str().unwrap(), "case {name} chunk {i} text");
            assert_eq!(g.tier.name(), w["tier"].as_str().unwrap(), "case {name} chunk {i} tier");
            let expected = blocks
                .iter()
                .find(|b| !b.text.is_empty() && (g.text == b.text || g.text.starts_with(&format!("{}\n\n", b.text))))
                .or_else(|| blocks.iter().find(|b| !b.text.is_empty() && b.text.contains(g.text.as_str())))
                .map(|b| b.i as u64);
            let kbf_block = w["meta"]["block"].as_u64().unwrap();
            if expected == Some(kbf_block) {
                assert_eq!(g.meta.block as u64, kbf_block, "case {name} chunk {i} block");
                assert_eq!(g.meta.page as u64, w["meta"]["page"].as_u64().unwrap(), "case {name} chunk {i} page");
                assert_eq!(g.meta.section.as_deref(), w["meta"]["section"].as_str(), "case {name} chunk {i} section");
            } else {
                assert_eq!(Some(g.meta.block as u64), expected, "case {name} chunk {i}: kbforge carries a stale block {kbf_block}; kbkit must name the block the chunk's text starts in");
                let b = blocks.iter().find(|b| b.i == g.meta.block).unwrap();
                assert_eq!(g.meta.page, b.page, "case {name} chunk {i} page follows its block");
                assert_eq!(g.meta.section, b.section, "case {name} chunk {i} section follows its block");
            }
            assert!(g.text.chars().count() <= kbkit::chunk::CHUNK_MAX, "case {name} chunk {i} exceeds CHUNK_MAX");
        }
    }
}

#[test]
fn blocks_match_kbforge() {
    let g = golden("blocks.json");
    let pages: Vec<String> = g["md"].as_str().unwrap().split('\x0c').map(|s| s.to_string()).collect();
    let (blocks, stats) = blocks_from_pages(&pages, "text");
    let want = g["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), want.len(), "block count");
    for (b, w) in blocks.iter().zip(want) {
        assert_eq!(b.text, w["text"].as_str().unwrap());
        assert_eq!(b.page as u64, w["page"].as_u64().unwrap());
        assert_eq!(b.section.as_deref(), w["section"].as_str());
        assert_eq!(b.kind, w["kind"].as_str().unwrap());
    }
    let ws = &g["stats"];
    assert_eq!(stats.blocks as u64, ws["blocks"].as_u64().unwrap());
    assert_eq!(stats.chars as u64, ws["chars"].as_u64().unwrap());
    assert_eq!(stats.index_blocks_dropped as u64, ws["index_blocks_dropped"].as_u64().unwrap());
    assert_eq!(stats.short_blocks_dropped as u64, ws["short_blocks_dropped"].as_u64().unwrap());
    assert_eq!(stats.prose_blocks as u64, ws["prose_blocks"].as_u64().unwrap());
    assert!(close(stats.prose_ratio, ws["prose_ratio"].as_f64().unwrap()));
    assert_eq!(stats.looks_like_prose, ws["looks_like_prose"].as_bool().unwrap());
    assert_eq!(stats.dropped_fragments, strs(&ws["dropped_fragments"]));
    let want_warn: Vec<String> = strs(&ws["warnings"]).iter().map(|w| w.split(':').next().unwrap().to_string()).collect();
    let got_warn: Vec<String> = stats.warnings.iter().map(|w| w.split(':').next().unwrap().to_string()).collect();
    assert_eq!(got_warn, want_warn);
    let (tiny, tstats) = blocks_from_pages(&["Tiny.\n\nMemo.".to_string()], "text");
    let tw = g["tiny"]["blocks"].as_array().unwrap();
    assert_eq!(tiny.len(), tw.len());
    assert_eq!(tiny[0].text, tw[0]["text"].as_str().unwrap());
    let want_tw: Vec<String> = strs(&g["tiny"]["warnings"]).iter().map(|w| w.split(':').next().unwrap().to_string()).collect();
    let got_tw: Vec<String> = tstats.warnings.iter().map(|w| w.split(':').next().unwrap().to_string()).collect();
    assert_eq!(got_tw, want_tw);
}

#[test]
fn decode_and_sniff_match_kbforge() {
    for case in golden("decode.json").as_array().unwrap() {
        if let Some(bytes) = case["bytes"].as_array() {
            let raw: Vec<u8> = bytes.iter().map(|b| b.as_u64().unwrap() as u8).collect();
            assert_eq!(decode(&raw), case["out"].as_str().unwrap(), "{}", case["note"]);
        } else {
            let sample = case["sample"].as_str().unwrap();
            let raw: Vec<u8> = match sample {
                "b%PDF-1.4" => b"%PDF-1.4".to_vec(),
                "nul" => b"abc\x00def".to_vec(),
                "empty" => vec![],
                "plain" => b"plain text here".to_vec(),
                "cp1252" => vec![0x63, 0x61, 0x66, 0xe9, 0x20, 0x6e, 0x61, 0xef, 0x76, 0x65],
                other => panic!("unknown sample {other}"),
            };
            assert_eq!(can_handle_text(&raw), case["can_handle"].as_bool().unwrap(), "can_handle {sample}");
        }
    }
}

#[test]
fn focus_grammar_matches_kbforge() {
    use kbkit::focus::{field_values, matches, parse_query};
    let g = golden("focus.json");
    for case in g["parse"].as_array().unwrap() {
        let q = case["q"].as_str().unwrap();
        let (clean, cons) = parse_query(q);
        assert_eq!(clean, case["clean"].as_str().unwrap(), "clean for {q:?}");
        let specs: Vec<String> = cons.iter().map(|c| c.spec()).collect();
        assert_eq!(specs, strs(&case["constraints"]), "constraints for {q:?}");
    }
    let meta = &g["meta"];
    for (field, want) in g["field_values"].as_object().unwrap() {
        assert_eq!(field_values(meta, field), strs(want), "field_values({field})");
    }
    for case in g["matches"].as_array().unwrap() {
        let q = case["q"].as_str().unwrap();
        let (_, cons) = parse_query(q);
        let got = matches(meta, &cons, None).unwrap();
        assert_eq!(got, case["ok"].as_bool().unwrap(), "matches({q:?})");
    }
}

#[test]
fn date_extraction_matches_kbforge() {
    use kbkit::dates::extract_date;
    for case in golden("dates.json").as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let got = extract_date(text);
        let want = &case["out"];
        if want[0].is_null() {
            assert!(got.is_none(), "expected no date in {text:?}, got {got:?}");
        } else {
            let (iso, (s, e)) = got.unwrap_or_else(|| panic!("expected a date in {text:?}"));
            assert_eq!(iso, want[0].as_str().unwrap(), "date in {text:?}");
            let ws = want[1][0].as_u64().unwrap() as usize;
            let we = want[1][1].as_u64().unwrap() as usize;
            let by_chars = (text[..s].chars().count(), text[..e].chars().count());
            assert_eq!(by_chars, (ws, we), "span in {text:?}");
        }
    }
}

#[test]
fn merkle_log_matches_kbforge() {
    use kbkit::mlog::MerkleLog;
    let g = golden("mlog.json");
    let cfg = g["config_hash"].as_str().unwrap();
    let td: PathBuf = std::env::temp_dir().join(format!("kbkit-mlog-golden-{}", std::process::id()));
    let _ = fs::remove_dir_all(&td);
    fs::create_dir_all(&td).unwrap();
    let mut log = MerkleLog::open(&td.join("log.jsonl")).unwrap();
    for e in g["entries"].as_array().unwrap() {
        let got = log.append_with(e["kind"].as_str().unwrap(), &e["payload"], cfg, e["wall_time"].as_i64().unwrap(), e["mono"].as_i64().unwrap()).unwrap();
        assert_eq!(got.payload_hash, e["payload_hash"].as_str().unwrap(), "payload hash seq {}", e["seq"]);
        assert_eq!(got.entry_hash, e["entry_hash"].as_str().unwrap(), "entry hash seq {}", e["seq"]);
    }
    assert_eq!(log.size() as u64, g["size"].as_u64().unwrap());
    assert_eq!(log.root(), g["root"].as_str().unwrap());
    assert_eq!(log.inclusion_proof(1).unwrap(), strs(&g["proof_seq1"]));
    assert_eq!(log.inclusion_proof(3).unwrap(), strs(&g["proof_seq3"]));
    let reopened = MerkleLog::open(&td.join("log.jsonl")).unwrap();
    assert_eq!(reopened.verify().unwrap().1, g["root"].as_str().unwrap());
    let _ = fs::remove_dir_all(&td);
}

#[test]
fn ignore_rules_match_kbforge() {
    let g = golden("ignore.json");
    let td: PathBuf = std::env::temp_dir().join(format!("kbkit-ignore-golden-{}", std::process::id()));
    let _ = fs::remove_dir_all(&td);
    for d in ["docs/sub", "build", "node_modules/x", "keep/inner"] {
        fs::create_dir_all(td.join(d)).unwrap();
    }
    fs::write(td.join(".kbignore"), g["root_kbignore"].as_str().unwrap()).unwrap();
    fs::write(td.join("docs/.kbignore"), g["docs_kbignore"].as_str().unwrap()).unwrap();
    let mut rules = IgnoreRules::load(&td, true).unwrap();
    let mut mismatches: Vec<String> = Vec::new();
    for case in g["decisions"].as_array().unwrap() {
        let path = case["path"].as_str().unwrap();
        let is_dir = case["is_dir"].as_bool().unwrap();
        let d = rules.decide(path, is_dir);
        let want_file = case["file"].as_str();
        let file_ok = match (want_file, d.file.as_deref()) {
            (None, None) => true,
            (Some(w), Some(got)) if w.ends_with("<built-in>") => got == "<built-in>",
            (Some(w), Some(got)) => got.replace('\\', "/").ends_with(w),
            _ => false,
        };
        let kind_ok = if case["rule"].is_null() { d.kind.is_none() } else { d.kind.as_deref() == case["kind"].as_str() };
        let ok = d.excluded == case["excluded"].as_bool().unwrap()
            && kind_ok
            && d.rule.as_deref() == case["rule"].as_str()
            && d.line.map(|l| l as u64) == case["line"].as_u64()
            && file_ok
            && rules.is_privileged(path, is_dir) == case["privileged"].as_bool().unwrap();
        let want_prefix = case["explain"].as_str().unwrap().split(' ').take(2).collect::<Vec<_>>().join(" ");
        let got_prefix = rules.explain(path, is_dir).split(' ').take(2).collect::<Vec<_>>().join(" ");
        if !ok || want_prefix != got_prefix {
            mismatches.push(format!("{path} dir={is_dir}: got {:?} want {}", d, case));
        }
    }
    let _ = fs::remove_dir_all(&td);
    assert!(mismatches.is_empty(), "ignore mismatches:\n{}", mismatches.join("\n"));
}
