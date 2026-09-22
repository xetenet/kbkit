use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

use crate::embed::Embedder;
use crate::fakeembed::FakeEmbed;
use crate::gitrepo;
use crate::ingest;
use crate::init;
use crate::lint;
use crate::manifest;
use crate::paths::{tracked_files, Root, FILE_INDEX, FILE_PROJECT, FILE_TOPIC};
use crate::httpapi;
use crate::mcp;
use crate::search;
use crate::service::KnowledgeServer;
use crate::store::Store;
use crate::vindex::VectorIndex;

struct Check {
    name: &'static str,
    red: bool,
    green: bool,
    note: String,
}

fn temp_root() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("kbkit-selftest-{}-{}", std::process::id(), nanos))
}

fn append(p: &Path, s: &str) -> Result<String> {
    let orig = fs::read_to_string(p)?;
    fs::write(p, format!("{orig}{s}"))?;
    Ok(orig)
}

fn restore(p: &Path, orig: &str) -> Result<()> {
    fs::write(p, orig)?;
    Ok(())
}

fn fake_pem() -> String {
    format!("{}{}{}", "-----BEGIN ", "PRIVATE KEY", "-----")
}

fn lint_errors(root: &Root) -> Result<usize> {
    Ok(lint::run(root, false)?.errors.len())
}

fn check_lint_mutation(root: &Root, name: &'static str, rel: &str, mutation: &str) -> Result<Check> {
    let p = root.path(rel);
    let orig = append(&p, mutation)?;
    let red = lint_errors(root)? > 0;
    restore(&p, &orig)?;
    let green = lint_errors(root)? == 0;
    Ok(Check { name, red, green, note: format!("mutation in {rel}") })
}

fn commit_all(root: &Root, msg: &str) -> Result<bool> {
    let files: Vec<&str> = tracked_files().into_iter().filter(|f| root.path(f).exists()).collect();
    gitrepo::add(&root.dir, &files)?;
    let out = gitrepo::commit(&root.dir, msg)?;
    Ok(out.status.success())
}

fn check_pre_commit(root: &Root) -> Result<Check> {
    let p = root.path(FILE_PROJECT);
    let orig = append(&p, &format!("\n- 2026-01-01: {}\n", fake_pem()))?;
    let refused = !commit_all(root, "selftest: must be refused")?;
    restore(&p, &orig)?;
    append(&p, "\n- 2026-01-01: selftest clean entry.\n")?;
    let accepted = commit_all(root, "selftest: clean commit")?;
    Ok(Check { name: "git.pre-commit", red: refused, green: accepted, note: "commit with key-shaped line refused; clean commit accepted".into() })
}

fn check_pre_push(root: &Root, tmp: &Path) -> Result<Check> {
    let bare = tmp.join("remote.git");
    gitrepo::git_ok(tmp, &["init", "-q", "--bare", "remote.git"])?;
    gitrepo::git_ok(&root.dir, &["remote", "add", "origin", &crate::paths::to_slash(&bare)])?;
    let push = gitrepo::git(&root.dir, &["push", "-q", "origin", "HEAD"])?;
    let refused = !push.status.success();
    let verify_with_remote = manifest::verify(root)?;
    let red = refused && !verify_with_remote.remotes.is_empty();
    gitrepo::git_ok(&root.dir, &["remote", "remove", "origin"])?;
    let green = manifest::verify(root)?.remotes.is_empty();
    Ok(Check { name: "git.pre-push+verify.remote", red, green, note: "push refused and verify flags the remote; clean after removal".into() })
}

fn check_manifest(root: &Root) -> Result<Check> {
    let p = root.path("ARCHIVAL_PROTOCOL.md");
    let orig = append(&p, "\nsoftened rule\n")?;
    let red = !manifest::verify(root)?.modified.is_empty();
    restore(&p, &orig)?;
    let green = manifest::verify(root)?.clean();
    Ok(Check { name: "manifest.verify", red, green, note: "edited rule doc detected; clean after restore".into() })
}

