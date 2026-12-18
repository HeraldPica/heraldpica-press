use crate::font::FontResolver;
use crate::layout::{GridPlan, LayoutPlan};
use crate::pdf::PdfRenderer;
use crate::pdf_compress::{compress_pdf, compressed_pdf_path};
use crate::project_plan::ProjectPlan;
use crate::typeset;
use crate::utils::resolve_path;
use anyhow::{Context, Result, bail};
use serde::Serialize;
use ferrous_opencc::{OpenCC, config::BuiltinConfig};
use model::template::{SpineItem, TemplateSpec};
use model::template_package::TemplatePackage;
use std::fs;
use std::path::{Path, PathBuf};

const PRODUCER: &str = "LumaLeaf Press structured project renderer";

struct StConverters {
    s2t: OpenCC,
    t2s: OpenCC,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageUnit {
    /// One PDF page per spread (printing / facsimile view).
    Plate,
    /// One PDF page per half-page: the plate is sliced at the fold (reading view).
    Face,
}

/// Explicit page selection for partial renders (`--scope leaf:` / `--scope unit:`).
#[derive(Debug, Clone)]
pub struct ScopeSelection {
    /// 1-based pages to keep, sorted and unique.
    pub pages: Vec<usize>,
    /// Output-name suffix without the leading underscore (`scope2-3`, `unit1`).
    pub label: String,
}

impl ScopeSelection {
    pub fn range(start: usize, end: usize) -> Self {
        ScopeSelection {
            pages: (start..=end).collect(),
            label: format!("scope{start}-{end}"),
        }
    }
}

/// One output page slice of a plate.
#[derive(Debug, Clone, Copy)]
pub struct FaceSlice {
    /// `plate`, `right` or `left`.
    pub side: &'static str,
    /// Plate x coordinate that maps to page x = 0.
    pub origin_x: f64,
    pub width: f64,
    pub height: f64,
}

/// Slice a plate into output pages for the requested page unit.
pub fn face_slices(layout: &LayoutPlan, page_unit: PageUnit) -> Vec<FaceSlice> {
    let width = layout.page.width;
    let height = layout.page.height;
    match page_unit {
        PageUnit::Plate => vec![FaceSlice {
            side: "plate",
            origin_x: 0.0,
            width,
            height,
        }],
        PageUnit::Face => {
            let center = width / 2.0;
            vec![
                FaceSlice {
                    side: "right",
                    origin_x: center,
                    width: width - center,
                    height,
                },
                FaceSlice {
                    side: "left",
                    origin_x: 0.0,
                    width: center,
                    height,
                },
            ]
        }
    }
}

pub struct ProjectRenderArgs {
    pub manifest_path: PathBuf,
    pub from: usize,
    pub to: usize,
    pub test_pages: Option<usize>,
    pub verbose: bool,
    pub dry_run: bool,
    pub compress: bool,
    /// Pin the PDF `CreationDate` (`YYYYMMDD`); `None` uses the local clock.
    pub date: Option<String>,
    /// Suppress human progress output on stdout so a caller that prints a JSON
    /// envelope keeps the stream machine-readable.
    pub quiet: bool,
    /// Output page unit: whole spread or one half-page per PDF page.
    pub page_unit: PageUnit,
    /// Keep only these 1-based pages; None keeps every page.
    pub scope: Option<ScopeSelection>,
}

pub fn run(args: ProjectRenderArgs) -> Result<Option<PathBuf>> {    if args.from == 0 || args.to == 0 {
        bail!("render range is 1-based; --from and --to must be positive");
    }
    if args.to < args.from {
        bail!("--to must be greater than or equal to --from");
    }

    let plan = ProjectPlan::load(&args.manifest_path)?;
    let package = TemplatePackage::load(&plan.template_path)?;
    let project_base = args
        .manifest_path
        .parent()
        .unwrap_or_else(|| Path::new("."));
    let template_root = template_root(&plan.template_path);
    let source_dir = resolve_path(project_base, &plan.project.source.text_dir);
    let output_dir = resolve_path(project_base, &plan.project.output.dir);
    let should_compress = args.compress || plan.project.output.compress;

    if args.dry_run {
        if !args.quiet {
            println!("render dry-run: {}", plan.summary());
            match discover_text_files(&source_dir) {
                Ok(files) => println!("source text files: {}", files.len()),
                Err(err) => println!("warning: source text files unavailable: {err:#}"),
            }
            println!("output dir: {}", output_dir.display());
            println!("compress: {should_compress}");
            for warning in &plan.warnings {
                println!("warning: {warning}");
            }
        }
        return Ok(None);
    }

    if !plan.warnings.is_empty() && !args.quiet {
        for warning in &plan.warnings {
            println!("warning: {warning}");
        }
    }

    let text_files = discover_text_files(&source_dir)?;
    let selected = select_text_files(&text_files, args.from, args.to)?;
    let template = &package.spec;
    let (text, source_spans) = preprocess_spans(&read_project_text(&selected)?, template);
    fs::create_dir_all(&output_dir)
        .with_context(|| format!("创建输出目录失败: {}", output_dir.display()))?;

    let mut fonts = FontResolver::new(project_base);
    let font_names = load_project_fonts(&mut fonts, project_base, &plan, template)?;
    let primary_font = font_names
        .first()
        .cloned()
        .context("project render requires at least one font")?;
    let converters = if plan.project.render.try_st {
        Some(StConverters {
            s2t: OpenCC::from_config(BuiltinConfig::S2t).context("初始化简体到繁体转换器失败")?,
            t2s: OpenCC::from_config(BuiltinConfig::T2s).context("初始化繁体到简体转换器失败")?,
        })
    } else {
        None
    };
    let cover_path = plan
        .project
        .source
        .cover
        .as_ref()
        .map(|cover| resolve_path(project_base, cover))
        .filter(|cover| cover.is_file());

    let slices = face_slices(&plan.layout, args.page_unit);
    let page_width = slices[0].width;
    let page_height = slices[0].height;
    let mut pdf = PdfRenderer::new(
        page_width,
        page_height,
        plan.project.project.name.clone(),
        String::new(),
        "LumaLeaf Press".to_string(),
        PRODUCER.to_string(),
    );
    pdf.set_creation_date(args.date.clone());
    for name in &font_names {
        let bytes = fonts
            .bytes(name)
            .with_context(|| format!("字体未加载: {name}"))?;
        pdf.add_font(name, bytes);
    }

    let background_path = resolve_background(&plan.layout, &template_root)?;
    if let Some(path) = &background_path {
        pdf.set_background_jpeg(path)?;
    }

    if let Some(cover_path) = &cover_path {
        if args.page_unit == PageUnit::Plate {
            draw_cover_page(&mut pdf, &plan.layout, cover_path)?;
        } else if !args.quiet {
            println!("warning: cover page is skipped when --page-unit face");
        }
    }

    render_text_pages(
        &mut pdf,
        &mut fonts,
        &font_names,
        &primary_font,
        &text,
        Some(&source_spans),
        &plan.layout,
        &template_root,
        template,
        &display_title(
            &plan.project.project.name,
            plan.project.render.title_postfix.as_deref(),
            args.from,
        ),
        converters.as_ref(),
        args.test_pages,
        args.verbose,
        args.page_unit,
        args.scope.clone(),
    )?;

    let output_name = output_name(
        &plan.project.project.name,
        args.test_pages.is_some(),
        args.page_unit,
        args.scope.as_ref(),
    );
    let output_path = output_dir.join(output_name);
    pdf.save(&output_path, background_path.as_deref())?;
    if should_compress {
        let compressed_path = compressed_pdf_path(&output_path);
        compress_pdf(&output_path, &compressed_path)?;
        fs::remove_file(&output_path)
            .with_context(|| format!("删除未压缩 PDF 失败: {}", output_path.display()))?;
        return Ok(Some(compressed_path));
    }
    Ok(Some(output_path))
}

/// What a render would produce, without loading fonts or writing a PDF.
#[derive(Debug, Clone, Serialize)]
pub struct RenderPreview {
    pub template_id: String,
    /// False when the source text is missing; the manifest itself is valid.
    pub available: bool,
    pub reason: Option<String>,
    pub page_unit: &'static str,
    /// spread pages in the typeset plan.
    pub plan_pages: usize,
    /// PDF pages after the page unit is applied.
    pub output_pages: usize,
    pub glyphs: usize,
    pub output_name: String,
    pub outline: Vec<crate::outline::OutlineEntry>,
    pub plan_warnings: Vec<typeset::PlanWarning>,
    pub scope_pages: Option<Vec<usize>>,
    pub scope_label: Option<String>,
}

/// Build the typeset plan and summarize the render that would be written.
pub fn preview_project(
    manifest_path: &Path,
    from: usize,
    to: usize,
    test_pages: Option<usize>,
    page_unit: PageUnit,
    scope: Option<ScopeSelection>,
) -> Result<RenderPreview> {
    let project = ProjectPlan::load(manifest_path)?;
    let name = output_name(
        &project.project.project.name,
        test_pages.is_some(),
        page_unit,
        scope.as_ref(),
    );
    let plan = match typeset_project_scoped(manifest_path, from, to, test_pages, scope.as_ref()) {
        Ok(plan) => plan,
        Err(err) if is_missing_source(&err) => {
            // The manifest is still inspectable even when the source text is
            // not on this machine; keep dry-run usable for that case.
            return Ok(RenderPreview {
                template_id: project.template_id,
                available: false,
                reason: Some(format!("{err:#}")),
                page_unit: match page_unit {
                    PageUnit::Plate => "plate",
                    PageUnit::Face => "face",
                },
                plan_pages: 0,
                output_pages: 0,
                glyphs: 0,
                output_name: name,
                outline: Vec::new(),
                plan_warnings: Vec::new(),
                scope_pages: scope.as_ref().map(|selection| selection.pages.clone()),
                scope_label: scope.as_ref().map(|selection| selection.label.clone()),
            });
        }
        Err(err) => return Err(err),
    };
    let (_, doc) = source_doc(manifest_path, from, to)?;
    let outline = crate::outline::outline(&plan, &doc);
    let slices = face_slices(&project.layout, page_unit);
    let glyphs = plan
        .pages
        .iter()
        .flat_map(|page| page.items.iter())
        .filter(|item| matches!(item, typeset::Item::Glyph { .. }))
        .count();
    Ok(RenderPreview {
        template_id: project.template_id,
        available: true,
        reason: None,
        page_unit: match page_unit {
            PageUnit::Plate => "plate",
            PageUnit::Face => "face",
        },
        plan_pages: plan.pages.len(),
        output_pages: plan.pages.len() * slices.len(),
        glyphs,
        output_name: name,
        outline,
        plan_warnings: plan.warnings,
        scope_pages: scope.as_ref().map(|selection| selection.pages.clone()),
        scope_label: scope.as_ref().map(|selection| selection.label.clone()),
    })
}

/// A missing source directory/file must not make the manifest unusable.
fn is_missing_source(err: &anyhow::Error) -> bool {
    let message = format!("{err:#}");
    message.contains("读取文本目录失败")
        || message.contains("读取文本失败")
        || message.contains("os error 2")
        || message.contains("os error 3")
        || message.contains("No such file")
}

fn output_name(
    name: &str,
    test_pages: bool,
    page_unit: PageUnit,
    scope: Option<&ScopeSelection>,
) -> String {
    let mut output_name = sanitize_filename(name);
    if test_pages {
        output_name.push_str("_test");
    }
    if page_unit == PageUnit::Face {
        output_name.push_str("_face");
    }
    if let Some(scope) = scope {
        output_name.push('_');
        output_name.push_str(&scope.label);
    }
    output_name.push_str(".pdf");
    output_name
}

/// Build the typeset plan for a project without loading fonts or writing a PDF.
pub fn typeset_project(
    manifest_path: &Path,
    from: usize,
    to: usize,
    test_pages: Option<usize>,
) -> Result<typeset::TypesetPlan> {
    typeset_project_scoped(manifest_path, from, to, test_pages, None)
}

/// Like [`typeset_project`], keeping only leaves in `scope` (1-based, inclusive).
pub fn typeset_project_scoped(
    manifest_path: &Path,
    from: usize,
    to: usize,
    test_pages: Option<usize>,
    scope: Option<&ScopeSelection>,
) -> Result<typeset::TypesetPlan> {
    if from == 0 || to == 0 {
        bail!("render range is 1-based; --from and --to must be positive");
    }
    if to < from {
        bail!("--to must be greater than or equal to --from");
    }
    let plan = ProjectPlan::load(manifest_path)?;
    let package = TemplatePackage::load(&plan.template_path)?;
    let project_base = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let source_dir = resolve_path(project_base, &plan.project.source.text_dir);
    let text_files = discover_text_files(&source_dir)?;
    let selected = select_text_files(&text_files, from, to)?;
    let (text, source_spans) = preprocess_spans(&read_project_text(&selected)?, &package.spec);
    let title = display_title(
        &plan.project.project.name,
        plan.project.render.title_postfix.as_deref(),
        from,
    );
    let mut typeset_plan = typeset::typeset_spanned(
        &text,
        Some(&source_spans),
        &plan.layout,
        &package.spec,
        test_pages,
        &title,
    )?;
    apply_page_scope(&mut typeset_plan, scope)?;
    Ok(typeset_plan)
}

/// Keep only pages selected by `scope`.
fn apply_page_scope(
    plan: &mut typeset::TypesetPlan,
    scope: Option<&ScopeSelection>,
) -> Result<()> {
    let Some(scope) = scope else {
        return Ok(());
    };
    if scope.pages.is_empty() {
        bail!("scope selects no pages");
    }
    let page_count = plan.pages.len();
    if let Some(page) = scope
        .pages
        .iter()
        .find(|page| **page == 0 || **page > page_count)
    {
        bail!(
            "scope {} selects page {page}, but the plan has {page_count} pages",
            scope.label
        );
    }
    plan.pages.retain(|page| scope.pages.contains(&page.no));
    Ok(())
}

/// Canonical source text for a project: whitespace-stripped text of the
/// selected source files, exactly what `typeset` numbers characters on.
pub fn source_text(manifest_path: &Path, from: usize, to: usize) -> Result<String> {
    Ok(source_doc(manifest_path, from, to)?.0)
}

/// Source text plus the unit/paragraph document over it.
pub fn source_doc(
    manifest_path: &Path,
    from: usize,
    to: usize,
) -> Result<(String, crate::text::Doc)> {
    let (text, doc, _) = source_doc_with_files(manifest_path, from, to)?;
    Ok((text, doc))
}

/// Like [`source_doc`], also returning the selected source files in unit order.
pub fn source_doc_with_files(
    manifest_path: &Path,
    from: usize,
    to: usize,
) -> Result<(String, crate::text::Doc, Vec<PathBuf>)> {
    if from == 0 || to == 0 {
        bail!("render range is 1-based; --from and --to must be positive");
    }
    if to < from {
        bail!("--to must be greater than or equal to --from");
    }
    let plan = ProjectPlan::load(manifest_path)?;
    let project_base = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let source_dir = resolve_path(project_base, &plan.project.source.text_dir);
    let text_files = discover_text_files(&source_dir)?;
    let selected = select_text_files(&text_files, from, to)?;
    let mut items = Vec::new();
    for path in &selected {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("读取文本失败: {}", path.display()))?;
        items.push((path.to_string_lossy().to_string(), raw));
    }
    let (text, doc) = crate::text::texts_to_doc(&items);
    Ok((text, doc, selected))
}
fn load_project_fonts(
    fonts: &mut FontResolver,
    base: &Path,
    plan: &ProjectPlan,
    template: &TemplateSpec,
) -> Result<Vec<String>> {
    let mut names = Vec::new();
    let primary_name = template.typography.text.font_role.clone();
    fonts.load_path(&primary_name, &resolve_path(base, &plan.project.fonts.text))?;
    names.push(primary_name);

    for (idx, font) in plan.project.fonts.fallback.iter().enumerate() {
        let name = format!("fallback-{}", idx + 1);
        fonts.load_path(&name, &resolve_path(base, font))?;
        names.push(name);
    }

    if let Some(logo) = &plan.project.fonts.logo {
        let name = "logo".to_string();
        fonts.load_path(&name, &resolve_path(base, logo))?;
        names.push(name);
    }

    Ok(names)
}

