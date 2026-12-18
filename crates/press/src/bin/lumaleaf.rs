use clap::Parser;
use engine::book::{BookMode, Cli};

fn main() -> anyhow::Result<()> {
    engine::book::run(BookMode::Normal, Cli::parse())
}
