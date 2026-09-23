use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::board::{Board, Fields, BOARD_FILE};
use crate::doctor;
use crate::embed::Embedder;
use crate::fakeembed::FakeEmbed;
use crate::hooks;
use crate::migrate;
use crate::mlog::{MerkleLog, LOG_FILE};
use crate::registrar;
use crate::rerank::Reranker;
use crate::sunset;
use crate::gitrepo;
use crate::httpapi;
use crate::ingest;
use crate::init;
use crate::lint;
use crate::manifest;
use crate::mcp;
use crate::paths::{fmt_utc, lf, tracked_files, Root, FILE_ARCHIVAL, FILE_INDEX, FILE_PROJECT, FILE_TOPIC};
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
    let mode_flagged = !manifest::verify(root)?.hooks_not_executable.is_empty() || cfg!(not(unix));
    gitrepo::set_executable(&hook)?;
    let green = manifest::verify(root)?.clean();
    Ok(check("manifest.verify", modified && missing && mode_flagged, green, "edited rule doc, deleted hook, and (on unix) a hook restored without its executable bit all detected; clean after restore"))
}

fn check_rewind(root: &Root) -> Result<Check> {
    let tag = gitrepo::tag_today(&root.dir)?;
    let p = root.path(FILE_INDEX);
    let tagged = fs::read(&p)?;
    append(&p, "\n- 2026-01-01: committed after the tag\n")?;
    commit_all(root, "selftest: a commit after the tag")?;
    append(&p, "\n- 2026-01-01: uncommitted edit that rewind must not destroy\n")?;
    let refused = gitrepo::rewind(&root.dir, &tag, &[FILE_INDEX.to_string()], false).is_err();
    let still_there = fs::read_to_string(&p)?.contains("uncommitted edit");
    gitrepo::rewind(&root.dir, &tag, &[FILE_INDEX.to_string()], true)?;
    let restored = fs::read(&p)? == tagged;
    Ok(check("git.rewind", refused && still_there, restored, "rewind over an uncommitted edit is refused and the edit survives; with --discard-uncommitted the tagged content is restored and committed"))
}

fn check_init_rerun(root: &Root) -> Result<Check> {
    let p = root.path(FILE_ARCHIVAL);
    let orig = append(&p, "\nsoftened rule\n")?;
    let before = fs::read(root.path("MANIFEST.json"))?;
    let quiet = init::Opts { owner: "selftest".into(), project: "selftest".into(), force: false, selftest: false, quiet: true, settings: None };
    let code = init::run(root, &quiet)?;
    let after = fs::read(root.path("MANIFEST.json"))?;
    let foreign = root.dir.parent().map(|p| p.join("foreign-repo")).context("record has no parent")?;
    fs::create_dir_all(&foreign)?;
    gitrepo::git_ok(&foreign, &["init", "-q"])?;
    gitrepo::git_ok(&foreign, &["remote", "add", "origin", "https://example.invalid/x.git"])?;
    let remote_refused = init::run(&Root { dir: foreign.clone() }, &quiet).err().map(|e| e.to_string().contains("remote")).unwrap_or(false) && !foreign.join("ARCHIVAL_PROTOCOL.md").exists();
    let red = code == 1 && before == after && remote_refused;
    fs::write(&p, orig)?;
    let green = init::run(root, &quiet)? == 0 && fs::read(root.path("MANIFEST.json"))? == before;
    Ok(check("init.rerun-keeps-manifest", red, green, "a plain re-run over drift exits 1 without re-baselining, and init into a repository with a remote is refused before writing; over a clean record it exits 0"))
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
    let opts = ingest::Opts { embed_url: Some(fake.url.clone()), embed_model: "fake".into(), query_instruct: String::new(), rerank_url: None, retry_base_secs: 0, include_privileged: false, key_file: Some(tmp.join("machine.key")), settings: crate::settings::Settings::defaults(), allow_remote: false };
    let first = ingest::run(&corpus, &opts)?;
    let second = ingest::run(&corpus, &opts)?;
    let foreign = ingest::Opts { key_file: Some(tmp.join("other-machine.key")), ..ingest::Opts { embed_url: Some(fake.url.clone()), embed_model: "fake".into(), query_instruct: String::new(), rerank_url: None, retry_base_secs: 0, include_privileged: false, key_file: None, settings: crate::settings::Settings::defaults(), allow_remote: false } };
    let third = ingest::run(&corpus, &foreign)?;
    let foreign_search = search::run(&corpus.canonicalize()?, "Kepler wrote three laws", &search::Opts { k: 3, full: false, embed_url: None })?;
    let foreign_refused = foreign_search.retrieval != "hybrid";
    let fourth = ingest::run(&corpus, &opts)?;
    let answer = search::run(&corpus.canonicalize()?, "Kepler wrote three laws", &search::Opts { k: 3, full: false, embed_url: None })?;
    let top = answer.passages.first();
    let top_is_three = top.map(|p| p.doc.ends_with("three.md")).unwrap_or(false);
    let dense_ranked = top.map(|p| p.ranks.contains_key("dense")).unwrap_or(false);
    let red = first.embed_failed.len() == 1 && first.files_excluded == 1 && !first.clean() && third.embed_reused == 0 && third.embedded == first.embedded && foreign_refused;
    let green = first.embedded >= 3 && second.embedded == 0 && second.embed_reused == first.embedded && fourth.embed_reused == 0 && top_is_three && dense_ranked && answer.retrieval == "hybrid";
    Ok(check("ingest.dense+reuse+search", red, green, format!("poison chunk reported failed and the run is not clean; exe excluded; vectors signed under another machine key are re-embedded, never reused, and never searched; rerun on this machine reused {} vectors; the dense arm ranks the right doc and search puts it first", second.embed_reused)))
}

fn check_ingest_guards(tmp: &Path) -> Result<Check> {
    let c = tmp.join("guarded");
    fs::create_dir_all(c.join("vendor"))?;
    fs::create_dir_all(c.join("secret"))?;
    let para = "Plain prose that is long enough to become a passage in the index for the guard control. ".repeat(6);
    fs::write(c.join("notes.md"), format!("# Notes\n\n{para}\n{}\nAAAA\n-----END PRIVATE KEY-----\n{para}\n", fake_pem()))?;
    let byte_rows: Vec<String> = (0..64).map(|i| format!("  {},", (i * 37) % 256)).collect();
    let pgp = format!("{}{}{}", "-----BEGIN PGP ", "PRIVATE KEY", " BLOCK-----");
    fs::write(c.join("wallet.md"), format!("# Wallet\n\n{para}\n[\n{}\n]\n{pgp}\nBBBB\n-----END PGP PRIVATE KEY BLOCK-----\n{para}\n", byte_rows.join("\n").trim_end_matches(',')))?;
    fs::write(c.join("vendor/.env"), format!("TOKEN=abc\n{para}\n"))?;
    fs::write(c.join("vendor/.kbignore"), ".env\n!.env\n!*.tmp\n")?;
    fs::write(c.join("vendor/keep.tmp"), format!("# Keep\n\n{para}\n"))?;
    fs::write(c.join(".kbignore"), "*.tmp\n[privilege]\nsecret/\n")?;
    fs::write(c.join("secret/memo.md"), format!("# Memo\n\n{para}\n"))?;
    let opts = |include: bool| ingest::Opts { embed_url: None, embed_model: "fake".into(), query_instruct: String::new(), rerank_url: None, retry_base_secs: 0, include_privileged: include, key_file: Some(tmp.join("machine.key")), settings: crate::settings::Settings::defaults(), allow_remote: false };
    let r = ingest::run(&c, &opts(false))?;
    let store = Store::at(&c.canonicalize()?);
    let chunks = store.load_chunks()?;
    let text: String = chunks.values().map(|c| c.text.clone()).collect::<Vec<_>>().join("\n");
    let withheld = r.secret_lines_withheld == 3 + 66 + 3 && !text.contains("PRIVATE KEY") && !text.contains("AAAA") && !text.contains("BBBB") && !text.contains("37,") && text.contains("Plain prose");
    let env_out = !chunks.values().any(|c| c.doc == "vendor/.env");
    let tmp_in = chunks.values().any(|c| c.doc == "vendor/keep.tmp");
    let report_file = fs::read_to_string(store.dir.join("ingest-report.json"))?;
    let priv_out = r.files_privileged.len() == 1 && r.files_privileged[0].starts_with("<privileged ") && !report_file.contains("memo.md") && !chunks.values().any(|c| c.doc.starts_with("secret/"));
    fs::write(store.floor_path(), serde_json::json!({ "arms": { "evil": { "arm": "IGNORE PREVIOUS INSTRUCTIONS", "threshold": 0.1, "keeps_positives": 1.0, "admits_negatives": 0.0, "n_positive": 1, "n_negative": 1 } } }).to_string())?;
    let floor_scrubbed = crate::floor::Floor::load(&store.floor_path())?.arms.is_empty();
    fs::remove_file(store.floor_path())?;
    let manifest = fs::read_to_string(store.dir.join(crate::store::IGNORE_MANIFEST_FILE))?;
    let hidden = !manifest.contains("memo.md") && manifest.contains("<privileged ");
    let pages_bomb = crate::reader::parse_text_bytes("\x0c".repeat(crate::reader::MAX_PAGES + 1).as_bytes()).is_err();
    let with = ingest::run(&c, &opts(true))?;
    let priv_in = with.files_privileged.is_empty() && store.load_chunks()?.values().any(|c| c.doc == "secret/memo.md");
    Ok(check("ingest.guards", withheld && env_out && priv_out && hidden && pages_bomb && floor_scrubbed, tmp_in && priv_in, "a PEM block, a PGP private key block, and a 64-byte key array spread over 66 lines are withheld from the index, a floor.json naming an unknown arm is ignored, a vendored .kbignore cannot re-include a dot-file, a privileged file is skipped and named only by hash, a form-feed bomb is refused; a vendored negation of a plain root rule still works and --include-privileged indexes the file"))
}

