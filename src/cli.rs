use anyhow::{bail, Result};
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
        #[arg(long, env = "KB_EMBED_MODEL", default_value = DEFAULT_MODEL)]
        embed_model: String,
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
pub enum LogCmd {
    #[command(about = "Recompute every hash and the root")]
    Verify,
    #[command(about = "Print the inclusion proof for one entry")]
    Proof { seq: usize },
    #[command(about = "Check an inclusion proof without the log")]
    Check { seq: usize, size: usize, entry_hash: String, root: String, #[arg(required = true)] proof: Vec<String> },
}

fn local_only(urls: &[Option<&str>], allow_remote: bool) -> Result<()> {
    crate::netclient::require_local(urls, allow_remote).map_err(|e| anyhow::anyhow!(e))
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
        Cmd::Init { owner, project, force, no_selftest } => init::run(&root, &init::Opts { owner, project, force, selftest: !no_selftest, quiet: false }),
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
            local_only(&[embed_url.as_deref(), rerank_url.as_deref()], allow_remote)?;
            let report = ingest::run(&root.dir, &ingest::Opts { embed_url, embed_model, query_instruct, rerank_url, retry_base_secs: 5, include_privileged, key_file: None })?;
            ingest::print(&report);
            Ok(if report.clean() { 0 } else { 1 })
        }
        Cmd::Search { query, k, json, full } => {
            let (embed_at, rerank_at) = search::endpoints(&root.dir, None, None, false)?;
            local_only(&[embed_at.as_deref(), rerank_at.as_deref()], allow_remote)?;
            let answer = search::run(&root.dir, &query, &search::Opts { k, full })?;
            search::print(&answer, json)?;
            Ok(0)
        }
        Cmd::Serve { stdio, http, embed_url, rerank_url, no_embed, http_allow_remote } => {
            let (embed_at, rerank_at) = search::endpoints(&root.dir, embed_url.clone(), rerank_url.clone(), no_embed)?;
            local_only(&[embed_at.as_deref(), rerank_at.as_deref()], allow_remote)?;
            eprintln!("kb: query text is sent to embed {} and rerank {}", embed_at.as_deref().unwrap_or("nowhere (lexical only)"), rerank_at.as_deref().unwrap_or("nowhere"));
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
                local_only(&[model_url.as_deref()], allow_remote)?;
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
