use crate::config::{self, CommentStyle};
use crate::font::FontResolver;
use crate::pdf_compress::compress_pdf;
use crate::pdf_edit::{ImagePlacement, place_images};
use anyhow::{Context, Result, bail};
use clap::Parser;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
pub struct FontCheckCli {
    #[arg(short = 'f', default_value_t = 1)]
    pub from: usize,
    #[arg(short = 't', default_value_t = 1)]
    pub to: usize,
}

#[derive(Parser, Debug)]
pub struct IndentTextCli {
    #[arg(short = 'n')]
    pub n: bool,
    #[arg(short = 'f', default_value_t = 1)]
    pub from: usize,
    #[arg(short = 't', default_value_t = 1)]
    pub to: usize,
}

#[derive(Parser, Debug)]
pub struct PdfCompressCli {
    #[arg(short = 'd')]
    pub dir: Option<PathBuf>,
}

#[derive(Parser, Debug)]
pub struct CharReplaceCli {
    #[arg(short = 'f', default_value_t = 1)]
    pub from: usize,
    #[arg(short = 't', default_value_t = 1)]
    pub to: usize,
}

#[derive(Parser, Debug)]
pub struct InsertImgCli {
    #[arg(short = 'i')]
    pub pdf_name: String,
}

#[derive(Parser, Debug)]
pub struct AddYinsCli {}

struct ReplacementStat {
    font: String,
    count: usize,
}

pub fn run_fontcheck(cli: FontCheckCli) -> Result<()> {
    let _ = (cli.from, cli.to);
    let cwd = std::env::current_dir().context("读取当前目录失败")?;
    let cfg_path = cwd.join("book.cfg");
    println!("read 'book.cfg'...");
    let book = config::read_config(&cfg_path, CommentStyle::HashComment)?;
    println!("\t标题：{}", config::get(&book, "title"));
    println!("\t作者：{}", config::get(&book, "author"));
    println!("\t背景：{}", config::get(&book, "canvas_id"));
    println!("\t字体1：{}", config::get(&book, "font1"));
    println!("\t字体2：{}", config::get(&book, "font2"));
    println!("\t字体3：{}", config::get(&book, "font3"));
    println!("\t字体4：{}", config::get(&book, "font4"));

    let fonts = (1..=4)
        .map(|idx| config::get(&book, &format!("font{idx}")).to_string())
        .filter(|font| !font.is_empty())
        .collect::<Vec<_>>();
    if fonts.is_empty() {
        bail!("book.cfg 未定义 font1");
    }

    let root = project_root_from_book_dir(&cwd)?;
    let mut resolver = FontResolver::new(&root);
    resolver.load_all(fonts.iter())?;

    let text_ba = cwd.join("text_ba");
    if !text_ba.is_dir() {
        bail!("未发现 text_ba 目录: {}", text_ba.display());
    }

    let mut entries = fs::read_dir(&text_ba)
        .with_context(|| format!("读取目录失败: {}", text_ba.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().ends_with(".txt"))
        })
        .collect::<Vec<_>>();
    entries.sort_by(|a, b| a.file_name().cmp(&b.file_name()));

    let mut rchars: HashMap<char, ReplacementStat> = HashMap::new();
    for path in entries {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        println!("checking 'text_ba/{name}' ... ");
        let content = fs::read_to_string(&path)
            .with_context(|| format!("读取文本失败: {}", path.display()))?
            .replace('|', "");
        for ch in content.chars() {
            if let Some(stat) = rchars.get_mut(&ch) {
                stat.count += 1;
                continue;
            }
            if let Some(font) = resolver.choose_font(ch, &fonts) {
                if font != fonts[0] {
                    rchars.insert(ch, ReplacementStat { font, count: 1 });
                }
            }
        }
    }

    let mut rows = rchars.into_iter().collect::<Vec<_>>();
    rows.sort_by(|(ca, a), (cb, b)| b.count.cmp(&a.count).then_with(|| ca.cmp(cb)));
    let mut output = String::new();
    for (ch, stat) in rows {
        output.push_str(&format!("{ch}|{}|{}|\n", stat.font, stat.count));
    }
    fs::write(cwd.join("replace.tmp"), output).context("写入 replace.tmp 失败")?;
    Ok(())
}

