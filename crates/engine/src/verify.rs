//! Artifact self-check: verify a produced PDF against stable checks.
//!
//! The kernel never claims "it rendered fine" — `verify` re-opens the artifact
//! and asserts structure: page boxes, content streams, font embedding,
//! ToUnicode maps, and page count against the expected plan. Every finding has
//! a stable code so an agent can branch on it without parsing prose.
use anyhow::{Context, Result};
use lopdf::{Document, Object, ObjectId};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const VERIFY_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    /// Stable diagnostic code (see `diagnostic_codes`).
    pub code: &'static str,
    pub severity: Severity,
    pub message: String,
    /// 1-based page number the finding belongs to, when page-local.
    pub page: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VerifyReport {
    pub schema_version: u32,
    pub pdf: PathBuf,
    pub page_count: usize,
    pub passed: bool,
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, Default)]
pub struct Expected {
    pub page_width: Option<f64>,
    pub page_height: Option<f64>,
    pub page_count: Option<usize>,
    /// Expected `Tj` operator count per output page (index 0 = page 1).
    pub text_counts: Option<Vec<usize>>,
}

/// Stable diagnostic codes emitted by `verify` (and later by typeset checks).
pub fn diagnostic_codes() -> Vec<(&'static str, Severity, &'static str)> {
    vec![
        ("E_PDF_UNREADABLE", Severity::Error, "PDF cannot be parsed"),
        (
            "E_PAGE_COUNT_MISMATCH",
            Severity::Error,
            "PDF page count differs from the typeset plan",
        ),
        (
            "E_PAGE_NO_CONTENTS",
            Severity::Error,
            "page has no content stream",
        ),
        (
            "E_PAGE_MEDIABOX_MISSING",
            Severity::Error,
            "page declares no MediaBox",
        ),
        (
            "E_PAGE_MEDIABOX_MISMATCH",
            Severity::Error,
            "page MediaBox differs from the template page size",
        ),
        (
            "E_FONT_NOT_EMBEDDED",
            Severity::Error,
            "font resource has no embedded FontFile",
        ),
        (
            "E_FONT_NO_TOUNICODE",
            Severity::Error,
            "Type0 font is missing its ToUnicode map",
        ),
        (
            "W_PAGE_NO_TEXT",
            Severity::Warning,
            "page content has no text operators",
        ),
        (
            "W_PAGE_SPARSE_CONTENT",
            Severity::Warning,
            "page content stream is suspiciously short",
        ),
        (
            "E_TEXT_COUNT_MISMATCH",
            Severity::Error,
            "PDF text operator count differs from the typeset plan",
        ),
    ]
}

/// Verify one PDF. A missing path is a dependency error (`Err`); a malformed
/// PDF is a failed check (`E_PDF_UNREADABLE` inside the report).
pub fn verify_pdf(path: &Path, expected: Option<&Expected>) -> Result<VerifyReport> {
    let mut checks = Vec::new();
    let document = match Document::load(path) {
        Ok(document) => document,
        Err(err) => {
            checks.push(Check {
                code: "E_PDF_UNREADABLE",
                severity: Severity::Error,
                message: format!("{err}"),
                page: None,
            });
            return Ok(VerifyReport {
                schema_version: VERIFY_SCHEMA_VERSION,
                pdf: path.to_path_buf(),
                page_count: 0,
                passed: false,
                checks,
            });
        }
    };

    let pages = document.get_pages();
    let page_count = pages.len();

    if let Some(expected_count) = expected.and_then(|expected| expected.page_count) {
        if expected_count != page_count {
            checks.push(Check {
                code: "E_PAGE_COUNT_MISMATCH",
                severity: Severity::Error,
                message: format!(
                    "expected {expected_count} page(s) from the plan, PDF has {page_count}"
                ),
                page: None,
            });
        }
    }

    for (page_number, page_id) in &pages {
        let page_number = *page_number as usize;
        check_page(&document, *page_id, page_number, expected, &mut checks);
    }

    let passed = !checks
        .iter()
        .any(|check| check.severity == Severity::Error);
    Ok(VerifyReport {
        schema_version: VERIFY_SCHEMA_VERSION,
        pdf: path.to_path_buf(),
        page_count,
        passed,
        checks,
    })
}

