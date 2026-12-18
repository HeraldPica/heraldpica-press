use clap::Parser;
use engine::tools::InsertImgCli;

fn main() -> anyhow::Result<()> {
    engine::tools::run_insertimg(InsertImgCli::parse())
}
