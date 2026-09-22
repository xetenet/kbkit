use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::embed::Embedder;
use crate::fakeembed::FakeEmbed;
use crate::gitrepo;
use crate::httpapi;
use crate::ingest;
use crate::init;
use crate::lint;
use crate::manifest;
use crate::mcp;
use crate::paths::{tracked_files, Root, FILE_ARCHIVAL, FILE_INDEX, FILE_PROJECT, FILE_TOPIC};
use crate::search;
use crate::service::KnowledgeServer;
use crate::store::Store;
use crate::vindex::{VectorIndex, VECTORS_FILE};

struct Check {
    name: &'static str,
    red: Option<bool>,
    green: bool,
    note: String,
}

fn check(name: &'static str, red: bool, green: bool, note: impl Into<String>) -> Check {
    Check { name, red: Some(red), green, note: note.into() }
}

fn green_only(name: &'static str, green: bool, note: impl Into<String>) -> Check {
    Check { name, red: None, green, note: note.into() }
}

fn temp_root() -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    std::env::temp_dir().join(format!("kbkit-selftest-{}-{}", std::process::id(), nanos))
}

fn append(p: &Path, s: &str) -> Result<Vec<u8>> {
    let orig = fs::read(p)?;
    let mut next = orig.clone();
    next.extend_from_slice(s.as_bytes());
    fs::write(p, next)?;
    Ok(orig)
}

fn append_bytes(p: &Path, extra: &[u8]) -> Result<Vec<u8>> {
    let orig = fs::read(p)?;
    let mut next = orig.clone();
    next.extend_from_slice(extra);
    fs::write(p, next)?;
    Ok(orig)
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
    fs::write(&p, orig)?;
    let green = lint_errors(root)? == 0;
    Ok(check(name, red, green, format!("mutation in {rel}")))
}

fn check_lint_non_utf8_secret(root: &Root) -> Result<Check> {
    let p = root.path("WORKING_AGREEMENT.md");
    let mut extra = format!("\n{} caf", fake_pem()).into_bytes();
    extra.push(0xE9);
    extra.push(b'\n');
    let orig = append_bytes(&p, &extra)?;
    let red = lint_errors(root)? > 0;
    fs::write(&p, orig)?;
    let green = lint_errors(root)? == 0;
    Ok(check("lint.secret-in-non-utf8-file", red, green, "key-shaped line in a cp1252 file is still caught"))
}

fn commit_all(root: &Root, msg: &str) -> Result<std::process::Output> {
    let files: Vec<&str> = tracked_files().into_iter().filter(|f| root.path(f).exists()).collect();
    gitrepo::add(&root.dir, &files)?;
    gitrepo::commit(&root.dir, msg)
}

fn check_pre_commit(root: &Root) -> Result<Check> {
    let p = root.path(FILE_PROJECT);
    let orig = append(&p, &format!("\n- 2026-01-01: {}\n", fake_pem()))?;
    gitrepo::add(&root.dir, &[FILE_PROJECT])?;
    fs::write(&p, &orig)?;
    let refused = !gitrepo::commit(&root.dir, "selftest: must be refused")?.status.success();
    gitrepo::add(&root.dir, &[FILE_PROJECT])?;
    append(&p, "\n- 2026-01-01: selftest clean entry.\n")?;
    let accepted = commit_all(root, "selftest: clean commit")?.status.success();
    Ok(check("git.pre-commit", refused, accepted, "key present only in the index is refused; a clean change commits"))
}

fn check_pre_push(root: &Root, tmp: &Path) -> Result<Check> {
    gitrepo::git_ok(tmp, &["init", "-q", "--bare", "remote.git"])?;
    gitrepo::git_ok(&root.dir, &["remote", "add", "origin", &crate::paths::to_slash(&tmp.join("remote.git"))])?;
    let push = gitrepo::git(&root.dir, &["push", "-q", "origin", "HEAD"])?;
    let refused = !push.status.success() && String::from_utf8_lossy(&push.stderr).contains("Push refused");
    let flagged = !manifest::verify(root)?.remotes.is_empty();
    gitrepo::git_ok(&root.dir, &["remote", "remove", "origin"])?;
    let green = manifest::verify(root)?.clean();
    Ok(check("git.pre-push+verify.remote", refused && flagged, green, "push refused by the hook's own message and verify flags the remote; clean after removal"))
}

