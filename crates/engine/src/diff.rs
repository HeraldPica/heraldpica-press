//! Plan diff: compare two typeset plans at cell level.
//!
//! Glyphs are matched by `(role, ch, occurrence)` within a page. Occurrence
//! disambiguates repeated characters (the 3rd 甲 in one page). A match whose
//! cell changed is reported as `moved`; unmatched entries are `added` /
//! `removed`.
use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::typeset::{Item, TypesetPage, TypesetPlan};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlyphEntry {
    pub cell: usize,
    pub role: String,
    pub ch: String,
    pub source: usize,
}

/// One page of a plan snapshot: only what the diff needs.
#[derive(Debug, Clone)]
pub struct SnapshotPage {
    pub no: usize,
    pub glyphs: Vec<GlyphEntry>,
}

/// A typeset plan loaded from JSON (`typeset --json --full` output or the raw
/// plan document).
#[derive(Debug, Clone)]
pub struct SnapshotPlan {
    pub template_id: Option<String>,
    pub pages: Vec<SnapshotPage>,
}

/// Extract a snapshot from either a full CLI envelope or a raw plan document.
pub fn snapshot_from_value(value: &serde_json::Value) -> anyhow::Result<SnapshotPlan> {
    let root = value
        .get("data")
        .and_then(|data| data.get("typeset"))
        .unwrap_or(value);
    if root.get("pages").is_none() {
        anyhow::bail!(
            "not a typeset plan: expected `pages` (pass the output of `typeset --json --full`)"
        );
    }
    let template_id = root
        .get("template_id")
        .and_then(|value| value.as_str())
        .map(|value| value.to_string());
    let pages_value = root["pages"].as_array().cloned().unwrap_or_default();
    let mut pages = Vec::with_capacity(pages_value.len());
    for (index, page) in pages_value.iter().enumerate() {
        let no = page
            .get("no")
            .and_then(|value| value.as_u64())
            .map(|value| value as usize)
            .unwrap_or(index + 1);
        let mut glyphs = Vec::new();
        for item in page
            .get("items")
            .and_then(|value| value.as_array())
            .into_iter()
            .flatten()
        {
            if item.get("kind").and_then(|value| value.as_str()) != Some("glyph") {
                continue;
            }
            glyphs.push(GlyphEntry {
                cell: item
                    .get("cell")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0) as usize,
                role: item
                    .get("role")
                    .and_then(|value| value.as_str())
                    .unwrap_or("text")
                    .to_string(),
                ch: item
                    .get("ch")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_string(),
                source: item
                    .get("source")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0) as usize,
            });
        }
        pages.push(SnapshotPage { no, glyphs });
    }
    Ok(SnapshotPlan { template_id, pages })
}

/// Diff two snapshots page by page.
pub fn diff_snapshots(a: &SnapshotPlan, b: &SnapshotPlan) -> DiffReport {
    let page_count = a.pages.len().max(b.pages.len());
    let mut pages = Vec::with_capacity(page_count);
    let mut summary = DiffSummary::default();
    for index in 0..page_count {
        let no = a
            .pages
            .get(index)
            .map(|page| page.no)
            .or_else(|| b.pages.get(index).map(|page| page.no))
            .unwrap_or(index + 1);
        let empty = Vec::new();
        let glyphs_a = a.pages.get(index).map(|page| &page.glyphs).unwrap_or(&empty);
        let glyphs_b = b.pages.get(index).map(|page| &page.glyphs).unwrap_or(&empty);
        let diff = diff_entries(no, glyphs_a, glyphs_b);
        summary.added += diff.added.len();
        summary.removed += diff.removed.len();
        summary.moved += diff.moved.len();
        summary.same += diff.same;
        pages.push(diff);
    }
    DiffReport {
        page_count_a: a.pages.len(),
        page_count_b: b.pages.len(),
        pages,
        summary,
    }
}

