//! Unit → leaf outline: which pages hold each source unit.
//!
//! A glyph's `source` index points at the canonical source text, and `Doc`
//! records unit ranges in the same space. Scanning the typeset plan therefore
//! maps units to the leaves that actually contain their characters.
use serde::Serialize;

use crate::layout::{face_of_cell, GridPlan};
use crate::text::Doc;
use crate::typeset::{Item, TypesetPlan};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct OutlineEntry {
    /// 1-based unit number.
    pub unit: usize,
    pub title: String,
    pub start: usize,
    pub end: usize,
    pub paragraphs: usize,
    /// 1-based page numbers that contain at least one glyph of this unit.
    pub leaves: Vec<usize>,
}

/// One placed glyph, addressed back to the source character index.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Placement {
    pub source: usize,
    pub page: usize,
    pub cell: usize,
    pub column: usize,
    pub row: usize,
    /// `R` / `L`; `None` only when the cell index is out of range.
    pub face: Option<&'static str>,
    pub role: &'static str,
    pub ch: String,
}

/// Find where the source characters in `[start, end)` were placed.
///
/// Results follow page/item order. `limit` caps the returned list; the boolean
/// reports whether the output was truncated.
pub fn placements(
    plan: &TypesetPlan,
    grid: &GridPlan,
    page_width: f64,
    start: usize,
    end: usize,
    limit: usize,
) -> (Vec<Placement>, bool) {
    let mut placed = Vec::new();
    let mut truncated = false;

    for page in &plan.pages {
        for item in &page.items {
            let Item::Glyph {
                source,
                cell,
                role,
                ch,
                ..
            } = item
            else {
                continue;
            };
            if *source < start || *source >= end {
                continue;
            }
            if placed.len() >= limit {
                truncated = true;
                break;
            }
            let Some(position) = grid.positions.get(*cell) else {
                continue;
            };
            placed.push(Placement {
                source: *source,
                page: page.no,
                cell: *cell,
                column: position.column,
                row: position.row,
                face: face_of_cell(grid, page_width, *cell).map(|face| face.as_str()),
                role,
                ch: ch.clone(),
            });
        }
        if truncated {
            break;
        }
    }

    (placed, truncated)
}

