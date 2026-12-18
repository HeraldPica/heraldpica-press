use super::cli::{
    AiProviderArg, BackgroundArgs, BackgroundKind, HarnessAiCommand, HarnessCommand,
    HarnessLoopCommand, DiffArgs, InspectArgs, PageUnitArg, SplitArgs, ProjectCommand, RenderArgs, SchemaKindArg,
    TemplateCommand, ToolCommand, TypesetArgs, VerifyArgs,
};
use super::output::{AppError, Class};
use super::output::{
    ENVELOPE_SCHEMA, LAYOUT_PLAN_SCHEMA, Output, SCHEMA_VERSION, TYPESET_PLAN_SCHEMA, stable_hash,
    warnings,
};
use anyhow::{Context, Result, bail};
use engine::ai::{self, AiImage, AiMessage, AiProvider, AiRequest, AiRole};
use engine::book::{self, BookMode};
use engine::canvas::{self, CanvasCli};
use engine::harness;
use engine::layout::{Face, GridPlan, LayoutPlan};
use engine::project_plan::ProjectPlan;
use engine::project_render::{self, ProjectRenderArgs};
use engine::tools::{
    self, AddYinsCli, CharReplaceCli, FontCheckCli, IndentTextCli, InsertImgCli, PdfCompressCli,
};
use engine::vision;
use model::{
    harness::{HarnessAiProvider, LoopAiConfig},
    project::ProjectSpec,
    template_package::TemplatePackage,
};
use std::fs;
use std::path::{Path, PathBuf};

use engine::text;

use engine::utils::fmt_number;

/// A 1-based range over units (`unit:`) or leaves/pages (`leaf:`/`page:`).
struct Scope {
    kind: String,
    start: usize,
    end: usize,
}

impl Scope {
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "kind": self.kind, "start": self.start, "end": self.end })
    }
}

/// Parse `unit:<n>`, `unit:<a>-<b>`, `leaf:<n>` or `page:<a>-<b>`.
fn parse_scope(raw: &str) -> Result<Scope> {
    let (kind, range) = raw.split_once(':').with_context(|| {
        format!("invalid scope `{raw}`; expected unit:<n>[-<n>] or leaf:<n>[-<n>]")
    })?;
    let kind = kind.to_ascii_lowercase();
    if !matches!(kind.as_str(), "unit" | "leaf" | "page") {
        bail!("unknown scope kind `{kind}`; expected unit, leaf or page");
    }
    let (start, end) = match range.split_once('-') {
        Some((start, end)) => (
            start
                .parse::<usize>()
                .with_context(|| format!("invalid scope start `{start}`"))?,
            end.parse::<usize>()
                .with_context(|| format!("invalid scope end `{end}`"))?,
        ),
        None => {
            let value = range
                .parse::<usize>()
                .with_context(|| format!("invalid scope number `{range}`"))?;
            (value, value)
        }
    };
    if start == 0 || end == 0 {
        bail!("scope ranges are 1-based");
    }
    if end < start {
        bail!("scope end {end} must be greater than or equal to start {start}");
    }
    Ok(Scope { kind, start, end })
}

fn page_unit(arg: PageUnitArg) -> engine::project_render::PageUnit {
    match arg {
        PageUnitArg::Plate => engine::project_render::PageUnit::Plate,
        PageUnitArg::Face => engine::project_render::PageUnit::Face,
    }
}

pub(in crate::app) fn run_render(args: RenderArgs, out: &Output) -> Result<()> {
    if let Some(project) = args.project {
        if args.multirows {
            bail!("--multirows is only supported by the legacy --book renderer");
        }
        if let Some(date) = &args.date {
            validate_date(date)?;
        }
        let unit = page_unit(args.page_unit);
        let manifest = project.clone();
        let scope = args.scope.as_deref().map(parse_scope).transpose()?;
        let selection = match &scope {
            Some(scope) => Some(resolve_selection(
                &manifest,
                args.from,
                args.to,
                scope,
            )?),
            None => None,
        };
        let scope_json = scope.as_ref().map(Scope::to_json);
        let scope_pages = selection
            .as_ref()
            .map(|selection| selection.pages.clone());
        let selection_for_verify = selection.clone();
        let dry_run = args.dry_run;
        if dry_run {
            if args.verify {
                bail!("--verify needs a written PDF; it cannot be combined with --dry-run");
            }
            let preview = project_render::preview_project(
                &manifest,
                args.from,
                args.to,
                args.test_pages,
                unit,
                selection.clone(),
            )?;
            let project_warnings = ProjectPlan::load(&manifest)?.warnings;
            if out.json {
                return out.emit(
                    serde_json::json!({
                        "mode": "project",
                        "manifest": manifest,
                        "dry_run": true,
                        "page_unit": preview.page_unit,
                        "scope": scope_json,
                        "scope_pages": scope_pages,
                        "preview": preview,
                    }),
                    warnings(project_warnings),
                );
            }
            println!(
                "render dry-run: {} -> {}",
                manifest.display(),
                preview.output_name
            );
            if !preview.available {
                println!("source text unavailable; layout preview skipped");
                if let Some(reason) = &preview.reason {
                    println!("reason: {reason}");
                }
                return Ok(());
            }
            println!(
                "pages: {} plan / {} output, glyphs: {}",
                preview.plan_pages, preview.output_pages, preview.glyphs
            );
            for entry in &preview.outline {
                println!(
                    "unit {} {} leaves {:?}",
                    entry.unit, entry.title, entry.leaves
                );
            }
            for warning in &preview.plan_warnings {
                println!(
                    "warning {}: {} (page {})",
                    warning.code, warning.message, warning.page
                );
            }
            return Ok(());
        }
        let output = project_render::run(ProjectRenderArgs {
            manifest_path: project,
            from: args.from,
            to: args.to,
            test_pages: args.test_pages,
            verbose: args.verbose,
            dry_run,
            compress: args.compress,
            date: args.date.clone(),
            quiet: out.json,
            page_unit: unit,
            scope: selection,
        })?;
        let mut self_check_json = None;
        if args.verify {
            let path = output
                .as_ref()
                .context("render produced no PDF to verify")?;
            let expected = expected_for_project(
                &manifest,
                args.from,
                args.to,
                args.test_pages,
                unit,
                selection_for_verify.as_ref(),
            )?;
            let report = engine::verify::verify_pdf(path, Some(&expected))?;
            if !report.passed {
                let errors: Vec<&str> = report
                    .checks
                    .iter()
                    .filter(|check| {
                        matches!(check.severity, engine::verify::Severity::Error)
                    })
                    .map(|check| check.code)
                    .collect();
                bail!(
                    "render self-check failed: {} error(s) [{}]; run `press verify` for the full report",
                    errors.len(),
                    errors.join(", ")
                );
            }
            if !out.json {
                println!(
                    "render self-check: passed ({} checks)",
                    report.checks.len()
                );
            }
            self_check_json = Some(serde_json::json!({
                "passed": true,
                "checks": report.checks.len(),
            }));
        }
        if out.json {
            let bytes = output
                .as_ref()
                .and_then(|path| fs::metadata(path).ok())
                .map(|meta| meta.len());
            // A dry run renders nothing, so surface the plan's path warnings here
            // instead of losing them with the suppressed human output.
            let render_warnings = if dry_run {
                ProjectPlan::load(&manifest)?.warnings
            } else {
                Vec::new()
            };
            let page_unit = match unit {
                engine::project_render::PageUnit::Plate => "plate",
                engine::project_render::PageUnit::Face => "face",
            };
            return out.emit(
                serde_json::json!({
                    "mode": "project",
                    "manifest": manifest,
                    "output": output,
                    "bytes": bytes,
                    "dry_run": dry_run,
                    "page_unit": page_unit,
                    "self_check": self_check_json,
                }),
                warnings(render_warnings),
            );
        }
        if let Some(output) = output {
            println!("rendered project: {}", output.display());
        }
        return Ok(());
    }

    if args.dry_run {
        bail!("--dry-run is only supported with --project");
    }
    if args.scope.is_some() {
        bail!("--scope is only supported with --project");
    }
    if args.verify {
        bail!("--verify is only supported with --project");
    }
    if args.page_unit == PageUnitArg::Face {
        bail!("--page-unit face is only supported with --project");
    }
    let book_id = args
        .book_id
        .context("render requires either --book <ID> or --project <PATH>")?;
    let mode = if args.multirows {
        BookMode::MultiRows
    } else {
        BookMode::Normal
    };
    book::run(
        mode,
        book::Cli {
            compress: args.compress,
            verbose: args.verbose,
            test_pages: args.test_pages,
            book_id,
            from: args.from,
            to: args.to,
        },
    )
}