fn check_page(
    document: &Document,
    page_id: ObjectId,
    page_number: usize,
    expected: Option<&Expected>,
    checks: &mut Vec<Check>,
) {
    // Content stream.
    match document.get_page_content(page_id) {
        Ok(content) if !content.is_empty() => {
            if content.len() < 64 {
                checks.push(Check {
                    code: "W_PAGE_SPARSE_CONTENT",
                    severity: Severity::Warning,
                    message: format!("page {page_number} content is only {} bytes", content.len()),
                    page: Some(page_number),
                });
            }
            if !contains_text_operator(&content) {
                checks.push(Check {
                    code: "W_PAGE_NO_TEXT",
                    severity: Severity::Warning,
                    message: format!("page {page_number} draws no text operators"),
                    page: Some(page_number),
                });
            }
        }
        _ => checks.push(Check {
            code: "E_PAGE_NO_CONTENTS",
            severity: Severity::Error,
            message: format!("page {page_number} has no readable content stream"),
            page: Some(page_number),
        }),
    }

    // Media box, compared with the template page size when provided.
    let page_object = document.get_object(page_id).ok();
    match page_object.and_then(|object| media_box(document, object)) {
        Some((width, height)) => {
            if let Some(expected) = expected {
                let width_ok = expected
                    .page_width
                    .map(|value| (value - f64::from(width)).abs() <= 0.5)
                    .unwrap_or(true);
                let height_ok = expected
                    .page_height
                    .map(|value| (value - f64::from(height)).abs() <= 0.5)
                    .unwrap_or(true);
                if !width_ok || !height_ok {
                    checks.push(Check {
                        code: "E_PAGE_MEDIABOX_MISMATCH",
                        severity: Severity::Error,
                        message: format!(
                            "page {page_number} MediaBox is {}x{}, template expects {}x{}",
                            width,
                            height,
                            expected.page_width.unwrap_or_default(),
                            expected.page_height.unwrap_or_default()
                        ),
                        page: Some(page_number),
                    });
                }
            }
        }
        None => checks.push(Check {
            code: "E_PAGE_MEDIABOX_MISSING",
            severity: Severity::Error,
            message: format!("page {page_number} declares no MediaBox"),
            page: Some(page_number),
        }),
    }

    // Content equivalence: the PDF should draw exactly the glyphs the plan
    // placed (plus the center strip text runs). Counted after the page-box check so a
    // structural mismatch still reports first.
    if let Some(expected_counts) = expected.and_then(|expected| expected.text_counts.as_ref()) {
        if let Some(&expected_ops) = expected_counts.get(page_number.saturating_sub(1)) {
            if let Ok(content) = document.get_page_content(page_id) {
                let actual = count_text_operators(&content);
                if actual != expected_ops {
                    checks.push(Check {
                        code: "E_TEXT_COUNT_MISMATCH",
                        severity: Severity::Error,
                        message: format!(
                            "page {page_number} draws {actual} text operator(s), plan expects {expected_ops}"
                        ),
                        page: Some(page_number),
                    });
                }
            }
        }
    }

    // Font resources: every Type0 font must be embedded and carry ToUnicode.
    if let Ok((resources, _)) = document.get_page_resources(page_id) {
        let fonts = resources
            .and_then(|resources| resolve_dict_value(document, resources, b"Font"))
            .and_then(|object| object.as_dict().ok());
        let Some(fonts) = fonts else {
            return;
        };
        for (name, font) in fonts.iter() {
            let font_name = String::from_utf8_lossy(name).to_string();
            let Some(font_dict) = as_resolved_dict(document, font) else {
                continue;
            };
            let subtype = font_dict
                .get(b"Subtype")
                .ok()
                .and_then(|object| object.as_name().ok())
                .map(|name| String::from_utf8_lossy(name).to_string())
                .unwrap_or_default();
            if subtype != "Type0" {
                continue;
            }
            if font_dict.get(b"ToUnicode").is_err() {
                checks.push(Check {
                    code: "E_FONT_NO_TOUNICODE",
                    severity: Severity::Error,
                    message: format!("page {page_number} font {font_name} has no ToUnicode map"),
                    page: Some(page_number),
                });
            }
            if !font_has_embedded_file(document, font_dict) {
                checks.push(Check {
                    code: "E_FONT_NOT_EMBEDDED",
                    severity: Severity::Error,
                    message: format!("page {page_number} font {font_name} is not embedded"),
                    page: Some(page_number),
                });
            }
        }
    }
}

fn contains_text_operator(content: &[u8]) -> bool {
    count_text_operators(content) > 0
}

/// Count `Tj` operators. The writer emits hex strings (`<0041> Tj`), so the
/// two-byte token cannot appear inside the string payload.
fn count_text_operators(content: &[u8]) -> usize {
    content.windows(2).filter(|window| *window == b"Tj").count()
}

/// Resolve `MediaBox`, walking up the page tree when inherited.
fn media_box<'a>(document: &'a Document, mut object: &'a Object) -> Option<(f32, f32)> {
    for _ in 0..8 {
        let dict = object.as_dict().ok()?;
        if let Ok(value) = dict.get(b"MediaBox") {
            let (_, target) = document.dereference(value).ok()?;
            let array = target.as_array().ok()?;
            let left = array.first()?.as_float().ok()?;
            let bottom = array.get(1)?.as_float().ok()?;
            let right = array.get(2)?.as_float().ok()?;
            let top = array.get(3)?.as_float().ok()?;
            return Some((right - left, top - bottom));
        }
        let parent = dict.get(b"Parent").ok()?;
        let (_, target) = document.dereference(parent).ok()?;
        object = target;
    }
    None
}

fn as_resolved_dict<'a>(
    document: &'a Document,
    object: &'a Object,
) -> Option<&'a lopdf::Dictionary> {
    let (_, target) = document.dereference(object).ok()?;
    target.as_dict().ok()
}