pub fn run_chareplace(cli: CharReplaceCli) -> Result<()> {
    let _ = (cli.from, cli.to);
    let cwd = std::env::current_dir().context("读取当前目录失败")?;
    let root = project_root_from_book_dir(&cwd)?;
    let book = config::read_config(&cwd.join("book.cfg"), CommentStyle::HashComment)?;
    let fonts = (1..=4)
        .map(|idx| config::get(&book, &format!("font{idx}")).to_string())
        .filter(|font| !font.is_empty())
        .collect::<Vec<_>>();
    if fonts.is_empty() {
        bail!("book.cfg 未定义 font1");
    }
    let mut resolver = FontResolver::new(&root);
    resolver.load_all(fonts.iter())?;

    let mut replacements: HashMap<String, String> = HashMap::new();
    let replace_text =
        fs::read_to_string(cwd.join("replace.txt")).context("读取 replace.txt 失败")?;
    for line in replace_text.lines() {
        let cols = line.split('|').collect::<Vec<_>>();
        if cols.len() <= 3 || cols[3].is_empty() {
            continue;
        }
        if let Some(font) = cols[3]
            .chars()
            .next()
            .and_then(|ch| resolver.choose_font(ch, &fonts))
        {
            if font == fonts[0] || fonts.get(1).is_some_and(|fn2| font == *fn2) {
                replacements.insert(cols[0].to_string(), cols[3].to_string());
            }
        }
    }

    let text_ba = cwd.join("text_ba");
    let text_dir = cwd.join("text");
    if !text_ba.is_dir() {
        bail!("未发现 text_ba 目录: {}", text_ba.display());
    }
    if !text_dir.is_dir() {
        bail!("未发现 text 目录: {}", text_dir.display());
    }
    let mut entries = fs::read_dir(&text_ba)
        .with_context(|| format!("读取目录失败: {}", text_ba.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_ascii_lowercase().ends_with(".txt"))
        })
        .collect::<Vec<_>>();
    entries.sort_by(|a, b| a.file_name().cmp(&b.file_name()));

    for path in entries {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        println!("replacing 'text_ba/{name}' ... ");
        let mut content = fs::read_to_string(&path)
            .with_context(|| format!("读取文本失败: {}", path.display()))?;
        for (from, to) in &replacements {
            content = regex_replace_tool(&content, from, to)?;
        }
        fs::write(text_dir.join(name), content)
            .with_context(|| format!("写入 text/{name} 失败"))?;
    }
    Ok(())
}

pub fn run_pdfcompress(cli: PdfCompressCli) -> Result<()> {
    let Some(dir) = cli.dir else {
        bail!("错误：未定义'-d'目标目录或目标目录不存在！");
    };
    if !dir.is_dir() {
        bail!("错误：未定义'-d'目标目录或目标目录不存在！");
    }

    for entry in fs::read_dir(&dir).with_context(|| format!("读取目录失败: {}", dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".pdf") || lower.ends_with("_已压缩.pdf") {
            continue;
        }
        let stem = name.strip_suffix(".pdf").unwrap_or(name);
        let output = dir.join(format!("{stem}_已压缩.pdf"));
        print!("压缩PDF文件'{}'...", output.to_string_lossy());
        compress_pdf(&path, &output)?;
        fs::remove_file(&path)
            .with_context(|| format!("删除未压缩 PDF 失败: {}", path.display()))?;
        println!("完成！");
    }
    Ok(())
}