fn render_text_pages(
    pdf: &mut PdfRenderer,
    fonts: &mut FontResolver,
    font_names: &[String],
    primary_font: &str,
    text: &str,
    source_spans: Option<&[usize]>,
    layout: &LayoutPlan,
    template_root: &Path,
    template: &TemplateSpec,
    title: &str,
    converters: Option<&StConverters>,
    test_pages: Option<usize>,
    verbose: bool,
    page_unit: PageUnit,
    scope: Option<ScopeSelection>,
) -> Result<()> {
    // Every placement decision happens in `typeset`; this function only draws
    // the resulting items, in order, page by page.
    let mut plan = typeset::typeset_spanned(text, source_spans, layout, template, test_pages, title)?;
    apply_page_scope(&mut plan, scope.as_ref())?;
    let grid = layout.text_grid().context("layout plan has no text grid")?;
    let slices = face_slices(layout, page_unit);

    for page in &plan.pages {
        for slice in &slices {
            pdf.new_page();
            let translated = slice.origin_x != 0.0;
            if translated {
                pdf.push_translate(-slice.origin_x, 0.0);
            }
            draw_baseplate(pdf, layout, template_root, &plan.spine)?;
            draw_spine_text(
                pdf,
                fonts,
                font_names,
                primary_font,
                converters,
                &page.spine_text,
            )?;

            for item in &page.items {
                match item {
                    typeset::Item::Glyph {
                        ch,
                        x,
                        y,
                        size,
                        rotate,
                        color,
                        ..
                    } => {
                        let Some(ch) = ch.chars().next() else {
                            continue;
                        };
                        let (glyph, font) =
                            resolve_glyph(fonts, ch, font_names, primary_font, converters);
                        if verbose {
                            eprintln!("[page {}] {ch} -> {font}", page.no);
                        }
                        pdf.text(*x, *y, &font, *size, &glyph.to_string(), *rotate, color)?;
                    }
                    typeset::Item::BookLine { x, y, .. } => {
                        draw_book_line(pdf, grid, *x, *y);
                    }
                }
            }
            if translated {
                pdf.pop_transform();
            }
        }
    }

    Ok(())
}

