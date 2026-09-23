use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;

use crate::board::{Board, Fields, DEFAULT_TTL_MIN};
use crate::embed::DEFAULT_MODEL;
use crate::ignore::IgnoreRules;
use crate::mlog::{MerkleLog, LOG_FILE};
use crate::paths::{to_slash, Root};
use crate::store::Store;
use crate::{doctor, gitrepo, hooks, httpapi, ingest, init, lint, manifest, mcp, migrate, registrar, search, selftest, sunset};

#[derive(Parser)]
#[command(name = "kb", version, about = "kbkit: a project record and its controls, with a local search index and MCP tools. README.md explains every module.")]
pub struct Cli {
    #[arg(long, global = true, env = "KB_ROOT")]
    pub root: Option<PathBuf>,
    #[arg(long, global = true, env = "KB_ALLOW_REMOTE_ENDPOINTS")]
    pub allow_remote_endpoints: bool,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand)]
pub enum Cmd {
    #[command(about = "Lay down a new record: rule documents, state files, git with hooks, manifest; then run the selftest")]
    Init {
        #[arg(long)]
        owner: String,
        #[arg(long)]
        project: String,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        no_selftest: bool,
    },
    #[command(about = "Check the record: section and lineage references, dates, index freshness, key-shaped strings")]
    Lint {
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        staged: bool,
    },
    #[command(about = "Recompute the manifest and report drift, a remote, or a hook that is not executable")]
    Verify,
    #[command(about = "Accept a deliberate rule change, show the manifest, or hash a source tree")]
    Manifest {
        #[command(subcommand)]
        cmd: ManifestCmd,
    },
    #[command(about = "Drive every control to fail and to pass in a throwaway record")]
    Selftest {
        #[arg(long)]
        keep: bool,
    },
    #[command(about = "Tag the record for today, or rewind named files to a tag")]
    Git {
        #[command(subcommand)]
        cmd: GitCmd,
    },
    #[command(about = "Index a folder: lexical index, optional dense vectors, and an append-only log")]
    Ingest {
        #[arg(long, env = "KB_EMBED_URL")]
        embed_url: Option<String>,
        #[arg(long, env = "KB_EMBED_MODEL")]
        embed_model: Option<String>,
        #[arg(long, env = "KB_QUERY_INSTRUCT", default_value = "")]
        query_instruct: String,
        #[arg(long, env = "KB_RERANK_URL")]
        rerank_url: Option<String>,
        #[arg(long)]
        include_privileged: bool,
    },
    #[command(about = "Search the index and print verbatim passages with provenance")]
    Search {
        query: String,
        #[arg(short, long, default_value_t = 10)]
        k: usize,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        full: bool,
    },
    #[command(about = "Serve the read-only tools over MCP on stdio and/or a local HTTP port")]
    Serve {
        #[arg(long)]
        stdio: bool,
        #[arg(long)]
        http: Option<String>,
        #[arg(long, env = "KB_EMBED_URL")]
        embed_url: Option<String>,
        #[arg(long, env = "KB_RERANK_URL")]
        rerank_url: Option<String>,
        #[arg(long)]
        no_embed: bool,
        #[arg(long)]
        http_allow_remote: bool,
    },
    #[command(about = "Choose the settings, then lay down a record or prepare a folder to index")]
    Setup,
    #[command(about = "Open the settings page on this machine, with every setting and its explanation")]
    Settings {
        #[arg(long)]
        approve: bool,
        #[arg(long)]
        for_user: bool,
        #[arg(long)]
        no_open: bool,
        #[arg(long, default_value_t = 15)]
        timeout_min: u64,
    },
    #[command(about = "Review, clear, or mark privileged-looking documents; run the audit model; sample the index")]
    Privilege {
        #[command(subcommand)]
        cmd: PrivilegeCmd,
    },
    #[command(about = "List or stop model servers kb started")]
    Models {
        #[command(subcommand)]
        cmd: ModelsCmd,
    },
    #[command(hide = true)]
    FakeModel {
        #[arg(short = 'm')]
        model: Option<String>,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long)]
        port: u16,
        #[arg(long)]
        embedding: bool,
    },
    #[command(about = "Say which ignore rule decides a path")]
    Explain {
        path: String,
    },
    #[command(about = "The harness hooks: session start, stop, and compaction")]
    Hook {
        #[command(subcommand)]
        cmd: HookCmd,
    },
    #[command(about = "Install the hooks into a harness settings file")]
    Hooks {
        #[command(subcommand)]
        cmd: HooksCmd,
    },
    #[command(about = "The shared task board: threads, claims, inbox, replies")]
    Board {
        #[command(subcommand)]
        cmd: BoardCmd,
    },
    #[command(about = "The end-of-session checklist")]
    Sunset {
        #[arg(long)]
        session: String,
        #[arg(long)]
        repo: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Check what is actually present: git, record, store, endpoints, disk, RAM, hooks")]
    Doctor {
        #[arg(long, env = "KB_EMBED_URL")]
        embed_url: Option<String>,
        #[arg(long, env = "KB_RERANK_URL")]
        rerank_url: Option<String>,
        #[arg(long)]
        settings: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Freeze an original, sample it, and record a verdict on the sample")]
    Migrate {
        #[command(subcommand)]
        cmd: MigrateCmd,
    },
    #[command(about = "Harvest recent session text into dated proposals, and apply them through lint")]
    Registrar {
        #[command(subcommand)]
        cmd: RegistrarCmd,
    },
    #[command(about = "Verify the ingest log, print an inclusion proof, or check one")]
    Log {
        #[command(subcommand)]
        cmd: LogCmd,
    },
}

#[derive(Subcommand)]
pub enum ManifestCmd {
    #[command(about = "Re-baseline the manifest after a deliberate rule change")]
    Accept,
    #[command(about = "Print the manifest")]
    Show,
    #[command(about = "Print a manifest over a source checkout and its hash")]
    Source {
        #[arg(long)]
        dir: PathBuf,
    },
}

#[derive(Subcommand)]
pub enum GitCmd {
    #[command(about = "Tag HEAD as state-YYYY-MM-DD")]
    Tag,
    #[command(about = "Restore named files to a tag and commit; refuses to discard uncommitted work")]
    Rewind {
        tag: String,
        #[arg(required = true)]
        files: Vec<String>,
        #[arg(long)]
        discard_uncommitted: bool,
    },
}

#[derive(Subcommand)]
pub enum HookCmd {
    #[command(about = "SessionStart: emit ATTENTION.md and section 0")]
    Start,
    #[command(about = "Stop: block the first stop when the record is missing or its state files are stale or future-dated")]
    Stop,
    #[command(about = "PreCompact and PostCompact guardrails")]
    Compact {
        #[arg(long)]
        phase: String,
    },
}

#[derive(Subcommand)]
pub enum HooksCmd {
    #[command(about = "Write the four hook entries into a harness settings file and read them back")]
    Install {
        #[arg(long, default_value = "claude-code")]
        harness: String,
        #[arg(long)]
        settings: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub enum BoardCmd {
    #[command(about = "Start a thread")]
    Begin { session: String, id: String, #[arg(long)] title: Option<String>, #[arg(long)] note: Option<String> },
    #[command(about = "Mark a thread built")]
    Build { session: String, id: String, #[arg(long)] note: Option<String> },
    #[command(about = "Mark a thread committed")]
    Commit { session: String, id: String, #[arg(long)] note: Option<String> },
    #[command(about = "Mark a thread live")]
    Live { session: String, id: String, #[arg(long)] note: Option<String> },
    #[command(about = "Mark a thread done")]
    Done { session: String, id: String, #[arg(long)] note: Option<String> },
    #[command(about = "Mark a thread blocked, with the reason")]
    Block { session: String, id: String, #[arg(long)] note: String },
    #[command(about = "Set a thread's status and fields")]
    Set { session: String, id: String, status: String, #[arg(long)] title: Option<String>, #[arg(long)] note: Option<String>, #[arg(long)] decision: Option<String>, #[arg(long)] rec: Option<String> },
    #[command(about = "Name a session")]
    Session { session: String, #[arg(long)] name: String },
    #[command(about = "Remove a thread")]
    Rm { session: String, id: String },
    #[command(about = "Print the board")]
    Show,
    #[command(about = "Write the board as one HTML page")]
    Render { #[arg(long)] out: Option<PathBuf> },
    #[command(about = "Claim files for a session, warning on overlap")]
    Claim { session: String, #[arg(required = true)] paths: Vec<String>, #[arg(long, default_value = "")] note: String, #[arg(long, default_value_t = DEFAULT_TTL_MIN)] ttl_min: i64 },
    #[command(about = "Release a session's claims")]
    Release { session: String, paths: Vec<String> },
    #[command(about = "List live claims")]
    Claims,
    #[command(about = "List the owner's unread responses, chat requests, and captured ideas")]
    Inbox,
    #[command(about = "Answer the owner on a thread")]
    Reply { session: String, id: String, #[arg(long)] text: String },
    #[command(about = "Clear a thread from the inbox")]
    Seen { session: String, id: String },
    #[command(about = "Mark a captured idea done")]
    IdeaDone { index: usize },
}

#[derive(Subcommand)]
pub enum MigrateCmd {
    #[command(about = "Copy an original into archive/ with its hash; never overwrites")]
    Freeze { file: PathBuf },
    #[command(about = "Draw a seeded sample of passages from a frozen original")]
    Sample { name: String, #[arg(long, default_value_t = 40)] n: usize, #[arg(long, default_value_t = 1)] seed: u64 },
    #[command(about = "Record the misses found in a sample; a judged sample is never re-judged or re-drawn")]
    Verdict { name: String, #[arg(long, default_value_t = 1)] seed: u64, #[arg(long, default_value = "")] miss: String, #[arg(long)] checker: String },
}

#[derive(Subcommand)]
pub enum RegistrarCmd {
    #[command(about = "Lint, harvest recent text, and ask a chat endpoint for proposals")]
    Run {
        #[arg(long)]
        deep: bool,
        #[arg(long, env = "KB_MODEL_URL")]
        model_url: Option<String>,
        #[arg(long, env = "KB_MODEL", default_value = "default")]
        model: String,
        #[arg(long)]
        transcripts: Vec<PathBuf>,
        #[arg(long)]
        window_hours: Option<f64>,
    },
    #[command(about = "Insert proposals that pass the anchor, date, and lint checks")]
    Apply { proposals: PathBuf },
}

#[derive(Subcommand)]
pub enum PrivilegeCmd {
    #[command(about = "List the review list: every group of identical privileged-looking matches and the documents carrying them")]
    Review,
    #[command(about = "Clear every document carrying this match; a person runs this at a terminal")]
    Clear {
        id: String,
        #[arg(long)]
        all_future: bool,
    },
    #[command(about = "Mark every document carrying this match privileged, now and in later ingests")]
    Mark { id: String },
    #[command(about = "List cleared matches")]
    Cleared,
    #[command(about = "List matches marked privileged")]
    Marked,
    #[command(about = "Remove a clearing; a person runs this at a terminal")]
    Unclear { id: String },
    #[command(about = "Remove a mark; a person runs this at a terminal")]
    Unmark { id: String },
    #[command(about = "Ask the audit model about every indexed document; it can only add to the review list")]
    Audit,
    #[command(about = "Draw a seeded sample of indexed passages for a person to check")]
    Sample { #[arg(long, default_value_t = 40)] n: usize, #[arg(long)] seed: u64 },
    #[command(about = "Record which sampled passages should have been privileged; once per sample")]
    Verdict { #[arg(long)] seed: u64, #[arg(long, default_value = "")] miss: String, #[arg(long)] checker: String },
}

#[derive(Subcommand)]
pub enum ModelsCmd {
    #[command(about = "List model servers kb started that are still running")]
    List,
    #[command(about = "Stop every model server kb started and confirm each is gone")]
    Stop,
}

#[derive(Subcommand)]
pub enum LogCmd {
    #[command(about = "Recompute every hash and the root")]
    Verify,
    #[command(about = "Print the inclusion proof for one entry")]
    Proof { seq: usize },
    #[command(about = "Check an inclusion proof without the log")]
    Check { seq: usize, size: usize, entry_hash: String, root: String, #[arg(required = true)] proof: Vec<String> },
}

fn chosen(root: &Root) -> Result<crate::settings::Settings> {
    use crate::settings::Trust;
    match crate::settings::load_trusted(&root.dir)? {
        Trust::Approved(s) => return Ok(s),
        Trust::Unapproved(s) => {
            if !crate::settings::is_interactive() {
                bail!(crate::settings::unapproved_offer(&root.dir));
            }
            if approve_at_terminal(&root.dir, &s)? {
                return Ok(s);
            }
            bail!("kbkit.toml not approved; nothing done");
        }
        Trust::Missing => {}
    }
    if !crate::settings::is_interactive() {
        bail!(crate::settings::first_run_offer(&root.dir));
    }
    eprintln!("first run here: choose the settings before kb goes on");
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout();
    let a = crate::setup::Wizard::new(&mut input, &mut out).run(&root.dir, false, true, &probe_embed, &probe_rerank)?;
    let mut s = a.settings;
    s.save(&root.dir, "first-run setup at a terminal")?;
    Ok(s)
}

fn approve_at_terminal(root: &std::path::Path, s: &crate::settings::Settings) -> Result<bool> {
    println!("kbkit.toml in {} was not saved on this machine, or was edited by hand.", crate::paths::display_path(root));
    println!("  {}", s.guard_line());
    for (what, l) in [("audit", &s.audit), ("embed_launch", &s.embed_launch)] {
        if !l.server_path.trim().is_empty() {
            println!("  {what} would start the program {} with the model {}", crate::paths::printable_line(&l.server_path), crate::paths::printable_line(&l.model_path));
        }
        if !l.url.trim().is_empty() {
            println!("  {what} would send documents to {}", crate::paths::printable_line(&l.url));
        }
    }
    for u in [&s.endpoints.embed_url, &s.endpoints.rerank_url] {
        if !u.trim().is_empty() {
            println!("  queries would go to {}", crate::paths::printable_line(u));
        }
    }
    println!("  {} match(es) cleared and {} marked privileged", s.privilege.cleared.len(), s.privilege.marked.len());
    print!("Approve these settings for this machine? [y/N] ");
    std::io::Write::flush(&mut std::io::stdout())?;
    let mut a = String::new();
    std::io::BufRead::read_line(&mut std::io::stdin().lock(), &mut a)?;
    if matches!(a.trim().to_lowercase().as_str(), "y" | "yes") {
        crate::settings::approve(root)?;
        println!("approved");
        Ok(true)
    } else {
        Ok(false)
    }
}

fn probe_embed(url: &str) -> std::result::Result<String, String> {
    crate::embed::Embedder::new(url, crate::embed::DEFAULT_MODEL, "").for_queries().probe().map(|d| format!("vectors of {d} dimensions")).map_err(|e| e.to_string())
}

fn probe_rerank(url: &str) -> std::result::Result<String, String> {
    let (_, rep) = crate::rerank::Reranker::new(url).rerank("probe", &["one".into(), "two".into()]);
    if rep.failed { Err(rep.reason) } else { Ok("rerank scores".into()) }
}

fn keyboard_only(what: &str) -> Result<()> {
    if !crate::settings::is_interactive() {
        bail!("{what} lowers a protection, so a person runs it at a terminal");
    }
    Ok(())
}

fn local_only(urls: &[Option<&str>], allow_remote: bool) -> Result<()> {
    crate::netclient::require_local(urls, allow_remote).map_err(|e| anyhow::anyhow!(e))
}

fn for_reading(root: &Root) -> crate::settings::Settings {
    match crate::settings::load_trusted(&root.dir) {
        Ok(crate::settings::Trust::Approved(s)) => s,
        Ok(crate::settings::Trust::Unapproved(_)) => {
            eprintln!("kb: the kbkit.toml here is not approved on this machine; using the defaults, every guard on. {}", crate::settings::unapproved_offer(&root.dir));
            crate::settings::Settings::defaults()
        }
        Ok(crate::settings::Trust::Missing) => {
            eprintln!("kb: no kbkit.toml here; using the defaults, every guard on. Choose settings with kb setup, or kb settings --for-user from an agent.");
            crate::settings::Settings::defaults()
        }
        Err(e) => {
            eprintln!("kb: kbkit.toml cannot be read ({e}); using the defaults, every guard on");
            crate::settings::Settings::defaults()
        }
    }
}

fn launch_embedder_for_queries(root: &Root, s: &crate::settings::Settings, needed: bool) -> Result<Option<crate::models::Launched>> {
    let l = &s.embed_launch;
    if !needed || l.server_path.trim().is_empty() || l.model_path.trim().is_empty() || !Store::at(&root.dir).vindex_exists() {
        return Ok(None);
    }
    let port = if l.port == 0 { 8094 } else { l.port };
    eprintln!("kb: starting the embedding model for these queries; it stops when kb exits");
    Ok(Some(crate::models::launch(&Store::at(&root.dir).dir, std::path::Path::new(l.server_path.trim()), std::path::Path::new(l.model_path.trim()), port, &["--embedding"], std::time::Duration::from_secs(300))?))
}

fn chosen_unsaved(root: &Root) -> Result<crate::settings::Settings> {
    if !crate::settings::is_interactive() {
        bail!(crate::settings::first_run_offer(&root.dir));
    }
    std::fs::create_dir_all(&root.dir)?;
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout();
    Ok(crate::setup::Wizard::new(&mut input, &mut out).run(&root.dir, true, true, &probe_embed, &probe_rerank)?.settings)
}

fn privilege_cmd(root: &Root, cmd: PrivilegeCmd, allow_remote: bool) -> Result<i32> {
    use crate::privilege as pv;
    let store = Store::at(&root.dir);
    match cmd {
        PrivilegeCmd::Review => {
            let r = pv::load_review(&store)?;
            if r.groups.is_empty() {
                println!("the review list is empty");
            }
            for g in &r.groups {
                let n = g.docs.len();
                println!("{}  {}  {} document(s){}", g.id, g.rule, n, if n > 1 { "  (one ruling covers all of them)" } else { "" });
                for d in g.docs.iter().take(8) {
                    println!("    {}", crate::paths::printable_line(d));
                }
                if n > 8 {
                    println!("    and {} more", n - 8);
                }
            }
            if !r.groups.is_empty() {
                println!("rule on a group: kb privilege mark <id> marks every document with that match privileged, now and later; kb privilege clear <id> releases the documents listed, and --all-future also releases every later document carrying the same match");
            }
            Ok(0)
        }
        PrivilegeCmd::Clear { id, all_future } => {
            keyboard_only("clearing a match")?;
            let g = pv::rule(&root.dir, &id, pv::Ruled::Cleared { all_future })?;
            if all_future {
                println!("cleared {} ({}) for the {} document(s) listed and for every later document carrying the same match", g.id, g.rule, g.docs.len());
            } else {
                println!("cleared {} ({}) for the {} document(s) listed; a later document with the same match is listed again", g.id, g.rule, g.docs.len());
            }
            Ok(0)
        }
        PrivilegeCmd::Mark { id } => {
            let g = pv::rule(&root.dir, &id, pv::Ruled::Marked)?;
            println!("marked {} ({}) privileged; {} document(s) now, and every later identical case, are skipped at the next ingest", g.id, g.rule, g.docs.len());
            Ok(0)
        }
        PrivilegeCmd::Cleared | PrivilegeCmd::Marked => {
            let s = crate::settings::Settings::load_or_defaults(&root.dir)?;
            let list = if matches!(cmd, PrivilegeCmd::Marked) { &s.privilege.marked } else { &s.privilege.cleared };
            if list.is_empty() {
                println!("none");
            }
            for r in list {
                println!("{}  {}  on {} by {}", r.id, r.rule, r.on, crate::paths::printable_line(&r.by));
            }
            Ok(0)
        }
        PrivilegeCmd::Unclear { id } => {
            keyboard_only("removing a clearing")?;
            pv::unrule(&root.dir, &id, false)?;
            println!("clearing {id} removed");
            Ok(0)
        }
        PrivilegeCmd::Unmark { id } => {
            keyboard_only("removing a privileged mark")?;
            pv::unrule(&root.dir, &id, true)?;
            println!("mark {id} removed");
            Ok(0)
        }
        PrivilegeCmd::Audit => {
            let s = chosen(root)?;
            if !s.guard("privilege_audit") {
                println!("privilege_audit is off in kbkit.toml; no model was launched");
                return Ok(0);
            }
            let a = crate::audit::Auditor::start(&store.dir, &s, allow_remote)?.context("no audit model or server is configured in kbkit.toml; run kb settings")?;
            let docs = store.load_docs()?;
            let mut review = pv::load_review(&store)?;
            let (mut checked, mut escalated, mut unreadable) = (0usize, 0usize, 0usize);
            let mut log = MerkleLog::open(&store.dir.join(LOG_FILE))?;
            let cfg_hash = store.load_config()?.embed_config_hash();
            let key = pv::key()?;
            let canon_root = root.dir.canonicalize()?;
            for rel in docs.keys() {
                let rp = std::path::Path::new(rel);
                let inside = !rp.is_absolute() && !rp.components().any(|c| matches!(c, std::path::Component::ParentDir));
                let p = canon_root.join(rel);
                let plain_file = std::fs::symlink_metadata(&p).map(|m| m.file_type().is_file() && m.len() <= crate::ingest::MAX_FILE_BYTES).unwrap_or(false);
                let bytes = if inside && plain_file { std::fs::read(&p).ok() } else { None };
                let bytes = match bytes {
                    Some(b) => b,
                    None => {
                        unreadable += 1;
                        continue;
                    }
                };
                let hash = crate::kbtypes::digest_bytes(&bytes);
                checked += 1;
                let answer = a.ask(&String::from_utf8_lossy(&bytes));
                let mut hits = std::collections::BTreeSet::new();
                if !matches!(answer, Ok(false)) {
                    hits.insert(pv::audit_hit(&key, rel, &hash));
                }
                let esc = matches!(pv::judge(&hits, &s, &hash), pv::Verdict::Suspect(_));
                if esc {
                    escalated += 1;
                    let hit = hits.iter().next().cloned().expect("an escalation carries its hit");
                    let id = pv::group_id(&hit.rule, &hit.match_sha256);
                    if !review.groups.iter().any(|g| g.id == id) {
                        review.groups.push(pv::Group { id, rule: hit.rule.clone(), match_sha256: hit.match_sha256.clone(), docs: vec![rel.clone()], doc_hashes: vec![hash.clone()] });
                    }
                }
                log.append("audit", &serde_json::json!({ "path": format!("<held {}>", &crate::kbtypes::digest_text(rel)[..16]), "hash": hash, "model": a.model_id, "answer": match &answer { Ok(true) => "privileged".to_string(), Ok(false) => "not privileged".to_string(), Err(e) => format!("undecided: {e}") }, "escalated": esc }), &cfg_hash)?;
            }
            pv::save_review(&store, &review)?;
            let note = a.finish()?;
            println!("audit: {checked} document(s) checked, {escalated} added to the review list, {unreadable} could not be read here; nothing was cleared");
            if escalated > 0 {
                println!("documents added here stay indexed and searchable until the next kb ingest, which holds them out while the quarantine_suspects guard is on");
            }
            println!("{note}");
            Ok(0)
        }
        PrivilegeCmd::Sample { n, seed } => {
            let s = pv::sample(&root.dir, n, seed)?;
            for p in s["passages"].as_array().unwrap_or(&vec![]) {
                println!("#{} {}:\n{}\n", p["n"], crate::paths::printable_line(p["doc"].as_str().unwrap_or("")), crate::paths::printable(p["text"].as_str().unwrap_or("")));
            }
            println!("sample seed {seed} saved; a person reads each passage, then runs kb privilege verdict --seed {seed} --miss <numbers> --checker <name>");
            Ok(0)
        }
        PrivilegeCmd::Verdict { seed, miss, checker } => {
            let misses: Vec<usize> = miss.split(',').filter(|s| !s.trim().is_empty()).map(|s| s.trim().parse::<usize>().map_err(|_| anyhow::anyhow!("--miss must be comma-separated passage numbers"))).collect::<Result<_>>()?;
            let v = pv::verdict(&root.dir, seed, &misses, &checker)?;
            println!("verdict: {} of {} sampled passages should have been privileged, checked by {}", v["verdict"]["miss_count"], v["verdict"]["passages"], crate::paths::printable_line(&checker));
            Ok(if v["verdict"]["miss_count"] == serde_json::json!(0) { 0 } else { 1 })
        }
    }
}

fn open_log(root: &Root) -> Result<MerkleLog> {
    let lp = Store::at(&root.dir).dir.join(LOG_FILE);
    if !lp.exists() {
        bail!("no ingest log at {}; run kb ingest first", lp.display());
    }
    MerkleLog::open(&lp)
}

fn status_cmd(root: &Root, session: &str, id: &str, status: &str, title: Option<&str>, note: Option<&str>) -> Result<i32> {
    let mut b = Board::open(&root.dir)?;
    let t = b.upsert(session, id, Some(status), &Fields { title, note, ..Fields::default() })?;
    b.save()?;
    println!("[{session}] {} -> {}", t["id"].as_str().unwrap_or(id), t["status"].as_str().unwrap_or(status));
    Ok(0)
}

pub fn run(cli: Cli) -> Result<i32> {
    let allow_remote = cli.allow_remote_endpoints;
    let root = Root::resolve(cli.root)?;
    match cli.cmd {
        Cmd::Init { owner, project, force, no_selftest } => {
            let settings = if crate::settings::Settings::exists(&root.dir) {
                chosen(&root)?;
                None
            } else {
                Some(chosen_unsaved(&root)?)
            };
            init::run(&root, &init::Opts { owner, project, force, selftest: !no_selftest, quiet: false, settings })
        }
        Cmd::Setup => {
            if !crate::settings::is_interactive() {
                bail!("kb setup asks questions at a terminal; an agent can run `kb settings --for-user` instead");
            }
            std::fs::create_dir_all(&root.dir)?;
            let stdin = std::io::stdin();
            let mut input = stdin.lock();
            let mut out = std::io::stdout();
            let record_default = root.path(crate::paths::FILE_ARCHIVAL).exists() || std::fs::read_dir(&root.dir).map(|mut d| d.next().is_none()).unwrap_or(true);
            let a = crate::setup::Wizard::new(&mut input, &mut out).run(&root.dir, record_default, false, &probe_embed, &probe_rerank)?;
            match a.kind {
                crate::setup::Kind::Record { owner, project } => {
                    let code = init::run(&root, &init::Opts { owner, project, force: false, selftest: true, quiet: false, settings: Some(a.settings) })?;
                    if code == 0 {
                        if let Some(p) = a.install_hooks {
                            let (added, replaced) = hooks::install_claude_code(&root, &p)?;
                            println!("claude-code hooks in {}: added [{}] replaced [{}]; read back and confirmed", p.display(), added.join(", "), replaced.join(", "));
                        }
                    }
                    Ok(code)
                }
                crate::setup::Kind::Folder => {
                    let mut s = a.settings;
                    s.save(&root.dir, "kb setup")?;
                    println!("wrote kbkit.toml ({})", s.guard_line());
                    println!("next: kb ingest --root {}", crate::paths::display_path(&root.dir));
                    Ok(0)
                }
            }
        }
        Cmd::Settings { approve, for_user, no_open, timeout_min } => {
            std::fs::create_dir_all(&root.dir)?;
            if approve {
                if !crate::settings::is_interactive() {
                    bail!("approving settings is for a person at a terminal; an agent runs kb settings --for-user");
                }
                return match crate::settings::load_trusted(&root.dir)? {
                    crate::settings::Trust::Missing => bail!("no kbkit.toml here; run kb setup or kb settings"),
                    crate::settings::Trust::Approved(_) => {
                        println!("kbkit.toml is already approved on this machine");
                        Ok(0)
                    }
                    crate::settings::Trust::Unapproved(s) => Ok(if approve_at_terminal(&root.dir, &s)? { 0 } else { 1 }),
                };
            }
            let via = if for_user { "settings page opened by an agent, saved by the user" } else { "settings page" };
            let served = crate::settingspage::start(&root.dir, via)?;
            let opened = !no_open && crate::settingspage::has_desktop() && crate::settingspage::open_browser(&served.url);
            if for_user {
                if opened {
                    println!("opened the kbkit settings page for the person at this machine: {}", served.url);
                } else {
                    println!("ask the person you work for to open this page on this machine: {}", served.url);
                }
                println!("waiting up to {timeout_min} minutes for them to save");
            } else if opened {
                println!("settings page open in your browser; waiting for Save ({})", served.url);
            } else {
                println!("open this page on this machine and press Save: {}", served.url);
            }
            if let Some(lowered) = served.wait(std::time::Duration::from_secs(timeout_min * 60)) {
                let s = crate::settings::Settings::load_or_defaults(&root.dir)?;
                println!("saved: {}", s.guard_line());
                if lowered {
                    if crate::settings::is_interactive() {
                        return Ok(if approve_at_terminal(&root.dir, &s)? { 0 } else { 1 });
                    }
                    println!("these settings lower protection, so kb keeps using the last approved settings (or the defaults) until a person runs kb settings --approve at a terminal");
                }
                Ok(0)
            } else {
                println!("not saved within {timeout_min} minutes; nothing changed");
                Ok(1)
            }
        }
        Cmd::Privilege { cmd } => privilege_cmd(&root, cmd, allow_remote),
        Cmd::Models { cmd } => {
            let dir = Store::at(&root.dir).dir;
            match cmd {
                ModelsCmd::List => {
                    let r = crate::models::resident(&dir);
                    if r.is_empty() {
                        println!("no model server started by kb is running for {}", crate::paths::display_path(&root.dir));
                    }
                    for e in &r {
                        println!("pid {} {} port {} {} since {}", e.pid, e.exe, e.port, e.model, e.started);
                    }
                    Ok(0)
                }
                ModelsCmd::Stop => {
                    let r = crate::models::stop_all(&dir)?;
                    for (e, gone) in &r {
                        println!("pid {} {}: {}", e.pid, e.exe, if *gone { "stopped and confirmed gone" } else { "STILL RUNNING" });
                    }
                    if r.is_empty() {
                        println!("nothing to stop");
                    }
                    Ok(if r.iter().all(|(_, g)| *g) { 0 } else { 1 })
                }
            }
        }
        Cmd::FakeModel { model: _, host, port, embedding: _ } => {
            let _fake = crate::fakeembed::FakeEmbed::start_on(&format!("{host}:{port}"), 8, "POISON-MARKER", 0)?;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
        Cmd::Lint { strict, staged } => {
            root.require()?;
            let report = lint::run(&root, staged)?;
            lint::print(&report);
            Ok(if !report.errors.is_empty() || (strict && !report.warnings.is_empty()) { 1 } else { 0 })
        }
        Cmd::Verify => {
            root.require()?;
            let report = manifest::verify(&root)?;
            manifest::print_verify(&report);
            Ok(if report.clean() { 0 } else { 1 })
        }
        Cmd::Manifest { cmd } => match cmd {
            ManifestCmd::Accept => {
                root.require()?;
                let hash = manifest::save(&root, &manifest::build(&root)?)?;
                println!("MANIFEST.json accepted");
                println!("manifest sha256 {hash}");
                println!("record this hash, the date, and the reason in STATE_BY_TOPIC.md topic C");
                Ok(0)
            }
            ManifestCmd::Show => {
                root.require()?;
                println!("{}", serde_json::to_string_pretty(&manifest::load(&root)?)?);
                Ok(0)
            }
            ManifestCmd::Source { dir } => {
                let json = manifest::to_bytes(&manifest::source_tree(&dir)?)?;
                println!("{}", String::from_utf8_lossy(&json));
                eprintln!("source manifest sha256 {}", crate::kbtypes::digest_bytes(&json));
                Ok(0)
            }
        },
        Cmd::Selftest { keep } => Ok(if selftest::run(keep)? { 0 } else { 1 }),
        Cmd::Git { cmd } => {
            root.require()?;
            if !gitrepo::is_repo(&root.dir) {
                bail!("{} is not a git repository; kb git commands act only on the record's own repository", root.dir.display());
            }
            match cmd {
                GitCmd::Tag => {
                    println!("{}", gitrepo::tag_today(&root.dir)?);
                    Ok(0)
                }
                GitCmd::Rewind { tag, files, discard_uncommitted } => {
                    if gitrepo::rewind(&root.dir, &tag, &files, discard_uncommitted)? {
                        println!("rewound {} file(s) to {tag} and committed", files.len());
                    } else {
                        println!("{} file(s) already match {tag}; nothing to commit", files.len());
                    }
                    Ok(0)
                }
            }
        }
        Cmd::Ingest { embed_url, embed_model, query_instruct, rerank_url, include_privileged } => {
            if include_privileged {
                keyboard_only("--include-privileged")?;
            }
            let s = chosen(&root)?;
            let allow = allow_remote || !s.guard("endpoint_locality");
            let embed_url = embed_url.or_else(|| s.embed_url());
            let rerank_url = rerank_url.or_else(|| s.rerank_url());
            let embed_model = embed_model.or_else(|| Some(s.endpoints.embed_model.trim().to_string()).filter(|m| !m.is_empty())).unwrap_or_else(|| DEFAULT_MODEL.to_string());
            local_only(&[embed_url.as_deref(), rerank_url.as_deref()], allow)?;
            let report = ingest::run(&root.dir, &ingest::Opts { embed_url, embed_model, query_instruct, rerank_url, retry_base_secs: 5, include_privileged, key_file: None, settings: s, allow_remote: allow })?;
            ingest::print(&report);
            Ok(if report.clean() { 0 } else { 1 })
        }
        Cmd::Search { query, k, json, full } => {
            let s = for_reading(&root);
            let (embed_at, rerank_at) = search::endpoints(&root.dir, None, None, false)?;
            local_only(&[embed_at.as_deref(), rerank_at.as_deref()], allow_remote || !s.guard("endpoint_locality"))?;
            let launched = launch_embedder_for_queries(&root, &s, embed_at.is_none())?;
            let answer = search::run(&root.dir, &query, &search::Opts { k, full, embed_url: launched.as_ref().map(|l| l.url.clone()) })?;
            drop(launched);
            search::print(&answer, json)?;
            Ok(0)
        }
        Cmd::Serve { stdio, http, embed_url, rerank_url, no_embed, http_allow_remote } => {
            let s = for_reading(&root);
            let http_allow_remote = http_allow_remote || !s.guard("http_loopback");
            eprintln!("kb: {}", s.guard_line());
            let (embed_at, rerank_at) = search::endpoints(&root.dir, embed_url.clone(), rerank_url.clone(), no_embed)?;
            local_only(&[embed_at.as_deref(), rerank_at.as_deref()], allow_remote || !s.guard("endpoint_locality"))?;
            let launched = if no_embed { None } else { launch_embedder_for_queries(&root, &s, embed_at.is_none())? };
            let embed_url = embed_url.or_else(|| launched.as_ref().map(|l| l.url.clone()));
            eprintln!("kb: query text is sent to embed {} and rerank {}", embed_url.as_deref().or(embed_at.as_deref()).unwrap_or("nowhere (lexical only)"), rerank_at.as_deref().unwrap_or("nowhere"));
            let server = Arc::new(search::open(&root.dir, embed_url, rerank_url, no_embed)?);
            match http {
                Some(bind) if stdio => {
                    let (addr, _stop) = httpapi::start(server.clone(), &bind, http_allow_remote)?;
                    eprintln!("kb: http api on http://{addr}");
                    mcp::serve_stdio(&server)?;
                }
                Some(bind) => httpapi::serve_blocking(server, &bind, http_allow_remote)?,
                None => mcp::serve_stdio(&server)?,
            }
            Ok(0)
        }
        Cmd::Explain { path } => {
            let rules = IgnoreRules::load(&root.dir, true)?;
            let abs = root.dir.join(&path);
            let is_dir = abs.is_dir() || path.ends_with('/');
            println!("{}", crate::paths::printable_line(&rules.explain(&to_slash(std::path::Path::new(&path)), is_dir)));
            Ok(0)
        }
        Cmd::Hook { cmd } => match cmd {
            HookCmd::Start => {
                println!("{}", hooks::start(&root)?);
                Ok(0)
            }
            HookCmd::Stop => {
                let active = if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                    false
                } else {
                    let mut input = String::new();
                    let _ = std::io::Read::read_to_string(&mut std::io::Read::take(std::io::stdin(), 1 << 20), &mut input);
                    hooks::stop_hook_active_from(&input)
                };
                let out = hooks::stop(&root, active);
                if !out.is_empty() {
                    println!("{out}");
                }
                Ok(0)
            }
            HookCmd::Compact { phase } => {
                let out = hooks::compact(&root, &phase)?;
                if !out.is_empty() {
                    println!("{out}");
                }
                Ok(0)
            }
        },
        Cmd::Hooks { cmd } => match cmd {
            HooksCmd::Install { harness, settings } => match harness.as_str() {
                "claude-code" => {
                    let path = settings.or_else(hooks::default_claude_settings).ok_or_else(|| anyhow::anyhow!("no settings path; pass --settings"))?;
                    let (added, replaced) = hooks::install_claude_code(&root, &path)?;
                    println!("claude-code hooks in {}: added [{}] replaced [{}]; read back and confirmed", path.display(), added.join(", "), replaced.join(", "));
                    Ok(0)
                }
                "git" => {
                    println!("git harness: the pre-commit lint and pre-push refusal are already installed by kb init.");
                    println!("UNVERIFIED for this harness: session-start injection, stop-time cadence check, compaction guard. Those need a harness with hooks; run them by hand with kb hook start|stop|compact.");
                    Ok(1)
                }
                other => bail!("unknown harness {other:?}; known: claude-code, git"),
            },
        },
        Cmd::Board { cmd } => {
            root.require()?;
            match cmd {
                BoardCmd::Begin { session, id, title, note } => status_cmd(&root, &session, &id, "building", title.as_deref(), note.as_deref()),
                BoardCmd::Build { session, id, note } => status_cmd(&root, &session, &id, "built", None, note.as_deref()),
                BoardCmd::Commit { session, id, note } => status_cmd(&root, &session, &id, "committed", None, note.as_deref()),
                BoardCmd::Live { session, id, note } => status_cmd(&root, &session, &id, "live", None, note.as_deref()),
                BoardCmd::Done { session, id, note } => status_cmd(&root, &session, &id, "done", None, note.as_deref()),
                BoardCmd::Block { session, id, note } => status_cmd(&root, &session, &id, "blocked", None, Some(&note)),
                BoardCmd::Set { session, id, status, title, note, decision, rec } => {
                    let mut b = Board::open(&root.dir)?;
                    let t = b.upsert(&session, &id, Some(&status), &Fields { title: title.as_deref(), note: note.as_deref(), decision: decision.as_deref(), rec: rec.as_deref() })?;
                    b.save()?;
                    println!("[{session}] {} -> {}", id, t["status"].as_str().unwrap_or(&status));
                    Ok(0)
                }
                BoardCmd::Session { session, name } => {
                    let mut b = Board::open(&root.dir)?;
                    b.name_session(&session, &name);
                    b.save()?;
                    println!("{session} = {name}");
                    Ok(0)
                }
                BoardCmd::Rm { session, id } => {
                    let mut b = Board::open(&root.dir)?;
                    let removed = b.remove(&session, &id);
                    b.save()?;
                    println!("{}", if removed { format!("removed {session}/{id}") } else { format!("no thread {session}/{id}") });
                    Ok(if removed { 0 } else { 1 })
                }
                BoardCmd::Show => {
                    println!("{}", Board::open(&root.dir)?.show());
                    Ok(0)
                }
                BoardCmd::Render { out } => {
                    let html = Board::open(&root.dir)?.render_html();
                    match out {
                        Some(p) => {
                            crate::paths::atomic_write(&p, html.as_bytes())?;
                            println!("wrote {}", p.display());
                        }
                        None => println!("{html}"),
                    }
                    Ok(0)
                }
                BoardCmd::Claim { session, paths, note, ttl_min } => {
                    let mut b = Board::open(&root.dir)?;
                    let conflicts = b.claim(&session, &paths, &note, ttl_min)?;
                    b.save()?;
                    for (other, other_note, overlap) in &conflicts {
                        println!("** WARNING: overlaps [{other}]{}: {}", if other_note.is_empty() { String::new() } else { format!(" ({other_note})") }, overlap.join(", "));
                    }
                    println!("[{session}] claimed {} path(s) for {ttl_min} min", paths.len());
                    Ok(if conflicts.is_empty() { 0 } else { 1 })
                }
                BoardCmd::Release { session, paths } => {
                    let mut b = Board::open(&root.dir)?;
                    b.release(&session, &paths);
                    b.save()?;
                    println!("[{session}] released {}", if paths.is_empty() { "all claims".to_string() } else { format!("{} path(s)", paths.len()) });
                    Ok(0)
                }
                BoardCmd::Claims => {
                    let b = Board::open(&root.dir)?;
                    let claims = b.claims();
                    if claims.is_empty() {
                        println!("(no active claims)");
                    }
                    for (s, c) in claims {
                        println!("[{s}] expires {}{}", c["expires_at"].as_str().unwrap_or("?"), c["note"].as_str().filter(|n| !n.is_empty()).map(|n| format!(" - {n}")).unwrap_or_default());
                        for p in c["paths"].as_array().unwrap_or(&vec![]) {
                            println!("    {}", p.as_str().unwrap_or(""));
                        }
                    }
                    Ok(0)
                }
                BoardCmd::Inbox => {
                    let lines = Board::open(&root.dir)?.inbox();
                    if lines.is_empty() {
                        println!("(no unread responses, chat requests, or ideas)");
                    }
                    for l in lines {
                        println!("{l}");
                    }
                    Ok(0)
                }
                BoardCmd::Reply { session, id, text } => {
                    let mut b = Board::open(&root.dir)?;
                    let ok = b.reply(&session, &id, &text);
                    b.save()?;
                    println!("{}", if ok { format!("reply set on {session}/{id}") } else { format!("no thread {session}/{id}") });
                    Ok(if ok { 0 } else { 1 })
                }
                BoardCmd::IdeaDone { index } => {
                    let mut b = Board::open(&root.dir)?;
                    let ok = b.idea_done(index);
                    b.save()?;
                    println!("{}", if ok { format!("idea #{index} marked handled") } else { format!("no idea #{index}") });
                    Ok(if ok { 0 } else { 1 })
                }
                BoardCmd::Seen { session, id } => {
                    let mut b = Board::open(&root.dir)?;
                    let ok = b.seen(&session, &id);
                    b.save()?;
                    println!("{}", if ok { format!("marked {session}/{id} seen") } else { format!("no thread {session}/{id}") });
                    Ok(if ok { 0 } else { 1 })
                }
            }
        }
        Cmd::Sunset { session, repo, json } => {
            let r = sunset::run(&root, &session, &repo)?;
            sunset::print(&r, json)?;
            Ok(if r.ok { 0 } else { 1 })
        }
        Cmd::Doctor { embed_url, rerank_url, settings, json } => {
            let (lines, ok) = doctor::run(&root, &doctor::Opts { embed_url, rerank_url, settings, allow_remote_endpoints: allow_remote })?;
            doctor::print(&lines, ok, json)?;
            Ok(if ok { 0 } else { 1 })
        }
        Cmd::Migrate { cmd } => match cmd {
            MigrateCmd::Freeze { file } => {
                let f = migrate::freeze(&root, &file)?;
                println!("frozen archive/{} ({} bytes) sha256 {}", f.name, f.bytes, f.sha256);
                println!("record in STATE_BY_TOPIC.md topic C: \"- {}: froze {} ({} bytes) sha256 {} before migration.\"", crate::paths::today(), f.name, f.bytes, f.sha256);
                Ok(0)
            }
            MigrateCmd::Sample { name, n, seed } => {
                let s = migrate::sample(&root, &name, n, seed)?;
                for p in s["passages"].as_array().unwrap_or(&vec![]) {
                    println!("#{} (line {}):\n{}\n", p["n"], p["line"], crate::paths::printable(p["text"].as_str().unwrap_or("")));
                }
                println!("sample of {} passage(s) from {name} with seed {seed} written to archive/{name}.sample-{seed}.json; have a DIFFERENT session check each one, then run kb migrate verdict", s["passages"].as_array().map(|a| a.len()).unwrap_or(0));
                Ok(0)
            }
            MigrateCmd::Verdict { name, seed, miss, checker } => {
                let misses: Vec<usize> = miss.split(',').filter(|s| !s.trim().is_empty()).map(|s| s.trim().parse::<usize>().map_err(|_| anyhow::anyhow!("--miss must be comma-separated passage numbers"))).collect::<Result<_>>()?;
                let v = migrate::verdict(&root, &name, seed, &misses, &checker)?;
                let vd = &v["verdict"];
                println!("verdict: {} miss(es) of {} passages, checked by {checker}", vd["miss_count"], vd["passages"]);
                println!("record in STATE_BY_TOPIC.md topic C: \"- {}: migration sample seed {seed}, {} passages, {} misses (checker: {checker}).\"", crate::paths::today(), vd["passages"], vd["miss_count"]);
                Ok(if vd["miss_count"] == serde_json::json!(0) { 0 } else { 1 })
            }
        },
        Cmd::Registrar { cmd } => match cmd {
            RegistrarCmd::Run { deep, model_url, model, transcripts, window_hours } => {
                let s = for_reading(&root);
                local_only(&[model_url.as_deref()], allow_remote || !s.guard("endpoint_locality"))?;
                let o = registrar::run(&root, &registrar::Opts { deep, model_url, model, transcripts, window_hours })?;
                println!("report {}", o.report_path.display());
                if let Some(p) = &o.proposals_path {
                    println!("proposals {} ({}); apply with kb registrar apply", p.display(), o.proposals);
                }
                println!("NOT done this run:");
                for n in &o.not_done {
                    println!("  {n}");
                }
                if o.not_done.is_empty() {
                    println!("  none");
                }
                Ok(if o.lint_errors > 0 { 1 } else { 0 })
            }
            RegistrarCmd::Apply { proposals } => {
                let o = registrar::apply(&root, &proposals)?;
                for a in &o.applied {
                    println!("applied  {}", crate::paths::printable_line(a));
                }
                for (l, why) in &o.rejected {
                    println!("rejected {}: {}", crate::paths::printable_line(l), crate::paths::printable_line(why));
                }
                if let Some(p) = &o.rejected_path {
                    println!("rejected proposals written to {}; the apply step never reads that directory", p.display());
                }
                Ok(if o.rejected.is_empty() { 0 } else { 1 })
            }
        },
        Cmd::Log { cmd } => match cmd {
            LogCmd::Check { seq, size, entry_hash, root: r, proof } => {
                let ok = MerkleLog::verify_inclusion(seq, size, &entry_hash, &proof, &r)?;
                println!("{}", if ok { "inclusion proof VERIFIES" } else { "inclusion proof FAILS" });
                Ok(if ok { 0 } else { 1 })
            }
            LogCmd::Verify => {
                let log = open_log(&root)?;
                let (n, r) = log.verify()?;
                println!("log verified: {n} entries, root {r}{}", if log.partial_tail_bytes > 0 { format!("; WARN {} uncommitted byte(s) after the last entry will be discarded on the next append", log.partial_tail_bytes) } else { String::new() });
                Ok(0)
            }
            LogCmd::Proof { seq } => {
                let log = open_log(&root)?;
                let proof = log.inclusion_proof(seq)?;
                let e = &log.entries()[seq];
                println!("{}", serde_json::to_string_pretty(&serde_json::json!({ "seq": seq, "size": log.size(), "entry_hash": e.entry_hash, "proof": proof, "root": log.root() }))?);
                Ok(0)
            }
        },
    }
}