/// Diff two entry lists as one page.
pub fn diff_entries(page_no: usize, a: &[GlyphEntry], b: &[GlyphEntry]) -> PageDiff {
    let index_a = index_entries(a);
    let index_b = index_entries(b);
    let mut diff = PageDiff {
        page: page_no,
        ..PageDiff::default()
    };
    for (key, entry_a) in &index_a {
        match index_b.get(key) {
            Some(entry_b) if entry_b.cell == entry_a.cell => diff.same += 1,
            Some(entry_b) => diff.moved.push(Moved {
                role: key.role.clone(),
                ch: key.ch.clone(),
                from_cell: entry_a.cell,
                to_cell: entry_b.cell,
            }),
            None => diff.removed.push(entry_a.clone().into_ref()),
        }
    }
    for (key, entry_b) in &index_b {
        if !index_a.contains_key(key) {
            diff.added.push(entry_b.clone().into_ref());
        }
    }
    diff.added.sort_by(|left, right| (left.cell, &left.ch).cmp(&(right.cell, &right.ch)));
    diff.removed.sort_by(|left, right| (left.cell, &left.ch).cmp(&(right.cell, &right.ch)));
    diff.moved.sort_by(|left, right| (left.from_cell, &left.ch).cmp(&(right.from_cell, &right.ch)));
    diff
}

impl GlyphEntry {
    fn into_ref(self) -> GlyphRef {
        GlyphRef {
            cell: self.cell,
            role: self.role,
            ch: self.ch,
            source: self.source,
        }
    }
}

