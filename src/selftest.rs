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
use crate::search;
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
