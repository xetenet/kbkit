use clap::Parser;

fn main() {
    let cli = kbkit::cli::Cli::parse();
    let code = match kbkit::cli::run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("kb: {err:#}");
            2
        }
    };
    std::process::exit(code);
}