fn draw_cover_page(pdf: &mut PdfRenderer, layout: &LayoutPlan, cover_path: &Path) -> Result<()> {
    pdf.new_page();
    let name = "ImProjectCover";
    pdf.add_jpeg_image(name, cover_path)?;
    pdf.draw_image(name, 0.0, 0.0, layout.page.width, layout.page.height);
    Ok(())
}

fn draw_baseplate(
    pdf: &mut PdfRenderer,
    layout: &LayoutPlan,
    template_root: &Path,
    spine: &[SpineItem],
) -> Result<()> {
    if let Some(background) = &layout.background {
        if let Some(color) = &background.color {
            pdf.fill_rect(0.0, 0.0, layout.page.width, layout.page.height, color);
        }
    }
    pdf.draw_background_rect(0.0, 0.0, layout.page.width, layout.page.height);

    for layer in &layout.layers {
        if layer.kind == "border" {
            pdf.stroke_rect(
                layer.rect.x,
                layer.rect.y,
                layer.rect.width,
                layer.rect.height,
                layer.line_width.unwrap_or(1.0),
                layer.color.as_deref().unwrap_or("black"),
            );
        } else if layer.kind == "rule" {
            pdf.line(
                layer.rect.x,
                layer.rect.y,
                layer.rect.x + layer.rect.width,
                layer.rect.y + layer.rect.height,
                layer.line_width.unwrap_or(1.0),
                layer.color.as_deref().unwrap_or("black"),
            );
        }
    }

    if let Some(grid) = layout.text_grid() {
        draw_text_grid(pdf, layout, grid);
        for item in spine {
            draw_fish_tail(pdf, layout, item);
        }
    }

    for layer in &layout.layers {
        if layer.kind == "image" {
            if let Some(image) = &layer.image {
                let image_path = resolve_path(template_root, image);
                let name = format!("ImLayer{}", layer.id.replace('-', "_"));
                pdf.add_jpeg_image(&name, &image_path)?;
                pdf.draw_image(
                    &name,
                    layer.rect.x,
                    layer.rect.y,
                    layer.rect.width,
                    layer.rect.height,
                );
            }
        }
    }

    Ok(())
}

