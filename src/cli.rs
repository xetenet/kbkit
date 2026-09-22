use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::{embed::Embedder, gitrepo, httpapi, ingest, init, lint, manifest, mcp, paths::Root, search, selftest, service::KnowledgeServer, store::Store};

#[derive(Parser)]
#[command(name = "kb", version, about = "Knowledge-base toolkit")]
pub struct Cli {
    #[arg(long, global = true, env = "KB_ROOT")]
    pub root: Option<PathBuf>,
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand)]
pub enum Cmd {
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
    Lint {
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        staged: bool,
    },
    Verify,
    Manifest {
        #[command(subcommand)]
        cmd: ManifestCmd,
    },
    Selftest {
        #[arg(long)]
        keep: bool,
    },
    Git {
        #[command(subcommand)]
        cmd: GitCmd,
    },
    Ingest {
        #[arg(long, env = "KB_EMBED_URL")]
        embed_url: Option<String>,
        #[arg(long, env = "KB_EMBED_MODEL", default_value = "qwen3-embed")]
        embed_model: String,
        #[arg(long, env = "KB_QUERY_INSTRUCT", default_value = "")]
        query_instruct: String,
    },
    Search {
        query: String,
        #[arg(short, long, default_value_t = 10)]
        k: usize,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        full: bool,
    },
    Serve {
        #[arg(long)]
        stdio: bool,
        #[arg(long)]
        http: Option<String>,
        #[arg(long, env = "KB_EMBED_URL")]
        embed_url: Option<String>,
        #[arg(long)]
        no_embed: bool,
    },
}

pub fn open_server(root: &Root, embed_url: Option<String>, no_embed: bool) -> Result<KnowledgeServer> {
    let config = Store::at(&root.dir).load_config()?;
    let url = if no_embed { None } else { embed_url.or(config.embed_url.clone()) };
    let embedder = url.map(|u| Embedder::new(&u, config.embed_model.as_deref().unwrap_or("qwen3-embed"), &config.query_instruct));
    KnowledgeServer::open(&root.dir, embedder)
}

#[derive(Subcommand)]
pub enum ManifestCmd {
    Accept,
    Show,
    Source {
        #[arg(long)]
        dir: PathBuf,
    },
}

#[derive(Subcommand)]
pub enum GitCmd {
    Tag,
    Rewind {
        tag: String,
        #[arg(required = true)]
        files: Vec<String>,
    },
}

pub fn run(cli: Cli) -> Result<i32> {
    let root = Root::resolve(cli.root)?;
    match cli.cmd {
        Cmd::Init { owner, project, force, no_selftest } => init::run(
            &root,
            &init::Opts { owner, project, force, selftest: !no_selftest },
        ),
        Cmd::Lint { strict, staged } => {
            root.require()?;
            let report = lint::run(&root, staged)?;
            lint::print(&report);
            let failed = !report.errors.is_empty() || (strict && !report.warnings.is_empty());
            Ok(if failed { 1 } else { 0 })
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
                let m = manifest::build(&root)?;
                let hash = manifest::save(&root, &m)?;
                println!("MANIFEST.json accepted");
                println!("manifest sha256 {hash}");
                println!("record this hash, the date, and the reason in STATE_BY_TOPIC.md topic C");
                Ok(0)
            }
            ManifestCmd::Show => {
                root.require()?;
                let m = manifest::load(&root)?;
                println!("{}", serde_json::to_string_pretty(&m)?);
                Ok(0)
            }
            ManifestCmd::Source { dir } => {
                let m = manifest::source_tree(&dir)?;
                let json = manifest::to_bytes(&m)?;
                println!("{}", String::from_utf8_lossy(&json));
                eprintln!("source manifest sha256 {}", manifest::sha256_bytes(&json));
                Ok(0)
            }
        },
        Cmd::Selftest { keep } => Ok(if selftest::run(keep)? { 0 } else { 1 }),
        Cmd::Ingest { embed_url, embed_model, query_instruct } => {
            let report = ingest::run(&root.dir, &ingest::Opts { embed_url, embed_model, query_instruct })?;
            ingest::print(&report);
            Ok(if report.files_unreadable.is_empty() && report.embed_failed.is_empty() { 0 } else { 1 })
        }
        Cmd::Search { query, k, json, full } => {
            let answer = search::run(&root.dir, &query, &search::Opts { k, json, full })?;
            search::print(&answer, json)?;
            Ok(0)
        }
        Cmd::Serve { stdio, http, embed_url, no_embed } => {
            let server = open_server(&root, embed_url.clone(), no_embed)?;
            match (stdio || http.is_none(), http) {
                (true, Some(bind)) => {
                    let second = open_server(&root, embed_url, no_embed)?;
                    let (addr, _stop) = httpapi::start(second, &bind)?;
                    eprintln!("kb: http api on http://{addr}");
                    mcp::serve_stdio(server)?;
                    Ok(0)
                }
                (true, None) => {
                    mcp::serve_stdio(server)?;
                    Ok(0)
                }
                (false, Some(bind)) => {
                    httpapi::serve_blocking(server, &bind)?;
                    Ok(0)
                }
                (false, None) => unreachable!(),
            }
        }
        Cmd::Git { cmd } => {
            root.require()?;
            match cmd {
                GitCmd::Tag => {
                    let tag = gitrepo::tag_today(&root.dir)?;
                    println!("{tag}");
                    Ok(0)
                }
                GitCmd::Rewind { tag, files } => {
                    gitrepo::rewind(&root.dir, &tag, &files)?;
                    println!("rewound {} file(s) to {tag} and committed", files.len());
                    Ok(0)
                }
            }
        }
    }
}