pub fn run_indentxt(cli: IndentTextCli) -> Result<()> {
    let _ = cli.n;
    let cwd = std::env::current_dir().context("读取当前目录失败")?;
    let root = project_root_from_book_dir(&cwd)?;
    let book = config::read_config(&cwd.join("book.cfg"), CommentStyle::HashComment)?;
    let _zhnums = config::read_num_map(&root.join("db").join("num2zh_jid.txt"))?;
    let row_num = config::usize_value(&book, "row_num");
    if row_num == 0 {
        bail!("book.cfg 中 row_num 无效");
    }
    for pid in cli.from..=cli.to {
        let input = cwd.join("tmp").join(format!("{pid}.txt"));
        let text = fs::read_to_string(&input)
            .with_context(|| format!("读取临时文本失败: {}", input.display()))?;
        let mut output = String::new();
        for raw in text.lines() {
            let mut line = raw
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>();
            line = replace_pairs_indent(&line, config::get(&book, "exp_replace_comma"));
            if config::i64_value(&book, "if_nocomma") == 1 {
                line = regex_replace_tool(&line, config::get(&book, "exp_nocomma"), "")?;
            }
            if config::i64_value(&book, "if_onlyperiod") == 1 {
                line = regex_replace_tool(&line, config::get(&book, "exp_onlyperiod"), "。")?;
                line = regex_replace_tool(&line, "。+", "。")?;
                if let Some(stripped) = line.strip_prefix('。') {
                    line = stripped.to_string();
                }
                line = line.replace("】【", "");
                line = line.replace("【。", "【");
            }
            if let Some(formatted) = format_indent_line(&line, &book, row_num) {
                line = formatted;
            }
            output.push_str(&line);
            output.push('\n');
        }

        let out_name = if pid <= 9 {
            format!("00{pid}.txt")
        } else if pid <= 99 {
            format!("0{pid}.txt")
        } else {
            format!("{pid}.txt")
        };
        fs::write(cwd.join("text").join(out_name), output).context("写入 text 输出失败")?;
    }
    Ok(())
}

fn format_indent_line(line: &str, book: &config::Config, row_num: usize) -> Option<String> {
    let mut chars = line.chars();
    if chars.next()? != 'S' {
        return None;
    }
    let snum = chars.next()?.to_digit(10)? as usize;
    let mut lchars = chars.collect::<Vec<_>>();
    let mut nchars: Vec<String> = Vec::new();
    let mut rflag = false;
    let mut cnt = 0.0f64;

    while !lchars.is_empty() {
        let lchar = lchars.remove(0);
        let chs = lchar.to_string();
        if regex_is_match(config::get(book, "text_comma_nop"), &chs)
            || regex_is_match(config::get(book, "comment_comma_nop"), &chs)
        {
            nchars.push(chs);
            continue;
        }
        if config::truthy(book, "if_book_vline") && (lchar == '《' || lchar == '》') {
            nchars.push(chs);
            continue;
        }
        if lchar == '【' {
            nchars.push(chs);
            rflag = true;
            cnt = (cnt + 0.5).floor();
            continue;
        }
        if lchar == '】' {
            nchars.push(chs);
            rflag = false;
            continue;
        }
        if !rflag {
            cnt = (cnt + 0.5).floor() + 1.0;
        } else {
            cnt += 0.5;
        }

        if !rflag {
            if cnt == 1.0 {
                nchars.push(format!("{}{}", "@".repeat(snum), lchar));
            } else if cnt <= (row_num - snum) as f64 {
                nchars.push(chs);
            } else {
                lchars.insert(0, lchar);
                cnt = 0.0;
            }
        } else if cnt == 0.5 {
            nchars.push(format!("{}】【{}", "@@".repeat(snum), lchar));
        } else if (cnt + 0.5).floor() <= (row_num - snum) as f64 {
            nchars.push(chs);
        } else {
            lchars.insert(0, lchar);
            cnt = 0.0;
        }
    }

    Some(nchars.concat())
}

fn replace_pairs_indent(input: &str, rules: &str) -> String {
    if rules.is_empty() {
        return input.to_string();
    }
    let mut out = input.to_string();
    for kv in rules.split('|') {
        let mut chars = kv.chars();
        if let (Some(k), Some(v)) = (chars.next(), chars.next()) {
            out = out.replace(k, &v.to_string());
        }
    }
    out
}

fn regex_replace_tool(input: &str, pattern: &str, replacement: &str) -> Result<String> {
    if pattern.is_empty() {
        return Ok(input.to_string());
    }
    let re = regex::Regex::new(pattern).with_context(|| format!("正则编译失败: {pattern}"))?;
    Ok(re
        .replace_all(input, regex::NoExpand(replacement))
        .into_owned())
}

fn regex_is_match(pattern: &str, value: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    regex::Regex::new(pattern).is_ok_and(|re| re.is_match(value))
}