fn draw_text_grid(pdf: &mut PdfRenderer, layout: &LayoutPlan, grid: &GridPlan) {
    let Some(first) = grid.positions.first() else {
        return;
    };
    let top = first.left.y + grid.cell_height;
    let bottom = layout.safe_area.y;
    let mut xs = grid
        .positions
        .iter()
        .filter(|cell| cell.row == 1)
        .map(|cell| cell.left.x)
        .filter(|x| {
            *x > layout.safe_area.x + 0.01
                && *x < layout.safe_area.x + layout.safe_area.width - 0.01
        })
        .collect::<Vec<_>>();
    xs.sort_by(|a, b| a.total_cmp(b));
    xs.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    for x in xs {
        pdf.line(x, bottom, x, top, 1.0, "black");
    }
}

fn draw_fish_tail(pdf: &mut PdfRenderer, layout: &LayoutPlan, item: &SpineItem) {
    if item.kind != "fish" {
        return;
    }
    let Some(grid) = layout.text_grid() else {
        return;
    };
    let center = layout.page.width / 2.0;
    let left = center - grid.center_gap / 2.0;
    let right = center + grid.center_gap / 2.0;
    let page_height = layout.page.height;
    let top = item.direction == "down";
    let (body_y, dir) = (
        page_height - item.y_from_top,
        if top { -1.0 } else { 1.0 },
    );
    let body_h = item.body_height;
    let tri_h = item.notch_height;
    let color = item.color.as_str();
    let far_y = body_y + (body_h + tri_h) * dir;
    let notch_y = body_y + body_h * dir;
    pdf.line(
        left,
        body_y - 5.0 * dir,
        right,
        body_y - 5.0 * dir,
        1.0,
        color,
    );
    pdf.fill_polygon(
        &[
            (left, body_y),
            (right, body_y),
            (right, far_y),
            (center, notch_y),
            (left, far_y),
        ],
        color,
    );
    if item.center_line {
        if top {
            pdf.line(
                center,
                page_height - 190.0,
                center,
                body_y + 5.0,
                15.0,
                color,
            );
        } else {
            pdf.line(center, body_y - 5.0, center, 40.0, 15.0, color);
        }
    }
}