/// Resolve a `unit:` scope to the leaves that contain those units.
fn resolve_unit_leaves(
    manifest: &Path,
    from: usize,
    to: usize,
    scope: &Scope,
) -> Result<Vec<usize>> {
    let typeset = project_render::typeset_project(manifest, from, to, None)?;
    let (_, doc) = project_render::source_doc(manifest, from, to)?;
    if scope.start > doc.units.len() || scope.end > doc.units.len() {
        bail!(
            "scope unit:{}-{} exceeds {} units",
            scope.start,
            scope.end,
            doc.units.len()
        );
    }
    let mut leaves = Vec::new();
    for entry in engine::outline::outline(&typeset, &doc)
        .into_iter()
        .filter(|entry| scope.start <= entry.unit && entry.unit <= scope.end)
    {
        leaves.extend(entry.leaves);
    }
    leaves.sort_unstable();
    leaves.dedup();
    if leaves.is_empty() {
        bail!(
            "scope unit:{}-{} maps to no leaves (units have no glyphs)",
            scope.start,
            scope.end
        );
    }
    Ok(leaves)
}

/// Turn a parsed scope into the engine's explicit page selection.
fn resolve_selection(
    manifest: &Path,
    from: usize,
    to: usize,
    scope: &Scope,
) -> Result<engine::project_render::ScopeSelection> {
    match scope.kind.as_str() {
        "leaf" | "page" => Ok(engine::project_render::ScopeSelection::range(
            scope.start, scope.end,
        )),
        "unit" => Ok(engine::project_render::ScopeSelection {
            pages: resolve_unit_leaves(manifest, from, to, scope)?,
            label: format!("unit{}-{}", scope.start, scope.end),
        }),
        other => bail!("unknown scope kind `{other}`; expected unit, leaf or page"),
    }
}

pub(in crate::app) fn run_typeset(args: TypesetArgs, out: &Output) -> Result<()> {
    let scope = args.scope.as_deref().map(parse_scope).transpose()?;
    let mut plan =
        project_render::typeset_project(&args.project, args.from, args.to, args.test_pages)?;
    let page_count = plan.pages.len();
    let resolved_pages: Option<Vec<usize>> = match &scope {
        None => None,
        Some(scope) => {
            let pages = match scope.kind.as_str() {
                "leaf" | "page" => {
                    if scope.start > page_count || scope.end > page_count {
                        bail!(
                            "scope {}:{}-{} exceeds {page_count} pages",
                            scope.kind,
                            scope.start,
                            scope.end
                        );
                    }
                    (scope.start..=scope.end).collect::<Vec<_>>()
                }
                "unit" => {
                    let leaves = resolve_unit_leaves(
                        &args.project,
                        args.from,
                        args.to,
                        scope,
                    )?;
                    if leaves.iter().any(|page| *page == 0 || *page > page_count) {
                        bail!(
                            "scope unit:{}-{} exceeds {page_count} pages",
                            scope.start,
                            scope.end
                        );
                    }
                    leaves
                }
                other => bail!(
                    "unknown scope kind `{other}`; expected unit, leaf or page"
                ),
            };
            plan.pages.retain(|page| pages.contains(&page.no));
            Some(pages)
        }
    };
    let (_, doc) = project_render::source_doc(&args.project, args.from, args.to)?;
    let outline = engine::outline::outline(&plan, &doc);
    let page_summaries = plan
        .pages
        .iter()
        .map(|page| serde_json::json!({ "no": page.no, "items": page.items.len() }))
        .collect::<Vec<_>>();
    if out.json {
        let mut data = serde_json::json!({
            "template_id": plan.template_id,
            "grid": plan.grid,
            "page_count": plan.pages.len(),
            "item_count": plan.item_count(),
            "scope": scope.as_ref().map(Scope::to_json),
            "scope_pages": resolved_pages,
            "outline": outline,
            "plan_warnings": plan.warnings,
            "pages": page_summaries,
        });
        if args.full {
            data["typeset"] = serde_json::to_value(&plan)?;
        }
        return out.emit(data, vec![]);
    }
    println!(
        "typeset: {} page(s), {} item(s), template {}",
        plan.pages.len(),
        plan.item_count(),
        plan.template_id
    );
    for page in &plan.pages {
        println!("  page {}: {} item(s)", page.no, page.items.len());
    }
    if args.full {
        if args.pretty {
            println!("{}", serde_json::to_string_pretty(&plan)?);
        } else {
            println!("{}", serde_json::to_string(&plan)?);
        }
    }
    Ok(())
}

/// `--date` must be a real `YYYYMMDD` day; otherwise the PDF would carry a
/// meaningless timestamp and reproducibility would silently break.
fn validate_date(date: &str) -> Result<()> {
    chrono::NaiveDate::parse_from_str(date, "%Y%m%d")
        .map(|_| ())
        .map_err(|_| anyhow::anyhow!("--date must be a valid YYYYMMDD date, got `{date}`"))
}

struct Address {
    page: usize,
    face: Option<Face>,
    cell: Option<usize>,
    column: Option<usize>,
    row: Option<usize>,
}

/// Parse `page:<n>` / `leaf:<n>`, optionally followed by `/face:R|L`, then
/// `/cell:<m>` or `/column:<c>/row:<r>`.
///
/// Pages/leaves are 1-based; cells, columns and rows are the 0-based values used
/// by the typeset plan and `LayoutPlan.frames[].grid.positions`.
fn parse_address(raw: &str) -> Result<Address> {
    let mut page = None;
    let mut face = None;
    let mut cell = None;
    let mut column = None;
    let mut row = None;
    for part in raw.split('/') {
        let (key, value) = part.split_once(':').with_context(|| {
            format!(
                "invalid address segment `{part}`; expected page:<n>, leaf:<n>, face:R|L, cell:<m> or column:<c>/row:<r>"
            )
        })?;
        match key {
            "page" | "leaf" => {
                let number = value.parse::<usize>().with_context(|| {
                    format!("invalid number `{value}` in address segment `{part}`")
                })?;
                page = Some(number);
            }
            "face" => {
                face = Some(Face::parse(value).with_context(|| {
                    format!("face must be R or L, got `{value}`")
                })?);
            }
            "cell" => {
                cell = Some(value.parse::<usize>().with_context(|| {
                    format!("invalid number `{value}` in address segment `{part}`")
                })?);
            }
            "column" => {
                column = Some(value.parse::<usize>().with_context(|| {
                    format!("invalid number `{value}` in address segment `{part}`")
                })?);
            }
            "row" => {
                row = Some(value.parse::<usize>().with_context(|| {
                    format!("invalid number `{value}` in address segment `{part}`")
                })?);
            }
            other => bail!(
                "unknown address key `{other}`; expected page, leaf, face, cell, column or row"
            ),
        }
    }
    let page = page.context("address must include page:<n> or leaf:<n>")?;
    if page == 0 {
        bail!("page/leaf numbers are 1-based");
    }
    if cell.is_none() && column.is_some() != row.is_some() {
        bail!("column and row must be given together");
    }
    if cell.is_some() && (column.is_some() || row.is_some()) {
        bail!("give either cell:<m> or column:<c>/row:<r>, not both");
    }
    Ok(Address {
        page,
        face,
        cell,
        column,
        row,
    })
}

