use clap::Parser;
use engine::canvas::CanvasCli;

fn main() -> anyhow::Result<()> {
    engine::canvas::run_vintage(CanvasCli::parse())
}