fn draw_spine_text(
    pdf: &mut PdfRenderer,
    fonts: &mut FontResolver,
    font_names: &[String],
    primary_font: &str,
    converters: Option<&StConverters>,
    runs: &[typeset::SpineText],
) -> Result<()> {
    for run in runs {
        match run.mode {
            typeset::TextMode::Line => {
                let x = run.x + run.width / 2.0 - run.size / 2.0;
                let top = run.y + run.height - run.size;
                pdf.text(x, top, primary_font, run.size, &run.text, 0.0, &run.color)?;
            }
            typeset::TextMode::Stacked => {
                let x = run.x + run.width / 2.0 - run.size / 2.0;
                let mut y = run.y + run.height - run.size;
                for ch in run.text.chars() {
                    if y < run.y {
                        break;
                    }
                    pdf.text(x, y, primary_font, run.size, &ch.to_string(), 0.0, &run.color)?;
                    y -= run.size * 1.2;
                }
            }
            typeset::TextMode::StackedInk => {
                let center_x = run.x + run.width / 2.0;
                let mut y = run.y + run.height - run.size;
                for ch in run.text.chars() {
                    if y < run.y {
                        break;
                    }
                    let (glyph, font) =
                        resolve_glyph(fonts, ch, font_names, primary_font, converters);
                    // Center the glyph's ink, not its em box: latin glyphs are
                    // narrower than the em and would otherwise sit left of the
                    // title column.
                    let x = fonts
                        .glyph_ink_box(&font, glyph, run.size)
                        .map(|(left, width)| center_x - left - width / 2.0)
                        .unwrap_or(center_x - run.size / 2.0);
                    pdf.text(x, y, &font, run.size, &glyph.to_string(), 0.0, &run.color)?;
                    y -= run.size * 1.2;
                }
            }
        }
    }
    Ok(())
}
fn draw_book_line(pdf: &mut PdfRenderer, grid: &GridPlan, line_x: f64, y: f64) {
    pdf.line(
        line_x,
        y - grid.cell_height * 0.3,
        line_x,
        y + grid.cell_height * 0.7,
        1.0,
        "black",
    );
}

