use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

pub fn compressed_pdf_path(input: &Path) -> PathBuf {
    let mut file_name = input
        .file_stem()
        .filter(|stem| !stem.is_empty())
        .map(OsString::from)
        .unwrap_or_else(|| OsString::from("output"));
    file_name.push("_已压缩.pdf");

    input
        .parent()
        .map(|parent| parent.join(&file_name))
        .unwrap_or_else(|| PathBuf::from(file_name))
}

pub fn compress_pdf(input: &Path, output: &Path) -> Result<()> {
    if !input.is_file() {
        bail!("PDF input does not exist: {}", input.display());
    }
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("创建压缩 PDF 输出目录失败: {}", parent.display()))?;
    }

    let candidates = ghostscript_candidates();
    for &command in &candidates {
        match run_ghostscript(command, input, output) {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => {
                bail!("Ghostscript `{command}` 压缩失败，退出状态: {status}");
            }
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(err).with_context(|| format!("运行 Ghostscript `{command}` 失败"));
            }
        }
    }

    bail!(
        "未找到 Ghostscript 可执行文件；请安装 Ghostscript 并确保 {} 在 PATH 中",
        candidates.join(" / ")
    )
}

fn run_ghostscript(command: &str, input: &Path, output: &Path) -> std::io::Result<ExitStatus> {
    let mut output_arg = OsString::from("-sOutputFile=");
    output_arg.push(output.as_os_str());

    Command::new(command)
        .arg("-sDEVICE=pdfwrite")
        .arg("-dCompatibilityLevel=1.4")
        .arg("-dPDFSETTINGS=/screen")
        .arg("-dNOPAUSE")
        .arg("-dQUIET")
        .arg("-dBATCH")
        .arg(output_arg)
        .arg(input)
        .status()
}

#[cfg(windows)]
fn ghostscript_candidates() -> Vec<&'static str> {
    vec!["gswin64c", "gswin32c", "gs"]
}

#[cfg(not(windows))]
fn ghostscript_candidates() -> Vec<&'static str> {
    vec!["gs"]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_pdf_path_adds_suffix_before_extension() {
        assert_eq!(
            compressed_pdf_path(Path::new("out/book.pdf")),
            PathBuf::from("out/book_已压缩.pdf")
        );
    }

    #[test]
    fn compressed_pdf_path_preserves_dotted_file_stem() {
        assert_eq!(
            compressed_pdf_path(Path::new("out/a.b.pdf")),
            PathBuf::from("out/a.b_已压缩.pdf")
        );
    }
}