pub(in crate::app) fn run_inspect(args: InspectArgs, out: &Output) -> Result<()> {
    if let Some(raw) = args.at.strip_prefix("unit:") {
        let index = raw.parse::<usize>().with_context(|| {
            format!("unit address must be `unit:<n>` (1-based), got `{}`", args.at)
        })?;
        let (text, doc) = project_render::source_doc(&args.project, args.from, args.to)?;
        if index == 0 || index > doc.units.len() {
            bail!(
                "unit {index} not found; the project has {} units",
                doc.units.len()
            );
        }
        let unit = &doc.units[index - 1];
        let full = text::span_text(
            &text,
            &text::Span {
                start: unit.start,
                end: unit.end,
            },
        );
        let preview: String = full.chars().take(80).collect();
        let paragraphs: Vec<_> = unit
            .paragraphs
            .iter()
            .map(|span| {
                serde_json::json!({
                    "start": span.start,
                    "end": span.end,
                    "chars": span.len(),
                })
            })
            .collect();
        let plan = project_render::typeset_project(&args.project, args.from, args.to, args.test_pages)?;
        let leaves = engine::outline::outline(&plan, &doc)
            .into_iter()
            .find(|entry| entry.unit == index)
            .map(|entry| entry.leaves)
            .unwrap_or_default();
        let data = serde_json::json!({
            "address": { "unit": index },
            "title": unit.title,
            "start": unit.start,
            "end": unit.end,
            "chars": unit.len(),
            "paragraphs": paragraphs,
            "leaves": leaves,
            "text": preview,
            "manifest": args.project,
        });
        let project = ProjectPlan::load(&args.project)?;
        if out.json {
            return out.emit(data, warnings(project.warnings));
        }
        println!(
            "unit:{index} {} [{}..{}) {} 段\n{}",
            unit.title,
            unit.start,
            unit.end,
            unit.paragraphs.len(),
            preview
        );
        return Ok(());
    }

    if let Some(raw) = args.at.strip_prefix("source:") {
        let (start, end) = match raw.split_once('-') {
            Some((start, end)) => (
                start.parse::<usize>().with_context(|| {
                    format!("invalid source range start `{start}`")
                })?,
                end.parse::<usize>()
                    .with_context(|| format!("invalid source range end `{end}`"))?,
            ),
            None => {
                let index = raw.parse::<usize>().with_context(|| {
                    format!(
                        "source address must be `source:<char-index>` or `source:<start>-<end>`, got `{}`",
                        args.at
                    )
                })?;
                (index, index + 1)
            }
        };
        if end <= start {
            bail!("source range must be `source:<start>-<end>` with start < end");
        }
        let (text, doc) = project_render::source_doc(&args.project, args.from, args.to)?;
        if end > doc.chars {
            bail!(
                "source range {start}-{end} is outside the text ({} characters)",
                doc.chars
            );
        }
        let project = ProjectPlan::load(&args.project)?;
        let grid = project
            .layout
            .text_grid()
            .context("layout plan has no text grid")?;
        let plan =
            project_render::typeset_project(&args.project, args.from, args.to, args.test_pages)?;
        let (placed, truncated) = engine::outline::placements(
            &plan,
            grid,
            project.layout.page.width,
            start,
            end,
            200,
        );
        let index = start;
        let paragraph = text::paragraph_at(&doc, index).copied();
        let unit = doc
            .units
            .iter()
            .find(|unit| index >= unit.start && index < unit.end)
            .map(|unit| {
                serde_json::json!({
                    "id": unit.id,
                    "title": unit.title,
                    "start": unit.start,
                    "end": unit.end,
                })
            });
        let preview = paragraph
            .map(|span| text::span_text(&text, &span))
            .unwrap_or_default();
        if out.json {
            return out.emit(
                serde_json::json!({
                    "address": { "source": index, "start": start, "end": end },
                    "chars": doc.chars,
                    "paragraphs": doc.paragraphs.len(),
                    "paragraph": paragraph,
                    "unit": unit,
                    "text": preview,
                    "placements": placed,
                    "placement_count": placed.len(),
                    "truncated": truncated,
                    "manifest": args.project,
                }),
                warnings(project.warnings),
            );
        }
        if placed.is_empty() {
            println!("source:{start}-{end} 没有对应的排版字形");
        }
        for placement in &placed {
            println!(
                "source:{} {} → page {} cell {} column {} row {} face {}",
                placement.source,
                placement.ch,
                placement.page,
                placement.cell,
                placement.column,
                placement.row,
                placement.face.unwrap_or("-")
            );
        }
        if truncated {
            println!("（仅显示前 200 条）");
        }
        return Ok(());
    }

    let address = parse_address(&args.at)?;
    let project = ProjectPlan::load(&args.project)?;
    let project_warnings = project.warnings.clone();
    let plan =
        project_render::typeset_project(&args.project, args.from, args.to, args.test_pages)?;
    let page = plan.page(address.page).with_context(|| {
        format!(
            "plan has no page {}; --test-pages may have limited the output",
            address.page
        )
    })?;
    let grid = project
        .layout
        .text_grid()
        .context("layout plan has no text grid")?;

    let mut data = serde_json::json!({
        "address": {
            "page": address.page,
            "leaf": address.page,
            "face": address.face.map(|face| face.as_str()),
        },
        "template_id": plan.template_id,
        "page_item_count": page.items.len(),
    });

    let cell = match (address.cell, address.column, address.row) {
        (Some(cell), _, _) => Some(cell),
        (None, Some(column), Some(row)) => Some(
            grid.positions
                .iter()
                .position(|position| position.column == column && position.row == row)
                .with_context(|| {
                    format!("no cell at column {column} row {row} (0-based)")
                })?,
        ),
        _ => None,
    };

    if let Some(face) = address.face {
        if let Some(cell_index) = cell {
            let actual = engine::layout::face_of_cell(
                grid,
                project.layout.page.width,
                cell_index,
            )
            .with_context(|| format!("cell {cell_index} has no geometry"))?;
            if actual != face {
                bail!(
                    "cell {cell_index} is on face {}, not face {}",
                    actual.as_str(),
                    face.as_str()
                );
            }
        } else {
            let mut cells = 0usize;
            let mut glyphs = 0usize;
            let mut book_lines = 0usize;
            for index in 0..grid.positions.len() {
                if engine::layout::face_of_cell(grid, project.layout.page.width, index)
                    != Some(face)
                {
                    continue;
                }
                cells += 1;
                for item in plan.items_at(address.page, index) {
                    match item {
                        engine::typeset::Item::Glyph { .. } => glyphs += 1,
                        engine::typeset::Item::BookLine { .. } => book_lines += 1,
                    }
                }
            }
            data["face"] = serde_json::json!({
                "side": face.as_str(),
                "cells": cells,
                "glyphs": glyphs,
                "book_lines": book_lines,
            });
            if out.json {
                return out.emit(data, warnings(project_warnings));
            }
            return print_json(&data, args.pretty);
        }
    }

    if let Some(cell) = cell {
        let position = grid.positions.get(cell).with_context(|| {
            format!("cell {cell} is out of range (0..{})", grid.positions.len())
        })?;
        let items = plan.items_at(address.page, cell);
        let face = engine::layout::face_of_cell(grid, project.layout.page.width, cell)
            .map(|face| face.as_str());
        let mu = serde_json::json!({
            "x": engine::units::to_mu(position.left.x),
            "y": engine::units::to_mu(position.left.y),
            "width": engine::units::to_mu(grid.cell_width),
            "height": engine::units::to_mu(grid.cell_height),
        });
        data["address"] = serde_json::json!({
            "page": address.page,
            "leaf": address.page,
            "face": face,
            "cell": cell,
            "column": position.column,
            "row": position.row,
            "left": { "x": position.left.x, "y": position.left.y },
            "right": { "x": position.right.x, "y": position.right.y },
            "mu": mu,
        });
        data["item_count"] = serde_json::json!(items.len());
        data["items"] = serde_json::to_value(&items)?;
    } else {
        let mut counts = serde_json::Map::new();
        for item in &page.items {
            let key = match item {
                engine::typeset::Item::Glyph { role, .. } => format!("glyph.{role}"),
                engine::typeset::Item::BookLine { .. } => "book-line".to_string(),
            };
            let entry = counts
                .entry(key)
                .or_insert_with(|| serde_json::json!(0));
            *entry = serde_json::json!(entry.as_u64().unwrap_or(0) + 1);
        }
        data["counts"] = serde_json::Value::Object(counts);

        // Page-level details: spine runs, per-face statistics and decisions.
        data["mu"] = serde_json::json!({
            "width": engine::units::to_mu(project.layout.page.width),
            "height": engine::units::to_mu(project.layout.page.height),
            "cell_width": engine::units::to_mu(grid.cell_width),
            "cell_height": engine::units::to_mu(grid.cell_height),
        });
        data["spine_text"] = serde_json::to_value(&page.spine_text)?;
        let mut faces = serde_json::Map::new();
        for face in [Face::Right, Face::Left] {
            let mut cells = 0usize;
            let mut glyphs = 0usize;
            let mut book_lines = 0usize;
            for index in 0..grid.positions.len() {
                if engine::layout::face_of_cell(grid, project.layout.page.width, index)
                    != Some(face)
                {
                    continue;
                }
                cells += 1;
                for item in plan.items_at(address.page, index) {
                    match item {
                        engine::typeset::Item::Glyph { .. } => glyphs += 1,
                        engine::typeset::Item::BookLine { .. } => book_lines += 1,
                    }
                }
            }
            faces.insert(
                face.as_str().to_string(),
                serde_json::json!({
                    "cells": cells,
                    "glyphs": glyphs,
                    "book_lines": book_lines,
                }),
            );
        }
        data["faces"] = serde_json::Value::Object(faces);
        let page_warnings: Vec<_> = plan
            .warnings
            .iter()
            .filter(|warning| warning.page == address.page)
            .collect();
        data["plan_warnings"] = serde_json::to_value(page_warnings)?;
    }

    if out.json {
        out.emit(data, warnings(project_warnings))
    } else {
        print_json(&data, args.pretty)
    }
}

fn load_snapshot(path: &Path) -> Result<engine::diff::SnapshotPlan> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("读取计划快照失败: {}", path.display()))?;
    // Editors and PowerShell redirects may prepend a UTF-8 BOM.
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let value: serde_json::Value =
        serde_json::from_str(raw).context("计划快照不是合法 JSON")?;
    engine::diff::snapshot_from_value(&value)
}