/// Map every unit in `doc` to the pages of `plan` that hold its glyphs.
pub fn outline(plan: &TypesetPlan, doc: &Doc) -> Vec<OutlineEntry> {
    let mut leaves: Vec<Vec<usize>> = doc.units.iter().map(|_| Vec::new()).collect();

    for page in &plan.pages {
        for item in &page.items {
            let Item::Glyph { source, .. } = item else {
                continue;
            };
            let Some(index) = doc
                .units
                .iter()
                .position(|unit| *source >= unit.start && *source < unit.end)
            else {
                continue;
            };
            if !leaves[index].contains(&page.no) {
                leaves[index].push(page.no);
            }
        }
    }

    for pages in &mut leaves {
        pages.sort_unstable();
    }

    doc.units
        .iter()
        .enumerate()
        .map(|(index, unit)| OutlineEntry {
            unit: unit.id,
            title: unit.title.clone(),
            start: unit.start,
            end: unit.end,
            paragraphs: unit.paragraphs.len(),
            leaves: leaves[index].clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{split_texts, Span, Unit};
    use crate::typeset::{GridInfo, TypesetPage};

    fn glyph(cell: usize, ch: &str, source: usize) -> Item {
        Item::Glyph {
            cell,
            occupies_cell: true,
            role: "text",
            punct_class: None,
            source,
            ch: ch.to_string(),
            x: 0.0,
            y: 0.0,
            size: 10.0,
            rotate: 0.0,
            color: "black".to_string(),
        }
    }

    fn page(no: usize, items: Vec<Item>) -> TypesetPage {
        TypesetPage {
            no,
            items,
            spine_text: Vec::new(),
        }
    }

    fn plan(pages: Vec<TypesetPage>) -> TypesetPlan {
        TypesetPlan {
            schema_version: 1,
            template_id: "t".to_string(),
            grid: GridInfo {
                columns: 1,
                rows: 1,
                center_gap: 0.0,
                cell_width: 10.0,
                cell_height: 10.0,
                capacity: 1,
            },
            spine: Vec::new(),
            warnings: Vec::new(),
            pages,
        }
    }

    fn doc() -> Doc {
        // Two units: "甲乙" then "丙丁".
        let mut doc = split_texts(&[
            ("001.txt".to_string(), "甲乙".to_string()),
            ("002.txt".to_string(), "丙丁".to_string()),
        ]);
        // Keep spans explicit for the synthetic text index space.
        doc.units = vec![
            Unit {
                id: 1,
                title: "001".to_string(),
                start: 0,
                end: 2,
                paragraphs: vec![Span { start: 0, end: 2 }],
            },
            Unit {
                id: 2,
                title: "002".to_string(),
                start: 2,
                end: 4,
                paragraphs: vec![Span { start: 2, end: 4 }],
            },
        ];
        doc.paragraphs = doc
            .units
            .iter()
            .flat_map(|unit| unit.paragraphs.clone())
            .collect();
        doc.chars = 4;
        doc
    }

    #[test]
    fn maps_units_to_the_pages_holding_their_glyphs() {
        let plan = plan(vec![
            page(1, vec![glyph(0, "甲", 0), glyph(1, "乙", 1)]),
            page(2, vec![glyph(0, "丙", 2), glyph(1, "丁", 3)]),
        ]);
        let entries = outline(&plan, &doc());
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].title, "001");
        assert_eq!(entries[0].leaves, vec![1]);
        assert_eq!(entries[1].title, "002");
        assert_eq!(entries[1].leaves, vec![2]);
    }

    #[test]
    fn placements_map_sources_to_cells_and_faces() {
        use crate::layout::LayoutPlan;

        let plate: model::plate::PlateSpec = toml::from_str(
            r#"
[plate]
id = "t"
name = "T"
version = 1

[page]
width = 400
height = 300

[[frames]]
id = "main-text"
kind = "text-flow"
x = 0
y = 0
width = 400
height = 300
role = "text"
columns = 4
rows = 3
"#,
        )
        .expect("plate");
        let layout = LayoutPlan::from_plate(&plate).expect("layout");
        let grid = layout.text_grid().expect("grid");
        let plan = plan(vec![page(
            1,
            vec![glyph(0, "甲", 10), glyph(1, "乙", 11)],
        )]);

        let (placed, truncated) = placements(&plan, grid, 400.0, 10, 12, 10);
        assert!(!truncated);
        assert_eq!(placed.len(), 2);
        assert_eq!(placed[0].source, 10);
        assert_eq!(placed[0].page, 1);
        assert_eq!(placed[0].cell, 0);
        assert_eq!(placed[0].column, 1);
        assert_eq!(placed[0].face, Some("R"));
        assert_eq!(placed[1].ch, "乙");

        let (placed, truncated) = placements(&plan, grid, 400.0, 10, 12, 1);
        assert!(truncated);
        assert_eq!(placed.len(), 1);
    }

    #[test]
    fn units_spanning_pages_list_every_leaf_once() {
        let plan = plan(vec![
            page(1, vec![glyph(0, "甲", 0)]),
            page(2, vec![glyph(0, "乙", 1), glyph(1, "甲", 0)]),
            page(3, vec![glyph(0, "丙", 2)]),
        ]);
        let entries = outline(&plan, &doc());
        assert_eq!(entries[0].leaves, vec![1, 2]);
        assert_eq!(entries[1].leaves, vec![3]);
    }

    #[test]
    fn units_without_glyphs_have_no_leaves() {
        let plan = plan(vec![page(1, vec![glyph(0, "甲", 0)])]);
        let entries = outline(&plan, &doc());
        assert_eq!(entries[0].leaves, vec![1]);
        assert!(entries[1].leaves.is_empty());
    }
}
