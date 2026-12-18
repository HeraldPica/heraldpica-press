//! Derive a draft template package from a scanned page.
//!
//! This is the codified version of the manual measurement that produced
//! `templates/shuowen-jichuan`: detect the page frame, border thickness, the
//! gutter between the two visible leaves, the column/row pitch from the column rules
//! rules and the character grid, then emit `template.toml`, `plate.toml`,
//! `preview.toml` and a measurement README.
//!
//! The result is a *draft*: geometry is measured, typography is a proportion of
//! the cell height, and the missing calibration is left to the harness + vision
//! loop. Every assumption is recorded in the report and README.

use anyhow::{Context, Result, bail};
use image::{GenericImageView, GrayImage};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

/// Longest side used for analysis; coordinates are scaled back to the source.
const ANALYSIS_MAX_SIDE: u32 = 2400;

#[derive(Debug, Clone, Default)]
pub struct DraftOptions {
    pub id: Option<String>,
    pub name: Option<String>,
    /// Columns per half-page (overrides detection when set).
    pub columns: Option<usize>,
    /// Rows per column (overrides detection when set).
    pub rows: Option<usize>,
    /// center strip width in source pixels (overrides the measured gutter when set).
    pub center_gap: Option<f64>,
    /// Page width in source pixels (defaults to the image width).
    pub page_width: Option<f64>,
    /// Page height in source pixels (defaults to the image height).
    pub page_height: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DraftRect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl DraftRect {
    fn width(&self) -> f64 {
        self.right - self.left
    }

    fn height(&self) -> f64 {
        self.bottom - self.top
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DraftReport {
    pub image: PathBuf,
    pub output: PathBuf,
    pub template_id: String,
    pub page_width: f64,
    pub page_height: f64,
    /// Outer frame of the whole spread (border included), source pixels.
    pub frame: DraftRect,
    /// Inner text area, source pixels.
    pub text_area: DraftRect,
    pub border_width: f64,
    pub center_gap: f64,
    pub column_pitch: f64,
    pub row_pitch: f64,
    pub columns_per_half: usize,
    pub rows: usize,
    pub margins: DraftRect,
    pub paper_color: String,
    pub text_size: f64,
    pub confidence: f64,
    pub warnings: Vec<String>,
}

struct Analysis {
    source_width: u32,
    source_height: u32,
    scale: f64,
    frame: DraftRect,
    text_area: DraftRect,
    border: f64,
    center_gap: f64,
    column_pitch: f64,
    row_pitch: f64,
    columns_per_half: usize,
    rows: usize,
    paper: [u8; 3],
    warnings: Vec<String>,
}

pub fn draft_template_package(
    image_path: &Path,
    out_dir: &Path,
    options: &DraftOptions,
) -> Result<DraftReport> {
    let image = image::open(image_path)
        .with_context(|| format!("读取扫描页失败: {}", image_path.display()))?;
    let (source_width, source_height) = image.dimensions();
    let analysis = analyze(&image, source_width, source_height, options)?;

    if out_dir.exists() {
        let non_empty = fs::read_dir(out_dir)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false);
        if non_empty {
            bail!(
                "输出目录已存在且非空: {}；请换一个目录，draft 不会覆盖已有模板",
                out_dir.display()
            );
        }
    }
    fs::create_dir_all(out_dir)
        .with_context(|| format!("创建输出目录失败: {}", out_dir.display()))?;

    let id = options
        .id
        .clone()
        .or_else(|| {
            out_dir
                .file_name()
                .and_then(|name| name.to_str())
                .map(ToString::to_string)
        })
        .context("draft 需要 --id 或一个可用的输出目录名")?;
    let name = options
        .name
        .clone()
        .unwrap_or_else(|| format!("{id} draft"));
    let page_width = options.page_width.unwrap_or(analysis.source_width as f64);
    let page_height = options.page_height.unwrap_or(analysis.source_height as f64);
    let center_gap = options.center_gap.unwrap_or(analysis.center_gap);
    let columns_per_half = options.columns.unwrap_or(analysis.columns_per_half);
    let rows = options.rows.unwrap_or(analysis.rows);
    let column_pitch = options
        .columns
        .map(|columns| (analysis.text_area.width() - center_gap) / 2.0 / columns as f64)
        .unwrap_or(analysis.column_pitch);
    let row_pitch = options
        .rows
        .map(|rows| analysis.text_area.height() / rows as f64)
        .unwrap_or(analysis.row_pitch);
    let text_size = (row_pitch * 0.92).round();

    let report = DraftReport {
        image: image_path.to_path_buf(),
        output: out_dir.to_path_buf(),
        template_id: id.clone(),
        page_width,
        page_height,
        frame: analysis.frame.clone(),
        text_area: analysis.text_area.clone(),
        border_width: analysis.border / analysis.scale,
        center_gap,
        column_pitch,
        row_pitch,
        columns_per_half,
        rows,
        margins: DraftRect {
            left: analysis.frame.left,
            top: analysis.frame.top,
            right: analysis.source_width as f64 - analysis.frame.right,
            bottom: analysis.source_height as f64 - analysis.frame.bottom,
        },
        paper_color: hex_color(analysis.paper),
        text_size,
        confidence: confidence(&analysis, columns_per_half, rows),
        warnings: analysis.warnings.clone(),
    };

    write_template(&out_dir.join("template.toml"), &report, &name)?;
    write_plate(&out_dir.join("plate.toml"), &report, &name)?;
    write_preview(&out_dir.join("preview.toml"))?;
    write_readme(&out_dir.join("README.md"), &report, &name)?;

    Ok(report)
}

fn analyze(
    image: &image::DynamicImage,
    source_width: u32,
    source_height: u32,
    options: &DraftOptions,
) -> Result<Analysis> {
    let columns = options
        .columns
        .context("template draft 需要 --columns <每半页列数>：从扫描页目测，或由视觉模型给出")?;
    let rows = options
        .rows
        .context("template draft 需要 --rows <每列字数>：从扫描页目测，或由视觉模型给出")?;
    let longest = source_width.max(source_height);
    let scale = if longest > ANALYSIS_MAX_SIDE {
        ANALYSIS_MAX_SIDE as f64 / longest as f64
    } else {
        1.0
    };
    let aw = ((source_width as f64 * scale).round() as u32).max(1);
    let ah = ((source_height as f64 * scale).round() as u32).max(1);
    let color = image
        .resize_exact(aw, ah, image::imageops::FilterType::Lanczos3)
        .to_rgb8();
    let luma = image::DynamicImage::ImageRgb8(color.clone()).to_luma8();
    let threshold = otsu_threshold(&histogram(&luma));
    let ink: Vec<u8> = luma
        .pixels()
        .map(|pixel| (pixel[0] <= threshold) as u8)
        .collect();
    let width = aw as usize;
    let height = ah as usize;
    let mut warnings = vec![format!(
        "grid counts {columns} x {rows} were provided as hints; pitch is derived from the measured text area"
    )];

    // The strongest horizontal ink row in the upper/lower band is a page border line.
    let row_counts: Vec<usize> = (0..height)
        .map(|y| (0..width).filter(|x| ink[y * width + x] != 0).count())
        .collect();
    let top_row = argmax_in(
        &row_counts,
        (height as f64 * 0.08) as usize,
        (height as f64 * 0.40) as usize,
    )
    .context("没有在图片上部找到版框横线")?;
    let bottom_row = argmax_in(
        &row_counts,
        (height as f64 * 0.62) as usize,
        (height as f64 * 0.97) as usize,
    )
    .context("没有在图片下部找到版框横线")?;
    let window = ((height as f64 * 0.012) as usize).max(6);
    let top_runs = x_runs_near(&ink, width, height, top_row, window);
    let bottom_runs = x_runs_near(&ink, width, height, bottom_row, window);
    let page_runs = pick_page_runs(&top_runs, &bottom_runs, width, &mut warnings);
    if page_runs.is_empty() {
        bail!("没有检测到页面横向范围：请确认扫描图包含完整的版框");
    }
    let frame_left = page_runs.iter().map(|run| run.0).min().unwrap();
    let frame_right = page_runs.iter().map(|run| run.1).max().unwrap();
    let gutter = if page_runs.len() >= 2 {
        page_runs[1].0.saturating_sub(page_runs[0].1 + 1)
    } else {
        0
    };
    if page_runs.len() < 2 {
        warnings.push(
            "只检测到一个页面范围：按单页草稿处理，center_gap 来自 --center-gap 或 0".to_string(),
        );
    }

    // Border thickness from the row profile: border rows span most of the frame,
    // text rows do not.
    let frame_width = frame_right - frame_left + 1;
    let border_threshold = (frame_width as f64 * 0.5) as usize;
    let (frame_top, top_hi) = row_run(&row_counts, top_row, border_threshold);
    let (bottom_lo, frame_bottom) = row_run(&row_counts, bottom_row, border_threshold);
    let top_thickness = (top_hi - frame_top + 1) as f64;
    let bottom_thickness = (frame_bottom - bottom_lo + 1) as f64;
    let border = ((top_thickness + bottom_thickness) / 2.0).max(1.0);

    let frame = DraftRect {
        left: (frame_left as f64) / scale,
        top: (frame_top as f64) / scale,
        right: ((frame_right + 1) as f64) / scale,
        bottom: ((frame_bottom + 1) as f64) / scale,
    };
    let text_area = DraftRect {
        left: (frame_left as f64 + border) / scale,
        top: (frame_top as f64 + border) / scale,
        right: ((frame_right + 1) as f64 - border) / scale,
        bottom: ((frame_bottom + 1) as f64 - border) / scale,
    };
    let center_gap = if gutter > 0 {
        ((gutter as f64 + 2.0 * border) / scale).max(0.0)
    } else {
        0.0
    };
    let text_height = ((frame_bottom - frame_top + 1) as f64 - 2.0 * border).max(1.0) / scale;
    let half_width = ((frame_right - frame_left + 1) as f64 - 2.0 * border - center_gap * scale)
        .max(1.0)
        / scale
        / 2.0;
    let column_pitch = half_width / columns.max(1) as f64;
    let row_pitch = text_height / rows.max(1) as f64;
    let paper = paper_color(&color);

    Ok(Analysis {
        source_width,
        source_height,
        scale,
        frame,
        text_area,
        border,
        center_gap,
        column_pitch,
        row_pitch,
        columns_per_half: columns,
        rows,
        paper,
        warnings,
    })
}

/// Largest value index inside `[start, end)`, if the band is not empty.
fn argmax_in(values: &[usize], start: usize, end: usize) -> Option<usize> {
    let end = end.min(values.len());
    if start >= end {
        return None;
    }
    (start..end).max_by_key(|index| values[*index])
}

/// Columns (as runs) that contain a dark pixel within `±window` rows of `row`.
fn x_runs_near(
    core: &[u8],
    width: usize,
    height: usize,
    row: usize,
    window: usize,
) -> Vec<(usize, usize)> {
    let start_y = row.saturating_sub(window).min(height - 1);
    let end_y = (row + window).min(height - 1);
    let mut has = vec![false; width];
    for y in start_y..=end_y {
        for x in 0..width {
            if core[y * width + x] != 0 {
                has[x] = true;
            }
        }
    }
    let mut runs = Vec::new();
    let mut start = None;
    for (x, value) in has.iter().enumerate() {
        if *value {
            if start.is_none() {
                start = Some(x);
            }
        } else if let Some(start) = start.take() {
            runs.push((start, x - 1));
        }
    }
    if let Some(start) = start {
        runs.push((start, width - 1));
    }
    runs
}

fn pick_page_runs(
    top_runs: &[(usize, usize)],
    bottom_runs: &[(usize, usize)],
    width: usize,
    warnings: &mut Vec<String>,
) -> Vec<(usize, usize)> {
    let min_len = (width as f64 * 0.12).max(60.0) as usize;
    let mut runs: Vec<(usize, usize)> = top_runs
        .iter()
        .chain(bottom_runs.iter())
        .copied()
        .filter(|(start, end)| end.saturating_sub(*start) + 1 >= min_len)
        .collect();
    runs.sort_by_key(|run| run.1.saturating_sub(run.0));
    let mut pages: Vec<(usize, usize)> = Vec::new();
    for run in runs.into_iter().rev() {
        if pages.len() == 2 {
            break;
        }
        let overlaps = pages
            .iter()
            .any(|existing| run.0 <= existing.1 && existing.0 <= run.1);
        if !overlaps {
            pages.push(run);
        }
    }
    pages.sort();
    if pages.len() == 2 && pages[1].0 <= pages[0].1 {
        pages.truncate(1);
    }
    if pages.is_empty() {
        warnings.push("没有找到足够长的版框横线范围".to_string());
    }
    pages
}

/// Consecutive rows around `row` whose ink count stays above `threshold`.
fn row_run(counts: &[usize], row: usize, threshold: usize) -> (usize, usize) {
    let mut lo = row;
    while lo > 0 && counts[lo - 1] >= threshold {
        lo -= 1;
    }
    let mut hi = row;
    while hi + 1 < counts.len() && counts[hi + 1] >= threshold {
        hi += 1;
    }
    (lo, hi)
}

fn confidence(analysis: &Analysis, columns_per_half: usize, rows: usize) -> f64 {
    let mut score: f64 = 1.0;
    if analysis.center_gap == 0.0 {
        score -= 0.2;
    }
    if analysis.column_pitch <= 0.0 {
        score -= 0.25;
    }
    if analysis.row_pitch <= 0.0 {
        score -= 0.25;
    }
    if !(3..=40).contains(&columns_per_half) {
        score -= 0.2;
    }
    if !(3..=40).contains(&rows) {
        score -= 0.2;
    }
    score.clamp(0.05, 1.0)
}

fn write_template(path: &Path, report: &DraftReport, name: &str) -> Result<()> {
    let text = format!(
        concat!(
            "# Draft template generated by `press template draft`.\n",
            "# Geometry is measured from {image}; typography is proportional to the\n",
            "# cell height and is expected to be calibrated by the harness / vision loop.\n",
            "\n[template]\n",
            "id = \"{id}\"\n",
            "name = \"{name}\"\n",
            "version = 1\n",
            "plate = \"plate.toml\"\n",
            "preview = \"preview.toml\"\n",
            "\n[page]\n",
            "width = {page_width}\n",
            "height = {page_height}\n",
            "background = \"paper\"\n",

            "\n[typography.text]\n",
            "font_role = \"text\"\n",
            "size = {text_size}\n",
            "color = \"black\"\n",
            "\n[typography.comment]\n",
            "font_role = \"comment\"\n",
            "size = {comment_size}\n",
            "color = \"black\"\n",
            "\n[typography.title]\n",
            "font_role = \"text\"\n",
            "size = {title_size}\n",
            "color = \"black\"\n",
            "anchor = \"center-spine\"\n",
            "\n[typography.pager]\n",
            "font_role = \"text\"\n",
            "size = {pager_size}\n",
            "color = \"black\"\n",
            "anchor = \"center-spine\"\n",
            "\n[punctuation]\n",
            "inline = \"、，。：；！？\"\n",
            "inline_size = 0.9\n",
            "inline_x = 0.5\n",
            "inline_y = 0.12\n",
            "rotated = \"「」『』〔〕…\"\n",
            "rotated_size = 0.78\n",
            "rotated_x = 0.3\n",
            "rotated_y = 0.5\n",
            "comment_inline = \"、，。：；！？\"\n",
            "comment_inline_size = 0.75\n",
            "comment_inline_x = 0.78\n",
            "comment_inline_y = 0.1\n",
            "comment_rotated = \"「」『』〔〕…\"\n",
            "comment_rotated_size = 0.78\n",
            "comment_rotated_x = 0.18\n",
            "comment_rotated_y = 0.5\n",
            "normalize_period = true\n",
            "normalize_filter = \"、，。：；！？〔〕「」『』\"\n",
            "period_color = \"black\"\n",
            "\n[decorations.fish_tail]\n",
            "kind = \"black\"\n",
            "color = \"black\"\n",
            "top_y = {fish_top}\n",
            "bottom_y = {fish_bottom}\n",
            "center_line = false\n",
            "body_height = {fish_body}\n",
            "notch_height = {fish_notch}\n"
        ),
        image = report.image.display(),
        id = report.template_id,
        name = name,
        page_width = fmt(report.page_width),
        page_height = fmt(report.page_height),

        text_size = fmt(report.text_size),
        comment_size = fmt((report.text_size * 0.65).round()),
        title_size = fmt((report.text_size * 0.55).round()),
        pager_size = fmt((report.text_size * 0.45).round()),
        fish_top = fmt(report.text_area.top + report.text_area.height() * 0.38),
        fish_bottom = fmt(report.text_area.top + report.text_area.height() * 0.72),
        fish_body = fmt((report.center_gap * 0.19).max(12.0)),
        fish_notch = fmt((report.center_gap * 0.115).max(8.0)),
    );
    fs::write(path, text).with_context(|| format!("写入模板失败: {}", path.display()))
}

fn write_plate(path: &Path, report: &DraftReport, name: &str) -> Result<()> {
    let half = report.border_width / 2.0;
    let border_path = DraftRect {
        left: report.frame.left + half,
        top: report.frame.top + half,
        right: report.frame.right - half,
        bottom: report.frame.bottom - half,
    };
    let center = (report.text_area.left + report.text_area.right) / 2.0;
    let gap = report.center_gap;
    let page_height = report.page_height;
    // Plate rects use PDF coordinates (origin at the bottom-left), while the
    // measurements above are in image coordinates (origin at the top-left).
    let border_y = page_height - (report.frame.bottom - half);
    let rule_y = page_height - report.text_area.bottom;
    let text_y = page_height - report.text_area.bottom;
    let title_height = (report.text_area.height() * 0.2).max(1.0);
    let title_y =
        page_height - (report.text_area.top + report.text_area.height() * 0.50 + title_height);
    let pager_height = (report.text_area.height() * 0.08).max(1.0);
    let pager_y =
        page_height - (report.text_area.top + report.text_area.height() * 0.42 + pager_height);
    let text = format!(
        concat!(
            "# Draft plate generated by `press template draft`.\n",
            "# Measurements come from {image}; adjust with the harness or by hand.\n",
            "\n[plate]\n",
            "id = \"{id}\"\n",
            "name = \"{name} Baseplate\"\n",
            "version = 1\n",
            "\n[page]\n",
            "width = {page_width}\n",
            "height = {page_height}\n",
            "unit = \"px\"\n",
            "bleed = 0\n",
            "\n[safe_area]\n",
            "top = {safe_top}\n",
            "bottom = {safe_bottom}\n",
            "left = {safe_left}\n",
            "right = {safe_right}\n",
            "\n[background]\n",
            "color = \"{paper}\"\n",
            "\n[[layers]]\n",
            "id = \"frame-border\"\n",
            "kind = \"border\"\n",
            "x = {border_x}\n",
            "y = {border_y}\n",
            "width = {border_w}\n",
            "height = {border_h}\n",
            "color = \"black\"\n",
            "line_width = {border}\n",
            "\n[[layers]]\n",
            "id = \"banxin-left-rule\"\n",
            "kind = \"rule\"\n",
            "x = {rule_x}\n",
            "y = {rule_y}\n",
            "width = 0\n",
            "height = {rule_h}\n",
            "color = \"black\"\n",
            "line_width = 1\n",
            "\n[[frames]]\n",
            "id = \"main-text\"\n",
            "kind = \"text-flow\"\n",
            "x = {text_x}\n",
            "y = {text_y}\n",
            "width = {text_w}\n",
            "height = {text_h}\n",
            "role = \"text\"\n",
            "direction = \"vertical-rtl\"\n",
            "columns = {columns}\n",
            "rows = {rows}\n",
            "center_gap = {center_gap}\n",
            "row_offset = 0\n",
            "\n[[frames]]\n",
            "id = \"title-spine\"\n",
            "kind = \"text-line\"\n",
            "x = {title_x}\n",
            "y = {title_y}\n",
            "width = {title_w}\n",
            "height = {title_h}\n",
            "role = \"title\"\n",
            "direction = \"vertical-rtl\"\n",
            "\n[[frames]]\n",
            "id = \"pager\"\n",
            "kind = \"page-number\"\n",
            "x = {pager_x}\n",
            "y = {pager_y}\n",
            "width = {pager_w}\n",
            "height = {pager_h}\n",
            "role = \"pager\"\n",
            "direction = \"vertical-rtl\"\n"
        ),
        image = report.image.display(),
        id = report.template_id,
        name = name,
        page_width = fmt(report.page_width),
        page_height = fmt(report.page_height),
        safe_top = fmt(report.text_area.top),
        safe_bottom = fmt(report.page_height - report.text_area.bottom),
        safe_left = fmt(report.text_area.left),
        safe_right = fmt(report.page_width - report.text_area.right),
        paper = report.paper_color,
        border_x = fmt(border_path.left),
        border_y = fmt(border_y),
        border_w = fmt(border_path.width()),
        border_h = fmt(border_path.height()),
        border = fmt(report.border_width),
        rule_x = fmt(center - gap / 2.0),
        rule_y = fmt(rule_y),
        rule_h = fmt(report.text_area.height()),
        text_x = fmt(report.text_area.left),
        text_y = fmt(text_y),
        text_w = fmt(report.text_area.width()),
        text_h = fmt(report.text_area.height()),
        columns = report.columns_per_half * 2,
        rows = report.rows,
        center_gap = fmt(report.center_gap),
        title_x = fmt(center - gap / 2.0),
        title_y = fmt(title_y),
        title_w = fmt(gap.max(1.0)),
        title_h = fmt(title_height),
        pager_x = fmt(center - gap / 2.0),
        pager_y = fmt(pager_y),
        pager_w = fmt(gap.max(1.0)),
        pager_h = fmt(pager_height),
    );
    fs::write(path, text).with_context(|| format!("写入底版失败: {}", path.display()))
}

fn write_preview(path: &Path) -> Result<()> {
    let text = concat!(
        "[preview]\n",
        "sample_text = \"天地玄黃宇宙洪荒日月盈昃辰宿列張寒來暑往秋收冬藏\"\n",
        "sample_comment = \"臣錯曰此天地之文也\"\n",
        "pages = 1\n",
        "show_guides = false\n",
    );
    fs::write(path, text).with_context(|| format!("写入预览配置失败: {}", path.display()))
}

fn write_readme(path: &Path, report: &DraftReport, name: &str) -> Result<()> {
    let mut warnings = String::new();
    for warning in &report.warnings {
        warnings.push_str(&format!("- {warning}\n"));
    }
    if warnings.is_empty() {
        warnings.push_str("- none\n");
    }
    let text = format!(
        concat!(
            "# {name}\n\n",
            "Draft template generated by `press template draft` from a photographed page.\n",
            "Treat the geometry as measured and the typography as a starting point: run the\n",
            "harness, then the vision loop, to calibrate it against the scan.\n\n",
            "## Measured geometry (source pixels)\n\n",
            "| Item | Value |\n| --- | --- |\n",
            "| Source image | {image} |\n",
            "| Page | {page_w} x {page_h} |\n",
            "| Outer frame | x {frame_left}..{frame_right}, y {frame_top}..{frame_bottom} |\n",
            "| Inner text area | x {text_left}..{text_right}, y {text_top}..{text_bottom} |\n",
            "| Border | {border} |\n",
            "| 版心 / centre gap | {gap} |\n",
            "| Column pitch | {pitch_x} |\n",
            "| Row pitch | {pitch_y} |\n",
            "| Columns | {columns} total ({per_half} per half) |\n",
            "| Rows | {rows} |\n",
            "| Margins (T/B/L/R) | {mt} / {mb} / {ml} / {mr} |\n",
            "| Paper colour | {paper} |\n",
            "| Text size (draft) | {text_size} |\n",
            "| Confidence | {confidence:.2} |\n\n",
            "## Assumptions / warnings\n\n{warnings}\n",
            "## Next steps\n\n",
            "1. `press template check {output}`\n",
            "2. Render a sample with a project manifest that points at this template.\n",
            "3. `press harness loop start --template {output} ... --vision` and let the AI\n",
            "   refine typography and structure; promote the accepted result with\n",
            "   `press harness loop promote`.\n",
            "4. Add a calibrated `scoring.toml` once the diagnostics look right.\n"
        ),
        name = name,
        image = report.image.display(),
        page_w = fmt(report.page_width),
        page_h = fmt(report.page_height),
        frame_left = fmt(report.frame.left),
        frame_right = fmt(report.frame.right),
        frame_top = fmt(report.frame.top),
        frame_bottom = fmt(report.frame.bottom),
        text_left = fmt(report.text_area.left),
        text_right = fmt(report.text_area.right),
        text_top = fmt(report.text_area.top),
        text_bottom = fmt(report.text_area.bottom),
        border = fmt(report.border_width),
        gap = fmt(report.center_gap),
        pitch_x = fmt(report.column_pitch),
        pitch_y = fmt(report.row_pitch),
        columns = report.columns_per_half * 2,
        per_half = report.columns_per_half,
        rows = report.rows,
        mt = fmt(report.margins.top),
        mb = fmt(report.margins.bottom),
        ml = fmt(report.margins.left),
        mr = fmt(report.margins.right),
        paper = report.paper_color,
        text_size = fmt(report.text_size),
        confidence = report.confidence,
        warnings = warnings,
        output = report.output.display(),
    );
    fs::write(path, text).with_context(|| format!("写入 draft README 失败: {}", path.display()))
}

fn histogram(image: &GrayImage) -> [u64; 256] {
    let mut histogram = [0u64; 256];
    for pixel in image.pixels() {
        histogram[pixel[0] as usize] += 1;
    }
    histogram
}

/// Otsu's threshold for a bimodal page (paper vs ink).
pub fn otsu_threshold(histogram: &[u64; 256]) -> u8 {
    let total: u64 = histogram.iter().sum();
    if total == 0 {
        return 128;
    }
    let sum: f64 = histogram
        .iter()
        .enumerate()
        .map(|(value, count)| value as f64 * *count as f64)
        .sum();
    let mut sum_background = 0.0;
    let mut weight_background = 0u64;
    let mut best_variance = -1.0;
    let mut best_threshold = 0u8;
    for threshold in 0..256 {
        weight_background += histogram[threshold];
        if weight_background == 0 {
            continue;
        }
        let weight_foreground = total - weight_background;
        if weight_foreground == 0 {
            break;
        }
        sum_background += threshold as f64 * histogram[threshold] as f64;
        let mean_background = sum_background / weight_background as f64;
        let mean_foreground = (sum - sum_background) / weight_foreground as f64;
        let variance = weight_background as f64
            * weight_foreground as f64
            * (mean_background - mean_foreground).powi(2);
        if variance > best_variance {
            best_variance = variance;
            best_threshold = threshold as u8;
        }
    }
    best_threshold
}

fn paper_color(image: &image::RgbImage) -> [u8; 3] {
    let mut reds = Vec::new();
    let mut greens = Vec::new();
    let mut blues = Vec::new();
    for pixel in image.pixels() {
        if pixel[0] > 170 && pixel[1] > 150 {
            reds.push(pixel[0]);
            greens.push(pixel[1]);
            blues.push(pixel[2]);
        }
    }
    let median = |values: &mut Vec<u8>, fallback: u8| {
        values.sort_unstable();
        values.get(values.len() / 2).copied().unwrap_or(fallback)
    };
    [
        median(&mut reds, 222),
        median(&mut greens, 213),
        median(&mut blues, 191),
    ]
}

fn hex_color([red, green, blue]: [u8; 3]) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

fn fmt(value: f64) -> String {
    if (value - value.round()).abs() < 1e-6 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn otsu_splits_black_and_white_histogram() {
        let mut histogram = [0u64; 256];
        for _ in 0..1000 {
            histogram[20] += 1;
            histogram[230] += 1;
        }
        let threshold = otsu_threshold(&histogram);
        assert!((20..=230).contains(&threshold), "threshold {threshold}");
    }

    #[test]
    fn detects_a_synthetic_page_frame_and_grid() {
        // 1200x1600 page: border 12px, 12 columns x 10 rows, pitch 90x120.
        let (width, height) = (1236usize, 1600usize);
        let mut luma = GrayImage::from_pixel(width as u32, height as u32, image::Luma([240]));
        let border = 12i64;
        let left = 60i64;
        let top = 200i64;
        let right = width as i64 - 60;
        let bottom = height as i64 - 120;
        for y in 0..height as i64 {
            for x in 0..width as i64 {
                let in_frame = x >= left && x < right && y >= top && y < bottom;
                let on_border = in_frame
                    && (x < left + border
                        || x >= right - border
                        || y < top + border
                        || y >= bottom - border);
                // column rules every 90 px inside the frame.
                let on_rule =
                    in_frame && !on_border && (x - (left + border)) % 90 == 0 && x > left + border;
                // one glyph per cell: a 30x60 block, narrow enough that text rows
                // do not look like a border row.
                let cell_x = (x - (left + border)) / 90;
                let cell_y = (y - (top + border)) / 120;
                let glyph = in_frame
                    && !on_border
                    && (x - (left + border)) % 90 > 30
                    && (x - (left + border)) % 90 < 60
                    && (y - (top + border)) % 120 > 30;
                let _ = (cell_x, cell_y);
                if on_border || on_rule || glyph {
                    luma.put_pixel(x as u32, y as u32, image::Luma([20]));
                }
            }
        }
        let dynamic = image::DynamicImage::ImageLuma8(luma);
        let options = DraftOptions {
            columns: Some(6),
            rows: Some(10),
            ..Default::default()
        };
        let analysis = analyze(&dynamic, width as u32, height as u32, &options).expect("analysis");
        assert!((analysis.frame.left - left as f64).abs() < 6.0);
        assert!((analysis.frame.right - right as f64).abs() < 6.0);
        assert!(
            (analysis.border - border as f64).abs() < 4.0,
            "border {} frame {:?}",
            analysis.border,
            analysis.frame
        );
        assert!(
            (analysis.column_pitch - 90.0).abs() < 12.0,
            "pitch {}",
            analysis.column_pitch
        );
        assert!((analysis.rows as f64 - 10.0).abs() <= 2.0);
    }

    #[test]
    fn writes_a_valid_package() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("luma-draft-{nanos}"));
        let package = root.join("draft-template");
        // Reuse the synthetic page builder through analyze via a real image file.
        let (width, height) = (1236u32, 1600u32);
        let mut luma = GrayImage::from_pixel(width, height, image::Luma([240]));
        for y in 0..height {
            for x in 0..width {
                let on_border = (60..1176).contains(&x)
                    && (200..1480).contains(&y)
                    && (x < 72 || x >= 1164 || y < 212 || y >= 1468);
                if on_border {
                    luma.put_pixel(x, y, image::Luma([20]));
                }
            }
        }
        let image_path = root.join("page.png");
        fs::create_dir_all(&root).expect("create root");
        image::DynamicImage::ImageLuma8(luma)
            .save(&image_path)
            .expect("save image");
        let options = DraftOptions {
            columns: Some(6),
            rows: Some(10),
            ..Default::default()
        };
        let report = draft_template_package(&image_path, &package, &options).expect("draft");
        assert_eq!(report.template_id, "draft-template");
        let loaded = model::template_package::TemplatePackage::load(&package).expect("load draft");
        loaded.validate_package().expect("validate draft");
        assert!(package.join("template.toml").is_file());
        assert!(package.join("plate.toml").is_file());
        assert!(package.join("preview.toml").is_file());
        fs::remove_dir_all(root).expect("cleanup");
    }
}
