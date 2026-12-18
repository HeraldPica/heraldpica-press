//! Typesetting: turn text + layout + template into placed glyphs.
//!
//! This module is the kernel's first real intermediate representation. It owns
//! every decision about *where a character goes* (cell assignment, inline
//! punctuation, comments, book-title lines) and produces plain data. Drawing
//! consumes that data without making layout decisions of its own.
//!
//! Determinism: the plan is a pure function of (text, layout, template). No
//! clocks, no fonts, no I/O.
use crate::layout::{FramePlan, GridPlan, LayoutPlan};
use anyhow::{Context, Result, bail};
use model::template::{SpineItem, TemplateSpec};
use serde::Serialize;

pub const TYPESET_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize)]
pub struct TypesetPlan {
    pub schema_version: u32,
    pub template_id: String,
    pub grid: GridInfo,
    /// Resolved center strip elements (decoration only; title/pager still use frames).
    pub spine: Vec<SpineItem>,
    /// Placement decisions worth reporting (line-break protection moves, forced breaks).
    pub warnings: Vec<PlanWarning>,
    pub pages: Vec<TypesetPage>,
}

/// A non-fatal typesetting decision the operator should know about.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PlanWarning {
    pub code: String,
    pub message: String,
    /// 1-based page the decision happened on.
    pub page: usize,
    pub cell: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GridInfo {
    pub columns: usize,
    pub rows: usize,
    pub center_gap: f64,
    pub cell_width: f64,
    pub cell_height: f64,
    pub capacity: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TypesetPage {
    /// 1-based page number, matching the renderer's pager.
    pub no: usize,
    pub items: Vec<Item>,
    /// center strip text (book title, page number) resolved for this page.
    pub spine_text: Vec<SpineText>,
}

/// A center strip text run: geometry and content only; glyph ink centering stays in the
/// draw layer because it depends on font metrics.
#[derive(Debug, Clone, Serialize)]
pub struct SpineText {
    /// `title` or `pager`.
    pub role: String,
    pub text: String,
    pub mode: TextMode,
    pub size: f64,
    pub color: String,
    /// Frame rectangle the run is laid out in (page coordinates, y from bottom).
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextMode {
    /// Vertical stack, each glyph's ink centered in the column (titles).
    StackedInk,
    /// Vertical stack with a fixed em-box x (page numbers).
    Stacked,
    /// One horizontal run (page numbers when the frame is not vertical).
    Line,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PunctClass {
    /// Opening bracket/quote: must not end a column.
    Open,
    /// Closing bracket/quote: must not start a column.
    Close,
}

/// Classify CJK opening/closing punctuation (line-break protection rules).
///
/// Only brackets and quotes are constrained; `、，。：；！？` and the rotated
/// ellipsis keep the template-driven inline/rotated behaviour.
pub fn punct_class(ch: char) -> Option<PunctClass> {
    const OPEN: &str = "（(〔[［【〖《〈「『‘“";
    const CLOSE: &str = "）)〕]］】〗》〉」』’”";
    if OPEN.contains(ch) {
        Some(PunctClass::Open)
    } else if CLOSE.contains(ch) {
        Some(PunctClass::Close)
    } else {
        None
    }
}

/// One glyph placed by the typesetter.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Item {
    /// One glyph placed by the typesetter.
    Glyph {
        /// Grid cell whose box the glyph uses (`grid.positions` index, 0-based).
        /// Inline punctuation and comment glyphs share their neighbour's cell.
        cell: usize,
        /// True when the glyph consumes the cell; false for glyphs that share
        /// one (inline punctuation, comment pairs, pulled-back closing marks).
        occupies_cell: bool,
        /// `text` or `comment`.
        role: &'static str,
        /// Set when the glyph is bracketed punctuation subject to line-break protection.
        punct_class: Option<PunctClass>,
        /// Character index in the source text (before preprocessing).
        source: usize,
        ch: String,
        x: f64,
        y: f64,
        size: f64,
        rotate: f64,
        color: String,
    },
    /// The vertical rule that marks a book title (`《…》`) run.
    BookLine { cell: usize, x: f64, y: f64 },
}

impl TypesetPlan {
    pub fn item_count(&self) -> usize {
        self.pages.iter().map(|page| page.items.len()).sum()
    }

    pub fn page(&self, no: usize) -> Option<&TypesetPage> {
        self.pages.iter().find(|page| page.no == no)
    }

    /// Items that sit on one grid cell of one page (shared cells included).
    pub fn items_at(&self, page_no: usize, cell: usize) -> Vec<&Item> {
        self.page(page_no)
            .map(|page| {
                page.items
                    .iter()
                    .filter(|item| item_cell(item) == Some(cell))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Grid cell an item sits on.
pub fn item_cell(item: &Item) -> Option<usize> {
    match item {
        Item::Glyph { cell, .. } | Item::BookLine { cell, .. } => Some(*cell),
    }
}

/// Typeset `text` onto the first text grid of `layout`.
///
/// `test_pages` mirrors the renderer's `--test-pages` switch: stop after that
/// many pages even when text remains.
pub fn typeset(
    text: &str,
    layout: &LayoutPlan,
    template: &TemplateSpec,
    test_pages: Option<usize>,
    title: &str,
) -> Result<TypesetPlan> {
    typeset_spanned(text, None, layout, template, test_pages, title)
}

/// Like [`typeset`], but every character carries its index in the *source*
/// text (before preprocessing) so the IR can point back at the original span.
pub fn typeset_spanned(
    text: &str,
    spans: Option<&[usize]>,
    layout: &LayoutPlan,
    template: &TemplateSpec,
    test_pages: Option<usize>,
    title: &str,
) -> Result<TypesetPlan> {
    // Invisible format characters (BOM, zero-width joiners) must never take a
    // cell; they are artifacts of copy/paste and file encodings, not content.
    let mut chars = Vec::new();
    let mut source = Vec::new();
    for (index, ch) in text.chars().enumerate() {
        if is_invisible_format(ch) {
            continue;
        }
        chars.push(ch);
        source.push(
            spans
                .and_then(|spans| spans.get(index).copied())
                .unwrap_or(index),
        );
    }
    typeset_indexed(chars, source, layout, template, test_pages, title)
}

fn typeset_indexed(
    chars: Vec<char>,
    source: Vec<usize>,
    layout: &LayoutPlan,
    template: &TemplateSpec,
    test_pages: Option<usize>,
    title: &str,
) -> Result<TypesetPlan> {
    let grid = layout.text_grid().context("layout plan has no text grid")?;
    let mut char_idx = 0usize;
    let mut pending_comment: Option<(Vec<char>, Vec<usize>)> = None;
    // Opening punctuation pushed off the end of a page waits for the next one.
    let mut pending_char: Option<(char, usize)> = None;
    let mut book_line = false;
    let mut page = 1usize;
    let mut pages = Vec::new();
    let mut warnings: Vec<PlanWarning> = Vec::new();
    let mut ruby_skips = 0usize;
    let mut ruby_first: Option<(usize, usize)> = None;

    loop {
        let mut items = Vec::new();
        let mut cell_idx = 0usize;
        let mut last_text_cell: Option<usize> = None;

        while cell_idx < grid.positions.len() {
            if let Some((ch, source_index)) = pending_char.take() {
                let placement = text_placement(grid, cell_idx, ch, template);
                items.push(Item::Glyph {
                    cell: cell_idx,
                    occupies_cell: true,
                    role: "text",
                    punct_class: punct_class(ch),
                    source: source_index,
                    ch: ch.to_string(),
                    x: placement.x,
                    y: placement.y,
                    size: placement.size,
                    rotate: placement.rotate,
                    color: placement.color,
                });
                char_idx += 1;
                last_text_cell = Some(cell_idx);
                cell_idx += 1;
                continue;
            }

            if let Some((comment, comment_source)) = pending_comment.take() {
                let occupancy = comment_occupancy(&comment, template);
                if occupancy > grid.positions.len() {
                    bail!("comment is too long to fit on one page");
                }
                if cell_idx + occupancy > grid.positions.len() {
                    pending_comment = Some((comment, comment_source));
                    break;
                }
                typeset_comment(
                    &mut items,
                    grid,
                    cell_idx,
                    &comment,
                    &comment_source,
                    template,
                );
                cell_idx += occupancy;
                continue;
            }

            if char_idx >= chars.len() {
                break;
            }

            let tags = &template.tags;
            if chars[char_idx] == tags.comment_open() {
                let open = char_idx;
                let comment = collect_comment(&chars, &mut char_idx, tags.comment_close());
                if comment.is_empty() {
                    continue;
                }
                let comment_source = source[open + 1..open + 1 + comment.len()].to_vec();
                let occupancy = comment_occupancy(&comment, template);
                if occupancy > grid.positions.len() {
                    bail!("comment is too long to fit on one page");
                }
                if cell_idx + occupancy > grid.positions.len() {
                    pending_comment = Some((comment, comment_source));
                    break;
                }
                typeset_comment(
                    &mut items,
                    grid,
                    cell_idx,
                    &comment,
                    &comment_source,
                    template,
                );
                cell_idx += occupancy;
                continue;
            }

            let ch = chars[char_idx];
            // Ruby markers are recognized but not rendered yet: skip the pair
            // and report it once instead of typesetting literal carets.
            if tags.ruby.chars().count() == 2
                && ch == tags.ruby_open()
                && chars.get(char_idx + 1) == Some(&tags.ruby_close())
            {
                ruby_skips += 1;
                ruby_first.get_or_insert((page, cell_idx));
                char_idx += 2;
                continue;
            }
            if ch == tags.title_open() {
                book_line = true;
                char_idx += 1;
                continue;
            }
            if ch == tags.title_close() {
                book_line = false;
                char_idx += 1;
                continue;
            }
            if ch == tags.space_char() {
                char_idx += 1;
                last_text_cell = None;
                cell_idx += 1;
                continue;
            }
            if ch == tags.newcol_char() {
                // Forced column break: skip the rest of this column.
                char_idx += 1;
                warnings.push(PlanWarning {
                    code: "W_FORCED_COLUMN_BREAK".to_string(),
                    message: "forced column break".to_string(),
                    page,
                    cell: Some(cell_idx),
                });
                let next_column = (cell_idx / grid.rows + 1) * grid.rows;
                if next_column >= grid.positions.len() {
                    break;
                }
                cell_idx = next_column;
                last_text_cell = None;
                continue;
            }
            if ch == tags.newleaf_char() {
                // Forced page break (leaf break).
                char_idx += 1;
                warnings.push(PlanWarning {
                    code: "W_FORCED_PAGE_BREAK".to_string(),
                    message: "forced page break".to_string(),
                    page,
                    cell: Some(cell_idx),
                });
                break;
            }

            let inline_cell = last_text_cell.filter(|_| is_inline_punctuation(template, ch));
            let class = punct_class(ch);
            let mut place_cell = inline_cell.unwrap_or(cell_idx);
            let mut consumes = inline_cell.is_none();
            let mut pulled_back = false;

            if consumes {
                let row = grid.positions[place_cell].row;
                if class == Some(PunctClass::Close) && row == 1 {
                    // line-start protection: a closing mark never starts a column, so share the
                    // previous cell and hang it below that glyph.
                    if let Some(previous) = last_text_cell {
                        place_cell = previous;
                        consumes = false;
                        pulled_back = true;
                    } else {
                        warnings.push(PlanWarning {
                            code: "W_CLOSE_AT_COLUMN_START".to_string(),
                            message: format!("closing mark {ch} starts a column and has no previous glyph to attach to"),
                            page,
                            cell: Some(cell_idx),
                        });
                    }
                } else if class == Some(PunctClass::Open) && row == grid.rows {
                    // line-end protection: an opening mark never ends a column; leave the last
                    // cell blank and start the next column with it.
                    if cell_idx + 1 >= grid.positions.len() {
                        warnings.push(PlanWarning {
                            code: "W_OPEN_PUSHED".to_string(),
                            message: format!("opening mark {ch} moved past the page end"),
                            page,
                            cell: Some(cell_idx),
                        });
                        pending_char = Some((ch, source[char_idx]));
                        break;
                    }
                    warnings.push(PlanWarning {
                        code: "W_OPEN_PUSHED".to_string(),
                        message: format!("opening mark {ch} moved to the next column"),
                        page,
                        cell: Some(cell_idx + 1),
                    });
                    cell_idx += 1;
                    place_cell = cell_idx;
                }
            }

            let mut placement = text_placement(grid, place_cell, ch, template);
            if pulled_back {
                // Sit in the lower part of the shared cell, after the glyph.
                placement.y -= grid.cell_height * 0.3;
            }
            items.push(Item::Glyph {
                cell: place_cell,
                occupies_cell: consumes,
                role: "text",
                punct_class: class,
                source: source[char_idx],
                ch: ch.to_string(),
                x: placement.x,
                y: placement.y,
                size: placement.size,
                rotate: placement.rotate,
                color: placement.color,
            });
            if book_line && consumes {
                items.push(Item::BookLine {
                    cell: place_cell,
                    x: placement.x - 2.0,
                    y: placement.y,
                });
            }
            char_idx += 1;
            if consumes {
                last_text_cell = Some(place_cell);
                cell_idx += 1;
            }
        }

        pages.push(TypesetPage {
            no: page,
            items,
            spine_text: spine_text_for_page(layout, template, page, title),
        });

        if (char_idx >= chars.len() && pending_comment.is_none() && pending_char.is_none())
            || test_pages == Some(page)
        {
            break;
        }
        page += 1;
    }

    if ruby_skips > 0 {
        let (page, cell) = ruby_first.unwrap_or((1, 0));
        warnings.push(PlanWarning {
            code: "W_RUBY_UNSUPPORTED".to_string(),
            message: format!(
                "{ruby_skips} ruby marker pair(s) (`{}`) skipped; ruby typesetting is not implemented yet",
                template.tags.ruby
            ),
            page,
            cell: Some(cell),
        });
    }

    Ok(TypesetPlan {
        schema_version: TYPESET_SCHEMA_VERSION,
        template_id: template.template.id.clone(),
        grid: GridInfo {
            columns: grid.columns,
            rows: grid.rows,
            center_gap: grid.center_gap,
            cell_width: grid.cell_width,
            cell_height: grid.cell_height,
            capacity: grid.capacity,
        },
        spine: template.decorations.spine_items(layout.page.height)?,
        warnings,
        pages,
    })
}

/// Codes emitted into `TypesetPlan.warnings` (also published by `capabilities`).
pub fn plan_warning_codes() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        (
            "W_OPEN_PUSHED",
            "warn",
            "opening bracket/quote was pushed to the next column or page",
        ),
        (
            "W_CLOSE_AT_COLUMN_START",
            "warn",
            "closing bracket/quote starts a column and has no previous glyph",
        ),
        (
            "W_FORCED_COLUMN_BREAK",
            "warn",
            "source marker forced a column break",
        ),
        (
            "W_FORCED_PAGE_BREAK",
            "warn",
            "source marker forced a page break",
        ),
        (
            "W_RUBY_UNSUPPORTED",
            "warn",
            "ruby markers were skipped because ruby typesetting is not implemented",
        ),
    ]
}

/// Resolve center strip text runs for one page: the book title (fixed per project) and
/// the page number (per page), using the title/pager frames of the plan.
fn spine_text_for_page(
    layout: &LayoutPlan,
    template: &TemplateSpec,
    page: usize,
    title: &str,
) -> Vec<SpineText> {
    let mut runs = Vec::new();
    if let Some(frame) = role_frame(layout, "title") {
        runs.push(SpineText {
            role: "title".to_string(),
            text: title.to_string(),
            mode: TextMode::StackedInk,
            size: template.typography.title.size,
            color: template.typography.title.color.clone(),
            x: frame.rect.x,
            y: frame.rect.y,
            width: frame.rect.width,
            height: frame.rect.height,
        });
    }
    if let Some(frame) = role_frame(layout, "pager") {
        let vertical = frame.explicit_direction && frame.direction.starts_with("vertical");
        runs.push(SpineText {
            role: "pager".to_string(),
            text: zh_number(page),
            mode: if vertical {
                TextMode::Stacked
            } else {
                TextMode::Line
            },
            size: template.typography.pager.size,
            color: template.typography.pager.color.clone(),
            x: frame.rect.x,
            y: frame.rect.y,
            width: frame.rect.width,
            height: frame.rect.height,
        });
    }
    runs
}

pub(crate) fn role_frame<'a>(layout: &'a LayoutPlan, role: &str) -> Option<&'a FramePlan> {
    layout
        .frames
        .iter()
        .find(|frame| frame.role.as_deref().is_some_and(|candidate| candidate == role))
}

/// Chinese numeral used for the page number in center strip.
pub(crate) fn zh_number(value: usize) -> String {
    const DIGITS: [&str; 10] = ["〇", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    match value {
        0..=10 => [
            "〇", "一", "二", "三", "四", "五", "六", "七", "八", "九", "十",
        ][value]
            .to_string(),
        11..=19 => format!("十{}", DIGITS[value % 10]),
        20..=99 => {
            let ten = value / 10;
            let one = value % 10;
            if one == 0 {
                format!("{}十", DIGITS[ten])
            } else {
                format!("{}十{}", DIGITS[ten], DIGITS[one])
            }
        }
        _ => value.to_string(),
    }
}

fn typeset_comment(
    items: &mut Vec<Item>,
    grid: &GridPlan,
    start_cell: usize,
    comment: &[char],
    sources: &[usize],
    template: &TemplateSpec,
) {
    let occupancy = comment_occupancy(comment, template);
    let mut advance_idx = 0usize;
    let mut last_base: Option<CommentBase> = None;
    let mut book_line = false;

    let title_open = template.tags.title_open();
    let title_close = template.tags.title_close();
    for (index, ch) in comment.iter().enumerate() {
        if *ch == title_open {
            book_line = true;
            continue;
        }
        if *ch == title_close {
            book_line = false;
            continue;
        }
        let is_inline = is_comment_inline_punctuation(template, *ch);
        let cell = comment_cell(start_cell, occupancy, advance_idx);
        let placement = comment_placement(
            grid,
            start_cell,
            occupancy,
            &mut advance_idx,
            &mut last_base,
            *ch,
            template,
        );
        items.push(Item::Glyph {
            cell,
            occupies_cell: false,
            role: "comment",
            punct_class: None,
            source: sources.get(index).copied().unwrap_or(index),
            ch: ch.to_string(),
            x: placement.x,
            y: placement.y,
            size: placement.size,
            rotate: placement.rotate,
            color: placement.color,
        });
        if book_line && !is_inline {
            items.push(Item::BookLine {
                cell,
                x: placement.x - 1.0,
                y: placement.y,
            });
        }
    }
}

struct GlyphPlacement {
    x: f64,
    y: f64,
    size: f64,
    rotate: f64,
    color: String,
}

#[derive(Clone, Copy)]
struct CommentBase {
    x: f64,
    y: f64,
}

fn text_placement(    grid: &GridPlan,
    cell_idx: usize,
    ch: char,
    template: &TemplateSpec,
) -> GlyphPlacement {
    let cell = &grid.positions[cell_idx];
    let p = &template.punctuation;
    let mut size = template.typography.text.size;
    let mut x = cell.left.x + (grid.cell_width - size) / 2.0;
    let mut y = cell.left.y;
    let mut rotate = 0.0;

    if is_inline_punctuation(template, ch) {
        size *= p.inline_size;
        x = cell.left.x + grid.cell_width * p.inline_x;
        y = cell.left.y - grid.cell_height * p.inline_y;
    }
    if is_rotated_punctuation(template, ch) {
        rotate = -90.0;
        size *= p.rotated_size;
        x += grid.cell_width * p.rotated_x;
        y += grid.cell_height * p.rotated_y;
    }

    GlyphPlacement {
        x,
        y,
        size,
        rotate,
        color: punctuation_color(template, ch, &template.typography.text.color),
    }
}

fn comment_placement(
    grid: &GridPlan,
    start_cell: usize,
    occupancy: usize,
    advance_idx: &mut usize,
    last_base: &mut Option<CommentBase>,
    ch: char,
    template: &TemplateSpec,
) -> GlyphPlacement {
    let p = &template.punctuation;
    let mut size = template.typography.comment.size;
    let mut rotate = 0.0;

    if is_comment_inline_punctuation(template, ch) {
        size *= p.comment_inline_size;
        let base = last_base.unwrap_or_else(|| comment_base(grid, start_cell, occupancy, 0));
        let x = base.x + grid.cell_width / 2.0 * p.comment_inline_x;
        let y = base.y - grid.cell_height * p.comment_inline_y;
        return GlyphPlacement {
            x,
            y,
            size,
            rotate: 0.0,
            color: punctuation_color(template, ch, &template.typography.comment.color),
        };
    }

    let base = comment_base(grid, start_cell, occupancy, *advance_idx);
    *last_base = Some(base);
    *advance_idx += 1;

    let mut x = base.x + (grid.cell_width - size * 2.0) / 4.0;
    let mut y = base.y + (grid.cell_height - size) / 4.0;

    if is_comment_rotated_punctuation(template, ch) {
        rotate = -90.0;
        size *= p.comment_rotated_size;
        x += grid.cell_width * p.comment_rotated_x;
        y += grid.cell_height * p.comment_rotated_y;
    }

    GlyphPlacement {
        x,
        y,
        size,
        rotate,
        color: punctuation_color(template, ch, &template.typography.comment.color),
    }
}

fn comment_base(
    grid: &GridPlan,
    start_cell: usize,
    occupancy: usize,
    advance_idx: usize,
) -> CommentBase {
    let cell = &grid.positions[comment_cell(start_cell, occupancy, advance_idx)];
    let point = if advance_idx < occupancy {
        cell.right
    } else {
        cell.left
    };
    CommentBase {
        x: point.x,
        y: point.y,
    }
}

/// Grid cell a comment glyph sits on. Two comment characters share one cell;
/// after the first row the pair wraps back to the left half of the cell.
fn comment_cell(start_cell: usize, occupancy: usize, advance_idx: usize) -> usize {
    let cell_offset = if advance_idx < occupancy {
        advance_idx
    } else {
        advance_idx - occupancy
    };
    start_cell + cell_offset
}

fn is_invisible_format(ch: char) -> bool {
    matches!(
        ch,
        '\u{feff}' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{180e}'
    )
}

fn collect_comment(chars: &[char], char_idx: &mut usize, close: char) -> Vec<char> {
    *char_idx += 1;
    let mut comment = Vec::new();
    while *char_idx < chars.len() {
        let ch = chars[*char_idx];
        *char_idx += 1;
        if ch == close {
            break;
        }
        comment.push(ch);
    }
    comment
}

fn comment_occupancy(comment: &[char], template: &TemplateSpec) -> usize {
    let title_open = template.tags.title_open();
    let title_close = template.tags.title_close();
    comment
        .iter()
        .filter(|ch| **ch != title_open && **ch != title_close && !is_comment_inline_punctuation(template, **ch))
        .count()
        .div_ceil(2)
}

fn is_inline_punctuation(template: &TemplateSpec, ch: char) -> bool {
    contains_char(&template.punctuation.inline, ch)
}

fn is_rotated_punctuation(template: &TemplateSpec, ch: char) -> bool {
    contains_char(&template.punctuation.rotated, ch)
}

fn is_comment_inline_punctuation(template: &TemplateSpec, ch: char) -> bool {
    if template.punctuation.comment_inline.is_empty() {
        return is_inline_punctuation(template, ch);
    }
    contains_char(&template.punctuation.comment_inline, ch)
}

fn is_comment_rotated_punctuation(template: &TemplateSpec, ch: char) -> bool {
    if template.punctuation.comment_rotated.is_empty() {
        return is_rotated_punctuation(template, ch);
    }
    contains_char(&template.punctuation.comment_rotated, ch)
}

fn punctuation_color(template: &TemplateSpec, ch: char, default: &str) -> String {
    if matches!(ch, '。' | '．') {
        if let Some(color) = &template.punctuation.period_color {
            return color.clone();
        }
    }
    default.to_string()
}

pub(crate) fn contains_char(chars: &str, ch: char) -> bool {
    chars.chars().any(|candidate| candidate == ch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::LayoutPlan;
    use model::plate::PlateSpec;
    use model::template::TemplateSpec;

    const PLATE: &str = r#"
[plate]
id = "test"
name = "Test"
version = 1

[page]
width = 1200
height = 1800
unit = "px"

[safe_area]
top = 100
bottom = 100
left = 100
right = 100

[[frames]]
id = "main-text"
kind = "text-flow"
x = 100
y = 100
width = 1000
height = 1600
role = "text"
direction = "vertical-rtl"
columns = 10
rows = 20
"#;

    const TEMPLATE: &str = r#"
[template]
id = "test"
name = "Test"
version = 1

[page]
width = 1200
height = 1800

[grid]
columns = 10
rows = 20
center_gap = 0
margin_top = 100
margin_bottom = 100
margin_left = 100
margin_right = 100

[typography.text]
font_role = "text"
size = 80
color = "black"

[typography.comment]
font_role = "comment"
size = 40
color = "black"

[typography.title]
font_role = "text"
size = 40
color = "black"

[typography.pager]
font_role = "text"
size = 30
color = "black"
"#;

    fn plan_for(template_toml: &str, plate_toml: &str) -> (LayoutPlan, TemplateSpec) {
        let plate: PlateSpec = toml::from_str(plate_toml).expect("plate");
        let template: TemplateSpec = toml::from_str(template_toml).expect("template");
        (LayoutPlan::from_plate(&plate).expect("layout"), template)
    }

    #[test]
    fn assigns_one_cell_per_character() {
        let (layout, template) = plan_for(TEMPLATE, PLATE);
        let plan = typeset("甲乙丙丁", &layout, &template, None, "").expect("typeset");
        assert_eq!(plan.pages.len(), 1);
        let cells = plan.pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Glyph {
                    cell,
                    occupies_cell,
                    ..
                } => Some((*cell, *occupies_cell)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(cells, vec![(0, true), (1, true), (2, true), (3, true)]);
    }

    #[test]
    fn inline_punctuation_shares_the_previous_cell() {
        let (layout, _) = plan_for(TEMPLATE, PLATE);
        let template_with_punct = format!(
            "{TEMPLATE}\n[punctuation]\ninline = \"，。\"\ninline_size = 0.85\ninline_x = 0.58\ninline_y = 0.16\n"
        );
        let template: TemplateSpec = toml::from_str(&template_with_punct).expect("template");
        let plan = typeset("甲，乙", &layout, &template, None, "").expect("typeset");
        let items = &plan.pages[0].items;
        assert_eq!(items.len(), 3);
        assert!(matches!(
            items[0],
            Item::Glyph {
                cell: 0,
                occupies_cell: true,
                ..
            }
        ));
        assert!(matches!(
            items[1],
            Item::Glyph {
                cell: 0,
                occupies_cell: false,
                ..
            }
        ));
        assert!(matches!(
            items[2],
            Item::Glyph {
                cell: 1,
                occupies_cell: true,
                ..
            }
        ));
        // Addressability: the inline punctuation is found under the cell it shares.
        assert_eq!(plan.items_at(1, 0).len(), 2);
    }

    #[test]
    fn comments_report_the_cell_they_sit_on() {
        let (layout, _) = plan_for(TEMPLATE, PLATE);
        let template = punctuated_template();
        let plan = typeset("甲【乙丙丁】戊", &layout, &template, None, "").expect("typeset");
        let comment_cells = plan.pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Glyph { cell, role, .. } if *role == "comment" => Some(*cell),
                _ => None,
            })
            .collect::<Vec<_>>();
        // 甲 owns cell 0, so the comment starts at cell 1; two characters per
        // cell means the third one wraps back to the first cell.
        assert_eq!(comment_cells, vec![1, 2, 1]);
        assert_eq!(plan.items_at(1, 1).len(), 2);
    }

    #[test]
    fn invisible_format_characters_never_occupy_cells() {
        let (layout, template) = plan_for(TEMPLATE, PLATE);
        let plan = typeset("\u{feff}甲\u{200b}乙\u{200d}", &layout, &template, None, "").expect("typeset");
        let chars = plan.pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Glyph { ch, .. } => Some(ch.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(chars, vec!["甲".to_string(), "乙".to_string()]);
    }

    const PUNCTUATION_SUFFIX: &str = "\n[punctuation]\ninline = \"。．，、；：？！\"\nrotated = \"（）《》〈〉\"\nperiod_color = \"red\"\n";

    fn punctuated_template() -> TemplateSpec {
        let text = format!("{TEMPLATE}{PUNCTUATION_SUFFIX}");
        toml::from_str::<TemplateSpec>(&text).expect("template")
    }

    #[test]
    fn collects_comments_without_markers_and_advances_index() {
        let chars = "甲【乙丙】丁".chars().collect::<Vec<_>>();
        let mut idx = 1;
        let comment = collect_comment(&chars, &mut idx, '】');
        assert_eq!(comment, vec!['乙', '丙']);
        assert_eq!(idx, 5);
        assert_eq!(chars[idx], '丁');
    }

    #[test]
    fn comment_occupancy_rounds_up_two_chars_per_cell() {
        let template = punctuated_template();
        assert_eq!(comment_occupancy(&['甲'], &template), 1);
        assert_eq!(comment_occupancy(&['甲', '乙'], &template), 1);
        assert_eq!(comment_occupancy(&['甲', '乙', '丙'], &template), 2);
        assert_eq!(comment_occupancy(&['甲', '。', '乙'], &template), 1);
    }

    #[test]
    fn applies_template_punctuation_rules() {
        let template = punctuated_template();
        assert!(is_inline_punctuation(&template, '。'));
        assert!(is_inline_punctuation(&template, '？'));
        assert!(!is_inline_punctuation(&template, '甲'));
        assert!(is_rotated_punctuation(&template, '《'));
        assert!(is_rotated_punctuation(&template, '）'));
        assert_eq!(punctuation_color(&template, '。', "black"), "red");
        assert_eq!(punctuation_color(&template, '甲', "black"), "black");
    }

    #[test]
    fn resolves_spine_items_from_the_template() {
        let (layout, _) = plan_for(TEMPLATE, PLATE);
        let template: TemplateSpec = toml::from_str(&format!(
            "{TEMPLATE}\n[decorations.fish_tail]\nkind = \"twin\"\ntop_y = 180\nbottom_y = 1500\ncolor = \"black\"\n"
        ))
        .expect("template");
        let plan = typeset("甲", &layout, &template, None, "").expect("typeset");
        assert_eq!(plan.spine.len(), 2);
        assert_eq!(plan.spine[0].y_from_top, 180.0);
        assert_eq!(plan.spine[1].y_from_top, 1500.0);
    }

    #[test]
    fn resolves_spine_text_runs_per_page() {
        let plate_with_spine = format!(
            "{PLATE}\n[[frames]]\nid = \"title-spine\"\nkind = \"text-line\"\nx = 0\ny = 0\nwidth = 100\nheight = 400\nrole = \"title\"\ndirection = \"vertical-rtl\"\n\n[[frames]]\nid = \"pager\"\nkind = \"page-number\"\nx = 0\ny = 500\nwidth = 100\nheight = 100\nrole = \"pager\"\ndirection = \"vertical-rtl\"\n"
        );
        let plate: PlateSpec = toml::from_str(&plate_with_spine).expect("plate");
        let layout = LayoutPlan::from_plate(&plate).expect("layout");
        let template: TemplateSpec = toml::from_str(TEMPLATE).expect("template");
        let plan = typeset("甲", &layout, &template, None, "書名").expect("typeset");
        let runs = &plan.pages[0].spine_text;
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].role, "title");
        assert_eq!(runs[0].text, "書名");
        assert!(matches!(runs[0].mode, TextMode::StackedInk));
        assert_eq!(runs[0].size, template.typography.title.size);
        assert_eq!(runs[1].role, "pager");
        assert_eq!(runs[1].text, "一");
        assert!(matches!(runs[1].mode, TextMode::Stacked));
    }

    const PLATE_SMALL: &str = r##"
[plate]
id = "small"
name = "Small"
version = 1

[page]
width = 400
height = 300
unit = "px"

[[frames]]
id = "main-text"
kind = "text-flow"
x = 0
y = 0
width = 400
height = 300
role = "text"
direction = "vertical-rtl"
columns = 4
rows = 3
"##;

    fn small_plan(text: &str) -> TypesetPlan {
        let plate: PlateSpec = toml::from_str(PLATE_SMALL).expect("plate");
        let layout = LayoutPlan::from_plate(&plate).expect("layout");
        let template: TemplateSpec = toml::from_str(TEMPLATE).expect("template");
        typeset(text, &layout, &template, None, "").expect("typeset")
    }

    fn find_glyph<'a>(plan: &'a TypesetPlan, target: &str) -> &'a Item {
        plan.pages
            .iter()
            .flat_map(|page| page.items.iter())
            .find(|item| matches!(item, Item::Glyph { ch, .. } if ch == target))
            .unwrap_or_else(|| panic!("glyph {target} not found"))
    }

    #[test]
    fn closing_punctuation_never_starts_a_column() {
        // cells (4 columns x 3 rows): 甲=0, 乙=1, 丙=2, 」 would be 3 = column 2
        // row 1, so it is pulled back into cell 2 and shares it.
        let plan = small_plan("甲乙丙」丁");
        match find_glyph(&plan, "」") {
            Item::Glyph {
                cell,
                occupies_cell,
                punct_class,
                ..
            } => {
                assert_eq!(*cell, 2);
                assert!(!*occupies_cell);
                assert_eq!(*punct_class, Some(PunctClass::Close));
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn opening_punctuation_never_ends_a_column() {
        // 甲=0, 乙=1, 「 would be 2 = column 1 row 3 (column end), so it skips
        // that cell and starts column 2 at cell 3.
        let plan = small_plan("甲乙「丙");
        match find_glyph(&plan, "「") {
            Item::Glyph {
                cell,
                occupies_cell,
                punct_class,
                ..
            } => {
                assert_eq!(*cell, 3);
                assert!(*occupies_cell);
                assert_eq!(*punct_class, Some(PunctClass::Open));
            }
            _ => unreachable!(),
        }
        assert!(
            plan.pages[0]
                .items
                .iter()
                .all(|item| item_cell(item) != Some(2)),
            "the column end cell must stay blank"
        );
    }

    #[test]
    fn opening_punctuation_at_page_end_waits_for_the_next_page() {
        // 12 cells; the 12th character is 「 and would end the last column.
        let plan = small_plan("甲乙丙丁戊己庚辛壬癸子「");
        assert_eq!(plan.pages.len(), 2);
        match &plan.pages[1].items[0] {
            Item::Glyph {
                ch, cell, occupies_cell, ..
            } => {
                assert_eq!(ch, "「");
                assert_eq!(*cell, 0);
                assert!(*occupies_cell);
            }
            other => panic!("unexpected first item on page 2: {other:?}"),
        }
    }

    #[test]
    fn punctuation_constraints_hold_across_a_long_sample() {
        let text = "甲」乙「丙」丁「戊」己「庚」辛「壬」癸".repeat(3);
        let plan = small_plan(&text);
        let rows = 3usize;
        let mut seen_previous = false;
        for page in &plan.pages {
            seen_previous = false;
            for item in &page.items {
                let Item::Glyph {
                    cell,
                    occupies_cell,
                    ch,
                    punct_class,
                    ..
                } = item
                else {
                    continue;
                };
                let row = (cell % rows) + 1;
                match punct_class {
                    Some(PunctClass::Close) => assert!(
                        !(*occupies_cell && row == 1 && seen_previous),
                        "closing mark {ch} starts a column on page {}",
                        page.no
                    ),
                    Some(PunctClass::Open) => assert!(
                        !(*occupies_cell && row == rows),
                        "opening mark {ch} ends a column on page {}",
                        page.no
                    ),
                    None => {}
                }
                if *occupies_cell {
                    seen_previous = true;
                }
            }
        }
    }

    #[test]
    fn glyphs_carry_source_indices() {
        let (layout, template) = plan_for(TEMPLATE, PLATE);
        // 甲=100, 【=101, 乙=102, 】=103, 丙=104: only glyphs keep their index.
        let spans = [100usize, 101, 102, 103, 104];
        let plan =
            typeset_spanned("甲【乙】丙", Some(&spans), &layout, &template, None, "")
                .expect("typeset");
        let sources: Vec<usize> = plan.pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Glyph { source, .. } => Some(*source),
                Item::BookLine { .. } => None,
            })
            .collect();
        assert_eq!(sources, vec![100, 102, 104]);
    }

    fn template_with_tags(extra: &str) -> TemplateSpec {
        toml::from_str(&format!("{TEMPLATE}\n[tags]\n{extra}")).expect("template")
    }

    #[test]
    fn custom_comment_and_title_markers_are_honoured() {
        let (layout, _) = plan_for(TEMPLATE, PLATE);
        let template = template_with_tags("comment = \"〖〗\"\ntitle = \"〈〉\"\n");
        let plan = typeset("甲〖乙〗〈丙〉", &layout, &template, None, "").expect("typeset");
        let items = &plan.pages[0].items;
        let comment = items
            .iter()
            .find(|item| matches!(item, Item::Glyph { role: "comment", .. }))
            .expect("comment glyph");
        match comment {
            Item::Glyph { ch, .. } => assert_eq!(ch, "乙"),
            _ => unreachable!(),
        }
        assert!(
            items
                .iter()
                .any(|item| matches!(item, Item::BookLine { .. })),
            "title markers should start a book line"
        );
    }

    #[test]
    fn custom_space_marker_occupies_a_cell() {
        let (layout, _) = plan_for(TEMPLATE, PLATE);
        let template = template_with_tags("space = \"~\"\n");
        let plan = typeset("甲~乙", &layout, &template, None, "").expect("typeset");
        let cell = |target: &str| {
            plan.pages[0]
                .items
                .iter()
                .find_map(|item| match item {
                    Item::Glyph { ch, cell, .. } if ch == target => Some(*cell),
                    _ => None,
                })
                .expect("glyph")
        };
        assert_eq!(cell("甲"), 0);
        assert_eq!(cell("乙"), 2);
    }

    #[test]
    fn newcol_marker_skips_to_the_next_column() {
        let plate: PlateSpec = toml::from_str(PLATE_SMALL).expect("plate");
        let layout = LayoutPlan::from_plate(&plate).expect("layout");
        let template = template_with_tags("newcol = \"&\"\n");
        let plan = typeset("甲乙&丙", &layout, &template, None, "").expect("typeset");
        let items = &plan.pages[0].items;
        assert_eq!(plan.pages.len(), 1);
        let cell_of = |target: &str| {
            items.iter().find_map(|item| match item {
                Item::Glyph { ch, cell, .. } if ch == target => Some(*cell),
                _ => None,
            })
        };
        assert_eq!(cell_of("乙"), Some(1));
        // 3 rows per column: & jumps from cell 2 to cell 3.
        assert_eq!(cell_of("丙"), Some(3));
    }

    #[test]
    fn newleaf_marker_starts_a_new_page() {
        let plate: PlateSpec = toml::from_str(PLATE_SMALL).expect("plate");
        let layout = LayoutPlan::from_plate(&plate).expect("layout");
        let template = template_with_tags("newleaf = \"|\"\n");
        let plan = typeset("甲|乙", &layout, &template, None, "").expect("typeset");
        assert_eq!(plan.pages.len(), 2);
        match &plan.pages[1].items[0] {
            Item::Glyph { ch, cell, .. } => {
                assert_eq!(ch, "乙");
                assert_eq!(*cell, 0);
            }
            other => panic!("unexpected item: {other:?}"),
        }
    }

    fn small_plan_with(template: &TemplateSpec, text: &str) -> TypesetPlan {
        let plate: PlateSpec = toml::from_str(PLATE_SMALL).expect("plate");
        let layout = LayoutPlan::from_plate(&plate).expect("layout");
        typeset(text, &layout, template, None, "").expect("typeset")
    }

    fn warning_codes(plan: &TypesetPlan) -> Vec<&str> {
        plan.warnings.iter().map(|w| w.code.as_str()).collect()
    }

    #[test]
    fn forced_breaks_are_reported() {
        let template = template_with_tags("newleaf = \"|\"\nnewcol = \"&\"\n");
        let page_break = small_plan_with(&template, "甲|乙");
        assert_eq!(page_break.pages.len(), 2);
        assert_eq!(warning_codes(&page_break), vec!["W_FORCED_PAGE_BREAK"]);

        let column_break = small_plan_with(&template, "甲乙&丙");
        assert_eq!(warning_codes(&column_break), vec!["W_FORCED_COLUMN_BREAK"]);
    }

    #[test]
    fn pushed_opening_mark_is_reported() {
        let template = template_with_tags("");
        let plan = small_plan_with(&template, "甲乙「丙");
        assert_eq!(warning_codes(&plan), vec!["W_OPEN_PUSHED"]);
        assert_eq!(plan.warnings[0].page, 1);
    }

    #[test]
    fn leading_closing_mark_is_reported_but_pull_back_is_not() {
        let template = template_with_tags("");
        let leading = small_plan_with(&template, "」丙");
        assert_eq!(warning_codes(&leading), vec!["W_CLOSE_AT_COLUMN_START"]);

        // A closing mark that can be pulled back into the previous cell is a
        // normal line-start protection decision, not a warning.
        let pulled = small_plan_with(&template, "甲乙丙」丁");
        assert!(warning_codes(&pulled).is_empty(), "{:?}", pulled.warnings);
    }

    #[test]
    fn ruby_markers_are_skipped_with_a_warning() {
        let template = template_with_tags("");
        let plan = small_plan_with(&template, "甲^^乙");
        assert_eq!(warning_codes(&plan), vec!["W_RUBY_UNSUPPORTED"]);
        let glyphs: Vec<&str> = plan.pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Glyph { ch, .. } => Some(ch.as_str()),
                Item::BookLine { .. } => None,
            })
            .collect();
        assert_eq!(glyphs, vec!["甲", "乙"]);
        assert_eq!(plan.warnings[0].cell, Some(1));

        let clean = small_plan_with(&template, "甲乙");
        assert!(warning_codes(&clean).is_empty());
    }

    #[test]
    fn plans_are_deterministic() {
        let (layout, template) = plan_for(TEMPLATE, PLATE);
        let first = typeset("天地玄黃宇宙洪荒", &layout, &template, None, "").expect("first");
        let second = typeset("天地玄黃宇宙洪荒", &layout, &template, None, "").expect("second");
        assert_eq!(
            serde_json::to_string(&first).expect("json"),
            serde_json::to_string(&second).expect("json")
        );
    }

    #[test]
    fn test_pages_limits_output() {
        let (layout, template) = plan_for(TEMPLATE, PLATE);
        let text = "天地玄黃宇宙洪荒日月盈昃辰宿列張".repeat(60);
        let limited = typeset(&text, &layout, &template, Some(2), "").expect("typeset");
        assert_eq!(limited.pages.len(), 2);
        let full = typeset(&text, &layout, &template, None, "").expect("typeset");
        assert!(full.pages.len() > 2);
    }
}