pub fn run_insertimg(cli: InsertImgCli) -> Result<()> {
    let cwd = std::env::current_dir().context("读取当前目录失败")?;
    let metrics = load_layout_metrics(&cwd)?;
    let pdfn = cli.pdf_name;
    let input = cwd.join(format!("{pdfn}.pdf"));
    if !input.is_file() {
        bail!("error: pdf file not found");
    }

    let cfg = fs::read_to_string(cwd.join("images.cfg")).context("读取 images.cfg 失败")?;
    println!("read 'images.cfg'...");
    let mut placements = Vec::new();
    for raw in cfg.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let compact = line
            .trim_start_matches('\u{feff}')
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>();
        let cols = compact.split('|').collect::<Vec<_>>();
        if cols.len() < 4 {
            continue;
        }
        let pid = cols[0].parse::<u32>().unwrap_or(0);
        let col_begin = cols[1].parse::<f64>().unwrap_or(0.0);
        let col_end = cols[2].parse::<f64>().unwrap_or(0.0);
        let img_id = cols[3];
        println!(
            "{} x {}, {pid}, {col_begin}, {col_end}, {img_id}",
            metrics.bg_width, metrics.bg_height
        );
        if !insertimg_legacy_placeholder_exists(&cwd) {
            let legacy_placeholder = cwd.join("images").join("001.jpg");
            bail!(
                "insertimg.pl legacy placeholder image missing: {}",
                legacy_placeholder.display()
            );
        }
        placements.push(insertimg_placement(
            &cwd, &metrics, pid, col_begin, col_end, img_id,
        ));
    }

    println!("open pdf '{pdfn}.pdf' ... ");
    place_images(&input, &cwd.join(format!("{pdfn}_image.pdf")), &placements)
}

fn insertimg_legacy_placeholder_exists(cwd: &Path) -> bool {
    cwd.join("images").join("001.jpg").is_file()
}

pub fn run_addyins(_cli: AddYinsCli) -> Result<()> {
    let cwd = std::env::current_dir().context("读取当前目录失败")?;
    let metrics = load_layout_metrics(&cwd)?;
    let cfg = fs::read_to_string(cwd.join("yins.cfg")).context("读取 yins.cfg 失败")?;
    println!("read 'yins.cfg'...");
    let mut by_pdf: HashMap<String, Vec<ImagePlacement>> = HashMap::new();

    for raw in cfg.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let compact = line
            .trim_start_matches('\u{feff}')
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>();
        let cols = compact.split('|').collect::<Vec<_>>();
        if cols.len() < 3 {
            continue;
        }
        let pos = cols[1].split(',').collect::<Vec<_>>();
        if pos.len() < 4 {
            continue;
        }
        by_pdf
            .entry(cols[0].to_string())
            .or_default()
            .push(yin_placement(
                &cwd,
                &metrics,
                pos[0].parse::<u32>().unwrap_or(0),
                pos[1].parse::<f64>().unwrap_or(0.0),
                pos[2].parse::<f64>().unwrap_or(0.0),
                pos[3].parse::<f64>().unwrap_or(0.0),
                cols[2],
            ));
    }

    for (pdfn, placements) in by_pdf {
        println!("open pdf '{pdfn}' ... ");
        place_images(
            &cwd.join(format!("{pdfn}.pdf")),
            &cwd.join(format!("{pdfn}_印章.pdf")),
            &placements,
        )?;
    }
    Ok(())
}

struct LayoutMetrics {
    bg_width: f64,
    bg_height: f64,
    bg_top: f64,
    bg_bottom: f64,
    bg_right: f64,
    col_num: f64,
    lc_width: f64,
    cw: f64,
    rh: f64,
}

fn load_layout_metrics(cwd: &Path) -> Result<LayoutMetrics> {
    println!("read 'book.cfg'...");
    let book = config::read_config(&cwd.join("book.cfg"), CommentStyle::HashComment)?;
    let root = project_root_from_book_dir(cwd)?;
    let canvas_id = config::get(&book, "canvas_id");
    println!("read '../../canvas/{canvas_id}.cfg'...");
    let canvas = config::read_config(
        &root.join("canvas").join(format!("{canvas_id}.cfg")),
        CommentStyle::HashComment,
    )?;
    let bg_width = config::f64_value(&canvas, "canvas_width");
    let bg_height = config::f64_value(&canvas, "canvas_height");
    let bg_top = config::f64_value(&canvas, "margins_top");
    let bg_bottom = config::f64_value(&canvas, "margins_bottom");
    let bg_left = config::f64_value(&canvas, "margins_left");
    let bg_right = config::f64_value(&canvas, "margins_right");
    let col_num = config::f64_value(&canvas, "leaf_col");
    let lc_width = config::f64_value(&canvas, "leaf_center_width");
    let row_num = config::f64_value(&book, "row_num");
    let cw = (bg_width - bg_left - bg_right - lc_width) / col_num;
    let rh = (bg_height - bg_top - bg_bottom) / row_num;
    Ok(LayoutMetrics {
        bg_width,
        bg_height,
        bg_top,
        bg_bottom,
        bg_right,
        col_num,
        lc_width,
        cw,
        rh,
    })
}

