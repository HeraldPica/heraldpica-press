use clap::Parser;
use engine::tools::AddYinsCli;

fn main() -> anyhow::Result<()> {
    engine::tools::run_addyins(AddYinsCli::parse())
}
