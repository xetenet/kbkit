use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::{gitrepo, init, lint, manifest, paths::Root, selftest};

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