pub(in crate::app) fn run_diff(args: DiffArgs, out: &Output) -> Result<()> {
    let scope = args.scope.as_deref().map(parse_scope).transpose()?;

    let (mode, meta_a, meta_b, report, layout_changed, template_changed, diff_warnings) =
        match (&args.a, &args.b, &args.plan_a, &args.plan_b) {
            (Some(a), Some(b), None, None) => {
                let plan_a = ProjectPlan::load(a)?;
                let plan_b = ProjectPlan::load(b)?;
                let typeset_a = project_render::typeset_project(a, args.from, args.to, None)?;
                let typeset_b = project_render::typeset_project(b, args.from, args.to, None)?;
                let layout_hash_a = mu_layout_hash(&plan_a.layout);
                let layout_hash_b = mu_layout_hash(&plan_b.layout);
                let mut seen = std::collections::BTreeSet::new();
                let mut diff_warnings = Vec::new();
                for warning in plan_a.warnings.iter().chain(plan_b.warnings.iter()) {
                    if seen.insert(warning.clone()) {
                        diff_warnings.push(warning.clone());
                    }
                }
                (
                    "manifest",
                    serde_json::json!({
                        "manifest": a,
                        "template_id": plan_a.template_id,
                        "layout_hash": layout_hash_a,
                        "pages": typeset_a.pages.len(),
                    }),
                    serde_json::json!({
                        "manifest": b,
                        "template_id": plan_b.template_id,
                        "layout_hash": layout_hash_b,
                        "pages": typeset_b.pages.len(),
                    }),
                    engine::diff::diff_plans(&typeset_a, &typeset_b),
                    Some(layout_hash_a != layout_hash_b),
                    plan_a.template_id != plan_b.template_id,
                    diff_warnings,
                )
            }
            (None, None, Some(plan_a_path), Some(plan_b_path)) => {
                let snapshot_a = load_snapshot(plan_a_path)?;
                let snapshot_b = load_snapshot(plan_b_path)?;
                let template_changed = match (&snapshot_a.template_id, &snapshot_b.template_id) {
                    (Some(left), Some(right)) => left != right,
                    _ => false,
                };
                (
                    "plan",
                    serde_json::json!({
                        "source": plan_a_path,
                        "template_id": snapshot_a.template_id,
                        "pages": snapshot_a.pages.len(),
                    }),
                    serde_json::json!({
                        "source": plan_b_path,
                        "template_id": snapshot_b.template_id,
                        "pages": snapshot_b.pages.len(),
                    }),
                    engine::diff::diff_snapshots(&snapshot_a, &snapshot_b),
                    None,
                    template_changed,
                    Vec::new(),
                )
            }
            _ => bail!("give either --a/--b (manifests) or --plan-a/--plan-b (snapshots)"),
        };

    let (report, scope_json, scope_pages) = match scope {
        Some(scope) => {
            let selected: Vec<usize> = match scope.kind.as_str() {
                "leaf" | "page" => {
                    let max_page = report.page_count_a.max(report.page_count_b);
                    if scope.start > max_page || scope.end > max_page {
                        bail!(
                            "scope {}:{}-{} exceeds {max_page} pages",
                            scope.kind,
                            scope.start,
                            scope.end
                        );
                    }
                    (scope.start..=scope.end).collect()
                }
                "unit" => {
                    let manifest = args
                        .a
                        .as_ref()
                        .context("--scope unit requires manifests (--a/--b)")?;
                    resolve_unit_leaves(manifest, args.from, args.to, &scope)?
                }
                other => bail!(
                    "unknown scope kind `{other}`; expected unit, leaf or page"
                ),
            };

            let pages: Vec<_> = report
                .pages
                .iter()
                .filter(|page| selected.contains(&page.page))
                .cloned()
                .collect();
            let mut summary = engine::diff::DiffSummary::default();
            for page in &pages {
                summary.added += page.added.len();
                summary.removed += page.removed.len();
                summary.moved += page.moved.len();
                summary.same += page.same;
            }
            let report = engine::diff::DiffReport {
                page_count_a: report.page_count_a,
                page_count_b: report.page_count_b,
                pages,
                summary,
            };
            (report, Some(scope.to_json()), Some(selected))
        }
        None => (report, None, None),
    };

    let data = serde_json::json!({
        "mode": mode,
        "a": meta_a,
        "b": meta_b,
        "layout_changed": layout_changed,
        "template_changed": template_changed,
        "scope": scope_json,
        "scope_pages": scope_pages,
        "diff": report,
    });

    if out.json {
        return out.emit(data, warnings(diff_warnings));
    }

    let summary = &data["diff"]["summary"];
    println!(
        "diff ({mode}): pages {} -> {}, added {} removed {} moved {} same {}",
        data["diff"]["page_count_a"],
        data["diff"]["page_count_b"],
        summary["added"],
        summary["removed"],
        summary["moved"],
        summary["same"]
    );
    if data["layout_changed"].as_bool() == Some(true) {
        println!(
            "layout changed: {} -> {}",
            data["a"]["layout_hash"], data["b"]["layout_hash"]
        );
    }
    for page in data["diff"]["pages"].as_array().into_iter().flatten() {
        let changed = page["added"].as_array().map_or(0, Vec::len)
            + page["removed"].as_array().map_or(0, Vec::len)
            + page["moved"].as_array().map_or(0, Vec::len);
        if changed > 0 {
            println!(
                "page {}: +{} -{} ~{}",
                page["page"],
                page["added"].as_array().map_or(0, Vec::len),
                page["removed"].as_array().map_or(0, Vec::len),
                page["moved"].as_array().map_or(0, Vec::len)
            );
        }
    }
    Ok(())
}

pub(in crate::app) fn run_split(args: SplitArgs, out: &Output) -> Result<()> {
    let (combined, doc, files) = match (&args.path, &args.project) {
        (Some(path), None) => {
            if args.from != 1 || args.to != 1 {
                bail!("--from/--to only apply with --project");
            }
            let files = collect_text_files(path)?;
            let mut items = Vec::new();
            for file in &files {
                let text = fs::read_to_string(file)
                    .with_context(|| format!("读取文本失败: {}", file.display()))?;
                items.push((file.to_string_lossy().to_string(), text));
            }
            let (combined, doc) = text::texts_to_doc(&items);
            (combined, doc, files)
        }
        (None, Some(project)) => {
            project_render::source_doc_with_files(project, args.from, args.to)?
        }
        _ => bail!("split needs either PATH or --project <manifest>"),
    };
    let scope = args.scope.as_deref().map(parse_scope).transpose()?;
    let range = match &scope {
        Some(scope) => {
            if scope.kind != "unit" {
                bail!("--scope for split must use `unit:<start>[-<end>]`");
            }
            if scope.start > doc.units.len() || scope.end > doc.units.len() {
                bail!(
                    "scope unit:{}-{} exceeds {} units",
                    scope.start,
                    scope.end,
                    doc.units.len()
                );
            }
            scope.start..=scope.end
        }
        None => 1..=doc.units.len(),
    };

    let mut entries = Vec::new();
    let mut paragraphs = Vec::new();
    let mut units = Vec::new();
    let mut scoped_chars = 0usize;
    for (index, unit) in doc.units.iter().enumerate() {
        if !range.contains(&unit.id) {
            continue;
        }
        scoped_chars += unit.len();
        entries.push(serde_json::json!({
            "path": files[index],
            "start": unit.start,
            "end": unit.end,
            "chars": unit.len(),
            "title": unit.title,
        }));
        for span in &unit.paragraphs {
            let full = text::span_text(&combined, span);
            let preview: String = full.chars().take(80).collect();
            paragraphs.push(serde_json::json!({
                "start": span.start,
                "end": span.end,
                "chars": span.len(),
                "preview": preview,
            }));
        }
        let preview: String = text::span_text(
            &combined,
            &text::Span {
                start: unit.start,
                end: unit.end,
            },
        )
        .chars()
        .take(80)
        .collect();
        units.push(serde_json::json!({
            "id": unit.id,
            "title": unit.title,
            "start": unit.start,
            "end": unit.end,
            "chars": unit.len(),
            "paragraphs": unit.paragraphs.len(),
            "preview": preview,
        }));
    }
    let scope_json = scope.as_ref().map(Scope::to_json);
    if out.json {
        return out.emit(
            serde_json::json!({
                "path": args.path,
                "project": args.project,
                "chars": scoped_chars,
                "total_chars": doc.chars,
                "scope": scope_json,
                "files": entries,
                "units": units,
                "paragraphs": paragraphs,
            }),
            warnings(vec![]),
        );
    }
    println!(
        "文本: {} 字（全书 {} 字）, {} 单元, {} 段",
        scoped_chars,
        doc.chars,
        units.len(),
        paragraphs.len()
    );
    for unit in &units {
        println!(
            "{:>3}. {} [{}..{}) {} 段",
            unit["id"], unit["title"], unit["start"], unit["end"], unit["paragraphs"]
        );
    }
    Ok(())
}