fn check_manifest(root: &Root) -> Result<Check> {
    let p = root.path(FILE_ARCHIVAL);
    let orig = append(&p, "\nsoftened rule\n")?;
    let modified = !manifest::verify(root)?.modified.is_empty();
    fs::write(&p, orig)?;
    let hook = root.path(".githooks/pre-push");
    let hook_bytes = fs::read(&hook)?;
    fs::remove_file(&hook)?;
    let missing = manifest::verify(root)?.missing.iter().any(|m| m == ".githooks/pre-push");
    fs::write(&hook, hook_bytes)?;
    let green = manifest::verify(root)?.clean();
    Ok(check("manifest.verify", modified && missing, green, "edited rule doc and deleted hook both detected; clean after restore"))
}

fn check_init_rerun(root: &Root) -> Result<Check> {
    let p = root.path(FILE_ARCHIVAL);
    let orig = append(&p, "\nsoftened rule\n")?;
    let before = fs::read(root.path("MANIFEST.json"))?;
    let quiet = init::Opts { owner: "selftest".into(), project: "selftest".into(), force: false, selftest: false, quiet: true };
    let code = init::run(root, &quiet)?;
    let after = fs::read(root.path("MANIFEST.json"))?;
    let red = code == 1 && before == after;
    fs::write(&p, orig)?;
    let green = init::run(root, &quiet)? == 0 && fs::read(root.path("MANIFEST.json"))? == before;
    Ok(check("init.rerun-keeps-manifest", red, green, "a plain re-run over drift exits 1 without re-baselining; over a clean record it exits 0"))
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

fn fast(fake: &FakeEmbed) -> Embedder {
    let mut e = Embedder::new(&fake.url, "fake", "");
    e.retry_base_secs = 0;
    e
}

fn check_embed_client(fake: &FakeEmbed) -> Result<Check> {
    let e = fast(fake);
    let dim = e.probe()?;
    let texts = vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()];
    let direct: Vec<Vec<f32>> = texts.iter().map(|t| e.embed(std::slice::from_ref(t), false).map(|v| v[0].clone())).collect::<Result<_, _>>()?;
    let batched = e.embed(&texts, false)?;
    let (vectors, failed, fatal) = e.embed_bisect(&["ok one".into(), "has POISON-MARKER inside".into(), "ok two".into()]);
    let red = failed == vec![1] && vectors[0].is_some() && vectors[2].is_some() && vectors[1].is_none() && fatal.is_none();
    Ok(check("embed.client", red, dim == fake.dim && direct == batched, "poison chunk isolated by bisect; batch order restored from index; probe dim"))
}

fn check_embed_retry(dim: usize) -> Result<Check> {
    let flaky = FakeEmbed::start(dim, "POISON-MARKER", 2)?;
    let e = fast(&flaky);
    let ok = e.embed(&["retry me".into()], false).is_ok();
    let served = flaky.requests.load(std::sync::atomic::Ordering::SeqCst);
    let dead = Embedder::new("http://127.0.0.1:9", "fake", "").for_queries();
    let started = std::time::Instant::now();
    let fails_fast = dead.embed(&["x".into()], true).is_err() && started.elapsed().as_secs() < 5;
    Ok(check("embed.retry+fail-fast", served >= 3 && fails_fast, ok, format!("two 503s then success ({served} requests); a dead endpoint fails in one attempt for queries")))
}

