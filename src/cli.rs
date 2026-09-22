use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;

use crate::embed::DEFAULT_MODEL;
use crate::ignore::IgnoreRules;
use crate::paths::{to_slash, Root};
use crate::{gitrepo, httpapi, ingest, init, lint, manifest, mcp, search, selftest};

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
        #[arg(long, env = "KB_EMBED_MODEL", default_value = DEFAULT_MODEL)]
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
    Explain {
        path: String,
    },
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
                GitCmd::Rewind { tag, files } => {
                    gitrepo::rewind(&root.dir, &tag, &files)?;
                    println!("rewound {} file(s) to {tag} and committed", files.len());
                    Ok(0)
                }
            }
        }
        Cmd::Ingest { embed_url, embed_model, query_instruct } => {
            let report = ingest::run(&root.dir, &ingest::Opts { embed_url, embed_model, query_instruct, retry_base_secs: 5 })?;
            ingest::print(&report);
            Ok(if report.clean() { 0 } else { 1 })
        }
        Cmd::Search { query, k, json, full } => {
            let answer = search::run(&root.dir, &query, &search::Opts { k, full })?;
            search::print(&answer, json)?;
            Ok(0)
        }
        Cmd::Serve { stdio, http, embed_url, no_embed } => {
            let server = Arc::new(search::open(&root.dir, embed_url, no_embed)?);
            match http {
                Some(bind) if stdio => {
                    let (addr, _stop) = httpapi::start(server.clone(), &bind)?;
                    eprintln!("kb: http api on http://{addr}");
                    mcp::serve_stdio(&server)?;
                }
                Some(bind) => httpapi::serve_blocking(server, &bind)?,
                None => mcp::serve_stdio(&server)?,
            }
            Ok(0)
        }
        Cmd::Explain { path } => {
            let rules = IgnoreRules::load(&root.dir, true)?;
            let abs = root.dir.join(&path);
            let is_dir = abs.is_dir() || path.ends_with('/');
            let rel = to_slash(std::path::Path::new(&path));
            println!("{}", rules.explain(&rel, is_dir));
            Ok(0)
        }
    }
}