fn collect_text_files(path: &Path) -> Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    if !path.is_dir() {
        bail!("path does not exist: {}", path.display());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let candidate = entry.path();
        if candidate.is_file()
            && candidate
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        {
            files.push(candidate);
        }
    }
    files.sort();
    Ok(files)
}

/// Structural expectations for a project artifact: page box, output page
/// count and per-page text-operator counts derived from the typeset plan.
fn expected_for_project(
    project: &Path,
    from: usize,
    to: usize,
    test_pages: Option<usize>,
    unit: engine::project_render::PageUnit,
    selection: Option<&engine::project_render::ScopeSelection>,
) -> Result<engine::verify::Expected> {
    let plan = ProjectPlan::load(project)?;
    let typeset = project_render::typeset_project_scoped(
        project,
        from,
        to,
        test_pages,
        selection,
    )?;
    let slices = project_render::face_slices(&plan.layout, unit);
    let mut text_counts = Vec::new();
    for page in &typeset.pages {
        let glyphs = page
            .items
            .iter()
            .filter(|item| matches!(item, engine::typeset::Item::Glyph { .. }))
            .count();
        let spine_ops: usize = page
            .spine_text
            .iter()
            .map(|run| match run.mode {
                engine::typeset::TextMode::Line => 1,
                _ => run.text.chars().count(),
            })
            .sum();
        for _ in 0..slices.len() {
            text_counts.push(glyphs + spine_ops);
        }
    }
    Ok(engine::verify::Expected {
        page_width: Some(slices[0].width),
        page_height: Some(slices[0].height),
        page_count: Some(typeset.pages.len() * slices.len()),
        text_counts: Some(text_counts),
    })
}

pub(in crate::app) fn run_verify(args: VerifyArgs, out: &Output) -> Result<(), AppError> {
    engine::verify::ensure_readable(&args.pdf)
        .map_err(|err| AppError::from_anyhow(Class::Dependency, err))?;

    let expected = match &args.project {
        Some(project) => {
            let scope = args
                .scope
                .as_deref()
                .map(parse_scope)
                .transpose()
                .map_err(|err| AppError::from_anyhow(Class::Input, err))?;
            let selection = match &scope {
                Some(scope) => Some(
                    resolve_selection(project, args.from, args.to, scope)
                        .map_err(|err| AppError::from_anyhow(Class::Input, err))?,
                ),
                None => None,
            };
            Some(
                expected_for_project(
                    project,
                    args.from,
                    args.to,
                    args.test_pages,
                    page_unit(args.page_unit),
                    selection.as_ref(),
                )
                .map_err(|err| AppError::from_anyhow(Class::Input, err))?,
            )
        }
        None => None,
    };

    let report = engine::verify::verify_pdf(&args.pdf, expected.as_ref())
        .map_err(|err| AppError::from_anyhow(Class::Verify, err))?;

    if report.passed {
        if out.json {
            let data = serde_json::to_value(&report)
                .map_err(|err| AppError::from_anyhow(Class::Internal, anyhow::Error::new(err)))?;
            return out
                .emit(data, vec![])
                .map_err(|err| AppError::from_anyhow(Class::Internal, err));
        }
        print_verify_checks("passed", &report);
        return Ok(());
    }

    if !out.json {
        print_verify_checks("FAILED", &report);
    }
    let error_count = report
        .checks
        .iter()
        .filter(|check| check.severity == engine::verify::Severity::Error)
        .count();
    let code = report
        .checks
        .iter()
        .find(|check| check.severity == engine::verify::Severity::Error)
        .map(|check| check.code)
        .unwrap_or("E_VERIFY_FAILED");
    let details = serde_json::to_value(&report)
        .map_err(|err| AppError::from_anyhow(Class::Internal, anyhow::Error::new(err)))?;
    Err(AppError::new(
        Class::Verify,
        format!("verification failed: {error_count} error(s)"),
    )
    .with_code(code)
    .with_hint("inspect `details.checks`; every entry carries a stable code")
    .with_details(details))
}

fn print_verify_checks(verdict: &str, report: &engine::verify::VerifyReport) {
    println!(
        "verify: {} page(s), {} check(s), {verdict}",
        report.page_count,
        report.checks.len()
    );
    for check in &report.checks {
        let page = check
            .page
            .map(|page| format!(" page {page}"))
            .unwrap_or_default();
        println!("  {}{page}: {}", check.code, check.message);
    }
}

pub(in crate::app) fn run_background(args: BackgroundArgs, _out: &Output) -> Result<()> {
    match args.kind {
        BackgroundKind::Canvas => {
            let canvas_id = args
                .canvas_id
                .context("background canvas requires --canvas <ID>")?;
            canvas::run_canvas(CanvasCli { canvas_id })
        }
        BackgroundKind::Vintage => {
            let canvas_id = args
                .canvas_id
                .context("background vintage requires --canvas <ID>")?;
            canvas::run_vintage(CanvasCli { canvas_id })
        }
        BackgroundKind::Bamboo => canvas::run_bamboo(),
    }
}

pub(in crate::app) fn run_tool(command: ToolCommand, _out: &Output) -> Result<()> {
    match command {
        ToolCommand::Fontcheck(args) => tools::run_fontcheck(FontCheckCli {
            from: args.from,
            to: args.to,
        }),
        ToolCommand::Chareplace(args) => tools::run_chareplace(CharReplaceCli {
            from: args.from,
            to: args.to,
        }),
        ToolCommand::Indentxt(args) => tools::run_indentxt(IndentTextCli {
            n: args.n,
            from: args.from,
            to: args.to,
        }),
        ToolCommand::Pdfcompress(args) => tools::run_pdfcompress(PdfCompressCli { dir: args.dir }),
        ToolCommand::Insertimg(args) => tools::run_insertimg(InsertImgCli {
            pdf_name: args.pdf_name,
        }),
        ToolCommand::Addyins => tools::run_addyins(AddYinsCli {}),
    }
}