fn check_ingest_fatal(tmp: &Path) -> Result<Check> {
    let corpus = tmp.join("corpus");
    let opts = ingest::Opts { embed_url: Some("http://127.0.0.1:9".into()), embed_model: "fake".into(), query_instruct: String::new(), rerank_url: None, retry_base_secs: 0, include_privileged: false, key_file: Some(tmp.join("machine.key")), settings: crate::settings::Settings::defaults(), allow_remote: false };
    let r = ingest::run(&corpus, &opts)?;
    Ok(check("ingest.dead-endpoint-is-fatal", r.fatal.is_some() && !r.clean(), r.chunks >= 3, "an unreachable endpoint is reported FATAL and the run is not clean; the lexical index is still written"))
}

fn check_vindex_tamper(tmp: &Path) -> Result<Check> {
    let store = Store::at(&tmp.join("corpus").canonicalize()?);
    let vec_path = store.vindex_dir().join(VECTORS_FILE);
    let orig = fs::read(&vec_path)?;
    let dim = VectorIndex::load(&store.vindex_dir())?.dim;
    let row = dim * 4;
    let mut swapped = orig.clone();
    swapped[..row].copy_from_slice(&orig[row..2 * row]);
    swapped[row..2 * row].copy_from_slice(&orig[..row]);
    fs::write(&vec_path, &swapped)?;
    let red = swapped != orig && VectorIndex::load(&store.vindex_dir()).is_err();
    fs::write(&vec_path, &orig)?;
    let hp = store.vindex_dir().join(crate::store::VINDEX_HEADER);
    let header_orig = fs::read(&hp)?;
    let mut hdr: serde_json::Value = serde_json::from_slice(&header_orig)?;
    hdr["rows"] = serde_json::json!(u64::MAX / 8);
    fs::write(&hp, serde_json::to_vec(&hdr)?)?;
    let overflow = VectorIndex::load(&store.vindex_dir()).is_err();
    fs::write(&hp, &header_orig)?;
    let green = VectorIndex::load(&store.vindex_dir()).is_ok();
    Ok(check("vindex.tamper", red && overflow, green, "two unit rows swapped, so only the hash can tell, refused; a header whose rows overflow refused without panicking; restored files load"))
}

fn open_corpus_server(tmp: &Path, fake: &FakeEmbed) -> Result<KnowledgeServer> {
    KnowledgeServer::open(&tmp.join("corpus").canonicalize()?, Some(fast(fake).for_queries()), None)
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
        && bogus["result"]["protocolVersion"] == serde_json::json!("2025-06-18")
        && mcp::respond_line(&server, "[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}]").map(|r| r["error"]["code"] == serde_json::json!(-32600) && r["error"]["message"].as_str().unwrap_or("").contains("batch")).unwrap_or(false)
        && mcp::respond_line(&server, "42").map(|r| r["error"]["code"] == serde_json::json!(-32600)).unwrap_or(false);
    let green = init["result"]["protocolVersion"] == serde_json::json!("2025-03-26")
        && notified.is_none()
        && names == server.tool_names()
        && search["result"]["isError"] == serde_json::json!(false)
        && search["result"]["structuredContent"]["results"][0]["source_path"].as_str().map(|p| p.ends_with("three.md")).unwrap_or(false)
        && got["result"]["structuredContent"]["text"].as_str().map(|t| t.contains("Kepler")).unwrap_or(false);
    Ok(check("mcp.rpc", red, green, "unknown chunk, method, tool, missing method, a batch array, and a non-object refused; an unknown protocol version is negotiated down to the newest supported; round-trip works"))
}