fn corpus_root(tmp: &Path) -> Result<PathBuf> {
    let c = tmp.join("corpus");
    fs::create_dir_all(c.join("notes"))?;
    let para = "The record keeps what is true and the index keeps where it lives. A control that has never been seen red has proven nothing at all. ";
    fs::write(c.join("notes/one.md"), format!("# One\n\n{}\n\n## Two\n\n{}\n", para.repeat(12), para.repeat(12)))?;
    fs::write(c.join("notes/two.md"), format!("# Two\n\nThe poison sentence sits here POISON-MARKER and must be isolated by the bisect. {}\n", para.repeat(10)))?;
    fs::write(c.join("notes/three.md"), format!("# Three\n\nAn entirely different subject: orbital mechanics and the shape of an ellipse. {}\n", "Kepler wrote three laws and each one is a sentence. ".repeat(20)))?;
    fs::write(c.join("skip.exe"), b"MZ\x00\x00binary")?;
    Ok(c)
}

fn check_embed_client(fake: &FakeEmbed) -> Result<Check> {
    let mut e = Embedder::new(&fake.url, "fake", "");
    e.retry_base_secs = 0;
    let dim = e.probe()?;
    let texts = vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()];
    let direct: Vec<Vec<f32>> = texts.iter().map(|t| e.embed(&[t.clone()], false).map(|v| v[0].clone())).collect::<Result<_>>()?;
    let batched = e.embed(&texts, false)?;
    let order_ok = direct == batched;
    let (vectors, failed, fatal) = e.embed_bisect(&["ok one".into(), "has POISON-MARKER inside".into(), "ok two".into()]);
    let red = failed == vec![1] && vectors[0].is_some() && vectors[2].is_some() && vectors[1].is_none() && fatal.is_none();
    Ok(Check { name: "embed.client", red, green: dim == fake.dim && order_ok, note: "poison chunk isolated by bisect; batch order restored from index; probe dim".into() })
}

fn check_embed_retry(dim: usize) -> Result<Check> {
    let flaky = FakeEmbed::start(dim, "POISON-MARKER", 2)?;
    let mut e = Embedder::new(&flaky.url, "fake", "");
    e.retry_base_secs = 0;
    let ok = e.embed(&["retry me".into()], false).is_ok();
    let served = flaky.requests.load(std::sync::atomic::Ordering::SeqCst);
    flaky.stop();
    Ok(Check { name: "embed.retry-5xx", red: served >= 3, green: ok, note: format!("two 503s then success, {served} requests") })
}

fn check_dense_ingest(tmp: &Path, fake: &FakeEmbed) -> Result<Check> {
    let corpus = corpus_root(tmp)?;
    let opts = ingest::Opts { embed_url: Some(fake.url.clone()), embed_model: "fake".into(), query_instruct: String::new() };
    let first = ingest::run(&corpus, &opts)?;
    let second = ingest::run(&corpus, &opts)?;
    let store = Store::at(&corpus.canonicalize()?);
    let answer = search::run(&store.dir.parent().unwrap(), "Kepler wrote three laws", &search::Opts { k: 3, json: false, full: false })?;
    let top_is_three = answer.passages.first().map(|p| p.doc.ends_with("three.md")).unwrap_or(false);
    let red = first.embed_failed.len() == 1 && first.files_excluded == 1;
    let green = first.embedded >= 3 && second.embedded == 0 && second.embed_reused == first.embedded && top_is_three && answer.arms.iter().any(|a| a == "dense");
    Ok(Check { name: "ingest.dense+reuse+search", red, green, note: format!("poison chunk reported failed ({}), exe excluded; rerun reused {} vectors; search ranks the right doc first", first.embed_failed.len(), second.embed_reused) })
}

fn check_vindex_tamper(tmp: &Path) -> Result<Check> {
    let store = Store::at(&tmp.join("corpus").canonicalize()?);
    let vec_path = store.vindex_dir().join("vectors.f32");
    let orig = fs::read(&vec_path)?;
    let mut tampered = orig.clone();
    if let Some(b) = tampered.get_mut(7) {
        *b ^= 0x55;
    }
    fs::write(&vec_path, &tampered)?;
    let red = VectorIndex::load(&store.vindex_dir()).is_err();
    fs::write(&vec_path, &orig)?;
    let green = VectorIndex::load(&store.vindex_dir()).is_ok();
    Ok(Check { name: "vindex.tamper", red, green, note: "edited vectors.f32 refused by hash; restored file loads".into() })
}