pub(in crate::app) fn run_template(command: TemplateCommand, out: &Output) -> Result<()> {
    match command {
        TemplateCommand::List { dir } => {
            let templates = TemplatePackage::discover_in(&dir)?;
            if templates.is_empty() {
                bail!("模板目录为空: {}", dir.display());
            }
            if out.json {
                let mut items = Vec::new();
                for template in &templates {
                    let item = match TemplatePackage::load(template) {
                        Ok(package) => {
                            let package_warnings =
                                package.validate_package().unwrap_or_default();
                            serde_json::json!({
                                "path": template,
                                "ok": true,
                                "id": package.spec.template.id,
                                "name": package.spec.template.name,
                                "version": package.spec.template.version,
                                "summary": package.summary(),
                                "warnings": warnings(package_warnings),
                            })
                        }
                        Err(err) => serde_json::json!({
                            "path": template,
                            "ok": false,
                            "error": format!("{err:#}"),
                        }),
                    };
                    items.push(item);
                }
                return out.emit(serde_json::json!({ "templates": items }), vec![]);
            }
            for template in templates {
                match TemplatePackage::load(&template).and_then(|package| {
                    let warnings = package.validate_package()?;
                    Ok((package, warnings))
                }) {
                    Ok((package, warnings)) => {
                        if warnings.is_empty() {
                            println!("{}  {}", template.display(), package.summary());
                        } else {
                            println!(
                                "{}  {} ({} warning(s))",
                                template.display(),
                                package.summary(),
                                warnings.len()
                            );
                        }
                    }
                    Err(err) => println!("{}  invalid: {err:#}", template.display()),
                }
            }
            Ok(())
        }
        TemplateCommand::Show { path } => {
            let package = TemplatePackage::load(&path)?;
            let package_warnings = package.validate_package()?;
            let layout = match &package.plate {
                Some(plate) => Some(LayoutPlan::from_plate(plate)?),
                None => None,
            };
            let mu_hash = layout.as_ref().map(|layout| mu_layout_hash(layout));
            let layout_hash = mu_hash.clone();
            let layout_hash_legacy = layout.as_ref().map(stable_hash).transpose()?;
            let effective_grid = package.effective_grid();
            if out.json {
                return out.emit(
                    serde_json::json!({
                        "root": package.root,
                        "paths": {
                            "template": package.spec_path,
                            "plate": package.plate_path,
                            "preview": package.preview_path,
                        },
                        "template": package.spec,
                        "plate": package.plate,
                        "preview": package.preview,
                        "mu": layout.as_ref().map(engine::units::mu_plan),
                        "mu_hash": layout.as_ref().map(|layout| {
                            engine::units::mu_hash(&engine::units::mu_plan(layout))
                        }),
                        "layout": layout,
                        "layout_hash": layout_hash,
                        "layout_hash_legacy": layout_hash_legacy,
                        "effective_grid": effective_grid,
                    }),
                    warnings(package_warnings),
                );
            }
            println!("{}", package.summary());
            println!("template: {}", package.spec_path.display());
            if let Some(plate_path) = &package.plate_path {
                println!("plate: {}", plate_path.display());
            }
            if let Some(preview_path) = &package.preview_path {
                println!("preview: {}", preview_path.display());
            }
            println!(
                "page: {} x {}",
                package.spec.page.width, package.spec.page.height
            );
            if let Some(grid) = &effective_grid {
                println!(
                    "grid: {} columns x {} rows, center gap {}, direction {} (from {})",
                    grid.columns, grid.rows, grid.center_gap, grid.direction, grid.source
                );
            }
            println!(
                "text: role={}, size={}, color={}",
                package.spec.typography.text.font_role,
                package.spec.typography.text.size,
                package.spec.typography.text.color
            );
            if let (Some(plate), Some(plan)) = (&package.plate, &layout) {
                println!(
                    "plate page: {} x {} {}",
                    plate.page.width, plate.page.height, plate.page.unit
                );
                println!(
                    "plate design: {} layer(s), {} frame(s)",
                    plate.layers.len(),
                    plate.frames.len()
                );
                println!("layout plan: {}", plan.summary());
            }
            if let Some(preview) = &package.preview {
                println!("preview: {}", preview.summary());
            }
            for warning in package_warnings {
                println!("warning: {warning}");
            }
            Ok(())
        }
        TemplateCommand::Check { path } => {
            let package = TemplatePackage::load(&path)?;
            let package_warnings = package.validate_package()?;
            let layout = match &package.plate {
                Some(plate) => Some(LayoutPlan::from_plate(plate)?),
                None => None,
            };
            let mu_hash = layout.as_ref().map(|layout| mu_layout_hash(layout));
            let layout_hash = mu_hash.clone();
            let layout_hash_legacy = layout.as_ref().map(stable_hash).transpose()?;
            if out.json {
                return out.emit(
                    serde_json::json!({
                        "valid": true,
                        "template": {
                            "id": package.spec.template.id,
                            "name": package.spec.template.name,
                            "version": package.spec.template.version,
                        },
                        "paths": {
                            "template": package.spec_path,
                            "plate": package.plate_path,
                            "preview": package.preview_path,
                        },
                        "has_plate": package.plate.is_some(),
                        "has_preview": package.preview.is_some(),
                        "mu": layout.as_ref().map(engine::units::mu_plan),
                        "mu_hash": layout.as_ref().map(|layout| {
                            engine::units::mu_hash(&engine::units::mu_plan(layout))
                        }),
                        "layout": layout,
                        "layout_hash": layout_hash,
                        "layout_hash_legacy": layout_hash_legacy,
                        "effective_grid": package.effective_grid(),
                    }),
                    warnings(package_warnings),
                );
            }
            println!("template ok: {}", package.spec.summary());
            if let (Some(plate), Some(plan)) = (&package.plate, &layout) {
                println!("plate ok: {}", plate.summary());
                println!("layout plan ok: {}", plan.summary());
            }
            if let Some(preview) = &package.preview {
                println!("preview ok: {}", preview.summary());
            }
            for warning in package_warnings {
                println!("warning: {warning}");
            }
            Ok(())
        }
        TemplateCommand::Plan { path } => {
            let package = TemplatePackage::load(&path)?;
            let package_warnings = package.validate_package()?;
            let plate = package
                .plate
                .as_ref()
                .context("template package does not define a plate")?;
            let plan = LayoutPlan::from_plate(plate)?;
            let mu_plan_value = engine::units::mu_plan(&plan);
            let mu_hash = engine::units::mu_hash(&mu_plan_value);
            let plan_hash = mu_hash.clone();
            let layout_hash_legacy = stable_hash(&plan)?;
            if out.json {
                return out.emit(
                    serde_json::json!({
                        "template": {
                            "id": package.spec.template.id,
                            "name": package.spec.template.name,
                            "version": package.spec.template.version,
                            "path": package.spec_path,
                        },
                        "plate": {
                            "path": package.plate_path,
                            "page": &plate.page,
                        },
                        "mu": mu_plan_value,
                        "mu_hash": mu_hash,
                        "layout": plan,
                        "layout_hash": plan_hash,
                        "layout_hash_legacy": layout_hash_legacy,
                        "effective_grid": package.effective_grid(),
                    }),
                    warnings(package_warnings),
                );
            }
            println!("layout plan: {}", plan.summary());
            println!(
                "safe area: x={}, y={}, width={}, height={}",
                fmt_number(plan.safe_area.x),
                fmt_number(plan.safe_area.y),
                fmt_number(plan.safe_area.width),
                fmt_number(plan.safe_area.height)
            );
            for frame in &plan.frames {
                println!(
                    "frame {}: kind={}, role={}, direction={}, x={}, y={}, width={}, height={}",
                    frame.id,
                    frame.kind,
                    frame.role.as_deref().unwrap_or("-"),
                    frame.direction,
                    fmt_number(frame.rect.x),
                    fmt_number(frame.rect.y),
                    fmt_number(frame.rect.width),
                    fmt_number(frame.rect.height)
                );
                if let Some(grid) = &frame.grid {
                    print_grid_summary(grid);
                }
            }
            for warning in package_warnings {
                println!("warning: {warning}");
            }
            Ok(())
        }
        TemplateCommand::Draft {
            image,
            out: out_path,
            id,
            name,
            columns,
            rows,
            center_gap,
            page_width,
            page_height,
            pretty,
        } => {
            let options = engine::template_draft::DraftOptions {
                id,
                name,
                columns,
                rows,
                center_gap,
                page_width,
                page_height,
            };
            let report = engine::template_draft::draft_template_package(&image, &out_path, &options)?;
            if out.json {
                return out.emit(serde_json::to_value(&report)?, vec![]);
            }
            print_json(&report, pretty)
        }
    }
}

fn print_grid_summary(grid: &GridPlan) {
    println!(
        "  grid: {} columns x {} rows, center gap {}, cell {} x {}, capacity {}",
        grid.columns,
        grid.rows,
        fmt_number(grid.center_gap),
        fmt_number(grid.cell_width),
        fmt_number(grid.cell_height),
        grid.capacity
    );
    if let Some(first) = grid.positions.first() {
        println!(
            "  first cell: index={}, column={}, row={}, left=({}, {}), right=({}, {})",
            first.index,
            first.column,
            first.row,
            fmt_number(first.left.x),
            fmt_number(first.left.y),
            fmt_number(first.right.x),
            fmt_number(first.right.y)
        );
    }
    if let Some(last) = grid.positions.last() {
        println!(
            "  last cell: index={}, column={}, row={}, left=({}, {}), right=({}, {})",
            last.index,
            last.column,
            last.row,
            fmt_number(last.left.x),
            fmt_number(last.left.y),
            fmt_number(last.right.x),
            fmt_number(last.right.y)
        );
    }
}

pub(in crate::app) fn run_project(command: ProjectCommand, out: &Output) -> Result<()> {
    match command {
        ProjectCommand::Show { path } => {
            let spec = ProjectSpec::load(&path)?;
            if out.json {
                return out.emit(
                    serde_json::json!({ "path": path, "project": spec }),
                    vec![],
                );
            }
            println!("{}", spec.summary());
            Ok(())
        }
        ProjectCommand::Check { path } => {
            let plan = ProjectPlan::load(&path)?;
            if out.json {
                return emit_project_plan(out, plan);
            }
            println!("project ok: {}", plan.project.summary());
            println!(
                "template ok: {} ({}) at {}",
                plan.template_name,
                plan.template_id,
                plan.template_path.display()
            );
            println!("layout plan ok: {}", plan.layout.summary());
            for warning in plan.warnings {
                println!("warning: {warning}");
            }
            Ok(())
        }
        ProjectCommand::Plan { path } => {
            let plan = ProjectPlan::load(&path)?;
            if out.json {
                return emit_project_plan(out, plan);
            }
            println!("project plan: {}", plan.summary());
            println!("manifest: {}", plan.manifest_path.display());
            println!("template: {}", plan.template_path.display());
            println!(
                "page: {} x {} {}",
                fmt_number(plan.layout.page.width),
                fmt_number(plan.layout.page.height),
                plan.layout.page.unit
            );
            println!(
                "safe area: x={}, y={}, width={}, height={}",
                fmt_number(plan.layout.safe_area.x),
                fmt_number(plan.layout.safe_area.y),
                fmt_number(plan.layout.safe_area.width),
                fmt_number(plan.layout.safe_area.height)
            );
            if let Some(grid) = plan.layout.text_grid() {
                print_grid_summary(grid);
            }
            for warning in plan.warnings {
                println!("warning: {warning}");
            }
            Ok(())
        }
    }
}

