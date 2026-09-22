mod cli;
mod gitrepo;
mod init;
mod lint;
mod manifest;
mod paths;
mod secrets;
mod selftest;
mod templates;

use clap::Parser;

fn main() {
    let cli = cli::Cli::parse();
    let code = match cli::run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("kb: {err:#}");
            2
        }
    };
    std::process::exit(code);
}
