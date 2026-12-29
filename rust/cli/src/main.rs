use abcde_cli::commands;
use anyhow::Result;
use clap::Parser;

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    commands::run(abcde_cli::args::Cli::parse().command)
}