fn resolve_dict_value<'a>(
    document: &'a Document,
    dict: &'a lopdf::Dictionary,
    key: &[u8],
) -> Option<&'a Object> {
    let value = dict.get(key).ok()?;
    let (_, inner) = document.dereference(value).ok()?;
    Some(inner)
}

fn font_has_embedded_file(document: &Document, font_dict: &lopdf::Dictionary) -> bool {
    let Some(descendants) = resolve_dict_value(document, font_dict, b"DescendantFonts") else {
        return false;
    };
    let Ok(descendants) = descendants.as_array() else {
        return false;
    };
    let Some(first) = descendants.first() else {
        return false;
    };
    let Ok((_, first)) = document.dereference(first) else {
        return false;
    };
    let Ok(descendant) = first.as_dict() else {
        return false;
    };
    let Some(descriptor) = resolve_dict_value(document, descendant, b"FontDescriptor") else {
        return false;
    };
    let Ok(descriptor) = descriptor.as_dict() else {
        return false;
    };
    descriptor.get(b"FontFile2").is_ok()
        || descriptor.get(b"FontFile3").is_ok()
        || descriptor.get(b"FontFile").is_ok()
}

/// Convenience for callers that only need the boolean verdict.
pub fn verify_passed(report: &VerifyReport) -> bool {
    report.passed
}

/// Serialize the code table for `capabilities --json`.
pub fn diagnostic_code_table() -> Vec<serde_json::Value> {
    diagnostic_codes()
        .into_iter()
        .map(|(code, severity, description)| {
            serde_json::json!({
                "code": code,
                "severity": severity,
                "description": description,
            })
        })
        .collect()
}

/// Load a PDF and fail with context when the path is unusable (used by CLI to
/// distinguish "dependency missing" from "checks failed").
pub fn ensure_readable(path: &Path) -> Result<()> {
    std::fs::metadata(path)
        .with_context(|| format!("PDF not found: {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::PdfRenderer;

    #[test]
    fn counts_text_operators_and_detects_their_absence() {
        assert_eq!(count_text_operators(b"<0041> Tj <0042> Tj"), 2);
        assert_eq!(count_text_operators(b"q 1 0 0 1 0 0 cm Q"), 0);
        assert!(contains_text_operator(b"<0041> Tj"));
        assert!(!contains_text_operator(b"q Q"));
    }

    fn sample_pdf(dir: &Path, width: f64, height: f64) -> PathBuf {
        let path = dir.join("sample.pdf");
        let mut pdf = PdfRenderer::new(
            width,
            height,
            "sample".to_string(),
            String::new(),
            "test".to_string(),
            "test".to_string(),
        );
        pdf.set_creation_date(Some("20260101".to_string()));
        pdf.new_page();
        pdf.line(10.0, 10.0, width - 10.0, height - 10.0, 1.0, "black");
        pdf.save(&path, None).expect("save pdf");
        path
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lumaleaf-verify-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn accepts_a_structural_pdf_with_warnings_only() {
        let dir = temp_dir("ok");
        let path = sample_pdf(&dir, 100.0, 200.0);
        let report = verify_pdf(
            &path,
            Some(&Expected {
                page_width: Some(100.0),
                page_height: Some(200.0),
                page_count: Some(1),
                text_counts: None,
            }),
        )
        .expect("verify");
        assert!(report.passed, "checks: {:?}", report.checks);
        assert_eq!(report.page_count, 1);
        // A line-only page draws no text: warning, not an error.
        assert!(
            report
                .checks
                .iter()
                .any(|check| check.code == "W_PAGE_NO_TEXT")
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_page_box_mismatch() {
        let dir = temp_dir("box");
        let path = sample_pdf(&dir, 100.0, 100.0);
        let report = verify_pdf(
            &path,
            Some(&Expected {
                page_width: Some(2480.0),
                page_height: Some(1860.0),
                page_count: Some(1),
                text_counts: None,
            }),
        )
        .expect("verify");
        assert!(!report.passed);
        assert!(
            report
                .checks
                .iter()
                .any(|check| check.code == "E_PAGE_MEDIABOX_MISMATCH")
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_page_count_mismatch() {
        let dir = temp_dir("count");
        let path = sample_pdf(&dir, 100.0, 100.0);
        let report = verify_pdf(
            &path,
            Some(&Expected {
                page_width: None,
                page_height: None,
                page_count: Some(2),
                text_counts: None,
            }),
        )
        .expect("verify");
        assert!(!report.passed);
        assert!(
            report
                .checks
                .iter()
                .any(|check| check.code == "E_PAGE_COUNT_MISMATCH")
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unreadable_pdf_becomes_a_failed_check() {
        let dir = temp_dir("bad");
        let path = dir.join("bad.pdf");
        std::fs::write(&path, b"not a pdf").expect("write");
        let report = verify_pdf(&path, None).expect("verify");
        assert!(!report.passed);
        assert_eq!(report.checks[0].code, "E_PDF_UNREADABLE");
        std::fs::remove_dir_all(&dir).ok();
    }
}