fn preprocess_text(text: &str, template: &TemplateSpec) -> String {
    preprocess_spans(text, template).0
}

/// Normalize the source and keep, for every kept character, its index in the
/// original text. `typeset` carries these indices into the IR as `source`.
fn preprocess_spans(text: &str, template: &TemplateSpec) -> (String, Vec<usize>) {
    let mut out = String::new();
    let mut spans = Vec::new();
    for (index, ch) in text.chars().enumerate() {
        if ch.is_whitespace() {
            continue;
        }
        let mut ch = match ch {
            ',' => '，',
            '.' => '。',
            ':' => '：',
            ';' => '；',
            '!' => '！',
            '?' => '？',
            '“' => '「',
            '”' => '」',
            '‘' => '『',
            '’' => '』',
            '⋯' => '…',
            '1' | '１' => '一',
            '2' | '２' => '二',
            '3' | '３' => '三',
            '4' | '４' => '四',
            '5' | '５' => '五',
            '6' | '６' => '六',
            '7' | '７' => '七',
            '8' | '８' => '八',
            '9' | '９' => '九',
            '0' | '０' => '〇',
            _ => ch,
        };
        if matches!(ch, '．' | '\u{3000}' | '-' | '─' | '〖' | '〗') {
            continue;
        }
        if template.punctuation.normalize_period
            && crate::typeset::contains_char(&template.punctuation.normalize_filter, ch)
        {
            ch = '。';
        }
        out.push(ch);
        spans.push(index);
    }
    (out, spans)
}

