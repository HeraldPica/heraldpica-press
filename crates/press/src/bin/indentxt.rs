use clap::Parser;
use engine::tools::IndentTextCli;

fn main() -> anyhow::Result<()> {
    engine::tools::run_indentxt(IndentTextCli::parse())
}