fn check_dense_ingest(tmp: &Path, fake: &FakeEmbed) -> Result<Check> {
    let corpus = corpus_root(tmp)?;
    let opts = ingest::Opts { embed_url: Some(fake.url.clone()), embed_model: "fake".into(), query_instruct: String::new(), retry_base_secs: 0 };
    let first = ingest::run(&corpus, &opts)?;
    let second = ingest::run(&corpus, &opts)?;
    let answer = search::run(&corpus.canonicalize()?, "Kepler wrote three laws", &search::Opts { k: 3, full: false })?;
    let top_is_three = answer.passages.first().map(|p| p.doc.ends_with("three.md")).unwrap_or(false);
    let red = first.embed_failed.len() == 1 && first.files_excluded == 1 && !first.clean();
    let green = first.embedded >= 3 && second.embedded == 0 && second.embed_reused == first.embedded && top_is_three && answer.retrieval == "hybrid";
    Ok(check("ingest.dense+reuse+search", red, green, format!("poison chunk reported failed and the run is not clean; exe excluded; rerun reused {} vectors; search ranks the right doc first", second.embed_reused)))
}

fn check_ingest_fatal(tmp: &Path) -> Result<Check> {
    let corpus = tmp.join("corpus");
    let opts = ingest::Opts { embed_url: Some("http://127.0.0.1:9".into()), embed_model: "fake".into(), query_instruct: String::new(), retry_base_secs: 0 };
    let r = ingest::run(&corpus, &opts)?;
    Ok(check("ingest.dead-endpoint-is-fatal", r.fatal.is_some() && !r.clean(), r.chunks >= 3, "an unreachable endpoint is reported FATAL and the run is not clean; the lexical index is still written"))
}

fn check_vindex_tamper(tmp: &Path) -> Result<Check> {
    let store = Store::at(&tmp.join("corpus").canonicalize()?);
    let vec_path = store.vindex_dir().join(VECTORS_FILE);
    let orig = fs::read(&vec_path)?;
    let mut tampered = orig.clone();
    if let Some(b) = tampered.get_mut(7) {
        *b ^= 0x55;
    }
    fs::write(&vec_path, &tampered)?;
    let red = VectorIndex::load(&store.vindex_dir()).is_err();
    fs::write(&vec_path, &orig)?;
    let green = VectorIndex::load(&store.vindex_dir()).is_ok();
    Ok(check("vindex.tamper", red, green, "edited vectors file refused by hash; restored file loads"))
}

fn open_corpus_server(tmp: &Path, fake: &FakeEmbed) -> Result<KnowledgeServer> {
    KnowledgeServer::open(&tmp.join("corpus").canonicalize()?, Some(fast(fake).for_queries()))
}