/// Emit a resolved project plan as one envelope: structured metadata + the
/// Deterministic plan digest: SHA-256 over the `mu` projection.
fn mu_layout_hash(layout: &engine::layout::LayoutPlan) -> String {
    engine::units::mu_hash(&engine::units::mu_plan(layout))
}

/// `LayoutPlan` that agents consume, with validator warnings promoted to the
/// envelope level.
fn emit_project_plan(out: &Output, plan: ProjectPlan) -> Result<()> {
    let project_warnings = plan.warnings.clone();
    let layout_hash = mu_layout_hash(&plan.layout);
    let layout_hash_legacy = stable_hash(&plan.layout)?;
    let effective_grid = plan.effective_grid;
    let mu = engine::units::mu_plan(&plan.layout);
    let mu_hash = engine::units::mu_hash(&mu);
    out.emit(
        serde_json::json!({
            "manifest": plan.manifest_path,
            "project": plan.project,
            "template": {
                "id": plan.template_id,
                "name": plan.template_name,
                "path": plan.template_path,
            },
            "mu": mu,
            "mu_hash": mu_hash,
            "layout": plan.layout,
            "layout_hash": layout_hash,
            "layout_hash_legacy": layout_hash_legacy,
            "effective_grid": effective_grid,
        }),
        warnings(project_warnings),
    )
}

pub(in crate::app) fn run_harness(command: HarnessCommand, out: &Output) -> Result<()> {
    match command {
        HarnessCommand::Inspect { path, pretty } => {
            let inspection = harness::inspect_template(&path)?;
            emit_or_print(out, &inspection, pretty)
        }
        HarnessCommand::Diagnose {
            image,
            template,
            pretty,
        } => {
            let diagnostic = match template {
                Some(template) => harness::diagnose_template_image(&template, &image)?,
                None => harness::diagnose_image(&image)?,
            };
            emit_or_print(out, &diagnostic, pretty)
        }
        HarnessCommand::Suggest {
            template,
            image,
            pretty,
        } => {
            let proposal = harness::suggest_patch(&template, &image)?;
            emit_or_print(out, &proposal, pretty)
        }
        HarnessCommand::Calibrate {
            template,
            reference,
            out: out_path,
            tolerance,
            absolute_tolerance,
            dry_run,
            pretty,
        } => {
            let report = harness::calibrate_template_scoring(
                &template,
                &reference,
                out_path.as_deref(),
                tolerance,
                absolute_tolerance,
                dry_run,
            )?;
            emit_or_print(out, &report, pretty)
        }
        HarnessCommand::Ai { command } => run_harness_ai(command, out),
        HarnessCommand::Loop { command } => run_harness_loop(command, out),
    }
}

fn run_harness_loop(command: HarnessLoopCommand, out: &Output) -> Result<()> {
    match command {
        HarnessLoopCommand::Start {
            template,
            project,
            provider,
            model,
            max_tokens,
            temperature,
            vision,
            sample_image,
            reference,
            whole_book,
            sample_pages,
            from,
            to,
            test_pages,
            out: out_path,
            max_iterations,
            pretty,
        } => {
            fs::create_dir_all(&out_path)
                .with_context(|| format!("创建 loop 输出目录失败: {}", out_path.display()))?;
            let id = format!("loop-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
            let run = harness::plan_loop(
                id,
                template,
                project,
                provider.map(|provider| LoopAiConfig {
                    provider: match provider {
                        AiProviderArg::OpenAi => HarnessAiProvider::OpenAi,
                        AiProviderArg::Anthropic => HarnessAiProvider::Anthropic,
                        AiProviderArg::DeepSeek => HarnessAiProvider::DeepSeek,
                    },
                    model,
                    max_tokens,
                    temperature,
                    vision,
                }),
                sample_image,
                reference,
                whole_book,
                sample_pages,
                from,
                to,
                test_pages,
                max_iterations,
            );
            let loop_path = out_path.join("loop.json");
            harness::save_loop_run(&loop_path, &run, pretty)?;
            emit_or_print(out, &run, pretty)
        }
        HarnessLoopCommand::Step {
            run,
            proposal,
            pretty,
        } => {
            let updated = harness::execute_loop_step_with_proposal(&run, proposal.as_deref())?;
            emit_or_print(out, &updated, pretty)
        }
        HarnessLoopCommand::Run { run, pretty } => {
            let updated = harness::execute_loop(&run)?;
            emit_or_print(out, &updated, pretty)
        }
        HarnessLoopCommand::Report {
            run,
            out: out_path,
            pretty,
        } => {
            if out.json {
                let report = harness::loop_report_json(&run)?;
                emit_or_print(out, &report, pretty)
            } else {
                let markdown = harness::loop_report_markdown(&run)?;
                match out_path {
                    Some(path) => {
                        fs::write(&path, markdown)
                            .with_context(|| format!("写入 loop 报告失败: {}", path.display()))?;
                        println!("loop report written to {}", path.display());
                        Ok(())
                    }
                    None => {
                        print!("{markdown}");
                        Ok(())
                    }
                }
            }
        }
        HarnessLoopCommand::Promote {
            run,
            destination,
            force,
            dry_run,
            calibrate,
            pretty,
        } => {
            let report =
                harness::promote_loop_run(&run, destination.as_deref(), force, dry_run, calibrate)?;
            emit_or_print(out, &report, pretty)
        }
    }
}

fn run_harness_ai(command: HarnessAiCommand, out: &Output) -> Result<()> {
    match command {
        HarnessAiCommand::Ping {
            provider,
            model,
            prompt,
            pretty,
        } => {
            let provider = match provider {
                AiProviderArg::OpenAi => AiProvider::OpenAi,
                AiProviderArg::Anthropic => AiProvider::Anthropic,
                AiProviderArg::DeepSeek => AiProvider::DeepSeek,
            };
            let config = ai::config_from_env(provider, model)?;
            let response = ai::complete(
                config,
                AiRequest {
                    messages: vec![
                        AiMessage::text(
                            AiRole::System,
                            "You are the LumaLeaf AI-native layout harness adapter. Return concise plain text.",
                        ),
                        AiMessage::text(AiRole::User, prompt),
                    ],
                    temperature: Some(0.0),
                    max_tokens: Some(64),
                },
            )?;
            emit_or_print(out, &response, pretty)
        }
        HarnessAiCommand::Complete {
            provider,
            model,
            prompt,
            prompt_file,
            image,
            dump_request,
            max_tokens,
            pretty,
        } => {
            let provider = match provider {
                AiProviderArg::OpenAi => AiProvider::OpenAi,
                AiProviderArg::Anthropic => AiProvider::Anthropic,
                AiProviderArg::DeepSeek => AiProvider::DeepSeek,
            };
            let prompt = match (prompt, prompt_file) {
                (Some(prompt), None) => prompt,
                (None, Some(path)) => fs::read_to_string(&path)
                    .with_context(|| format!("读取 prompt 文件失败: {}", path.display()))?,
                (None, None) => bail!("harness ai complete requires --prompt or --prompt-file"),
                (Some(_), Some(_)) => bail!("use either --prompt or --prompt-file, not both"),
            };
            let vision = match image {
                Some(path) => Some(vision::prepare_vision_image(
                    &path,
                    vision::DEFAULT_VISION_MAX_SIDE,
                )?),
                None => None,
            };
            let user_message = match &vision {
                Some(image) => AiMessage::with_images(
                    AiRole::User,
                    prompt,
                    vec![AiImage::from_base64(
                        image.media_type.clone(),
                        image.data_base64.clone(),
                    )],
                ),
                None => AiMessage::text(AiRole::User, prompt),
            };
            let request = AiRequest {
                messages: vec![
                    AiMessage::text(
                        AiRole::System,
                        "You are an AI-native book layout expert operating the LumaLeaf harness. Return concise JSON only when asked for JSON.",
                    ),
                    user_message,
                ],
                temperature: Some(0.2),
                max_tokens: Some(max_tokens),
            };
            if let Some(path) = dump_request {
                let model = model
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| ai::default_model(provider).to_string());
                let body = ai::build_request_body(provider, &model, &request)?;
                fs::write(&path, serde_json::to_vec_pretty(&body)?)
                    .with_context(|| format!("写入请求体失败: {}", path.display()))?;
                let bytes = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
                if out.json {
                    return out.emit(
                        serde_json::json!({
                            "request_body": path,
                            "bytes": bytes,
                            "sent": false,
                        }),
                        vec![],
                    );
                }
                println!(
                    "request body written to {} ({} bytes, not sent)",
                    path.display(),
                    bytes
                );
                return Ok(());
            }
            let config = ai::config_from_env(provider, model)?;
            let response = ai::complete(config, request)?;
            emit_or_print(out, &response, pretty)
        }
    }
}