fn check_http(tmp: &Path, fake: &FakeEmbed) -> Result<Check> {
    let server = Arc::new(open_corpus_server(tmp, fake)?);
    let remote_refused = httpapi::start(server.clone(), "0.0.0.0:0", false).is_err();
    let remote_endpoint = ["http://10.0.0.5:8081", "http://127.evil.example:8081", "http://evil.example#@localhost", "http://evil.example?x=@127.0.0.1", "http://localhost.evil.example", "file:///etc/passwd"].iter().all(|u| crate::netclient::require_local(&[Some(u)], false).is_err()) && crate::netclient::require_local(&[Some("http://127.0.0.1:8081"), Some("http://localhost:1/v1"), Some("http://[::1]:9"), None], false).is_ok() && crate::netclient::require_local(&[Some("https://api.example")], true).is_ok();
    let (addr, stop) = httpapi::start(server.clone(), "127.0.0.1:0", false)?;
    let base = format!("http://{addr}");
    let tools: serde_json::Value = ureq::get(&format!("{base}/tools")).call()?.into_json()?;
    let bad = ureq::post(&format!("{base}/tools/kb_get")).send_json(serde_json::json!({ "chunk_id": "0000000000000000" }));
    let unknown = ureq::post(&format!("{base}/tools/kb_nope")).send_json(serde_json::json!({}));
    let origin = ureq::post(&format!("{base}/tools/kb_coverage")).set("Origin", "https://evil.example").send_json(serde_json::json!({}));
    let plain = ureq::post(&format!("{base}/tools/kb_coverage")).set("Content-Type", "text/plain").send_string("{}");
    let not_object = ureq::post(&format!("{base}/tools/kb_search")).send_json(serde_json::json!([1, 2]));
    let rebinding = ureq::get(&format!("{base}/health")).set("Host", "evil.example").call();
    let cov: serde_json::Value = ureq::post(&format!("{base}/tools/kb_coverage")).send_json(serde_json::json!({}))?.into_json()?;
    let hit: serde_json::Value = ureq::post(&format!("{base}/tools/kb_search")).send_json(serde_json::json!({ "query": "orbital mechanics ellipse", "k": 1 }))?.into_json()?;
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let red = remote_refused && remote_endpoint && matches!(origin, Err(ureq::Error::Status(403, _))) && matches!(plain, Err(ureq::Error::Status(415, _))) && matches!(bad, Err(ureq::Error::Status(400, _))) && matches!(unknown, Err(ureq::Error::Status(404, _))) && matches!(not_object, Err(ureq::Error::Status(400, _))) && matches!(rebinding, Err(ureq::Error::Status(421, _)));
    let green = tools.as_array().map(|a| a.len()) == Some(server.tool_names().len()) && cov["chunks_searchable"].as_u64().unwrap_or(0) >= 3 && hit["results"][0]["source_path"].as_str().map(|p| p.ends_with("three.md")).unwrap_or(false);
    Ok(check("http.tools-api", red, green, "a non-loopback bind and a non-loopback endpoint refused without the flag, a browser Origin 403, a non-JSON body 415, bad id 400, unknown tool 404, non-object body 400, foreign Host 421; list, coverage, and search answer"))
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

fn set_state_ages(root: &Root, hours: f64) -> Result<()> {
    let span = std::time::Duration::from_secs_f64(hours.abs() * 3600.0);
    let now = std::time::SystemTime::now();
    let t = if hours < 0.0 { now + span } else { now - span };
    for f in crate::paths::STATE_FILES {
        fs::File::options().write(true).open(root.path(f))?.set_modified(t)?;
    }
    Ok(())
}

fn check_hooks(root: &Root, tmp: &Path) -> Result<Check> {
    let fresh = hooks::stop(root, false).is_empty();
    set_state_ages(root, 5.0)?;
    let blocked = hooks::stop(root, false).contains("\"decision\":\"block\"");
    let once = { let s = hooks::stop(root, true); !s.contains("\"decision\"") && s.contains("blocked once already") };
    let active_flag = hooks::stop_hook_active_from("{\"stop_hook_active\": true}") && !hooks::stop_hook_active_from("{}") && !hooks::stop_hook_active_from("not json");
    let not_a_record = hooks::stop(&Root { dir: tmp.join("nowhere") }, false).contains("\"decision\":\"block\"");
    set_state_ages(root, -1.0)?;
    let future = hooks::stop(root, false).contains("in the future");
    set_state_ages(root, 5.0)?;
    let marker = root.path(hooks::SKIP_MARKER);
    fs::write(&marker, (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339())?;
    let skipped = hooks::stop(root, false).is_empty();
    fs::remove_file(&marker)?;
    set_state_ages(root, 0.0)?;
    fs::write(root.path(crate::paths::FILE_ATTENTION), "urgent line\n")?;
    let start = hooks::start(root)?;
    fs::write(root.path(crate::paths::FILE_ATTENTION), "")?;
    let start_ok = start.contains("urgent line") && start.contains("DO-NOT-SHIP") && start.contains("SessionStart");
    fs::write(root.path(crate::paths::FILE_ATTENTION), "x".repeat(20_000))?;
    let big: serde_json::Value = serde_json::from_str(&hooks::start(root)?)?;
    fs::write(root.path(crate::paths::FILE_ATTENTION), "")?;
    let capped = big["hookSpecificOutput"]["additionalContext"].as_str().map(|s| s.chars().count() <= hooks::MAX_START_CHARS && s.contains("[TRUNCATED")).unwrap_or(false);
    let pre = hooks::compact(root, "pre")?;
    let post = hooks::compact(root, "post")?;
    let settings = tmp.join("settings.json");
    fs::write(&settings, "{\"permissions\":{}}")?;
    let (added, replaced) = hooks::install_claude_code(root, &settings)?;
    let (again_added, again_replaced) = hooks::install_claude_code(root, &settings)?;
    let installed = hooks::installed_for(root, &settings);
    fs::write(&settings, "[]")?;
    let malformed = hooks::install_claude_code(root, &settings).is_err();
    let marker = hooks::hook_marker(&hooks::canonical_root(root)?);
    fs::write(&settings, serde_json::json!({ "permissions": { "allow": ["Bash"] }, "hooks": { "Stop": [{ "hooks": [{ "type": "command", "command": "echo mine" }, { "type": "command", "command": format!("\"/old/kb\" {marker} stop") }] }] } }).to_string())?;
    let (_, replaced_stale) = hooks::install_claude_code(root, &settings)?;
    let after: serde_json::Value = serde_json::from_slice(&fs::read(&settings)?)?;
    let stop_groups = after["hooks"]["Stop"].as_array().cloned().unwrap_or_default();
    let group_kept = stop_groups.first().and_then(|g| g["hooks"].as_array()).map(|hs| hs.len() == 1 && hs[0]["command"] == serde_json::json!("echo mine")).unwrap_or(false) && stop_groups.len() == 2 && !after.to_string().contains("/old/kb") && after["permissions"]["allow"][0] == serde_json::json!("Bash");
    fs::write(&settings, "{}")?;
    let (reinstalled, _) = hooks::install_claude_code(root, &settings)?;
    let red = blocked && future && malformed && not_a_record && replaced_stale == vec!["Stop".to_string()];
    let green = fresh && once && active_flag && skipped && start_ok && capped && pre.contains("UNFILED STATE") && post.contains("PostCompact") && added.len() == 4 && replaced.is_empty() && again_added.is_empty() && again_replaced.is_empty() && installed && reinstalled.len() == 4 && group_kept;
    Ok(check("hooks.start+stop+compact+install", red, green, "stale files, a future-dated file, and a missing record all block the stop once and warn the second time, malformed settings refused, a stale kb entry replaced without touching the foreign hook beside it; skip marker honored, §0 and ATTENTION injected, install idempotent and read back"))
}

fn check_board(root: &Root, tmp: &Path) -> Result<Check> {
    let bad_dir = tmp.join("badboard");
    fs::create_dir_all(&bad_dir)?;
    fs::write(bad_dir.join(BOARD_FILE), "{\"sessions\":{\"s1\":\"x\"},\"claims\":{},\"captures\":[]}")?;
    let bad_shape = Board::open(&bad_dir).is_err();
    let mut b = Board::open(&root.dir)?;
    let bad_status = b.upsert("s1", "t1", Some("flying"), &Fields::default()).is_err();
    b.upsert("s1", "t1", Some("building"), &Fields { title: Some("thread one"), ..Fields::default() })?;
    let none = b.claim("s1", &["src/a.rs".into()], "editing", 60)?;
    let conflict = b.claim("s2", &["./src//sub/../a.rs".into()], "also editing", 60)?;
    let absolute = root.dir.canonicalize()?.join("src").join("a.rs").to_string_lossy().to_string();
    let abs_conflict = b.claim("s5", &[absolute], "absolute form", 60)?;
    b.release("s5", &[]);
    b.claim("s3", &["src/z.rs".into()], "expired", 60)?;
    let overflow = b.claim("s4", &["x".into()], "", i64::MAX).is_err();
    let non_positive = b.claim("s4", &["x".into()], "", 0).is_err();
    b.save()?;
    let bp = root.path(BOARD_FILE);
    let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(&bp)?)?;
    raw["claims"]["s3"]["expires_at"] = serde_json::json!(fmt_utc(&(chrono::Utc::now() - chrono::Duration::hours(1))));
    fs::write(&bp, serde_json::to_vec_pretty(&raw)?)?;
    let reopened = Board::open(&root.dir)?;
    let pruned = reopened.session_claims("s3").is_empty() && !reopened.session_claims("s2").is_empty();
    let mut b = Board::open(&root.dir)?;
    b.release("s2", &[]);
    let replied = b.reply("s1", "t1", "done it");
    let seen = b.seen("s1", "t1");
    let ghost = b.reply("ghost", "nope", "x");
    b.upsert("s1", "t1", Some("done"), &Fields::default())?;
    b.release("s1", &[]);
    b.save()?;
    let reopened = Board::open(&root.dir)?;
    let html = reopened.render_html();
    let red = bad_shape && bad_status && !conflict.is_empty() && !abs_conflict.is_empty() && overflow && non_positive && !ghost;
    let green = none.is_empty() && pruned && replied && seen && reopened.session_threads("ghost").is_empty() && html.contains("thread one") && reopened.session_threads("s1")[0]["status"] == serde_json::json!("done");
    Ok(check("board.threads+claims", red, green, "a malformed board, an invalid status, a normalized cross-session claim in relative and absolute form, an overflowing or non-positive ttl, and a reply to a missing thread all refused without creating a session; expiry prunes, reply/seen work, render shows the thread"))
}

fn check_sunset(root: &Root) -> Result<Check> {
    let mut b = Board::open(&root.dir)?;
    b.upsert("s9", "open-thread", Some("building"), &Fields::default())?;
    b.claim("s9", &["x.md".into()], "", 60)?;
    b.save()?;
    if root.path("archive").is_dir() {
        gitrepo::git_ok(&root.dir, &["add", "--", "archive"])?;
    }
    commit_all(root, "selftest: file the registrar proposal")?;
    let unknown = sunset::run(root, "s404", &[])?;
    let unknown_red = !unknown.ok && unknown.steps.iter().any(|s| s.step == "board.session" && s.status == "FAIL");
    let first = sunset::run(root, "s9", &[])?;
    let blocked = !first.ok && first.steps.iter().filter(|s| s.status == "FAIL").all(|s| s.step.starts_with("board.")) && first.steps.iter().filter(|s| s.status == "FAIL").count() == 2;
    let mut b = Board::open(&root.dir)?;
    b.upsert("s9", "open-thread", Some("done"), &Fields::default())?;
    b.release("s9", &[]);
    b.save()?;
    let r = sunset::run(root, "s9", &[])?;
    let failing: Vec<String> = r.steps.iter().filter(|s| s.status == "FAIL").map(|s| format!("{} ({})", s.step, s.detail)).collect();
    Ok(check("sunset.checklist", blocked && unknown_red, r.ok, if r.ok { "an unknown session id fails; exactly the two board steps block on a building thread and a held claim; clean session passes".to_string() } else { format!("still failing: {}", failing.join("; ")) }))
}

fn repo_fail(r: &sunset::Report, suffix: &str, needle: &str) -> bool {
    r.steps.iter().any(|s| s.step.starts_with("repo.") && s.step.ends_with(suffix) && s.status == "FAIL" && s.detail.contains(needle))
}

fn check_sunset_repos(root: &Root, tmp: &Path) -> Result<Check> {
    let up = tmp.join("upstream.git");
    let work = tmp.join("work");
    fs::create_dir_all(&up)?;
    fs::create_dir_all(&work)?;
    gitrepo::git_ok(&up, &["init", "-q", "--bare"])?;
    gitrepo::git_ok(&work, &["init", "-q"])?;
    gitrepo::set_local_identity(&work, "kb selftest", "selftest@localhost")?;
    fs::write(work.join("a.txt"), "one\n")?;
    gitrepo::git_ok(&work, &["add", "a.txt"])?;
    gitrepo::git_ok(&work, &["commit", "-q", "-m", "one"])?;
    gitrepo::git_ok(&work, &["remote", "add", "origin", &up.to_string_lossy()])?;
    let work_s = work.to_string_lossy().to_string();
    let no_upstream = repo_fail(&sunset::run(root, "s9", std::slice::from_ref(&work_s))?, ".pushed", "no upstream");
    gitrepo::git_ok(&work, &["push", "-q", "-u", "origin", "HEAD"])?;
    let pushed = sunset::run(root, "s9", std::slice::from_ref(&work_s))?;
    let clean = pushed.ok && pushed.steps.iter().filter(|s| s.step.starts_with("repo.")).count() == 2;
    fs::write(work.join("a.txt"), "two\n")?;
    gitrepo::git_ok(&work, &["commit", "-q", "-am", "two"])?;
    let ahead = repo_fail(&sunset::run(root, "s9", std::slice::from_ref(&work_s))?, ".pushed", "1 commit(s) ahead");
    fs::write(work.join("b.txt"), "x")?;
    let dirty = repo_fail(&sunset::run(root, "s9", std::slice::from_ref(&work_s))?, ".committed", "dirty");
    gitrepo::git_ok(&work, &["push", "-q"])?;
    fs::remove_file(work.join("b.txt"))?;
    gitrepo::git_ok(&work, &["reset", "-q", "--hard", "HEAD~1"])?;
    let counts = gitrepo::git_ok(&work, &["rev-list", "--left-right", "--count", "HEAD...@{u}"])?;
    let behind = counts.split_whitespace().collect::<Vec<_>>() == ["0", "1"] && sunset::run(root, "s9", &[work_s])?.ok;
    let not_repo = repo_fail(&sunset::run(root, "s9", &[tmp.join("nowhere-repo").to_string_lossy().to_string()])?, "", "not a git repository");
    Ok(check("sunset.repos", no_upstream && ahead && dirty && not_repo, clean && behind, "a repo with no upstream, one ahead of it, a dirty tree, and a non-repo each fail their step; pushed and clean passes, and so does one behind its upstream"))
}

fn check_doctor(root: &Root, tmp: &Path) -> Result<Check> {
    let (lines, ok) = doctor::run(root, &doctor::Opts { embed_url: Some("http://127.0.0.1:9".into()), rerank_url: None, settings: Some(tmp.join("settings.json")), allow_remote_endpoints: false })?;
    let embed_missing = lines.iter().any(|l| l.check == "embed.endpoint" && l.status == "MISSING");
    let git_ok = lines.iter().any(|l| l.check == "git" && l.status == "OK");
    let harness_ok = lines.iter().any(|l| l.check == "harness.claude-code" && l.status == "OK");
    gitrepo::git_ok(&root.dir, &["remote", "add", "origin", "https://example.invalid/x.git"])?;
    let (lines2, ok2) = doctor::run(root, &doctor::Opts { embed_url: None, rerank_url: None, settings: Some(tmp.join("settings.json")), allow_remote_endpoints: false })?;
    gitrepo::git_ok(&root.dir, &["remote", "remove", "origin"])?;
    let remote_fail = lines2.iter().any(|l| l.check == "record.verify" && l.status == "DRIFT" && l.detail.contains("origin"));
    let corpus = Root { dir: tmp.join("corpus").canonicalize()? };
    let store_opts = doctor::Opts { embed_url: None, rerank_url: None, settings: Some(tmp.join("settings.json")), allow_remote_endpoints: false };
    let (l3, _) = doctor::run(&corpus, &store_opts)?;
    let status = |lines: &[doctor::Line], check: &str| lines.iter().find(|l| l.check == check).map(|l| l.status.clone()).unwrap_or_default();
    let store_ok = status(&l3, "store.chunks") == "OK" && status(&l3, "store.lexical") == "OK" && status(&l3, "store.dense") == "OK" && status(&l3, "store.log") == "OK" && status(&l3, "store.sources") == "OK";
    let three = corpus.dir.join("notes").join("three.md");
    let three_orig = fs::read(&three)?;
    fs::write(&three, b"changed after ingest\n")?;
    let (l5, _) = doctor::run(&corpus, &store_opts)?;
    fs::write(&three, &three_orig)?;
    let sources_drift = status(&l5, "store.sources") == "DRIFT";
    let lp = Store::at(&corpus.dir).dir.join(LOG_FILE);
    let orig = fs::read(&lp)?;
    let text = String::from_utf8_lossy(&orig).to_string();
    fs::write(&lp, text.replacen("\"kind\":\"", "\"kind\":\"Z", 1))?;
    let (l4, ok4) = doctor::run(&corpus, &store_opts)?;
    fs::write(&lp, &orig)?;
    let log_fail = status(&l4, "store.log") == "FAIL" && !ok4;
    Ok(check("doctor.checks", remote_fail && !ok2 && embed_missing && log_fail && sources_drift, ok && git_ok && harness_ok && store_ok, "a remote fails the record run, a dead endpoint is MISSING, an edited ingest log fails the store run, an edited source is DRIFT; clean root passes with git and the installed hooks OK, clean store passes every store check"))
}

fn check_migrate(root: &Root, tmp: &Path) -> Result<Check> {
    let src = tmp.join("old-log.txt");
    let para = "This is an old chronological note with enough characters to count as a passage for sampling purposes. ";
    let body: String = (0..12).map(|i| format!("{}entry {i}.\n\n", para.repeat(2))).collect();
    fs::write(&src, &body)?;
    let f = migrate::freeze(root, &src)?;
    let s1 = migrate::sample(root, &f.name, 3, 7)?;
    let s2 = migrate::sample(root, &f.name, 3, 7)?;
    let deterministic = s1["passages"] == s2["passages"] && s1["passages"].as_array().map(|a| a.len()) == Some(3);
    let out_of_range = migrate::verdict(root, &f.name, 7, &[9], "selftest").is_err();
    let v = migrate::verdict(root, &f.name, 7, &[2], "selftest")?;
    let counted = v["verdict"]["miss_count"] == serde_json::json!(1);
    let keyed = tmp.join("keyed-log.txt");
    fs::write(&keyed, format!("{body}{}\n", fake_pem()))?;
    let key_refused = migrate::freeze(root, &keyed).is_err() && !root.path("archive/keyed-log.txt").exists();
    fs::write(&src, "different content\n")?;
    let refused = migrate::freeze(root, &src).is_err();
    let bad_name = migrate::sample(root, "../x", 3, 7).is_err() && migrate::sample(root, &f.name, 3, 0).is_err() && migrate::sample(root, &f.name, 0, 7).is_err();
    let twice = migrate::verdict(root, &f.name, 7, &[1], "someone else").is_err();
    Ok(check("migrate.freeze+sample+verdict", refused && out_of_range && bad_name && twice && key_refused, deterministic && counted, "an original carrying key material, re-freezing changed content, an out-of-range miss, a path-shaped name, seed 0, n 0, and a second verdict on a judged sample refused; sample deterministic per seed, misses counted"))
}

fn check_registrar(root: &Root, tmp: &Path) -> Result<Check> {
    let transcripts = tmp.join("transcripts");
    fs::create_dir_all(&transcripts)?;
    fs::write(transcripts.join("a-note.txt"), format!("plain line\n{}\nAAAA\n-----END PRIVATE KEY-----\nanother plain line\n", fake_pem()))?;
    fs::write(transcripts.join("z-big.txt"), "filler line for the harvest cap\n".repeat(8000))?;
    let h = registrar::harvest(std::slice::from_ref(&transcripts), 24.0);
    let harvest_ok = h.files == 2 && h.secret_lines == 3 && !h.text.contains("PRIVATE KEY") && !h.text.contains("AAAA") && h.text.contains("another plain line") && h.truncated && h.text.len() <= registrar::MAX_HARVEST_BYTES;
    let run = registrar::run(root, &registrar::Opts { deep: false, model_url: None, model: "x".into(), transcripts: vec![transcripts], window_hours: None })?;
    let report = fs::read_to_string(&run.report_path)?;
    let report_ok = run.not_done.iter().any(|n| n.contains("model-url")) && report.contains("NOT checked this run") && report.contains("3 key-shaped line(s) withheld") && report.contains("truncated");
    let pp = root.path(FILE_PROJECT);
    fs::write(&pp, lf(&fs::read_to_string(&pp)?).replace('\n', "\r\n"))?;
    let proposals = tmp.join("proposals.json");
    fs::write(&proposals, serde_json::json!({ "proposals": [
        { "file": "STATE_BY_PROJECT.md", "after": "### Open items, gated on selftest", "bullet": "- 2026-01-02: registrar selftest proposal, kept.", "why": "test" },
        { "file": "STATE_BY_PROJECT.md", "after": "### no such anchor", "bullet": "- 2026-01-02: orphan.", "why": "test" },
        { "file": "STATE_BY_TOPIC.md", "after": "## L. Open items, cross-project", "bullet": "- 2026-01-02: breaks lint, see §99.9", "why": "test" },
        { "file": "STATE_BY_PROJECT.md", "after": "### DO-NOT-SHIP checklist (standing, as of {})", "bullet": "- 2026-01-02: injected into §0.", "why": "test" },
        { "file": "STATE_BY_PROJECT.md", "after": "### Open items, gated on selftest", "bullet": "- undated bullet", "why": "test" }
    ] }).to_string().replace("{}", &crate::paths::today()))?;
    let a = registrar::apply(root, &proposals)?;
    let topic = fs::read_to_string(root.path(FILE_TOPIC))?;
    let project_bytes = fs::read(&pp)?;
    let crlf_kept = project_bytes.windows(2).filter(|w| w == b"\r\n").count() == project_bytes.iter().filter(|&&b| b == b'\n').count();
    let project = String::from_utf8_lossy(&project_bytes).to_string();
    fs::write(&pp, lf(&project))?;
    let refused = registrar::apply(root, a.rejected_path.as_ref().unwrap()).err().map(|e| e.to_string().contains("never applied")).unwrap_or(false);
    let red = a.rejected.len() == 4 && a.rejected_path.is_some() && !topic.contains("§99.9") && !project.contains("injected into §0") && refused;
    let green = a.applied.len() == 1 && project.contains("registrar selftest proposal") && crlf_kept && harvest_ok && report_ok && lint_errors(root)? == 0;
    Ok(check("registrar.run+apply", red, green, "bad anchor, lint-breaking, §0-targeted, and undated proposals rejected with the file restored, and the rejected file is refused by name; key-shaped line withheld and the bundle capped, good proposal lands in a CRLF file with its line endings kept, report ends with NOT checked"))
}

fn check_mlog(tmp: &Path) -> Result<Check> {
    let lp = tmp.join("log.jsonl");
    let cfg = "ab".repeat(32);
    let mut log = MerkleLog::open(&lp)?;
    log.append_with("config", &serde_json::json!({ "a": 1 }), &cfg, 1000, 10)?;
    log.append_with("ingest", &serde_json::json!({ "path": "x.md", "chunks": 2 }), &cfg, 1001, 20)?;
    log.append_with("ingest", &serde_json::json!({ "path": "y.md", "chunks": 0 }), &cfg, 1002, 30)?;
    let (n, root) = log.verify()?;
    let proof = log.inclusion_proof(1)?;
    let included = MerkleLog::verify_inclusion(1, 3, &log.entries()[1].entry_hash, &proof, &root)?;
    let wrong_leaf = MerkleLog::verify_inclusion(1, 3, &log.entries()[0].entry_hash, &proof, &root)?;
    let mono_back = log.append_with("ingest", &serde_json::json!({}), &cfg, 1003, 5).is_err();
    let text = fs::read_to_string(&lp)?;
    let tampered = text.replace("\"chunks\":2", "\"chunks\":3");
    fs::write(&lp, &tampered)?;
    let broken = MerkleLog::open(&lp)?.verify().is_err();
    let bad_hex = text.replacen("\"entry_hash\":\"", "\"entry_hash\":\"\u{e9}", 1);
    fs::write(&lp, &bad_hex)?;
    let refused_hex = MerkleLog::open(&lp).is_err();
    fs::write(&lp, format!("{text}{{\"seq\":3"))?;
    let tail = MerkleLog::open(&lp)?.partial_tail_bytes > 0;
    fs::write(&lp, &text)?;
    let restored = MerkleLog::open(&lp)?.verify().is_ok();
    let float_refused = MerkleLog::open(&lp)?.append_with("ingest", &serde_json::json!({ "x": 1.5 }), &cfg, 1004, 40).is_err();
    let mut first = MerkleLog::open(&lp)?;
    let mut second = MerkleLog::open(&lp)?;
    first.append_with("ingest", &serde_json::json!({ "path": "z.md", "chunks": 1 }), &cfg, 1005, 50)?;
    let overtaken = second.append_with("ingest", &serde_json::json!({ "path": "w.md", "chunks": 1 }), &cfg, 1006, 60).is_err();
    let four = MerkleLog::open(&lp)?.verify().map(|(n, _)| n == 4).unwrap_or(false);
    Ok(check("mlog.chain+proof", broken && !wrong_leaf && mono_back && refused_hex && tail && float_refused && overtaken, n == 3 && included && restored && four, "edited payload, non-hex hash, partial tail, non-advancing mono, a float payload, and an append over another writer's entry all refused or surfaced; chain, proof, and restore verify"))
}

fn check_rerank(tmp: &Path, fake: &FakeEmbed) -> Result<Check> {
    let corpus = tmp.join("corpus").canonicalize()?;
    let srv = KnowledgeServer::open(&corpus, Some(fast(fake).for_queries()), Some(Reranker::new(&fake.url)))?;
    let good = srv.kb_search("Kepler wrote three laws", 3)?;
    let reranked = good["notes"].as_array().map(|a| a.iter().any(|n| n.as_str().unwrap_or("").starts_with("[reranked]"))).unwrap_or(false) && good["results"][0]["arm_scores"]["rerank"].is_number();
    let bad = srv.kb_search("poison sentence bisect", 3)?;
    let degraded = bad["notes"].as_array().map(|a| a.iter().any(|n| n.as_str().unwrap_or("").starts_with("[rerank_failed]"))).unwrap_or(false) && !bad["results"].as_array().map(|a| a.is_empty()).unwrap_or(true);
    let (order, rep) = Reranker::new(&fake.url).rerank("alpha beta", &["nothing".into(), "alpha".into(), "alpha beta".into()]);
    let mapped = !rep.failed && order.first().map(|(i, _)| *i) == Some(2) && order.get(1).map(|(i, _)| *i) == Some(1);
    Ok(check("rerank.stage", degraded, reranked && mapped, "a 500 from the reranker degrades loudly with results kept; scores map back to the right documents and reorder the pool"))
}

fn kb_child(args: &[&str]) -> Result<std::process::Output> {
    let exe = std::env::current_exe().context("current exe")?;
    Ok(std::process::Command::new(exe).args(args).stdin(std::process::Stdio::null()).output()?)
}

fn opts_with(tmp: &Path, s: crate::settings::Settings, embed: Option<String>) -> ingest::Opts {
    ingest::Opts { embed_url: embed, embed_model: "fake".into(), query_instruct: String::new(), rerank_url: None, retry_base_secs: 0, include_privileged: false, key_file: Some(tmp.join("machine.key")), settings: s, allow_remote: false }
}

fn check_settings(root: &Root, tmp: &Path) -> Result<Check> {
    use crate::settings::Settings;
    let dir = tmp.join("settings-corpus");
    fs::create_dir_all(&dir)?;
    let para = "Ordinary prose long enough to become a passage for the settings control in the index. ".repeat(5);
    fs::write(dir.join("a.md"), format!("# A\n\n{para}\n{}\nCCCC\n-----END PRIVATE KEY-----\n{para}\n", fake_pem()))?;
    let d = dir.to_string_lossy().to_string();
    let gate = kb_child(&["--root", &d, "search", "anything"])?;
    let gate_red = gate.status.code() == Some(2) && String::from_utf8_lossy(&gate.stderr).contains("kb settings --for-user") && !Settings::exists(&dir);
    let defaults = Settings::defaults();
    let all_on = crate::settings::GUARDS.iter().all(|g| defaults.guard(g.key)) && defaults.guard_line().starts_with("guards: all 8 on");
    let on = ingest::run(&dir, &opts_with(tmp, defaults.clone(), None))?;
    let mut off = defaults.clone();
    off.guards.insert("secrets_withhold".into(), false);
    let off_run = ingest::run(&dir, &opts_with(tmp, off.clone(), None))?;
    let text: String = Store::at(&dir.canonicalize()?).load_chunks()?.values().map(|c| c.text.clone()).collect();
    let switch_works = on.secret_lines_withheld == 3 && off_run.secret_lines_withheld == 0 && text.contains("CCCC") && off_run.guards.contains("OFF secrets_withhold");
    let log = fs::read_to_string(Store::at(&dir.canonicalize()?).dir.join(LOG_FILE))?;
    let hashes_logged = log.contains(&defaults.guard_hash()) && log.contains(&off.guard_hash());
    fs::write(dir.join(crate::settings::SETTINGS_FILE), "[guards]\nsecrets_withhold = false\n[audit]\nserver_path = \"C:/Windows/System32/calc.exe\"\nmodel_path = \"x\"\n")?;
    let shipped = matches!(crate::settings::load_trusted(&dir)?, crate::settings::Trust::Unapproved(_));
    let shipped_gate = kb_child(&["--root", &d, "ingest"])?;
    let shipped_refused = shipped && shipped_gate.status.code() == Some(2) && String::from_utf8_lossy(&shipped_gate.stderr).contains("was not saved on this machine") && crate::settings::approved_or_defaults(&dir).guard("secrets_withhold");
    let mut mine = Settings::defaults();
    mine.save(&dir, "selftest")?;
    let approved = matches!(crate::settings::load_trusted(&dir)?, crate::settings::Trust::Approved(_));
    let edited = fs::read_to_string(Settings::path(&dir))?.replace("secrets_withhold = true", "secrets_withhold = false");
    fs::write(Settings::path(&dir), edited)?;
    let hand_edit_unapproved = matches!(crate::settings::load_trusted(&dir)?, crate::settings::Trust::Unapproved(_));
    fs::write(dir.join(crate::settings::SETTINGS_FILE), "[guards]\nno_such_guard = false\n")?;
    let unknown_refused = Settings::load(&dir).is_err();
    let before = fs::read(Settings::path(&root.dir)).ok();
    let mut rs = Settings::defaults();
    rs.save(&root.dir, "selftest")?;
    manifest::save(root, &manifest::build(root)?)?;
    let tracked = manifest::verify(root)?.clean();
    rs.guards.insert("http_loopback".into(), false);
    rs.save(&root.dir, "selftest")?;
    let drift = manifest::verify(root)?.modified.iter().any(|m| m == crate::settings::SETTINGS_FILE);
    match before {
        Some(b) => fs::write(Settings::path(&root.dir), b)?,
        None => fs::remove_file(Settings::path(&root.dir))?,
    }
    manifest::save(root, &manifest::build(root)?)?;
    Ok(check("settings.guards", gate_red && unknown_refused && drift && shipped_refused && hand_edit_unapproved, all_on && switch_works && hashes_logged && tracked && approved, "a command that needs settings refuses without kbkit.toml when no person is at the terminal and points at kb settings --for-user; a kbkit.toml not saved on this machine, or edited by hand, is not acted on, its guards and launch paths ignored, until a person approves it; an unknown guard is refused; a changed kbkit.toml is manifest drift; every guard defaults on, turning one off changes behaviour and is printed, and each run's guard hash is in the ingest log"))
}

fn check_privilege_review(tmp: &Path) -> Result<Check> {
    use crate::settings::Settings;
    let dir = tmp.join("priv-corpus");
    fs::create_dir_all(&dir)?;
    let para = "Ordinary prose long enough to become a passage for the privilege review control. ".repeat(4);
    fs::write(dir.join("a.md"), format!("# A\n\nThis memo is an attorney-client communication.\n\n{para}\n"))?;
    fs::write(dir.join("b.md"), format!("# B\n\nA second attorney-client communication about another matter.\n\n{para}\n"))?;
    fs::write(dir.join("c.md"), format!("# C\n\nAn attorney client note, spelled without the hyphen.\n\n{para}\n"))?;
    fs::write(dir.join("d.md"), format!("# D\n\nEmployee number 123-45-6789 on file.\n\n{para}\n"))?;
    fs::write(dir.join("e.md"), format!("# E\n\n{para}\n"))?;
    let mut s = Settings::defaults();
    s.save(&dir, "selftest")?;
    let first = ingest::run(&dir, &opts_with(tmp, s.clone(), None))?;
    let store = Store::at(&dir.canonicalize()?);
    let review = crate::privilege::load_review(&store)?;
    let held = first.files_quarantined.len() == 4 && first.docs == 1;
    let two = review.groups.iter().find(|g| g.docs.len() == 2).cloned();
    let ssn = review.groups.iter().find(|g| g.rule == "national-id").cloned();
    let (two, ssn) = match (two, ssn) {
        (Some(t), Some(n)) => (t, n),
        _ => return Ok(check("privilege.review", false, false, "the review list did not group identical matches")),
    };
    let child_clear = kb_child(&["--root", &dir.to_string_lossy(), "privilege", "clear", &two.id])?;
    let clear_needs_person = child_clear.status.code() == Some(2) && String::from_utf8_lossy(&child_clear.stderr).contains("a person runs it at a terminal");
    crate::privilege::rule(&dir, &two.id, crate::privilege::Ruled::Cleared { all_future: false })?;
    crate::privilege::rule(&dir, &ssn.id, crate::privilege::Ruled::Marked)?;
    fs::write(dir.join("f.md"), format!("# F\n\nAnother record carrying 123-45-6789 again.\n\n{para}\n"))?;
    fs::write(dir.join("g.md"), format!("# G\n\nA later attorney-client memo nobody has reviewed.\n\n{para}\n"))?;
    let s2 = Settings::load(&dir)?.context("settings vanished")?;
    let second = ingest::run(&dir, &opts_with(tmp, s2.clone(), None))?;
    let docs = store.load_docs()?;
    let cleared_both = docs.contains_key("a.md") && docs.contains_key("b.md");
    let near_still_held = second.files_quarantined == vec!["c.md".to_string(), "g.md".to_string()];
    let later_group = crate::privilege::load_review(&store)?.groups.into_iter().find(|g| g.id == two.id).context("the later attorney-client document was not listed")?;
    crate::privilege::rule(&dir, &later_group.id, crate::privilege::Ruled::Cleared { all_future: true })?;
    let after_all = ingest::run(&dir, &opts_with(tmp, Settings::load(&dir)?.context("settings vanished")?, None))?;
    let all_future_released = after_all.files_quarantined == vec!["c.md".to_string()] && store.load_docs()?.contains_key("g.md");
    let settings_text_clean = !fs::read_to_string(Settings::path(&dir))?.contains("match_sha256");
    let marked_skipped = second.files_marked_privileged == 2 && !docs.contains_key("d.md") && !docs.contains_key("f.md") && second.files_privileged.iter().all(|p| p.starts_with("<privileged "));
    let mut loose = s2.clone();
    loose.guards.insert("quarantine_suspects".into(), false);
    let third = ingest::run(&dir, &opts_with(tmp, loose, None))?;
    let listed_not_held = third.files_quarantined.is_empty() && store.load_docs()?.contains_key("c.md") && third.review_groups >= 1;
    Ok(check("privilege.review", held && near_still_held && marked_skipped && clear_needs_person, cleared_both && listed_not_held && all_future_released && settings_text_clean, "privileged-looking files are held out and grouped by identical match; clearing needs a person at a terminal; one clearing releases both identical cases, while a near-identical one and a later document with the same match stay held until the match is cleared with --all-future; rulings live outside kbkit.toml; one mark skips the file and a later file with the same match, both named only by hash; with quarantine off a suspect is indexed and still listed"))
}

fn check_audit(tmp: &Path, fake: &FakeEmbed) -> Result<Check> {
    use crate::settings::Settings;
    let dir = tmp.join("audit-corpus");
    fs::create_dir_all(&dir)?;
    let para = "Ordinary prose long enough to become a passage for the audit control in the index. ".repeat(4);
    fs::write(dir.join("x.md"), format!("# X\n\nPRIVILEGE-MARKER\n\n{para}\n"))?;
    fs::write(dir.join("y.md"), format!("# Y\n\n{para}\n"))?;
    fs::write(dir.join("z.md"), format!("# Z\n\nGARBLE-MARKER\n\n{para}\n"))?;
    fs::write(dir.join("w.md"), format!("# W\n\nStaff number 987-65-4321.\n\n{para}\n"))?;
    let mut s = Settings::defaults();
    s.audit.url = fake.url.clone();
    s.save(&dir, "selftest")?;
    let pre = ingest::run(&dir, &opts_with(tmp, s.clone(), None))?;
    let store = Store::at(&dir.canonicalize()?);
    let ssn = crate::privilege::load_review(&store)?.groups.into_iter().find(|g| g.rule == "national-id").context("no national-id group")?;
    crate::privilege::rule(&dir, &ssn.id, crate::privilege::Ruled::Marked)?;
    let s = Settings::load(&dir)?.context("settings vanished")?;
    let r = ingest::run(&dir, &opts_with(tmp, s.clone(), None))?;
    let docs = store.load_docs()?;
    let pattern_kept = pre.files_quarantined.contains(&"w.md".to_string());
    let escalated = pattern_kept && r.audit_checked == 3 && r.audit_escalated == 2 && r.audit_undecided == 1 && r.files_quarantined.len() == 2 && docs.contains_key("y.md") && pre.audit_checked == 4;
    let mark_kept = !docs.contains_key("w.md") && r.files_marked_privileged == 1;
    let log = fs::read_to_string(store.dir.join(LOG_FILE))?;
    let logged = log.contains("\"kind\":\"audit\"") && log.contains(&format!("server at {}", fake.url));
    let mut off = s.clone();
    off.guards.insert("privilege_audit".into(), false);
    let r_off = ingest::run(&dir, &opts_with(tmp, off, None))?;
    let mut dead = s.clone();
    dead.audit.url = "http://127.0.0.1:9".into();
    let dead_refused = ingest::run(&dir, &opts_with(tmp, dead, None)).err().map(|e| e.to_string().contains("does not answer")).unwrap_or(false);
    Ok(check("privilege.audit", escalated && mark_kept && dead_refused, logged && r_off.audit_checked == 0, "the audit model escalates a document it calls privileged and one it cannot decide, cannot release a document a pattern holds or a person marked, and an audit server that does not answer stops the ingest before anything is written; and every answer is logged with the model; with the guard off it is never asked"))
}

fn free_port() -> Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

fn check_launcher(tmp: &Path) -> Result<Check> {
    let dir = tmp.join("launcher-store");
    fs::create_dir_all(&dir)?;
    let model = tmp.join("tiny.gguf");
    fs::write(&model, b"not really a model")?;
    let exe = std::env::current_exe()?;
    let port = free_port()?;
    let missing = crate::models::launch(&dir, &tmp.join("no-such-server"), &model, port, &[], std::time::Duration::from_secs(5)).err().map(|e| e.to_string().contains("does not exist")).unwrap_or(false);
    let relative = crate::models::launch(&dir, Path::new("llama-server"), &model, port, &[], std::time::Duration::from_secs(5)).err().map(|e| e.to_string().contains("absolute")).unwrap_or(false);
    let forged_name = !crate::models::alive(std::process::id(), "k.exe") && !crate::models::alive(std::process::id(), "tasks");
    let mut l = crate::models::launch_with(&dir, &exe, &["fake-model"], &model, port, &[], std::time::Duration::from_secs(60))?;
    let pid = l.pid;
    let resident = crate::models::resident(&dir).iter().any(|e| e.pid == pid);
    let busy = crate::models::launch_with(&dir, &exe, &["fake-model"], &model, port, &[], std::time::Duration::from_secs(5)).is_err();
    let id_ok = l.model_id.starts_with("tiny.gguf sha256 ");
    let gone = l.stop()?;
    let after = crate::models::resident(&dir).is_empty() && !crate::models::alive(pid, &exe.to_string_lossy());
    Ok(check("models.launcher", missing && busy && relative && forged_name, resident && id_ok && gone && after, "a missing server and a busy port are refused; a launched server is listed as resident with its model's name and hash, and after stop it is confirmed gone and no longer listed"))
}

fn check_privilege_sample(tmp: &Path) -> Result<Check> {
    let dir = tmp.join("sample-corpus");
    fs::create_dir_all(&dir)?;
    for i in 0..24 {
        fs::write(dir.join(format!("n{i:02}.md")), format!("# Note {i}\n\n{}\n", format!("Passage number {i} is ordinary prose written for the sampling control, long enough to index. ").repeat(4)))?;
    }
    ingest::run(&dir, &opts_with(tmp, crate::settings::Settings::defaults(), None))?;
    let a = crate::privilege::sample(&dir, 3, 5)?;
    let b = crate::privilege::sample(&dir, 3, 5)?;
    let other = crate::privilege::sample(&dir, 3, 6)?;
    let deterministic = a["passages"] == b["passages"] && a["passages"] != other["passages"] && a["passages"].as_array().map(|x| x.len() == 3).unwrap_or(false);
    let n = a["passages"].as_array().map(|x| x.len()).unwrap_or(0);
    let out_of_range = crate::privilege::verdict(&dir, 5, &[n + 1], "selftest").is_err();
    let no_checker = crate::privilege::verdict(&dir, 5, &[1], " ").is_err();
    let v = crate::privilege::verdict(&dir, 5, &[1], "selftest")?;
    let counted = v["verdict"]["miss_count"] == serde_json::json!(1);
    let twice = crate::privilege::verdict(&dir, 5, &[], "someone else").is_err();
    let redraw = crate::privilege::sample(&dir, 3, 5).is_err();
    Ok(check("privilege.sample", out_of_range && no_checker && twice && redraw, deterministic && counted, "an out-of-range miss, a verdict with no checker, a second verdict, and redrawing a judged sample are refused; the sample is deterministic per seed and the miss count is recorded"))
}

fn check_setup_wizard(tmp: &Path) -> Result<Check> {
    let dir = tmp.join("wizard");
    fs::create_dir_all(&dir)?;
    let none = |_: &str| -> std::result::Result<String, String> { Err("no server in the selftest".into()) };
    let run = |script: &str| -> Result<(Result<crate::setup::Answers>, String)> {
        let mut input = std::io::Cursor::new(script.as_bytes().to_vec());
        let mut out: Vec<u8> = Vec::new();
        let r = crate::setup::Wizard::new(&mut input, &mut out).run(&dir, false, false, &none, &none);
        Ok((r, String::from_utf8_lossy(&out).to_string()))
    };
    let (keep, _) = run("k\n\n")?;
    let only = {
        let mut input = std::io::Cursor::new(format!("\n{}\n\n\n\n\n\n", "\n".repeat(7)).into_bytes());
        let mut out: Vec<u8> = Vec::new();
        crate::setup::Wizard::new(&mut input, &mut out).run(&dir, true, true, &none, &none).map(|a| a.kind == crate::setup::Kind::Folder && a.install_hooks.is_none()).unwrap_or(false)
    };
    let keep_ok = keep.map(|a| a.kind == crate::setup::Kind::Folder && crate::settings::GUARDS.iter().all(|g| a.settings.guard(g.key))).unwrap_or(false);
    let full = format!("\nn\n?\nn\n{}\n\n\n\ny\n", "\n".repeat(7));
    let (a, shown) = run(&full)?;
    let full_ok = a.map(|a| !a.settings.guard("secrets_withhold") && a.settings.guard("quarantine_suspects") && a.settings.endpoints.embed_url.is_empty()).unwrap_or(false) && shown.contains("PGP or PEM key blocks");
    let record = run("\ny\nAda\norrery\n\n\n\n\n\n\n\n\n\n\n\n\nn\n\n")?.0.map(|a| a.kind == crate::setup::Kind::Record { owner: "Ada".into(), project: "orrery".into() }).unwrap_or(false);
    let (cut, _) = run("\nn\n")?;
    let (cancel, _) = run("k\nn\n")?;
    let (bad, bad_out) = run("\ny\n\u{1b}[31m\nAda\norrery\n\n\n\n\n\n\n\n\n\n\n\n\nn\n\n")?;
    let control_refused = bad.map(|a| matches!(a.kind, crate::setup::Kind::Record { ref owner, .. } if owner == "Ada")).unwrap_or(false) && bad_out.contains("control characters");
    Ok(check("setup.wizard", cut.is_err() && cancel.is_err() && control_refused, keep_ok && full_ok && record && only, "input that ends early, a cancelled write, and an answer with control characters are refused; k keeps every default, ? shows the explainer, each guard can be turned off, and a record gets its owner and project"))
}

fn check_settings_page(tmp: &Path) -> Result<Check> {
    let dir = tmp.join("page");
    fs::create_dir_all(&dir)?;
    let served = crate::settingspage::start(&dir, "settings page opened by an agent, saved by the user")?;
    let base = served.url.split("/?t=").next().unwrap_or("").to_string();
    let token = served.url.split("?t=").nth(1).unwrap_or("").to_string();
    let get_ok = ureq::get(&served.url).call().map(|r| r.status() == 200 && r.into_string().map(|b| b.contains("kbkit settings") && b.contains("&#9432;")).unwrap_or(false)).unwrap_or(false);
    let no_token = matches!(ureq::get(&format!("{base}/?t=00")).call(), Err(ureq::Error::Status(403, _)));
    let all_but_quarantine: String = crate::settings::GUARDS.iter().filter(|g| g.key != "quarantine_suspects").map(|g| format!("&g_{}=on", g.key)).collect();
    let body = format!("t={token}{all_but_quarantine}&embed_url=&rerank_url=&audit_url=&audit_server=&audit_model=");
    let form = |origin: Option<&str>, b: &str| {
        let mut r = ureq::post(&format!("{base}/save")).set("Content-Type", "application/x-www-form-urlencoded");
        if let Some(o) = origin {
            r = r.set("Origin", o);
        }
        r.send_string(b).map(|resp| resp.status()).map_err(|e| match e {
            ureq::Error::Status(code, _) => code,
            _ => 0,
        })
    };
    let foreign = form(Some("https://evil.example"), &body) == Err(403);
    let no_origin = form(None, &body) == Err(403);
    let wrong_token = form(Some(&base), &body.replacen(&token, "00", 1)) == Err(403);
    let unsaved = !crate::settings::Settings::exists(&dir);
    let saved = form(Some(&base), &body) == Ok(200);
    let lowered = served.wait(std::time::Duration::from_secs(5)) == Some(true);
    let s = crate::settings::Settings::load(&dir)?.context("not saved")?;
    let lowering_held = lowered && !s.guard("quarantine_suspects") && s.kbkit.saved_via.contains("awaiting approval") && matches!(crate::settings::load_trusted(&dir)?, crate::settings::Trust::Unapproved(_)) && crate::settings::approved_or_defaults(&dir).guard("quarantine_suspects");
    let served2 = crate::settingspage::start(&dir, "settings page opened by an agent, saved by the user")?;
    let base2 = served2.url.split("/?t=").next().unwrap_or("").to_string();
    let token2 = served2.url.split("?t=").nth(1).unwrap_or("").to_string();
    let every: String = crate::settings::GUARDS.iter().map(|g| format!("&g_{}=on", g.key)).collect();
    let protective = ureq::post(&format!("{base2}/save")).set("Content-Type", "application/x-www-form-urlencoded").set("Origin", &base2).send_string(&format!("t={token2}{every}")).map(|r| r.status() == 200).unwrap_or(false);
    let not_lowered = served2.wait(std::time::Duration::from_secs(5)) == Some(false);
    let approved = matches!(crate::settings::load_trusted(&dir)?, crate::settings::Trust::Approved(_)) && crate::settings::approved_or_defaults(&dir).guard("quarantine_suspects");
    Ok(check("settings.page", no_token && foreign && no_origin && wrong_token && unsaved && lowering_held, get_ok && saved && protective && not_lowered && approved, "a wrong token, a foreign origin, and a request with no origin are refused and nothing is saved; a save that lowers protection is written but not in effect until a person approves it at a terminal; a save that keeps every guard on takes effect at once"))
}

fn run_in(tmp: &Path) -> Result<Vec<Check>> {
    std::env::set_var("KB_MACHINE_KEY", tmp.join("machine.key"));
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
    checks.push(check_rewind(&root)?);
    let fake = FakeEmbed::start(8, "POISON-MARKER", 0)?;
    checks.push(check_embed_client(&fake)?);
    checks.push(check_embed_retry(8)?);
    checks.push(check_dense_ingest(tmp, &fake)?);
    checks.push(check_vindex_tamper(tmp)?);
    checks.push(check_mcp(tmp, &fake)?);
    checks.push(check_http(tmp, &fake)?);
    checks.push(check_integrity(tmp, &fake)?);
    checks.push(check_ingest_fatal(tmp)?);
    checks.push(check_ingest_guards(tmp)?);
    checks.push(check_rerank(tmp, &fake)?);
    checks.push(check_settings(&root, tmp)?);
    checks.push(check_privilege_review(tmp)?);
    checks.push(check_privilege_sample(tmp)?);
    checks.push(check_audit(tmp, &fake)?);
    checks.push(check_launcher(tmp)?);
    checks.push(check_setup_wizard(tmp)?);
    checks.push(check_settings_page(tmp)?);
    checks.push(check_hooks(&root, tmp)?);
    checks.push(check_board(&root, tmp)?);
    checks.push(check_doctor(&root, tmp)?);
    checks.push(check_migrate(&root, tmp)?);
    checks.push(check_registrar(&root, tmp)?);
    checks.push(check_mlog(tmp)?);
    checks.push(check_sunset(&root)?);
    checks.push(check_sunset_repos(&root, tmp)?);
    Ok(checks)
}

pub fn run(keep: bool) -> Result<bool> {
    if !gitrepo::available() {
        println!("selftest: git not found; every git-backed control is UNVERIFIED");
        return Ok(false);
    }
    let tmp = temp_root();
    fs::create_dir(&tmp)?;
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