fn index_entries(entries: &[GlyphEntry]) -> BTreeMap<GlyphKey, GlyphEntry> {
    let mut counts: HashMap<(String, String), usize> = HashMap::new();
    let mut map = BTreeMap::new();
    for entry in entries {
        let occurrence = counts
            .entry((entry.role.clone(), entry.ch.clone()))
            .and_modify(|count| *count += 1)
            .or_insert(1);
        map.insert(
            GlyphKey {
                role: entry.role.clone(),
                ch: entry.ch.clone(),
                occurrence: *occurrence,
            },
            entry.clone(),
        );
    }
    map
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GlyphRef {
    pub cell: usize,
    pub role: String,
    pub ch: String,
    pub source: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Moved {
    pub role: String,
    pub ch: String,
    pub from_cell: usize,
    pub to_cell: usize,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct PageDiff {
    pub page: usize,
    pub added: Vec<GlyphRef>,
    pub removed: Vec<GlyphRef>,
    pub moved: Vec<Moved>,
    pub same: usize,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct DiffSummary {
    pub added: usize,
    pub removed: usize,
    pub moved: usize,
    pub same: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffReport {
    pub page_count_a: usize,
    pub page_count_b: usize,
    pub pages: Vec<PageDiff>,
    pub summary: DiffSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct GlyphKey {
    role: String,
    ch: String,
    occurrence: usize,
}

fn empty_page(no: usize) -> TypesetPage {
    TypesetPage {
        no,
        items: Vec::new(),
        spine_text: Vec::new(),
    }
}
fn page_entries(page: &TypesetPage) -> Vec<GlyphEntry> {
    page.items
        .iter()
        .filter_map(|item| match item {
            Item::Glyph {
                cell,
                role,
                ch,
                source,
                ..
            } => Some(GlyphEntry {
                cell: *cell,
                role: role.to_string(),
                ch: ch.clone(),
                source: *source,
            }),
            Item::BookLine { .. } => None,
        })
        .collect()
}

pub fn diff_page(page_no: usize, a: &TypesetPage, b: &TypesetPage) -> PageDiff {
    diff_entries(page_no, &page_entries(a), &page_entries(b))
}
pub fn diff_plans(a: &TypesetPlan, b: &TypesetPlan) -> DiffReport {
    let page_count = a.pages.len().max(b.pages.len());
    let mut pages = Vec::with_capacity(page_count);
    let mut summary = DiffSummary::default();

    for index in 0..page_count {
        let page_a = a
            .pages
            .get(index)
            .cloned()
            .unwrap_or_else(|| empty_page(index + 1));
        let page_b = b
            .pages
            .get(index)
            .cloned()
            .unwrap_or_else(|| empty_page(index + 1));
        let diff = diff_page(index + 1, &page_a, &page_b);
        summary.added += diff.added.len();
        summary.removed += diff.removed.len();
        summary.moved += diff.moved.len();
        summary.same += diff.same;
        pages.push(diff);
    }

    DiffReport {
        page_count_a: a.pages.len(),
        page_count_b: b.pages.len(),
        pages,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::typeset::TypesetPage;

    fn glyph(cell: usize, ch: &str) -> Item {
        Item::Glyph {
            cell,
            occupies_cell: true,
            role: "text",
            punct_class: None,
            source: cell,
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

    #[test]
    fn snapshot_parses_envelopes_and_rejects_other_json() {
        let envelope = serde_json::json!({
            "ok": true,
            "data": { "typeset": { "template_id": "t", "pages": [{ "no": 1, "items": [
                { "kind": "glyph", "cell": 0, "role": "text", "ch": "甲", "source": 5 },
                { "kind": "book-line", "cell": 0, "x": 0.0, "y": 0.0 }
            ] }] } }
        });
        let snapshot = snapshot_from_value(&envelope).expect("snapshot");
        assert_eq!(snapshot.template_id.as_deref(), Some("t"));
        assert_eq!(snapshot.pages[0].no, 1);
        assert_eq!(snapshot.pages[0].glyphs.len(), 1);
        assert_eq!(snapshot.pages[0].glyphs[0].ch, "甲");
        assert_eq!(snapshot.pages[0].glyphs[0].source, 5);

        assert!(snapshot_from_value(&serde_json::json!({ "ok": true })).is_err());
    }

    #[test]
    fn snapshot_diff_pairs_repeated_glyphs() {
        let a = snapshot_from_value(&serde_json::json!({
            "template_id": "t",
            "pages": [{ "no": 1, "items": [
                { "kind": "glyph", "cell": 0, "role": "text", "ch": "甲", "source": 0 },
                { "kind": "glyph", "cell": 1, "role": "text", "ch": "甲", "source": 1 }
            ] }]
        }))
        .expect("snapshot a");
        let b = snapshot_from_value(&serde_json::json!({
            "template_id": "t",
            "pages": [{ "no": 1, "items": [
                { "kind": "glyph", "cell": 0, "role": "text", "ch": "甲", "source": 0 },
                { "kind": "glyph", "cell": 2, "role": "text", "ch": "甲", "source": 1 }
            ] }]
        }))
        .expect("snapshot b");
        let report = diff_snapshots(&a, &b);
        assert_eq!(report.summary.same, 1);
        assert_eq!(report.summary.moved, 1);
        assert_eq!(report.summary.added, 0);
    }

    #[test]
    fn identical_pages_report_only_same() {
        let a = page(1, vec![glyph(0, "甲"), glyph(1, "乙")]);
        let b = page(1, vec![glyph(0, "甲"), glyph(1, "乙")]);
        let diff = diff_page(1, &a, &b);
        assert_eq!(diff.same, 2);
        assert!(diff.added.is_empty() && diff.removed.is_empty() && diff.moved.is_empty());
    }

    #[test]
    fn changed_cells_are_moved_and_extra_glyphs_are_reported() {
        let a = page(1, vec![glyph(0, "甲"), glyph(1, "乙"), glyph(2, "丙")]);
        let b = page(1, vec![glyph(0, "甲"), glyph(1, "丙")]);
        let diff = diff_page(1, &a, &b);
        assert_eq!(diff.same, 1);
        assert_eq!(diff.moved.len(), 1);
        assert_eq!(diff.moved[0].ch, "丙");
        assert_eq!(diff.moved[0].from_cell, 2);
        assert_eq!(diff.moved[0].to_cell, 1);
        assert_eq!(diff.removed.len(), 1);
        assert_eq!(diff.removed[0].ch, "乙");
        assert!(diff.added.is_empty());
    }

    #[test]
    fn repeated_characters_are_matched_by_occurrence() {
        let a = page(1, vec![glyph(0, "甲"), glyph(1, "甲")]);
        let b = page(1, vec![glyph(0, "甲"), glyph(2, "甲")]);
        let diff = diff_page(1, &a, &b);
        assert_eq!(diff.same, 1);
        assert_eq!(diff.moved.len(), 1);
        assert_eq!(diff.moved[0].from_cell, 1);
        assert_eq!(diff.moved[0].to_cell, 2);
    }

    #[test]
    fn shorter_plan_pages_are_counted_as_added() {
        let a = TypesetPlan {
            schema_version: 1,
            template_id: "t".to_string(),
            grid: crate::typeset::GridInfo {
                columns: 1,
                rows: 1,
                center_gap: 0.0,
                cell_width: 10.0,
                cell_height: 10.0,
                capacity: 1,
            },
            spine: Vec::new(),
            warnings: Vec::new(),
            pages: vec![page(1, vec![glyph(0, "甲")])],
        };
        let b = TypesetPlan {
            pages: vec![
                page(1, vec![glyph(0, "甲")]),
                page(2, vec![glyph(0, "乙")]),
            ],
            ..a.clone()
        };
        let report = diff_plans(&a, &b);
        assert_eq!(report.page_count_a, 1);
        assert_eq!(report.page_count_b, 2);
        assert_eq!(report.summary.added, 1);
        assert_eq!(report.summary.same, 1);
        assert_eq!(report.pages.len(), 2);
    }
}