/// Print the value as one envelope under `--json` (agents) or keep the legacy
/// raw JSON output (harness commands have always printed JSON).
fn emit_or_print<T: serde::Serialize>(out: &Output, value: &T, pretty: bool) -> Result<()> {
    if out.json {
        out.emit(serde_json::to_value(value)?, vec![])
    } else {
        print_json(value, pretty)
    }
}

pub(in crate::app) fn run_capabilities(out: &Output, pretty: bool) -> Result<()> {
    let payload = capabilities_payload();
    if out.json {
        out.emit(payload, vec![])
    } else {
        print_json(&payload, pretty)
    }
}

/// Build the self-description document. Kept separate from printing so the
/// contract can be unit-tested.
/// Every diagnostic code the kernel can emit, with the stage that emits it.
fn diagnostics_payload() -> Vec<serde_json::Value> {
    let mut entries: Vec<serde_json::Value> = engine::verify::diagnostic_code_table()
        .into_iter()
        .map(|mut entry| {
            entry["stage"] = serde_json::json!("verify");
            entry
        })
        .collect();
    for (code, severity, description) in engine::typeset::plan_warning_codes() {
        entries.push(serde_json::json!({
            "code": code,
            "severity": severity,
            "description": description,
            "stage": "typeset",
        }));
    }
    for (code, severity, description) in model::template_package::TemplatePackage::warning_codes() {
        entries.push(serde_json::json!({
            "code": code,
            "severity": severity,
            "description": description,
            "stage": "template",
        }));
    }
    entries
}

pub(in crate::app) fn capabilities_payload() -> serde_json::Value {
    use clap::CommandFactory;
    let command = super::cli::AppCli::command();
    let commands = command
        .get_subcommands()
        .filter(|sub| sub.get_name() != "help")
        .map(describe_command)
        .collect::<Vec<_>>();
    let global_args = command
        .get_arguments()
        .filter(|arg| !matches!(arg.get_id().as_str(), "help" | "version"))
        .map(describe_arg)
        .collect::<Vec<_>>();
    serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "kernel": {
            "name": "lumaleaf-press",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "commands": commands,
        "global_args": global_args,
        "json_verbs": ["capabilities", "schema", "template", "project", "render", "typeset", "inspect", "split", "diff", "verify", "harness"],
        "schemas": [
            {
                "kind": "envelope",
                "version": SCHEMA_VERSION,
                "id": "https://lumaleaf.press/schema/envelope/1",
            },
            {
                "kind": "layout-plan",
                "version": SCHEMA_VERSION,
                "id": "https://lumaleaf.press/schema/layout-plan/1",
            },
            {
                "kind": "typeset-plan",
                "version": SCHEMA_VERSION,
                "id": "https://lumaleaf.press/schema/typeset-plan/1",
            },
        ],
        "exit_codes": {
            "0": "ok",
            "1": "internal",
            "2": "usage",
            "3": "input",
            "4": "dependency",
            "5": "render",
            "6": "verify",
        },
        "diagnostics": diagnostics_payload(),
        "notes": [
            "with --json every supported verb prints exactly one envelope on stdout",
            "template/project plan emits the LayoutPlan document described by schema --kind layout-plan",
            "verbs outside json_verbs reject --json before running instead of mixing text and JSON",
        ],
    })
}

pub(in crate::app) fn run_schema(kind: SchemaKindArg, out: &Output, pretty: bool) -> Result<()> {
    let payload = schema_payload(kind);
    if out.json {
        out.emit(payload, vec![])
    } else {
        print_json(&payload["schema"], pretty)
    }
}

fn schema_payload(kind: SchemaKindArg) -> serde_json::Value {
    let (name, raw) = match kind {
        SchemaKindArg::Envelope => ("envelope", ENVELOPE_SCHEMA),
        SchemaKindArg::LayoutPlan => ("layout-plan", LAYOUT_PLAN_SCHEMA),
        SchemaKindArg::TypesetPlan => ("typeset-plan", TYPESET_PLAN_SCHEMA),
    };
    // The constants are compile-time literals; parsing here proves they stay
    // valid JSON and gives callers a structured document.
    let schema: serde_json::Value =
        serde_json::from_str(raw).expect("published schema must be valid JSON");
    serde_json::json!({
        "kind": name,
        "version": SCHEMA_VERSION,
        "schema": schema,
    })
}

/// Describe one clap command (and its args/subcommands) as machine-readable data.
fn describe_command(command: &clap::Command) -> serde_json::Value {
    let args = command
        .get_arguments()
        .filter(|arg| !matches!(arg.get_id().as_str(), "help" | "version"))
        .map(describe_arg)
        .collect::<Vec<_>>();
    let subcommands = command
        .get_subcommands()
        .filter(|sub| sub.get_name() != "help")
        .map(describe_command)
        .collect::<Vec<_>>();
    serde_json::json!({
        "name": command.get_name(),
        "about": command.get_about().map(|about| about.to_string()),
        "args": args,
        "subcommands": subcommands,
    })
}

fn describe_arg(arg: &clap::Arg) -> serde_json::Value {
    // Boolean flags expose synthetic true/false possible values; keep the
    // description focused on real enumerations.
    let possible = if matches!(arg.get_action(), clap::ArgAction::SetTrue) {
        Vec::new()
    } else {
        arg.get_possible_values()
            .iter()
            .map(|value| value.get_name().to_string())
            .collect::<Vec<_>>()
    };
    let defaults = arg
        .get_default_values()
        .iter()
        .map(|value| value.to_string_lossy().to_string())
        .collect::<Vec<_>>();
    serde_json::json!({
        "id": arg.get_id().to_string(),
        "long": arg.get_long().map(|long| format!("--{long}")),
        "short": arg.get_short().map(|short| format!("-{short}")),
        "required": arg.is_required_set(),
        "defaults": defaults,
        "possible_values": possible,
        "help": arg.get_help().map(|help| help.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_payload_is_versioned_and_lists_every_verb() {
        let payload = capabilities_payload();
        assert_eq!(payload["schema_version"], 1);
        let commands = payload["commands"].as_array().expect("commands array");
        assert!(commands.len() >= 8, "expected the full verb surface");
        let names = commands
            .iter()
            .map(|command| command["name"].as_str().expect("command name").to_string())
            .collect::<Vec<_>>();
        for expected in [
            "render",
            "template",
            "project",
            "harness",
            "capabilities",
            "schema",
        ] {
            assert!(names.contains(&expected.to_string()), "missing {expected}");
        }
    }

    #[test]
    fn capabilities_payload_documents_the_global_json_flag() {
        let payload = capabilities_payload();
        let args = payload["global_args"].as_array().expect("global args");
        assert!(args.iter().any(|arg| arg["long"] == "--json"));
        assert_eq!(payload["exit_codes"]["4"], "dependency");
        assert_eq!(payload["exit_codes"]["6"], "verify");
        assert!(
            payload["json_verbs"]
                .as_array()
                .expect("json verbs")
                .iter()
                .any(|verb| verb == "template")
        );
    }

    #[test]
    fn capability_descriptions_include_nested_subcommands() {
        let payload = capabilities_payload();
        let template = payload["commands"]
            .as_array()
            .expect("commands")
            .iter()
            .find(|command| command["name"] == "template")
            .expect("template command");
        let subcommands = template["subcommands"].as_array().expect("subcommands");
        assert!(subcommands.iter().any(|sub| sub["name"] == "plan"));
    }

    #[test]
    fn schema_payload_wraps_each_published_document() {
        let envelope = schema_payload(SchemaKindArg::Envelope);
        assert_eq!(
            envelope["schema"]["$id"],
            "https://lumaleaf.press/schema/envelope/1"
        );
        let plan = schema_payload(SchemaKindArg::LayoutPlan);
        assert_eq!(
            plan["schema"]["$id"],
            "https://lumaleaf.press/schema/layout-plan/1"
        );
        assert_eq!(plan["version"], 1);
    }

    #[test]
    fn boolean_flags_do_not_advertise_true_false_values() {
        let payload = capabilities_payload();
        let render = payload["commands"]
            .as_array()
            .expect("commands")
            .iter()
            .find(|command| command["name"] == "render")
            .expect("render command");
        let dry_run = render["args"]
            .as_array()
            .expect("args")
            .iter()
            .find(|arg| arg["long"] == "--dry-run")
            .expect("--dry-run");
        assert_eq!(
            dry_run["possible_values"]
                .as_array()
                .expect("possible values")
                .len(),
            0
        );
    }
}

fn print_json<T: serde::Serialize>(value: &T, pretty: bool) -> Result<()> {
    if pretty {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        println!("{}", serde_json::to_string(value)?);
    }
    Ok(())
}