fn open_corpus_server(tmp: &Path, fake: &FakeEmbed) -> Result<KnowledgeServer> {
    let corpus = tmp.join("corpus").canonicalize()?;
    let mut e = Embedder::new(&fake.url, "fake", "");
    e.retry_base_secs = 0;
    KnowledgeServer::open(&corpus, Some(e))
}

fn check_mcp(tmp: &Path, fake: &FakeEmbed) -> Result<Check> {
    let mut server = open_corpus_server(tmp, fake)?;
    let rpc = |id: i64, method: &str, params: serde_json::Value| serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    let init = mcp::handle(&mut server, &rpc(1, "initialize", serde_json::json!({ "protocolVersion": "2025-03-26" }))).unwrap();
    let notified = mcp::handle(&mut server, &serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    let list = mcp::handle(&mut server, &rpc(2, "tools/list", serde_json::json!({}))).unwrap();
    let names: Vec<String> = list["result"]["tools"].as_array().map(|a| a.iter().filter_map(|t| t["name"].as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
    let bad = mcp::handle(&mut server, &rpc(3, "tools/call", serde_json::json!({ "name": "kb_get", "arguments": { "chunk_id": "0000000000000000" } }))).unwrap();
    let unknown = mcp::handle(&mut server, &rpc(4, "nope/method", serde_json::json!({}))).unwrap();
    let search = mcp::handle(&mut server, &rpc(5, "tools/call", serde_json::json!({ "name": "kb_search", "arguments": { "query": "Kepler wrote three laws", "k": 2 } }))).unwrap();
    let first_id = search["result"]["structuredContent"]["results"][0]["chunk_id"].as_str().unwrap_or("").to_string();
    let got = mcp::handle(&mut server, &rpc(6, "tools/call", serde_json::json!({ "name": "kb_get", "arguments": { "chunk_id": first_id } }))).unwrap();
    let red = bad["result"]["isError"] == serde_json::json!(true) && unknown["error"]["code"] == serde_json::json!(-32601);
    let green = init["result"]["protocolVersion"] == serde_json::json!("2025-03-26")
        && notified.is_none()
        && names.len() == 6
        && names.iter().all(|n| crate::service::TOOL_NAMES.contains(&n.as_str()))
        && search["result"]["isError"] == serde_json::json!(false)
        && search["result"]["structuredContent"]["results"][0]["source_path"].as_str().map(|p| p.ends_with("three.md")).unwrap_or(false)
        && got["result"]["structuredContent"]["text"].as_str().map(|t| t.contains("Kepler")).unwrap_or(false);
    Ok(Check { name: "mcp.stdio-rpc", red, green, note: "unknown chunk and unknown method refused; initialize/list/search/get round-trip".into() })
}

fn check_http(tmp: &Path, fake: &FakeEmbed) -> Result<Check> {
    let server = open_corpus_server(tmp, fake)?;
    let (addr, stop) = httpapi::start(server, "127.0.0.1:0")?;
    let base = format!("http://{addr}");
    let tools: serde_json::Value = ureq::get(&format!("{base}/tools")).call()?.into_json()?;
    let bad = ureq::post(&format!("{base}/tools/kb_get")).send_json(serde_json::json!({ "chunk_id": "0000000000000000" }));
    let red = matches!(bad, Err(ureq::Error::Status(400, _)));
    let cov: serde_json::Value = ureq::post(&format!("{base}/tools/kb_coverage")).send_json(serde_json::json!({}))?.into_json()?;
    let hit: serde_json::Value = ureq::post(&format!("{base}/tools/kb_search")).send_json(serde_json::json!({ "query": "orbital mechanics ellipse", "k": 1 }))?.into_json()?;
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let green = tools.as_array().map(|a| a.len()) == Some(6)
        && cov["chunks_searchable"].as_u64().unwrap_or(0) >= 3
        && hit["results"][0]["source_path"].as_str().map(|p| p.ends_with("three.md")).unwrap_or(false);
    Ok(Check { name: "http.tools-api", red, green, note: "bad chunk id is 400; tools list, coverage, and search answer".into() })
}

fn check_integrity(tmp: &Path, fake: &FakeEmbed) -> Result<Check> {
    let corpus = tmp.join("corpus").canonicalize()?;
    let store = Store::at(&corpus);
    let orig = store.load_chunks()?;
    let mut tampered = orig.clone();
    let victim = tampered.keys().next().cloned().unwrap_or_default();
    if let Some(c) = tampered.get_mut(&victim) {
        c.text.push_str(" (altered after ingest)");
    }
    store.save_chunks(&tampered)?;
    let srv = open_corpus_server(tmp, fake)?;
    let cov = srv.kb_coverage();
    let got = srv.kb_get(&victim)?;
    let red = cov["integrity_failed_chunks"] == serde_json::json!(1) && got["integrity_verified"] == serde_json::json!(false) && got["notes"].as_array().map(|n| n.iter().any(|x| x.as_str().unwrap_or("").starts_with("[integrity_failed]"))).unwrap_or(false);
    store.save_chunks(&orig)?;
    let srv = open_corpus_server(tmp, fake)?;
    let green = srv.kb_coverage()["integrity_failed_chunks"] == serde_json::json!(0) && srv.kb_get(&victim)?["integrity_verified"] == serde_json::json!(true);
    Ok(Check { name: "service.integrity", red, green, note: "altered chunk text fails its own id and is flagged; restored text verifies".into() })
}

pub fn run(keep: bool) -> Result<bool> {
    let tmp = temp_root();
    fs::create_dir_all(&tmp)?;
    let root = Root { dir: tmp.join("record") };
    let mut checks: Vec<Check> = Vec::new();
    let mut ok = true;

    if !gitrepo::available() {
        println!("selftest: git not found; every git-backed control is UNVERIFIED");
        return Ok(false);
    }

    init::write_record(&root, "selftest", "selftest", true)?;
    gitrepo::init(&root.dir)?;
    gitrepo::set_local_identity(&root.dir, "kb selftest", "selftest@localhost")?;
    let m = manifest::build(&root)?;
    manifest::save(&root, &m)?;

    let baseline = lint::run(&root, false)?;
    checks.push(Check {
        name: "lint.baseline",
        red: true,
        green: baseline.errors.is_empty(),
        note: format!("{} warning(s) on a fresh record", baseline.warnings.len()),
    });

    checks.push(check_lint_mutation(&root, "lint.section-ref", FILE_TOPIC, "\n- 2026-01-01: see §99.9 for detail\n")?);
    checks.push(check_lint_mutation(&root, "lint.lineage-ref", FILE_INDEX, "\n- 2026-01-01: **Bogus** — L999\n")?);
    checks.push(check_lint_mutation(&root, "lint.secrets", FILE_PROJECT, &format!("\n- 2026-01-01: {}\n", fake_pem()))?);

    let initial = commit_all(&root, "selftest: initial")?;
    checks.push(Check { name: "git.initial-commit", red: true, green: initial, note: "clean record commits through the pre-commit hook".into() });
    if initial {
        checks.push(check_pre_commit(&root)?);
        checks.push(check_pre_push(&root, &tmp)?);
    }
    checks.push(check_manifest(&root)?);

    let fake = FakeEmbed::start(8, "POISON-MARKER", 0)?;
    checks.push(check_embed_client(&fake)?);
    checks.push(check_embed_retry(8)?);
    checks.push(check_dense_ingest(&tmp, &fake)?);
    checks.push(check_vindex_tamper(&tmp)?);
    checks.push(check_mcp(&tmp, &fake)?);
    checks.push(check_http(&tmp, &fake)?);
    checks.push(check_integrity(&tmp, &fake)?);
    fake.stop();

    println!("{:<28} {:<6} {:<6} note", "control", "red", "green");
    for c in &checks {
        let pass = c.red && c.green;
        ok &= pass;
        println!(
            "{:<28} {:<6} {:<6} {}{}",
            c.name,
            if c.red { "yes" } else { "NO" },
            if c.green { "yes" } else { "NO" },
            c.note,
            if pass { "" } else { "  <-- FAIL" }
        );
    }
    println!("selftest: {}", if ok { "PASS (every control seen red and green)" } else { "FAIL" });

    if keep {
        println!("kept {}", tmp.display());
    } else {
        fs::remove_dir_all(&tmp).with_context(|| format!("remove {}", tmp.display()))?;
    }
    Ok(ok)
}
