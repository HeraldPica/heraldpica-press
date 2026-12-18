use clap::Parser;
use engine::tools::CharReplaceCli;

fn main() -> anyhow::Result<()> {
    engine::tools::run_chareplace(CharReplaceCli::parse())
}