fn display_title(name: &str, postfix: Option<&str>, from: usize) -> String {
    let mut title = name.to_string();
    if let Some(postfix) = postfix {
        title.push_str(&postfix.replace('X', &typeset::zh_number(from)));
    }
    title
}

fn resolve_glyph(
    fonts: &mut FontResolver,
    ch: char,
    font_names: &[String],
    primary_font: &str,
    converters: Option<&StConverters>,
) -> (char, String) {
    if let Some(font) = fonts.choose_font(ch, font_names) {
        if font != primary_font {
            if let Some(converted) = try_st_trans(fonts, ch, primary_font, converters) {
                return (converted, primary_font.to_string());
            }
        }
        return (ch, font);
    }
    if let Some(converted) = try_st_trans(fonts, ch, primary_font, converters) {
        return (converted, primary_font.to_string());
    }
    let fallback = fonts
        .choose_font('□', font_names)
        .unwrap_or_else(|| primary_font.to_string());
    ('□', fallback)
}

fn try_st_trans(
    fonts: &mut FontResolver,
    ch: char,
    primary_font: &str,
    converters: Option<&StConverters>,
) -> Option<char> {
    let converters = converters?;
    let source = ch.to_string();
    let s2t = converters.s2t.convert(&source);
    if let Some(candidate) = first_hanconvert_char(&s2t) {
        if fonts.supports(primary_font, candidate) {
            return Some(candidate);
        }
    }
    let t2s = converters.t2s.convert(&source);
    if let Some(candidate) = first_hanconvert_char(&t2s) {
        if fonts.supports(primary_font, candidate) {
            return Some(candidate);
        }
    }
    None
}

fn first_hanconvert_char(converted: &str) -> Option<char> {
    converted.replace("[]", "").chars().next()
}

fn resolve_background(layout: &LayoutPlan, template_root: &Path) -> Result<Option<PathBuf>> {
    let Some(background) = &layout.background else {
        return Ok(None);
    };
    let Some(image) = &background.image else {
        return Ok(None);
    };
    let path = resolve_path(template_root, image);
    if !path.is_file() {
        bail!("background image does not exist: {}", path.display());
    }
    Ok(Some(path))
}

