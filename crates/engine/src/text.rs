//! Source document model: paragraph spans over a text.
//!
//! The kernel never rewrites the source; it only records ranges. A `Span` uses
//! **character** indices (not bytes) so it stays stable across encodings and
//! matches what the typesetter consumes.
use serde::Serialize;

pub const TEXT_SCHEMA_VERSION: u32 = 1;

/// A half-open character range in the source text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn contains(&self, index: usize) -> bool {
        index >= self.start && index < self.end
    }

    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Doc {
    pub schema_version: u32,
    pub chars: usize,
    /// Flat paragraph list over the concatenated text.
    pub paragraphs: Vec<Span>,
    /// Source units (one per file); spans are absolute in the concatenated text.
    pub units: Vec<Unit>,
}

/// One source unit: a file (chapter), or a standalone text.
#[derive(Debug, Clone, Serialize)]
pub struct Unit {
    /// 1-based unit number.
    pub id: usize,
    pub title: String,
    pub start: usize,
    pub end: usize,
    pub paragraphs: Vec<Span>,
}

impl Unit {
    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Canonical text form used by the typesetter: whitespace is dropped per line,
/// lines are joined without separators (this is the index space for `source`).
pub fn canonicalize(raw: &str) -> String {
    canonicalize_with_map(raw).0
}

/// Canonicalize and record, for every raw character, its canonical index
/// (dropped characters point at the next kept position).
fn canonicalize_with_map(raw: &str) -> (String, Vec<usize>) {
    let mut text = String::new();
    let mut map = Vec::new();
    let mut len = 0usize;
    for ch in raw.chars() {
        map.push(len);
        if !ch.is_whitespace() {
            text.push(ch);
            len += 1;
        }
    }
    (text, map)
}

/// Split several named texts into units and paragraphs.
///
/// Units are concatenated in the given order without separators, matching
/// `read_project_text` (so `source` indices and unit ranges share one space).
pub fn split_texts(items: &[(String, String)]) -> Doc {
    texts_to_doc(items).1
}

/// Like [`split_texts`], also returning the concatenated canonical text.
pub fn texts_to_doc(items: &[(String, String)]) -> (String, Doc) {
    let mut combined = String::new();
    let mut units = Vec::new();
    let mut paragraphs = Vec::new();

    for (name, raw) in items {
        let (unit_text, map) = canonicalize_with_map(raw);
        let start = combined.chars().count();
        combined.push_str(&unit_text);
        let end = combined.chars().count();
        let mut unit_paragraphs = Vec::new();
        for span in split_paragraphs_in(raw) {
            // Convert raw character indices to canonical indices.
            let local_start = map.get(span.start).copied().unwrap_or(0);
            let local_end = map
                .get(span.end.saturating_sub(1))
                .copied()
                .map(|index| index + 1)
                .unwrap_or(local_start);
            let span = Span {
                start: start + local_start,
                end: start + local_end,
            };
            unit_paragraphs.push(span);
            paragraphs.push(span);
        }
        units.push(Unit {
            id: units.len() + 1,
            title: unit_title(name, &unit_text),
            start,
            end,
            paragraphs: unit_paragraphs,
        });
    }

    let doc = Doc {
        schema_version: TEXT_SCHEMA_VERSION,
        chars: combined.chars().count(),
        paragraphs,
        units,
    };
    (combined, doc)
}

/// Title derived from the file stem, falling back to the first characters.
fn unit_title(name: &str, text: &str) -> String {
    let stem = std::path::Path::new(name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string());
    if !stem.is_empty() {
        return stem;
    }
    text.chars().take(20).collect()
}

/// Split text into paragraphs on blank lines.
///
/// Whitespace inside a paragraph is kept in the range (the renderer drops its
/// own whitespace); leading/trailing blank lines are skipped.
fn split_paragraphs_in(text: &str) -> Vec<Span> {
    let chars = text.chars().collect::<Vec<_>>();
    let count = chars.len();
    let mut paragraphs = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;

    while index < count {
        if chars[index] == '\n' {
            // A blank line is a newline, optional spaces, then another newline.
            let mut next = index + 1;
            while next < count && matches!(chars[next], ' ' | '\t' | '\r') {
                next += 1;
            }
            if next < count && chars[next] == '\n' {
                push_trimmed(&chars, start, index, &mut paragraphs);
                // Skip the whole blank-line run; the next paragraph starts
                // after it.
                let mut after = next;
                while after < count && chars[after].is_whitespace() {
                    after += 1;
                }
                start = after;
                index = after;
                continue;
            }
        }
        index += 1;
    }
    push_trimmed(&chars, start, count, &mut paragraphs);

    paragraphs
}

/// Split text into paragraph spans (character indices into `text`).
pub fn split_paragraphs(text: &str) -> Doc {
    let chars = text.chars().collect::<Vec<_>>();
    let paragraphs = split_paragraphs_in(text);
    Doc {
        schema_version: TEXT_SCHEMA_VERSION,
        chars: chars.len(),
        paragraphs,
        units: Vec::new(),
    }
}

fn push_trimmed(chars: &[char], mut start: usize, mut end: usize, out: &mut Vec<Span>) {
    while start < end && chars[start].is_whitespace() {
        start += 1;
    }
    while end > start && chars[end - 1].is_whitespace() {
        end -= 1;
    }
    if end > start {
        out.push(Span { start, end });
    }
}

/// Text slice for a span (character based).
pub fn span_text(text: &str, span: &Span) -> String {
    text.chars()
        .skip(span.start)
        .take(span.len())
        .collect::<String>()
}

/// Paragraph containing `index`, if any.
pub fn paragraph_at<'a>(doc: &'a Doc, index: usize) -> Option<&'a Span> {
    doc.paragraphs.iter().find(|span| span.contains(index))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_blank_line_separated_paragraphs() {
        let text = "第一段文字\n\n第二段文字\n继续第二段\n\n\n第三段";
        let doc = split_paragraphs(text);
        assert_eq!(doc.paragraphs.len(), 3);
        assert_eq!(span_text(text, &doc.paragraphs[0]), "第一段文字");
        assert_eq!(
            span_text(text, &doc.paragraphs[1]),
            "第二段文字\n继续第二段"
        );
        assert_eq!(span_text(text, &doc.paragraphs[2]), "第三段");
    }

    #[test]
    fn single_newlines_stay_inside_a_paragraph() {
        let text = "一行\n二行\n三行";
        let doc = split_paragraphs(text);
        assert_eq!(doc.paragraphs.len(), 1);
        assert_eq!(span_text(text, &doc.paragraphs[0]), "一行\n二行\n三行");
    }

    #[test]
    fn character_indices_not_bytes() {
        let text = "甲乙\n\n丙丁";
        let doc = split_paragraphs(text);
        assert_eq!(doc.chars, 6);
        assert_eq!(doc.paragraphs[1], Span { start: 4, end: 6 });
        assert_eq!(span_text(text, &doc.paragraphs[1]), "丙丁");
    }

    #[test]
    fn texts_to_doc_groups_units_and_keeps_paragraph_offsets() {
        let (text, doc) = texts_to_doc(&[
            ("001.txt".to_string(), "甲\n乙\n\n丙".to_string()),
            ("002.txt".to_string(), "丁".to_string()),
        ]);
        assert_eq!(text, "甲乙丙丁");
        assert_eq!(doc.chars, 4);
        assert_eq!(doc.units.len(), 2);
        assert_eq!(doc.units[0].title, "001");
        assert_eq!((doc.units[0].start, doc.units[0].end), (0, 3));
        assert_eq!(doc.units[0].paragraphs.len(), 2);
        assert_eq!(span_text(&text, &doc.units[0].paragraphs[0]), "甲乙");
        assert_eq!(span_text(&text, &doc.units[0].paragraphs[1]), "丙");
        assert_eq!(doc.units[1].title, "002");
        assert_eq!((doc.units[1].start, doc.units[1].end), (3, 4));
        assert_eq!(span_text(&text, &doc.units[1].paragraphs[0]), "丁");
        assert_eq!(doc.paragraphs.len(), 3);
    }

    #[test]
    fn unit_title_falls_back_to_text_content() {
        let doc = split_texts(&[("".to_string(), "甲乙丙".to_string())]);
        assert_eq!(doc.units[0].title, "甲乙丙");
    }

    #[test]
    fn paragraph_at_finds_the_containing_block() {
        let text = "甲乙\n\n丙丁";
        let doc = split_paragraphs(text);
        assert_eq!(paragraph_at(&doc, 0), Some(&Span { start: 0, end: 2 }));
        assert_eq!(paragraph_at(&doc, 3), None);
        assert_eq!(paragraph_at(&doc, 4), Some(&Span { start: 4, end: 6 }));
    }
}
