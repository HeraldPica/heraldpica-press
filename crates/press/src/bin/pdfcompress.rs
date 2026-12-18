use clap::Parser;
use engine::tools::PdfCompressCli;

fn main() -> anyhow::Result<()> {
    engine::tools::run_pdfcompress(PdfCompressCli::parse())
}