fn discover_text_files(path: &Path) -> Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    let mut files = fs::read_dir(path)
        .with_context(|| format!("读取文本目录失败: {}", path.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    !name.starts_with('.') && name.to_ascii_lowercase().ends_with(".txt")
                })
        })
        .collect::<Vec<_>>();
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    if files.is_empty() {
        bail!("文本目录为空: {}", path.display());
    }
    Ok(files)
}

fn select_text_files(files: &[PathBuf], from: usize, to: usize) -> Result<Vec<PathBuf>> {
    if from > files.len() {
        bail!("--from exceeds text file count: {from} > {}", files.len());
    }
    if to > files.len() {
        bail!("--to exceeds text file count: {to} > {}", files.len());
    }
    Ok(files[(from - 1)..to].to_vec())
}

fn read_project_text(files: &[PathBuf]) -> Result<String> {
    let mut text = String::new();
    for path in files {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("读取文本失败: {}", path.display()))?;
        for line in raw.lines() {
            text.extend(line.chars().filter(|ch| !ch.is_whitespace()));
        }
    }
    Ok(text)
}

fn template_root(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    }
}

fn sanitize_filename(name: &str) -> String {
    let sanitized = name
        .chars()
        .map(|ch| match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => ch,
        })
        .collect::<String>();
    if sanitized.trim().is_empty() {
        "output".to_string()
    } else {
        sanitized
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_typeset_keeps_only_selected_pages() {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/sample.project.toml");
        let selection = ScopeSelection {
            pages: vec![1],
            label: "unit1-1".to_string(),
        };
        let plan = typeset_project_scoped(&manifest, 1, 1, None, Some(&selection))
            .expect("typeset");
        assert_eq!(plan.pages.len(), 1);

        let missing = ScopeSelection {
            pages: vec![9],
            label: "scope9-9".to_string(),
        };
        let error = typeset_project_scoped(&manifest, 1, 1, None, Some(&missing))
            .expect_err("out of range");
        assert!(format!("{error}").contains("scope scope9-9"), "{error}");
    }

    #[test]
    fn face_slices_split_the_plate_in_half() {
        let plate: model::plate::PlateSpec = toml::from_str(
            r#"
[plate]
id = "t"
name = "T"
version = 1

[page]
width = 1000
height = 800

[[frames]]
id = "main-text"
kind = "text-flow"
x = 0
y = 0
width = 1000
height = 800
role = "text"
columns = 10
rows = 20
"#,
        )
        .expect("plate");
        let layout = LayoutPlan::from_plate(&plate).expect("layout");

        let plate_slices = face_slices(&layout, PageUnit::Plate);
        assert_eq!(plate_slices.len(), 1);
        assert_eq!(plate_slices[0].side, "plate");
        assert_eq!(plate_slices[0].width, 1000.0);

        let faces = face_slices(&layout, PageUnit::Face);
        assert_eq!(faces.len(), 2);
        assert_eq!(faces[0].side, "right");
        assert_eq!(faces[0].origin_x, 500.0);
        assert_eq!(faces[0].width, 500.0);
        assert_eq!(faces[1].side, "left");
        assert_eq!(faces[1].origin_x, 0.0);
        assert_eq!(faces[1].width, 500.0);
    }

    #[test]
    fn selects_one_based_text_file_range() {
        let files = vec![
            PathBuf::from("001.txt"),
            PathBuf::from("002.txt"),
            PathBuf::from("003.txt"),
        ];

        let selected = select_text_files(&files, 2, 3).expect("selected files");

        assert_eq!(
            selected,
            vec![PathBuf::from("002.txt"), PathBuf::from("003.txt")]
        );
    }

    #[test]
    fn sanitizes_windows_file_name_characters() {
        assert_eq!(
            sanitize_filename("a<b>:c\"d/e\\f|g?h*"),
            "a_b__c_d_e_f_g_h_"
        );
        assert_eq!(sanitize_filename("   "), "output");
    }

    #[test]
    fn strips_hanconvert_empty_markers_from_candidates() {
        assert_eq!(first_hanconvert_char("[]漢"), Some('漢'));
        assert_eq!(first_hanconvert_char("漢[]"), Some('漢'));
        assert_eq!(first_hanconvert_char("[]"), None);
    }
}