fn check_mcp(tmp: &Path, fake: &FakeEmbed) -> Result<Check> {
    let server = open_corpus_server(tmp, fake)?;
    let rpc = |id: i64, method: &str, params: serde_json::Value| serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    let init = mcp::handle(&server, &rpc(1, "initialize", serde_json::json!({ "protocolVersion": "2025-03-26" }))).unwrap();
    let bogus = mcp::handle(&server, &rpc(7, "initialize", serde_json::json!({ "protocolVersion": "9999-01-01" }))).unwrap();
    let notified = mcp::handle(&server, &serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    let list = mcp::handle(&server, &rpc(2, "tools/list", serde_json::json!({}))).unwrap();
    let names: Vec<String> = list["result"]["tools"].as_array().map(|a| a.iter().filter_map(|t| t["name"].as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
    let bad = mcp::handle(&server, &rpc(3, "tools/call", serde_json::json!({ "name": "kb_get", "arguments": { "chunk_id": "0000000000000000" } }))).unwrap();
    let unknown_method = mcp::handle(&server, &rpc(4, "nope/method", serde_json::json!({}))).unwrap();
    let unknown_tool = mcp::handle(&server, &rpc(8, "tools/call", serde_json::json!({ "name": "kb_nope" }))).unwrap();
    let no_method = mcp::handle(&server, &serde_json::json!({ "jsonrpc": "2.0", "id": 9 })).unwrap();
    let search = mcp::handle(&server, &rpc(5, "tools/call", serde_json::json!({ "name": "kb_search", "arguments": { "query": "Kepler wrote three laws", "k": 2 } }))).unwrap();
    let first_id = search["result"]["structuredContent"]["results"][0]["chunk_id"].as_str().unwrap_or("").to_string();
    let got = mcp::handle(&server, &rpc(6, "tools/call", serde_json::json!({ "name": "kb_get", "arguments": { "chunk_id": first_id } }))).unwrap();
    let red = bad["result"]["isError"] == serde_json::json!(true)
        && unknown_method["error"]["code"] == serde_json::json!(-32601)
        && unknown_tool["error"]["code"] == serde_json::json!(-32602)
        && no_method["error"]["code"] == serde_json::json!(-32600)
        && bogus["result"]["protocolVersion"] == serde_json::json!("2025-06-18");
    let green = init["result"]["protocolVersion"] == serde_json::json!("2025-03-26")
        && notified.is_none()
        && names == server.tool_names()
        && search["result"]["isError"] == serde_json::json!(false)
        && search["result"]["structuredContent"]["results"][0]["source_path"].as_str().map(|p| p.ends_with("three.md")).unwrap_or(false)
        && got["result"]["structuredContent"]["text"].as_str().map(|t| t.contains("Kepler")).unwrap_or(false);
    Ok(check("mcp.rpc", red, green, "unknown chunk, method, tool, missing method, and unsupported version all refused; round-trip works"))
}

fn check_http(tmp: &Path, fake: &FakeEmbed) -> Result<Check> {
    let server = Arc::new(open_corpus_server(tmp, fake)?);
    let (addr, stop) = httpapi::start(server.clone(), "127.0.0.1:0")?;
    let base = format!("http://{addr}");
    let tools: serde_json::Value = ureq::get(&format!("{base}/tools")).call()?.into_json()?;
    let bad = ureq::post(&format!("{base}/tools/kb_get")).send_json(serde_json::json!({ "chunk_id": "0000000000000000" }));
    let unknown = ureq::post(&format!("{base}/tools/kb_nope")).send_json(serde_json::json!({}));
    let not_object = ureq::post(&format!("{base}/tools/kb_search")).send_json(serde_json::json!([1, 2]));
    let rebinding = ureq::get(&format!("{base}/health")).set("Host", "evil.example").call();
    let cov: serde_json::Value = ureq::post(&format!("{base}/tools/kb_coverage")).send_json(serde_json::json!({}))?.into_json()?;
    let hit: serde_json::Value = ureq::post(&format!("{base}/tools/kb_search")).send_json(serde_json::json!({ "query": "orbital mechanics ellipse", "k": 1 }))?.into_json()?;
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let red = matches!(bad, Err(ureq::Error::Status(400, _))) && matches!(unknown, Err(ureq::Error::Status(404, _))) && matches!(not_object, Err(ureq::Error::Status(400, _))) && matches!(rebinding, Err(ureq::Error::Status(421, _)));
    let green = tools.as_array().map(|a| a.len()) == Some(server.tool_names().len()) && cov["chunks_searchable"].as_u64().unwrap_or(0) >= 3 && hit["results"][0]["source_path"].as_str().map(|p| p.ends_with("three.md")).unwrap_or(false);
    Ok(check("http.tools-api", red, green, "bad id 400, unknown tool 404, non-object body 400, foreign Host 421; list, coverage, and search answer"))
}

fn check_integrity(tmp: &Path, fake: &FakeEmbed) -> Result<Check> {
    let store = Store::at(&tmp.join("corpus").canonicalize()?);
    let orig = store.load_chunks()?;
    let mut tampered = orig.clone();
    let victim = tampered.keys().next().cloned().unwrap_or_default();
    if let Some(c) = tampered.get_mut(&victim) {
        c.text.push_str(" (altered after ingest)");
    }
    store.save_chunks(&tampered)?;
    let srv = open_corpus_server(tmp, fake)?;
    let got = srv.kb_get(&victim)?;
    let red = srv.kb_coverage()["integrity_failed_chunks"] == serde_json::json!(1) && got["integrity_verified"] == serde_json::json!(false) && got["notes"].as_array().map(|n| n.iter().any(|x| x.as_str().unwrap_or("").starts_with("[integrity_failed]"))).unwrap_or(false);
    store.save_chunks(&orig)?;
    let srv = open_corpus_server(tmp, fake)?;
    let green = srv.kb_coverage()["integrity_failed_chunks"] == serde_json::json!(0) && srv.kb_get(&victim)?["integrity_verified"] == serde_json::json!(true);
    Ok(check("service.integrity", red, green, "altered chunk text fails its own id and is flagged; restored text verifies"))
}

fn run_in(tmp: &Path) -> Result<Vec<Check>> {
    let root = Root { dir: tmp.join("record") };
    let mut checks: Vec<Check> = Vec::new();
    init::write_record(&root, "selftest", "selftest", true)?;
    gitrepo::init(&root.dir)?;
    gitrepo::set_local_identity(&root.dir, "kb selftest", "selftest@localhost")?;
    gitrepo::stage_executable(&root.dir, &crate::paths::HOOK_FILES)?;
    let m = manifest::build(&root)?;
    manifest::save(&root, &m)?;
    let baseline = lint::run(&root, false)?;
    checks.push(green_only("lint.baseline", baseline.errors.is_empty(), format!("{} warning(s) on a fresh record", baseline.warnings.len())));
    checks.push(check_lint_mutation(&root, "lint.section-ref", FILE_TOPIC, "\n- 2026-01-01: see §99.9 for detail\n")?);
    checks.push(check_lint_mutation(&root, "lint.lineage-ref", FILE_INDEX, "\n- 2026-01-01: **Bogus** — L999\n")?);
    checks.push(check_lint_mutation(&root, "lint.secrets", FILE_PROJECT, &format!("\n- 2026-01-01: {}\n", fake_pem()))?);
    checks.push(check_lint_non_utf8_secret(&root)?);
    let p = root.path(FILE_INDEX);
    let orig = append(&p, "\n- 2026-01-01: **Solana** (an L1 chain) — §1\n")?;
    let prose_ok = lint_errors(&root)? == 0;
    fs::write(&p, orig)?;
    checks.push(green_only("lint.lineage-prose-not-citation", prose_ok, "an L1 in prose outside the citation tail is not an unresolved reference"));
    let initial = commit_all(&root, "selftest: initial")?.status.success();
    checks.push(green_only("git.initial-commit", initial, "clean record commits through the pre-commit hook"));
    if initial {
        checks.push(check_pre_commit(&root)?);
        checks.push(check_pre_push(&root, tmp)?);
    }
    checks.push(check_manifest(&root)?);
    checks.push(check_init_rerun(&root)?);
    let fake = FakeEmbed::start(8, "POISON-MARKER", 0)?;
    checks.push(check_embed_client(&fake)?);
    checks.push(check_embed_retry(8)?);
    checks.push(check_dense_ingest(tmp, &fake)?);
    checks.push(check_vindex_tamper(tmp)?);
    checks.push(check_mcp(tmp, &fake)?);
    checks.push(check_http(tmp, &fake)?);
    checks.push(check_integrity(tmp, &fake)?);
    checks.push(check_ingest_fatal(tmp)?);
    Ok(checks)
}

pub fn run(keep: bool) -> Result<bool> {
    if !gitrepo::available() {
        println!("selftest: git not found; every git-backed control is UNVERIFIED");
        return Ok(false);
    }
    let tmp = temp_root();
    fs::create_dir_all(&tmp)?;
    let outcome = run_in(&tmp);
    if !keep {
        let _ = fs::remove_dir_all(&tmp);
    } else {
        println!("kept {}", tmp.display());
    }
    let checks = outcome.with_context(|| "selftest aborted")?;
    let mut ok = true;
    println!("{:<34} {:<6} {:<6} note", "control", "red", "green");
    for c in &checks {
        let pass = c.red.unwrap_or(true) && c.green;
        ok &= pass;
        println!("{:<34} {:<6} {:<6} {}{}", c.name, match c.red { Some(true) => "yes", Some(false) => "NO", None => "n/a" }, if c.green { "yes" } else { "NO" }, c.note, if pass { "" } else { "  <-- FAIL" });
    }
    println!("selftest: {}", if ok { "PASS" } else { "FAIL" });
    Ok(ok)
}