fn insertimg_placement(
    cwd: &Path,
    metrics: &LayoutMetrics,
    pid: u32,
    col_begin: f64,
    col_end: f64,
    img_id: &str,
) -> ImagePlacement {
    let iw = (col_end - col_begin + 1.0) * metrics.cw;
    let mut ix = metrics.bg_width - metrics.bg_right - metrics.cw * col_end;
    if col_begin > metrics.col_num / 2.0 {
        ix -= metrics.lc_width;
    }
    let iy = metrics.bg_bottom;
    ImagePlacement {
        page: pid,
        image_path: cwd.join("images").join(format!("{img_id}.jpg")),
        x: ix + 10.0,
        y: iy + 10.0,
        width: iw - 20.0,
        height: Some(metrics.bg_height - metrics.bg_top - metrics.bg_bottom - 20.0),
        white_rect: Some((
            ix + 10.0,
            iy + 1.0,
            iw - 20.0,
            metrics.bg_height - metrics.bg_top - metrics.bg_bottom - 3.0,
        )),
    }
}

fn yin_placement(
    cwd: &Path,
    metrics: &LayoutMetrics,
    pid: u32,
    col_begin: f64,
    row_begin: f64,
    cols: f64,
    yinfn: &str,
) -> ImagePlacement {
    let iw = cols * metrics.cw;
    let mut ix = metrics.bg_width - metrics.bg_right - metrics.cw * col_begin;
    if col_begin > metrics.col_num / 2.0 {
        ix -= metrics.lc_width;
    }
    ImagePlacement {
        page: pid,
        image_path: cwd.join("yins").join(yinfn),
        x: ix,
        y: metrics.bg_bottom + metrics.rh * (row_begin - 1.0),
        width: iw,
        height: None,
        white_rect: None,
    }
}

fn project_root_from_book_dir(book_dir: &Path) -> Result<PathBuf> {
    let root = book_dir
        .join("..")
        .join("..")
        .canonicalize()
        .with_context(|| format!("无法从 {} 定位项目根目录", book_dir.display()))?;
    if !root.join("fonts").is_dir() {
        bail!("未发现字体目录: {}", root.join("fonts").display());
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_text_adds_space_at_column_start() {
        let mut book = config::Config::new();
        book.insert("text_comma_nop".to_string(), "，|。".to_string());
        book.insert("comment_comma_nop".to_string(), "，|。".to_string());
        book.insert("if_book_vline".to_string(), "1".to_string());
        assert_eq!(
            format_indent_line("S2甲乙丙丁", &book, 3).unwrap(),
            "@@甲@@乙@@丙@@丁"
        );
    }

    #[test]
    fn pdfcompress_stem_handles_dotted_names() {
        let name = "a.b.pdf";
        let stem = name.strip_suffix(".pdf").unwrap_or(name);
        assert_eq!(format!("{stem}_已压缩.pdf"), "a.b_已压缩.pdf");
    }

    #[test]
    fn chareplace_preserves_regex_replacement_semantics() {
        assert_eq!(regex_replace_tool("甲甲乙", "甲", "丙").unwrap(), "丙丙乙");
        assert_eq!(regex_replace_tool("甲", "甲", "$1").unwrap(), "$1");
    }

    #[test]
    fn regex_replace_tool_rejects_invalid_pattern() {
        assert!(regex_replace_tool("abc", "[invalid", "").is_err());
    }

    #[test]
    fn insertimg_requires_legacy_placeholder_image_like_perl() {
        let base = std::env::temp_dir().join(format!(
            "press-insertimg-placeholder-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("images")).unwrap();
        assert!(!insertimg_legacy_placeholder_exists(&base));

        std::fs::write(base.join("images").join("001.jpg"), b"placeholder").unwrap();
        assert!(insertimg_legacy_placeholder_exists(&base));
        let _ = std::fs::remove_dir_all(&base);
    }
}
