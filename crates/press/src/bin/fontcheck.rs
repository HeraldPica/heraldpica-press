use clap::Parser;
use engine::tools::FontCheckCli;

fn main() -> anyhow::Result<()> {
    engine::tools::run_fontcheck(FontCheckCli::parse())
}
