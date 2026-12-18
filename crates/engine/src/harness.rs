use crate::ai::{self, AiImage, AiMessage, AiProvider, AiRequest, AiResponse, AiRole};
use crate::layout::{LayoutPlan, PagePlan, Rect};
use crate::project_render::{self, PageUnit, ProjectRenderArgs};
use crate::utils::fmt_number;
use crate::vision::{self, VisionImage};
use anyhow::{Context, Result, bail};
use image::GenericImageView;
use model::harness::{
    BookDiagnostic, BookPageDiagnostic, DiagnosticIssue, DiagnosticSeverity, HarnessAiProvider,
    HarnessControl, HarnessInspection, ImageDiagnostic, LoopAiConfig, LoopDecision, LoopIteration,
    LoopIterationState, LoopRun, LoopStatus, PatchAction, PatchOperation, PatchProposal,
    PatchProposalSet, ProposalEvidence, VisualMeasurement,
};
use model::project::ProjectSpec;
use model::template_package::TemplatePackage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const BASELINE_CONTROL: &str = "sample-regression.baseline";
const MAX_PLATE_PROPOSAL_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy)]
struct SupportedControl {
    id: &'static str,
    value_kind: &'static str,
}

#[derive(Debug, Clone, Copy)]
struct DiagnosticRect {
    x_min: f64,
    y_min: f64,
    x_max: f64,
    y_max: f64,
}

#[derive(Debug, Clone)]
struct DiagnosticRegions {
    title_band: DiagnosticRect,
    pager_band: DiagnosticRect,
    text_area: DiagnosticRect,
    border_inner: DiagnosticRect,
    ornaments: Vec<DiagnosticRect>,
}

#[derive(Debug, Clone, Copy)]
struct DarkGeometry {
    dark_ratio: f64,
    center_x: f64,
    center_y: f64,
}

impl DiagnosticRegions {
    fn generic() -> Self {
        Self {
            title_band: DiagnosticRect::new(0.44, 0.0, 0.56, 0.72),
            pager_band: DiagnosticRect::new(0.44, 0.22, 0.56, 0.34),
            text_area: DiagnosticRect::new(0.04, 0.05, 0.96, 0.9),
            border_inner: DiagnosticRect::new(0.04, 0.04, 0.96, 0.9),
            ornaments: Vec::new(),
        }
    }

    fn from_template(template_path: &Path) -> Result<Self> {
        let mut regions = Self::generic();
        let package = TemplatePackage::load(template_path)?;
        let Some(plate) = package.plate.as_ref() else {
            return Ok(regions);
        };
        let plan = LayoutPlan::from_plate(plate)?;
        regions.border_inner = DiagnosticRect::from_layout_rect(&plan.safe_area, &plan.page);
        if let Some(fish_tail) = package.spec.decorations.fish_tail.as_ref() {
            let width = plan.text_grid().map(|grid| grid.center_gap).unwrap_or(80.0);
            let height = 80.0;
            let x = (plan.page.width - width) / 2.0;
            regions.ornaments = vec![
                DiagnosticRect::from_image_rect(x, fish_tail.top_y, width, height, &plan.page),
                DiagnosticRect::from_image_rect(
                    x,
                    fish_tail.bottom_y - height,
                    width,
                    height,
                    &plan.page,
                ),
            ];
        }
        for frame in &plan.frames {
            match frame.role.as_deref() {
                Some("title") => {
                    regions.title_band = DiagnosticRect::from_layout_rect(&frame.rect, &plan.page)
                }
                Some("pager") => {
                    regions.pager_band = DiagnosticRect::from_layout_rect(&frame.rect, &plan.page)
                }
                Some("text") => {
                    regions.text_area = DiagnosticRect::from_layout_rect(&frame.rect, &plan.page)
                }
                _ if frame.kind == "text-flow" => {
                    regions.text_area = DiagnosticRect::from_layout_rect(&frame.rect, &plan.page)
                }
                _ => {}
            }
        }
        Ok(regions)
    }
}

impl DiagnosticRect {
    fn new(x_min: f64, y_min: f64, x_max: f64, y_max: f64) -> Self {
        Self {
            x_min,
            y_min,
            x_max,
            y_max,
        }
    }

    fn from_layout_rect(rect: &Rect, page: &PagePlan) -> Self {
        let x_min = rect.x / page.width;
        let x_max = (rect.x + rect.width) / page.width;
        let y_min = 1.0 - ((rect.y + rect.height) / page.height);
        let y_max = 1.0 - (rect.y / page.height);
        Self::new(
            x_min.clamp(0.0, 1.0),
            y_min.clamp(0.0, 1.0),
            x_max.clamp(0.0, 1.0),
            y_max.clamp(0.0, 1.0),
        )
    }

    fn from_image_rect(x: f64, y: f64, width: f64, height: f64, page: &PagePlan) -> Self {
        Self::new(
            (x / page.width).clamp(0.0, 1.0),
            (y / page.height).clamp(0.0, 1.0),
            ((x + width) / page.width).clamp(0.0, 1.0),
            ((y + height) / page.height).clamp(0.0, 1.0),
        )
    }

    fn dark_ratio(self, image: &image::RgbImage) -> f64 {
        dark_ratio_in_rect(image, self.x_min, self.y_min, self.x_max, self.y_max)
    }

    fn outside_dark_ratio(self, image: &image::RgbImage) -> f64 {
        dark_ratio_outside_rect(image, self.x_min, self.y_min, self.x_max, self.y_max)
    }

    fn dark_geometry(self, image: &image::RgbImage) -> Option<DarkGeometry> {
        dark_geometry_in_rect(image, self.x_min, self.y_min, self.x_max, self.y_max)
    }
}

const SUPPORTED_CONTROLS: &[SupportedControl] = &[
    SupportedControl {
        id: "composition.typography.text.size",
        value_kind: "number",
    },
    SupportedControl {
        id: "composition.typography.comment.size",
        value_kind: "number",
    },
    SupportedControl {
        id: "composition.typography.title.size",
        value_kind: "number",
    },
    SupportedControl {
        id: "composition.typography.pager.size",
        value_kind: "number",
    },
    SupportedControl {
        id: "composition.grid.center-gap",
        value_kind: "number",
    },
    SupportedControl {
        id: "composition.grid.row-offset",
        value_kind: "number",
    },
    SupportedControl {
        id: "composition.punctuation.inline-offset",
        value_kind: "x,y",
    },
    SupportedControl {
        id: "composition.punctuation.comment-inline-offset",
        value_kind: "x,y",
    },
    SupportedControl {
        id: "decorations.fish-tail.top-y",
        value_kind: "number",
    },
    SupportedControl {
        id: "decorations.fish-tail.bottom-y",
        value_kind: "number",
    },
];

#[derive(Debug, Clone, Deserialize)]
struct ScoringConfig {
    #[serde(default = "default_targets")]
    targets: HashMap<String, [f64; 2]>,
    #[serde(default)]
    weights: ScoringWeights,
}

#[derive(Debug, Clone, Deserialize)]
struct ScoringWeights {
    #[serde(default = "default_penalty_weight")]
    penalty: f64,
    #[serde(default = "default_change_cost_weight")]
    change_cost: f64,
    #[serde(default = "default_density_drift_weight")]
    density_drift: f64,
    #[serde(default = "default_center_drift_weight")]
    center_drift: f64,
    #[serde(default = "default_complexity_cost_weight")]
    complexity_cost: f64,
    #[serde(default = "default_balance_weight")]
    left_right_balance: f64,
    #[serde(default = "default_top_bottom_balance_weight")]
    top_bottom_balance: f64,
}

impl Default for ScoringWeights {
    fn default() -> Self {
        Self {
            penalty: default_penalty_weight(),
            change_cost: default_change_cost_weight(),
            density_drift: default_density_drift_weight(),
            center_drift: default_center_drift_weight(),
            complexity_cost: default_complexity_cost_weight(),
            left_right_balance: default_balance_weight(),
            top_bottom_balance: default_top_bottom_balance_weight(),
        }
    }
}

impl Default for ScoringConfig {
    fn default() -> Self {
        Self {
            targets: default_targets(),
            weights: ScoringWeights::default(),
        }
    }
}

fn default_targets() -> HashMap<String, [f64; 2]> {
    [
        ("page.dark-ratio", [0.045, 0.085]),
        ("center-spine.dark-ratio", [0.055, 0.09]),
        ("left-page.dark-ratio", [0.045, 0.085]),
        ("right-page.dark-ratio", [0.045, 0.085]),
        ("top-band.dark-ratio", [0.015, 0.09]),
        ("bottom-band.dark-ratio", [0.015, 0.09]),
        ("title-band.dark-ratio", [0.015, 0.12]),
        ("pager-band.dark-ratio", [0.0, 0.06]),
        ("text-area.dark-ratio", [0.045, 0.1]),
        ("border-band.dark-ratio", [0.01, 0.09]),
        ("density.balance.left-right", [0.0, 0.02]),
        ("density.balance.top-bottom", [0.0, 0.025]),
        ("title-band.center-x-offset", [0.0, 0.08]),
        ("ornament.anchor-offset.max", [0.0, 0.2]),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value))
    .collect()
}

fn default_penalty_weight() -> f64 {
    100.0
}
fn default_change_cost_weight() -> f64 {
    1.0
}
fn default_density_drift_weight() -> f64 {
    4.0
}
fn default_center_drift_weight() -> f64 {
    2.0
}
fn default_complexity_cost_weight() -> f64 {
    1.0
}
fn default_balance_weight() -> f64 {
    6.0
}
fn default_top_bottom_balance_weight() -> f64 {
    3.0
}

pub fn inspect_template(path: &Path) -> Result<HarnessInspection> {
    let package = TemplatePackage::load(path)?;
    let warnings = package.validate_package()?;
    let mut controls = Vec::new();
    let mut capabilities = vec![
        "template.inspect".to_string(),
        "sample.diagnose.image".to_string(),
        "render.project.sample".to_string(),
        "loop.execute.step".to_string(),
    ];

    controls.push(HarnessControl {
        id: "composition.typography.text.size".to_string(),
        kind: "scalar".to_string(),
        current: fmt_number(package.spec.typography.text.size),
        affects: vec!["text-density".to_string(), "page-rhythm".to_string()],
    });
    controls.push(HarnessControl {
        id: "composition.typography.comment.size".to_string(),
        kind: "scalar".to_string(),
        current: fmt_number(package.spec.typography.comment.size),
        affects: vec![
            "annotation-density".to_string(),
            "annotation-legibility".to_string(),
        ],
    });
    controls.push(HarnessControl {
        id: "composition.typography.title.size".to_string(),
        kind: "scalar".to_string(),
        current: fmt_number(package.spec.typography.title.size),
        affects: vec!["title-balance".to_string(), "spine-weight".to_string()],
    });
    controls.push(HarnessControl {
        id: "composition.typography.pager.size".to_string(),
        kind: "scalar".to_string(),
        current: fmt_number(package.spec.typography.pager.size),
        affects: vec!["pager-legibility".to_string(), "spine-weight".to_string()],
    });
    controls.push(HarnessControl {
        id: "composition.punctuation.inline-offset".to_string(),
        kind: "vector2".to_string(),
        current: format!(
            "{},{}",
            fmt_number(package.spec.punctuation.inline_x),
            fmt_number(package.spec.punctuation.inline_y)
        ),
        affects: vec!["punctuation-balance".to_string()],
    });
    controls.push(HarnessControl {
        id: "composition.punctuation.comment-inline-offset".to_string(),
        kind: "vector2".to_string(),
        current: format!(
            "{},{}",
            fmt_number(package.spec.punctuation.comment_inline_x),
            fmt_number(package.spec.punctuation.comment_inline_y)
        ),
        affects: vec![
            "annotation-density".to_string(),
            "punctuation-balance".to_string(),
        ],
    });

    if let Some(fish_tail) = &package.spec.decorations.fish_tail {
        controls.push(HarnessControl {
            id: "decorations.fish-tail.top-y".to_string(),
            kind: "scalar".to_string(),
            current: fmt_number(fish_tail.top_y),
            affects: vec!["center-spine-balance".to_string()],
        });
        controls.push(HarnessControl {
            id: "decorations.fish-tail.bottom-y".to_string(),
            kind: "scalar".to_string(),
            current: fmt_number(fish_tail.bottom_y),
            affects: vec!["center-spine-balance".to_string()],
        });
    }

    if let Some(plate) = &package.plate {
        let plan = LayoutPlan::from_plate(plate)?;
        if let Some(grid) = plan.text_grid() {
            controls.push(HarnessControl {
                id: "composition.grid.columns".to_string(),
                kind: "integer".to_string(),
                current: grid.columns.to_string(),
                affects: vec!["reading-rhythm".to_string(), "density".to_string()],
            });
            controls.push(HarnessControl {
                id: "composition.grid.center-gap".to_string(),
                kind: "scalar".to_string(),
                current: fmt_number(grid.center_gap),
                affects: vec!["spine-balance".to_string()],
            });
        }
        if let Some(frame) = plate.frames.iter().find(|frame| frame.id == "main-text") {
            controls.push(HarnessControl {
                id: "composition.grid.row-offset".to_string(),
                kind: "scalar".to_string(),
                current: fmt_number(frame.row_offset),
                affects: vec!["page-rhythm".to_string(), "grid-registration".to_string()],
            });
        }
        for layer in &plate.layers {
            controls.push(HarnessControl {
                id: format!("plate.layer.{}.position", layer.id),
                kind: "rect".to_string(),
                current: format!(
                    "{},{},{},{}",
                    fmt_number(layer.x),
                    fmt_number(layer.y),
                    layer
                        .width
                        .map(fmt_number)
                        .unwrap_or_else(|| "-".to_string()),
                    layer
                        .height
                        .map(fmt_number)
                        .unwrap_or_else(|| "-".to_string())
                ),
                affects: vec!["baseplate-balance".to_string()],
            });
        }
    } else {
        capabilities.retain(|capability| capability != "render.project.sample");
    }

    Ok(HarnessInspection {
        target: path.to_path_buf(),
        summary: package.summary(),
        controls,
        capabilities,
        warnings,
    })
}

pub fn diagnose_image(path: &Path) -> Result<ImageDiagnostic> {
    diagnose_image_with_scoring(path, &ScoringConfig::default())
}

pub fn diagnose_template_image(template_path: &Path, image_path: &Path) -> Result<ImageDiagnostic> {
    let scoring = load_scoring_config(template_path)?;
    diagnose_image_for_template(image_path, template_path, &scoring)
}

fn diagnose_image_with_scoring(path: &Path, scoring: &ScoringConfig) -> Result<ImageDiagnostic> {
    diagnose_image_with_regions(path, scoring, &DiagnosticRegions::generic())
}

fn diagnose_image_for_template(
    path: &Path,
    template_path: &Path,
    scoring: &ScoringConfig,
) -> Result<ImageDiagnostic> {
    let regions = DiagnosticRegions::from_template(template_path)
        .with_context(|| format!("读取模板诊断区域失败: {}", template_path.display()))?;
    diagnose_image_with_regions(path, scoring, &regions)
}

fn diagnose_image_with_regions(
    path: &Path,
    scoring: &ScoringConfig,
    regions: &DiagnosticRegions,
) -> Result<ImageDiagnostic> {
    let image = image::open(path).with_context(|| format!("读取样张失败: {}", path.display()))?;
    let (width, height) = image.dimensions();
    let rgb = image.to_rgb8();

    let page_dark = dark_ratio_in_rect(&rgb, 0.0, 0.0, 1.0, 1.0);
    let center_dark = dark_ratio_in_rect(&rgb, 0.45, 0.0, 0.55, 1.0);
    let left_dark = dark_ratio_in_rect(&rgb, 0.0, 0.0, 0.5, 1.0);
    let right_dark = dark_ratio_in_rect(&rgb, 0.5, 0.0, 1.0, 1.0);
    let top_dark = dark_ratio_in_rect(&rgb, 0.0, 0.0, 1.0, 0.15);
    let bottom_dark = dark_ratio_in_rect(&rgb, 0.0, 0.85, 1.0, 1.0);
    let title_dark = regions.title_band.dark_ratio(&rgb);
    let pager_dark = regions.pager_band.dark_ratio(&rgb);
    let text_area_dark = regions.text_area.dark_ratio(&rgb);
    let border_dark = regions.border_inner.outside_dark_ratio(&rgb);
    let left_right_balance = (left_dark - right_dark).abs();
    let top_bottom_balance = (top_dark - bottom_dark).abs();
    let title_geometry = regions.title_band.dark_geometry(&rgb);
    let pager_geometry = regions.pager_band.dark_geometry(&rgb);
    let ornament_geometries = regions
        .ornaments
        .iter()
        .map(|region| region.dark_geometry(&rgb))
        .collect::<Vec<_>>();
    let ornament_anchor_offset = ornament_geometries
        .iter()
        .flatten()
        .map(|geometry| center_offset(geometry.center_x, geometry.center_y))
        .fold(0.0, f64::max);
    let ornament_presence = ornament_geometries
        .iter()
        .flatten()
        .map(|geometry| geometry.dark_ratio)
        .reduce(f64::min)
        .unwrap_or(0.0);
    let mut measurements = vec![
        measurement_value("page.dark-ratio", page_dark),
        measurement_value("center-spine.dark-ratio", center_dark),
        measurement_value("left-page.dark-ratio", left_dark),
        measurement_value("right-page.dark-ratio", right_dark),
        measurement_value("top-band.dark-ratio", top_dark),
        measurement_value("bottom-band.dark-ratio", bottom_dark),
        measurement_value("title-band.dark-ratio", title_dark),
        measurement_value("pager-band.dark-ratio", pager_dark),
        measurement_value("text-area.dark-ratio", text_area_dark),
        measurement_value("border-band.dark-ratio", border_dark),
        measurement_value("density.balance.left-right", left_right_balance),
        measurement_value("density.balance.top-bottom", top_bottom_balance),
    ];
    if let Some(geometry) = title_geometry {
        measurements.push(measurement_value(
            "title-band.center-x-offset",
            (geometry.center_x - 0.5).abs(),
        ));
    }
    if let Some(geometry) = pager_geometry {
        measurements.push(measurement_value(
            "pager-band.center-x-offset",
            (geometry.center_x - 0.5).abs(),
        ));
        measurements.push(measurement_value(
            "pager-band.center-y-offset",
            (geometry.center_y - 0.5).abs(),
        ));
    }
    if !regions.ornaments.is_empty() {
        measurements.push(measurement_value(
            "ornament.anchor-offset.max",
            ornament_anchor_offset,
        ));
        measurements.push(measurement_value(
            "ornament.presence.min-dark-ratio",
            ornament_presence,
        ));
        if let Some(geometry) = ornament_geometries.first().copied().flatten() {
            measurements.push(measurement_value(
                "ornament.top.center-y",
                regions.ornaments[0].y_min
                    + geometry.center_y * (regions.ornaments[0].y_max - regions.ornaments[0].y_min),
            ));
        }
        if let (Some(region), Some(geometry)) = (
            regions.ornaments.get(1),
            ornament_geometries.get(1).copied().flatten(),
        ) {
            measurements.push(measurement_value(
                "ornament.bottom.center-y",
                region.y_min + geometry.center_y * (region.y_max - region.y_min),
            ));
        }
    }

    let mut issues = Vec::new();
    for measurement in &measurements {
        if let Some(target) = scoring.targets.get(&measurement.id) {
            if measurement.value < target[0] {
                issues.push(issue_for_measurement(
                    &measurement.id,
                    DiagnosticSeverity::Warning,
                    measurement.value,
                    target[0],
                    false,
                ));
            } else if measurement.value > target[1] {
                issues.push(issue_for_measurement(
                    &measurement.id,
                    DiagnosticSeverity::Warning,
                    measurement.value,
                    target[1],
                    true,
                ));
            }
        }
    }

    Ok(ImageDiagnostic {
        target: path.to_path_buf(),
        width,
        height,
        measurements,
        issues,
    })
}

pub fn suggest_patch(template_path: &Path, image_path: &Path) -> Result<PatchProposal> {
    let inspection = inspect_template(template_path)?;
    let scoring = load_scoring_config(template_path)?;
    let diagnostic = diagnose_image_for_template(image_path, template_path, &scoring)?;
    let center_dark = measurement(&diagnostic, "center-spine.dark-ratio").unwrap_or(0.0);
    let page_dark = measurement(&diagnostic, "page.dark-ratio").unwrap_or(0.0);
    let mut operations = Vec::new();
    let mut evidence = Vec::new();

    evidence.push(ProposalEvidence {
        source: diagnostic.target.display().to_string(),
        metric: "center-spine.dark-ratio".to_string(),
        value: center_dark,
        target: Some("<= 0.09".to_string()),
    });
    evidence.push(ProposalEvidence {
        source: diagnostic.target.display().to_string(),
        metric: "page.dark-ratio".to_string(),
        value: page_dark,
        target: Some("<= 0.085".to_string()),
    });

    if center_dark > 0.09 {
        if let Some(control) = control(&inspection, "composition.grid.center-gap") {
            let current = parse_scalar(&control.current).unwrap_or(120.0);
            operations.push(PatchOperation {
                control: control.id.clone(),
                action: PatchAction::Set,
                current: Some(control.current.clone()),
                proposed: fmt_number(current + 4.0),
                reason: "reduce center-spine visual weight with a conservative gap increase"
                    .to_string(),
            });
        }
    }

    if page_dark > 0.085 {
        if let Some(control) = control(&inspection, "composition.typography.text.size") {
            let current = parse_scalar(&control.current).unwrap_or(42.0);
            operations.push(PatchOperation {
                control: control.id.clone(),
                action: PatchAction::Set,
                current: Some(control.current.clone()),
                proposed: fmt_number((current - 1.0).max(1.0)),
                reason: "reduce page dark ratio with a one-step text size decrease".to_string(),
            });
        }
    }

    if operations.is_empty() {
        operations.push(PatchOperation {
            control: "sample-regression.baseline".to_string(),
            action: PatchAction::Set,
            current: None,
            proposed: "baseline".to_string(),
            reason: "diagnostic metrics are already inside the first-pass harness target ranges"
                .to_string(),
        });
    }

    let confidence = if diagnostic.issues.is_empty() {
        0.64
    } else {
        0.74
    };
    Ok(PatchProposal {
        id: "harness-proposal-visual-balance-001".to_string(),
        summary:
            "Conservative visual-balance proposal generated from template controls and sample diagnostics"
                .to_string(),
        confidence,
        operations,
        plate_toml: None,
        evidence,
    })
}

pub fn plan_loop(
    id: String,
    template: PathBuf,
    project: PathBuf,
    ai: Option<LoopAiConfig>,
    sample_image: Option<PathBuf>,
    reference_image: Option<PathBuf>,
    whole_book: bool,
    sample_pages: usize,
    render_from: usize,
    render_to: usize,
    test_pages: Option<usize>,
    max_iterations: usize,
) -> LoopRun {
    let template = absolutize(&template).unwrap_or(template);
    let project = absolutize(&project).unwrap_or(project);
    let sample_image = sample_image
        .as_ref()
        .and_then(|path| absolutize(path).ok())
        .or(sample_image);
    let reference_image = reference_image
        .as_ref()
        .and_then(|path| absolutize(path).ok())
        .or(reference_image);
    let iterations = (0..max_iterations)
        .map(|index| LoopIteration {
            index: index + 1,
            state: LoopIterationState::Planned,
            diagnostic: None,
            book_diagnostic: None,
            proposal: None,
            candidate_diagnostic: None,
            candidate_book_diagnostic: None,
            candidate_template: None,
            candidate_project: None,
            candidate_image: None,
            decision: LoopDecision {
                accepted: false,
                reason: "planned; no proposal evaluated yet".to_string(),
            },
            structural_diff: None,
        })
        .collect::<Vec<_>>();
    LoopRun {
        id,
        status: LoopStatus::Planned,
        working_template: template.clone(),
        working_project: project.clone(),
        template,
        project,
        ai,
        whole_book,
        sample_pages: sample_pages.max(1),
        sample_image,
        reference_image,
        sample_images: Vec::new(),
        render_from,
        render_to,
        test_pages,
        iterations,
    }
}

pub fn load_loop_run(path: &Path) -> Result<LoopRun> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("读取 loop run 失败: {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("解析 loop run 失败: {}", path.display()))
}

pub fn save_loop_run(path: &Path, run: &LoopRun, pretty: bool) -> Result<()> {
    write_json(path, run, pretty)
}

pub fn execute_loop_step(loop_path: &Path) -> Result<LoopRun> {
    execute_loop_step_with_proposal(loop_path, None)
}

/// Execute the next planned iteration.
///
/// When `proposal` is given, the proposal JSON is used instead of calling a
/// provider. This keeps the evaluation, rendering and acceptance machinery
/// identical for offline proposals (an external model, a human, or a test).
pub fn execute_loop_step_with_proposal(
    loop_path: &Path,
    proposal: Option<&Path>,
) -> Result<LoopRun> {
    let loop_path = absolutize(loop_path)?;
    let mut run = load_loop_run(&loop_path)?;
    let loop_dir = loop_path
        .parent()
        .context("loop.json must be stored inside a loop directory")?;
    let next_index = run
        .iterations
        .iter()
        .position(|iteration| matches!(iteration.state, LoopIterationState::Planned))
        .context("loop run has no planned iterations left")?;
    let iteration_number = run.iterations[next_index].index;
    let iter_dir = loop_dir.join(format!("iter-{iteration_number:03}"));
    fs::create_dir_all(&iter_dir)
        .with_context(|| format!("创建 loop iteration 目录失败: {}", iter_dir.display()))?;

    run.status = LoopStatus::Running;

    let scoring = load_scoring_config(&run.working_template)?;
    let inspection = inspect_template(&run.working_template)?;
    write_json(&iter_dir.join("inspect.json"), &inspection, true)?;
    let before_book = if run.whole_book {
        let baseline_dir = iter_dir.join("baseline-book");
        fs::create_dir_all(&baseline_dir)
            .with_context(|| format!("创建整书基线目录失败: {}", baseline_dir.display()))?;
        Some(evaluate_working_book(
            &run,
            &baseline_dir,
            &run.working_template,
            &run.working_project,
            &scoring,
        )?)
    } else {
        None
    };
    let baseline_image = if let Some(book) = &before_book {
        book.pages
            .iter()
            .find(|page| page.page == book.worst_page)
            .or_else(|| book.pages.first())
            .map(|page| page.image.clone())
            .context("整书诊断没有生成样张")?
    } else {
        resolve_baseline_image(&run, loop_dir)?
    };
    let before = before_book
        .as_ref()
        .map(|book| book.aggregate.clone())
        .unwrap_or(diagnose_image_for_template(
            &baseline_image,
            &run.working_template,
            &scoring,
        )?);
    write_json(&iter_dir.join("diagnose-before.json"), &before, true)?;
    if let Some(book) = &before_book {
        write_json(&iter_dir.join("book-diagnose-before.json"), book, true)?;
    }

    if diagnostic_is_acceptable(&before, &scoring)
        && before_book
            .as_ref()
            .is_none_or(|book| book.max_penalty <= 0.0)
    {
        let proposal = baseline_proposal(&before);
        write_json(&iter_dir.join("proposal.json"), &proposal, true)?;
        let iteration = run
            .iterations
            .get_mut(next_index)
            .context("planned iteration disappeared during execution")?;
        iteration.state = LoopIterationState::Evaluated;
        iteration.diagnostic = Some(before.clone());
        iteration.book_diagnostic = before_book.clone();
        iteration.proposal = Some(proposal);
        iteration.decision = LoopDecision {
            accepted: true,
            reason: "baseline already satisfies harness targets; loop stopped before AI proposal"
                .to_string(),
        };
        run.status = LoopStatus::Complete;
        save_loop_run(&loop_path, &run, true)?;
        return Ok(run);
    }

    let vision_images = prepare_loop_vision(&run, &iter_dir, &baseline_image)?;

    let proposals = if let Some(proposal_path) = proposal {
        if run.ai.is_some() {
            write_loop_prompt(
                &run,
                &iter_dir,
                &inspection,
                &before,
                before_book.as_ref(),
                next_index,
                vision_images.as_ref(),
                &scoring,
            )?;
            write_json(
                &iter_dir.join("external-proposal.json"),
                &json!({
                    "mode": "external-proposal",
                    "prompt": "ai-prompt.txt",
                    "image": vision_images.as_ref().map(|_| "ai-image.jpg"),
                    "reference": vision_images
                        .as_ref()
                        .and_then(|images| images.reference.as_ref())
                        .map(|_| "ai-reference.jpg"),
                    "proposal_file": proposal_path.display().to_string(),
                }),
                true,
            )?;
        }
        let proposal_text = fs::read_to_string(proposal_path)
            .with_context(|| format!("读取提案文件失败: {}", proposal_path.display()))?;
        let proposals = parse_ai_proposals(&proposal_text, &inspection, &before)?;
        write_json(
            &iter_dir.join("proposal-input.json"),
            &json!({
                "source": "file",
                "path": proposal_path.display().to_string(),
                "proposals": proposals,
            }),
            true,
        )?;
        proposals
    } else if let Some(ai_config) = run.ai.clone() {
        let prompt = write_loop_prompt(
            &run,
            &iter_dir,
            &inspection,
            &before,
            before_book.as_ref(),
            next_index,
            vision_images.as_ref(),
            &scoring,
        )?;
        let response = request_ai_loop_proposal(
            &ai_config,
            &prompt,
            vision_images.as_ref().map(|images| &images.render),
            vision_images
                .as_ref()
                .and_then(|images| images.reference.as_ref()),
        )?;
        write_json(&iter_dir.join("ai-response.json"), &response, true)?;
        match parse_ai_proposals(&response.text, &inspection, &before) {
            Ok(proposals) => proposals,
            Err(first_error) => {
                let repair_prompt = build_repair_prompt(&prompt, &response.text, &first_error);
                fs::write(iter_dir.join("ai-repair-prompt.txt"), &repair_prompt)
                    .with_context(|| format!("写入 AI 修复 prompt 失败: {}", iter_dir.display()))?;
                let repaired = request_ai_loop_proposal(
                    &ai_config,
                    &repair_prompt,
                    vision_images.as_ref().map(|images| &images.render),
                    vision_images
                        .as_ref()
                        .and_then(|images| images.reference.as_ref()),
                )?;
                write_json(&iter_dir.join("ai-response-repair.json"), &repaired, true)?;
                match parse_ai_proposals(&repaired.text, &inspection, &before) {
                    Ok(proposals) => proposals,
                    Err(second_error) => {
                        write_json(
                            &iter_dir.join("ai-parse-error.json"),
                            &json!({
                                "first_error": format!("{first_error:#}"),
                                "second_error": format!("{second_error:#}"),
                                "first_response_chars": response.text.chars().count(),
                                "repair_response_chars": repaired.text.chars().count(),
                            }),
                            true,
                        )?;
                        let iteration = run
                            .iterations
                            .get_mut(next_index)
                            .context("planned iteration disappeared during execution")?;
                        iteration.state = LoopIterationState::Evaluated;
                        iteration.diagnostic = Some(before.clone());
                        iteration.book_diagnostic = before_book.clone();
                        iteration.decision = LoopDecision {
                            accepted: false,
                            reason: format!(
                                "AI response could not be parsed after one repair attempt: {second_error:#}"
                            ),
                        };
                        run.status = LoopStatus::Blocked;
                        save_loop_run(&loop_path, &run, true)?;
                        return Ok(run);
                    }
                }
            }
        }
    } else {
        vec![suggest_patch(&run.working_template, &baseline_image)?]
    };
    write_json(
        &iter_dir.join("proposal-set.json"),
        &PatchProposalSet {
            proposals: proposals.clone(),
        },
        true,
    )?;
    if proposals.is_empty() {
        let iteration = run
            .iterations
            .get_mut(next_index)
            .context("planned iteration disappeared during execution")?;
        iteration.state = LoopIterationState::Evaluated;
        iteration.diagnostic = Some(before.clone());
        iteration.book_diagnostic = before_book.clone();
        iteration.decision = LoopDecision {
            accepted: false,
            reason:
                "AI returned no proposals; the baseline is retained and the loop cannot continue"
                    .to_string(),
        };
        run.status = LoopStatus::Blocked;
        save_loop_run(&loop_path, &run, true)?;
        return Ok(run);
    }
    let proposal = proposals
        .first()
        .cloned()
        .context("proposal set was empty after parsing")?;

    if !proposals.iter().any(has_actionable_operations) {
        let iteration = run
            .iterations
            .get_mut(next_index)
            .context("planned iteration disappeared during execution")?;
        iteration.state = LoopIterationState::Evaluated;
        iteration.diagnostic = Some(before.clone());
        iteration.book_diagnostic = before_book.clone();
        iteration.proposal = Some(proposal);
        iteration.decision = LoopDecision {
            accepted: true,
            reason: "baseline already satisfies current harness targets; no patch applied"
                .to_string(),
        };
        run.status = LoopStatus::Complete;
        save_loop_run(&loop_path, &run, true)?;
        return Ok(run);
    }

    let mut evaluations = Vec::new();
    let mut candidate_errors = Vec::new();
    for (proposal_idx, proposal) in proposals.iter().enumerate() {
        if !has_actionable_operations(proposal) || proposal_was_rejected(&run, next_index, proposal)
        {
            continue;
        }
        let candidate_dir = if proposals.len() == 1 {
            iter_dir.clone()
        } else {
            iter_dir.join(format!("candidate-{:03}", proposal_idx + 1))
        };
        fs::create_dir_all(&candidate_dir)
            .with_context(|| format!("创建候选输出目录失败: {}", candidate_dir.display()))?;
        write_json(&candidate_dir.join("proposal.json"), proposal, true)?;
        match evaluate_candidate_proposal(&run, proposal, &candidate_dir, &before, &scoring) {
            Ok(evaluation) => {
                write_json(
                    &candidate_dir.join("diagnose-after.json"),
                    &evaluation.diagnostic,
                    true,
                )?;
                if let Some(book) = &evaluation.book_diagnostic {
                    write_json(&candidate_dir.join("book-diagnose-after.json"), book, true)?;
                }
                evaluations.push(evaluation);
            }
            Err(error) => {
                candidate_errors.push(json!({
                    "index": proposal_idx + 1,
                    "proposal": proposal.id,
                    "structural": proposal.plate_toml.is_some(),
                    "error": format!("{error:#}"),
                }));
            }
        }
    }

    if !candidate_errors.is_empty() {
        write_json(
            &iter_dir.join("candidate-errors.json"),
            &candidate_errors,
            true,
        )?;
    }

    if evaluations.is_empty() {
        let iteration = run
            .iterations
            .get_mut(next_index)
            .context("planned iteration disappeared during execution")?;
        iteration.state = LoopIterationState::Evaluated;
        iteration.diagnostic = Some(before.clone());
        iteration.book_diagnostic = before_book.clone();
        iteration.proposal = Some(proposal);
        let reason = if candidate_errors.is_empty() {
            "all actionable proposals were repeated, unsupported, or empty; loop is blocked until the search strategy expands".to_string()
        } else {
            format!(
                "all {} candidate proposal(s) failed before scoring; first error: {}",
                candidate_errors.len(),
                candidate_errors
                    .first()
                    .and_then(|error| error.get("error"))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error")
            )
        };
        iteration.decision = LoopDecision {
            accepted: false,
            reason,
        };
        run.status = LoopStatus::Blocked;
        save_loop_run(&loop_path, &run, true)?;
        return Ok(run);
    }

    evaluations.sort_by(|left, right| left.score.total_cmp(&right.score));
    write_json(&iter_dir.join("candidate-ranking.json"), &evaluations, true)?;
    let best = evaluations
        .into_iter()
        .next()
        .context("candidate evaluations disappeared")?;
    write_json(&iter_dir.join("proposal.json"), &best.proposal, true)?;
    write_json(
        &iter_dir.join("diagnose-after.json"),
        &best.diagnostic,
        true,
    )?;

    let accepted = candidate_is_acceptable(&before, before_book.as_ref(), &best, &scoring);
    let reason = if let (Some(before_book), Some(after_book)) =
        (before_book.as_ref(), best.book_diagnostic.as_ref())
    {
        format!(
            "whole-book objective {} -> {}, mean penalty {} -> {}, worst-page penalty {} (page {}) -> {} (page {}), score {}",
            fmt_number(book_objective(before_book)),
            fmt_number(book_objective(after_book)),
            fmt_number(before_book.mean_penalty),
            fmt_number(after_book.mean_penalty),
            fmt_number(before_book.max_penalty),
            before_book.worst_page,
            fmt_number(after_book.max_penalty),
            after_book.worst_page,
            fmt_number(best.score),
        )
    } else {
        format!(
            "center-spine.dark-ratio {} -> {}, page.dark-ratio {} -> {}, penalty {} -> {}, score {}",
            fmt_number(measurement(&before, "center-spine.dark-ratio").unwrap_or(0.0)),
            fmt_number(measurement(&best.diagnostic, "center-spine.dark-ratio").unwrap_or(0.0)),
            fmt_number(measurement(&before, "page.dark-ratio").unwrap_or(0.0)),
            fmt_number(measurement(&best.diagnostic, "page.dark-ratio").unwrap_or(0.0)),
            fmt_number(diagnostic_penalty(&before, &scoring)),
            fmt_number(best.penalty),
            fmt_number(best.score),
        )
    };

    let structural_diff = best.proposal.plate_toml.as_ref().map(|new_plate| {
        let old_plate =
            fs::read_to_string(run.working_template.join("plate.toml")).unwrap_or_default();
        plate_diff(&old_plate, new_plate)
    });

    let iteration = run
        .iterations
        .get_mut(next_index)
        .context("planned iteration disappeared during execution")?;
    iteration.state = LoopIterationState::Evaluated;
    iteration.diagnostic = Some(before.clone());
    iteration.book_diagnostic = before_book;
    iteration.proposal = Some(best.proposal.clone());
    iteration.candidate_diagnostic = Some(best.diagnostic.clone());
    iteration.candidate_book_diagnostic = best.book_diagnostic.clone();
    iteration.candidate_template = Some(best.template.clone());
    iteration.candidate_project = Some(best.project.clone());
    iteration.candidate_image = Some(best.image.clone());
    iteration.decision = LoopDecision { accepted, reason };
    iteration.structural_diff = structural_diff;

    if accepted {
        run.working_template = best.template;
        run.working_project = best.project;
        run.sample_image = Some(best.image);
        run.sample_images = best.images;
    }

    if run
        .iterations
        .iter()
        .skip(next_index + 1)
        .any(|iteration| matches!(iteration.state, LoopIterationState::Planned))
    {
        run.status = LoopStatus::Running;
    } else {
        run.status = LoopStatus::Complete;
    }

    save_loop_run(&loop_path, &run, true)?;
    Ok(run)
}

pub fn execute_loop(loop_path: &Path) -> Result<LoopRun> {
    loop {
        let run = load_loop_run(loop_path)?;
        if matches!(run.status, LoopStatus::Complete | LoopStatus::Blocked)
            || !run
                .iterations
                .iter()
                .any(|iteration| matches!(iteration.state, LoopIterationState::Planned))
        {
            return Ok(run);
        }
        execute_loop_step(loop_path)?;
    }
}

/// Human-readable diff between two plate.toml texts: changed scalars, moved or
/// resized frames/layers (matched by id), added/removed entries.
pub fn plate_diff(before: &str, after: &str) -> Vec<String> {
    let before: toml::Value = match toml::from_str(before) {
        Ok(value) => value,
        Err(error) => return vec![format!("before plate was not valid TOML: {error}")],
    };
    let after: toml::Value = match toml::from_str(after) {
        Ok(value) => value,
        Err(error) => return vec![format!("after plate was not valid TOML: {error}")],
    };
    let mut changes = Vec::new();
    diff_toml_value("", &before, &after, &mut changes);
    if changes.is_empty() {
        changes.push("no changes".to_string());
    }
    changes.truncate(40);
    changes
}

fn diff_toml_value(path: &str, before: &toml::Value, after: &toml::Value, out: &mut Vec<String>) {
    use toml::Value;
    if before == after {
        return;
    }
    match (before, after) {
        (Value::Table(before), Value::Table(after)) => {
            for (key, before_value) in before {
                if path == "plate" && matches!(key.as_str(), "id" | "name" | "version") {
                    continue;
                }
                let child = join_path(path, key);
                match after.get(key) {
                    Some(after_value) => diff_toml_value(&child, before_value, after_value, out),
                    None => out.push(format!("{child}: removed")),
                }
            }
            for key in after.keys() {
                if !before.contains_key(key) {
                    out.push(format!("{}: added", join_path(path, key)));
                }
            }
        }
        (Value::Array(before), Value::Array(after)) => {
            let ids = |values: &[Value]| {
                values
                    .iter()
                    .filter_map(|value| value.get("id").and_then(Value::as_str).map(str::to_string))
                    .collect::<Vec<_>>()
            };
            let before_ids = ids(before);
            let after_ids = ids(after);
            if before_ids.len() == before.len() && after_ids.len() == after.len() {
                for (item, id) in before.iter().zip(before_ids.iter()) {
                    if let Some(other) = after
                        .iter()
                        .find(|value| value.get("id").and_then(Value::as_str) == Some(id.as_str()))
                    {
                        diff_toml_value(&format!("{path}[{id}]"), item, other, out);
                    } else {
                        out.push(format!("{path}[{id}]: removed"));
                    }
                }
                for id in &after_ids {
                    if !before_ids.contains(id) {
                        out.push(format!("{path}[{id}]: added"));
                    }
                }
            } else {
                out.push(format!(
                    "{path}: {} entries -> {}",
                    before.len(),
                    after.len()
                ));
            }
        }
        _ => out.push(format!(
            "{path}: {} -> {}",
            format_toml_value(before),
            format_toml_value(after)
        )),
    }
}

fn join_path(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn format_toml_value(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => text.clone(),
        toml::Value::Integer(number) => number.to_string(),
        toml::Value::Float(number) => fmt_number(*number),
        toml::Value::Boolean(flag) => flag.to_string(),
        toml::Value::Datetime(stamp) => stamp.to_string(),
        other => format!("{other:?}"),
    }
}

fn loop_state_label(state: LoopIterationState) -> &'static str {
    match state {
        LoopIterationState::Planned => "planned",
        LoopIterationState::Diagnosed => "diagnosed",
        LoopIterationState::Proposed => "proposed",
        LoopIterationState::Rendered => "rendered",
        LoopIterationState::Evaluated => "evaluated",
    }
}

fn loop_status_label(status: LoopStatus) -> &'static str {
    match status {
        LoopStatus::Planned => "planned",
        LoopStatus::Running => "running",
        LoopStatus::Complete => "complete",
        LoopStatus::Blocked => "blocked",
    }
}

/// Candidate rows from `<loop_dir>/iter-NNN/candidate-ranking.json`, summarized
/// for the report (id, penalty, score, whether the proposal was structural).
fn candidate_ranking_values(loop_path: &Path, index: usize) -> Vec<Value> {
    let path = loop_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("iter-{index:03}"))
        .join("candidate-ranking.json");
    let Ok(text) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(rows) = serde_json::from_str::<Vec<Value>>(&text) else {
        return Vec::new();
    };
    rows.into_iter()
        .map(|row| {
            let proposal = row.get("proposal");
            json!({
                "proposal": proposal.and_then(|value| value.get("id")).cloned().unwrap_or(Value::Null),
                "structural": proposal
                    .and_then(|value| value.get("plate_toml"))
                    .map(|value| !value.is_null())
                    .unwrap_or(false),
                "penalty": row.get("penalty").cloned().unwrap_or(Value::Null),
                "score": row.get("score").cloned().unwrap_or(Value::Null),
                "image": row.get("image").cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}

fn metric_pair(
    before: Option<&ImageDiagnostic>,
    after: Option<&ImageDiagnostic>,
    id: &str,
) -> Value {
    match (
        before.and_then(|diagnostic| measurement(diagnostic, id)),
        after.and_then(|diagnostic| measurement(diagnostic, id)),
    ) {
        (Some(before), Some(after)) => json!([before, after]),
        _ => Value::Null,
    }
}

/// Machine-readable summary of a loop run: decisions, proposals and the
/// before/after metrics that drove them.
pub fn loop_report_json(loop_path: &Path) -> Result<Value> {
    let run = load_loop_run(loop_path)?;
    let provider = run
        .ai
        .as_ref()
        .map(|ai| format!("{:?}", ai.provider).to_lowercase());
    let iterations = run
        .iterations
        .iter()
        .map(|iteration| {
            let proposal = iteration.proposal.as_ref().map(|proposal| {
                json!({
                    "id": proposal.id,
                    "summary": proposal.summary,
                    "confidence": proposal.confidence,
                    "structural": proposal.plate_toml.is_some(),
                    "operations": proposal.operations.iter().map(|operation| json!({
                        "control": operation.control,
                        "proposed": operation.proposed,
                    })).collect::<Vec<_>>(),
                })
            });
            json!({
                "index": iteration.index,
                "state": loop_state_label(iteration.state),
                "accepted": iteration.decision.accepted,
                "reason": iteration.decision.reason,
                "proposal": proposal,
                "metrics": {
                    "page.dark-ratio": metric_pair(iteration.diagnostic.as_ref(), iteration.candidate_diagnostic.as_ref(), "page.dark-ratio"),
                    "text-area.dark-ratio": metric_pair(iteration.diagnostic.as_ref(), iteration.candidate_diagnostic.as_ref(), "text-area.dark-ratio"),
                    "center-spine.dark-ratio": metric_pair(iteration.diagnostic.as_ref(), iteration.candidate_diagnostic.as_ref(), "center-spine.dark-ratio"),
                    "title-band.center-x-offset": metric_pair(iteration.diagnostic.as_ref(), iteration.candidate_diagnostic.as_ref(), "title-band.center-x-offset"),
                },
                "candidate_image": iteration.candidate_image.as_ref().map(|path| path.display().to_string()),
                "candidate_template": iteration.candidate_template.as_ref().map(|path| path.display().to_string()),
                "structural_diff": iteration.structural_diff,
                "candidates": candidate_ranking_values(loop_path, iteration.index),
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "id": run.id,
        "status": loop_status_label(run.status),
        "template": run.template.display().to_string(),
        "project": run.project.display().to_string(),
        "provider": provider,
        "vision": run.ai.as_ref().is_some_and(|ai| ai.vision),
        "reference": run.reference_image.as_ref().map(|path| path.display().to_string()),
        "iterations": iterations,
    }))
}

/// Human-readable Markdown report for a loop run.
pub fn loop_report_markdown(loop_path: &Path) -> Result<String> {
    let run = load_loop_run(loop_path)?;
    let mut out = String::new();
    out.push_str(&format!("# Loop report: {}\n\n", run.id));
    out.push_str(&format!("- status: `{}`\n", loop_status_label(run.status)));
    out.push_str(&format!("- template: `{}`\n", run.template.display()));
    out.push_str(&format!("- project: `{}`\n", run.project.display()));
    if let Some(ai) = &run.ai {
        out.push_str(&format!(
            "- provider: `{:?}`, model: `{}`, vision: {}, temperature: {}\n",
            ai.provider,
            ai.model.as_deref().unwrap_or("(default)"),
            ai.vision,
            fmt_number(ai.temperature)
        ));
    }
    if let Some(reference) = &run.reference_image {
        out.push_str(&format!("- reference: `{}`\n", reference.display()));
    }
    let accepted = run
        .iterations
        .iter()
        .filter(|iteration| iteration.decision.accepted)
        .count();
    out.push_str(&format!(
        "- accepted iterations: {accepted} / {}\n\n",
        run.iterations.len()
    ));
    for iteration in &run.iterations {
        let verdict = if iteration.decision.accepted {
            "accepted"
        } else {
            "not accepted"
        };
        out.push_str(&format!(
            "## Iteration {} — {} ({})\n\n",
            iteration.index,
            loop_state_label(iteration.state),
            verdict
        ));
        if let Some(proposal) = &iteration.proposal {
            out.push_str(&format!(
                "- proposal: `{}` — {} (confidence {})\n",
                proposal.id,
                proposal.summary,
                fmt_number(proposal.confidence)
            ));
            if proposal.plate_toml.is_some() {
                out.push_str("- structural proposal (`plate_toml`)\n");
            }
            for operation in &proposal.operations {
                out.push_str(&format!(
                    "- operation: `{}` = `{}`\n",
                    operation.control, operation.proposed
                ));
            }
        }
        if let Some(changes) = &iteration.structural_diff {
            out.push_str("- structural changes:\n");
            for change in changes {
                out.push_str(&format!("  - `{change}`\n"));
            }
        }
        let candidates = candidate_ranking_values(loop_path, iteration.index);
        if !candidates.is_empty() {
            let selected = iteration
                .proposal
                .as_ref()
                .map(|proposal| proposal.id.as_str());
            out.push_str(&format!("- candidates evaluated: {}\n", candidates.len()));
            for candidate in &candidates {
                let id = candidate["proposal"].as_str().unwrap_or("?");
                let penalty = candidate["penalty"].as_f64().unwrap_or(0.0);
                let score = candidate["score"].as_f64().unwrap_or(0.0);
                let structural = candidate["structural"].as_bool().unwrap_or(false);
                let marker = if Some(id) == selected {
                    " (selected)"
                } else {
                    ""
                };
                out.push_str(&format!(
                    "  - `{id}` — penalty {}, score {} (structural: {structural}){marker}\n",
                    fmt_number(penalty),
                    fmt_number(score),
                ));
            }
        }
        out.push_str(&format!("- decision: {}\n", iteration.decision.reason));
        for id in [
            "page.dark-ratio",
            "center-spine.dark-ratio",
            "text-area.dark-ratio",
            "title-band.center-x-offset",
        ] {
            let before = iteration
                .diagnostic
                .as_ref()
                .and_then(|diagnostic| measurement(diagnostic, id));
            let after = iteration
                .candidate_diagnostic
                .as_ref()
                .and_then(|diagnostic| measurement(diagnostic, id));
            if let (Some(before), Some(after)) = (before, after) {
                out.push_str(&format!(
                    "- {id}: {} → {}\n",
                    fmt_number(before),
                    fmt_number(after)
                ));
            }
        }
        if let Some(image) = &iteration.candidate_image {
            out.push_str(&format!("- candidate page: `{}`\n", image.display()));
        }
        out.push('\n');
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize)]
pub struct PromoteReport {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub backup: Option<PathBuf>,
    pub files: usize,
    pub template_id: String,
    pub accepted_iteration: Option<usize>,
    pub decision: Option<String>,
    pub warnings: Vec<String>,
    pub dry_run: bool,
    /// Scoring snapshot written after promote when `--calibrate` was used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calibration: Option<CalibrationReport>,
}

/// Copy the accepted candidate template of a loop run back into a template
/// package.
///
/// The destination (default: the loop's original template) is validated before
/// anything is written. When it already exists, it is moved — never deleted —
/// into `<repo>/.to_delete/promote-<timestamp>/<name>` first, so the previous
/// design stays recoverable. `dry_run` reports the plan without touching disk.
pub fn promote_loop_run(
    loop_path: &Path,
    destination: Option<&Path>,
    force: bool,
    dry_run: bool,
    calibrate: bool,
) -> Result<PromoteReport> {
    let loop_path = absolutize(loop_path)?;
    let run = load_loop_run(&loop_path)?;
    let source = absolutize(&run.working_template)?;
    let source_package = TemplatePackage::load(&source)
        .with_context(|| format!("加载被接受的候选模板失败: {}", source.display()))?;
    source_package
        .validate_package()
        .with_context(|| "被接受的候选模板未通过模板校验")?;

    let original = absolutize(&run.template)?;
    let same_as_original = source == original
        || (fs::canonicalize(&source).ok().is_some()
            && fs::canonicalize(&source).ok() == fs::canonicalize(&original).ok());
    let accepted =
        run.iterations.iter().rev().find(|iteration| {
            iteration.decision.accepted && iteration.candidate_template.is_some()
        });
    let Some(accepted) = accepted else {
        bail!(
            "loop has no accepted candidate iteration; promote needs an accepted iteration first"
        );
    };
    if same_as_original {
        bail!("accepted template is already the loop's original template; nothing to promote");
    }

    let destination = match destination {
        Some(path) => absolutize(path)?,
        None => original.clone(),
    };
    if destination == source {
        bail!(
            "source and destination are the same directory: {}",
            source.display()
        );
    }
    let destination_non_empty = destination.is_dir()
        && fs::read_dir(&destination)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false);
    if destination_non_empty && !force && !dry_run {
        bail!(
            "destination template already exists: {}; re-run with --force to back it up into .to_delete/ and replace it",
            destination.display()
        );
    }

    let files = count_files(&source)?;
    let template_id = source_package.spec.template.id.clone();
    let backup = if destination_non_empty {
        Some(promote_backup_path(&destination))
    } else {
        None
    };
    let decision = Some(accepted.decision.reason.clone());

    if dry_run {
        return Ok(PromoteReport {
            source,
            destination,
            backup,
            files,
            template_id,
            accepted_iteration: Some(accepted.index),
            decision,
            warnings: source_package.validate_package()?,
            dry_run: true,
            calibration: None,
        });
    }

    if let Some(backup) = &backup {
        if let Some(parent) = backup.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("创建备份目录失败: {}", parent.display()))?;
        }
        fs::rename(&destination, backup).with_context(|| {
            format!(
                "备份旧模板失败（请手动把 {} 移到 {} 后重试）",
                destination.display(),
                backup.display()
            )
        })?;
    }
    copy_dir_recursive(&source, &destination)?;
    let promoted = TemplatePackage::load(&destination)
        .with_context(|| format!("加载提升后的模板失败: {}", destination.display()))?;
    let warnings = promoted.validate_package()?;
    let calibration = if calibrate {
        let image = accepted
            .candidate_image
            .as_ref()
            .context("--calibrate 需要被接受迭代的候选渲染图 candidate_image")?;
        Some(calibrate_template_scoring(
            &destination,
            image,
            None,
            0.12,
            0.003,
            false,
        )?)
    } else {
        None
    };
    Ok(PromoteReport {
        source,
        destination,
        backup,
        files,
        template_id,
        accepted_iteration: Some(accepted.index),
        decision,
        warnings,
        dry_run: false,
        calibration,
    })
}

fn promote_backup_path(destination: &Path) -> PathBuf {
    let root = find_repo_root(destination).unwrap_or_else(|| {
        destination
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    });
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("template");
    root.join(".to_delete")
        .join(format!("promote-{stamp}"))
        .join(name)
}

fn find_repo_root(start: &Path) -> Option<PathBuf> {
    let mut current = Some(start);
    while let Some(path) = current {
        if path.join(".git").exists() || path.join("Cargo.toml").is_file() {
            return Some(path.to_path_buf());
        }
        current = path.parent();
    }
    None
}

fn count_files(path: &Path) -> Result<usize> {
    let mut count = 0;
    for entry in fs::read_dir(path).with_context(|| format!("读取目录失败: {}", path.display()))?
    {
        let entry = entry?;
        let entry_path = entry.path();
        if entry_path.is_dir() {
            count += count_files(&entry_path)?;
        } else {
            count += 1;
        }
    }
    Ok(count)
}

#[derive(Debug, Clone, Serialize)]
pub struct CalibrationReport {
    pub template: PathBuf,
    pub reference: PathBuf,
    pub output: PathBuf,
    pub tolerance: f64,
    pub absolute_tolerance: f64,
    pub targets: BTreeMap<String, [f64; 2]>,
    pub issues_before: Vec<String>,
    pub issues_after: Vec<String>,
    pub dry_run: bool,
}

/// Derive `scoring.toml` targets from a reference render.
///
/// The reference must be a *rendered sample of the template that represents the
/// desired look* (e.g. a human-approved layout). Targets are the measured values
/// ± `tolerance` (with an absolute floor), so the harness accepts that look and
/// flags drift away from it. Existing target keys and weights are preserved.
pub fn calibrate_template_scoring(
    template_path: &Path,
    reference_image: &Path,
    out: Option<&Path>,
    tolerance: f64,
    absolute_tolerance: f64,
    dry_run: bool,
) -> Result<CalibrationReport> {
    if !(0.0..=1.0).contains(&tolerance) {
        bail!("tolerance must be between 0 and 1");
    }
    if absolute_tolerance < 0.0 {
        bail!("absolute tolerance must be >= 0");
    }
    let template_path = absolutize(template_path)?;
    let reference_image = absolutize(reference_image)?;
    let package = TemplatePackage::load(&template_path)?;
    package.validate_package()?;
    let scoring = load_scoring_config(&template_path)?;
    let diagnostic = diagnose_image_for_template(&reference_image, &template_path, &scoring)?;
    if diagnostic.measurements.is_empty() {
        bail!("参考渲染没有产生任何测量值: {}", reference_image.display());
    }
    let mut keys: Vec<String> = scoring.targets.keys().cloned().collect();
    keys.sort();
    let targets = calibrated_targets(
        &diagnostic.measurements,
        keys.iter().map(String::as_str),
        tolerance,
        absolute_tolerance,
    );
    if targets.is_empty() {
        bail!("没有任何目标指标匹配诊断测量值");
    }
    let calibrated = ScoringConfig {
        targets: targets
            .iter()
            .map(|(key, value)| (key.clone(), *value))
            .collect(),
        weights: scoring.weights.clone(),
    };
    let after = diagnose_image_for_template(&reference_image, &template_path, &calibrated)?;
    let output = match out {
        Some(path) => absolutize(path)?,
        None => template_path.join("scoring.toml"),
    };

    if !dry_run {
        if output.exists() {
            let backup = calibration_backup_path(&output);
            if let Some(parent) = backup.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("创建校准备份目录失败: {}", parent.display()))?;
            }
            fs::copy(&output, &backup).with_context(|| {
                format!(
                    "备份旧评分文件失败: {} -> {}",
                    output.display(),
                    backup.display()
                )
            })?;
        }
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("创建评分输出目录失败: {}", parent.display()))?;
        }
        let label = format!(
            "{} ({})",
            package.spec.template.name, package.spec.template.id
        );
        fs::write(
            &output,
            render_scoring_toml(
                &label,
                &reference_image,
                &targets,
                &scoring.weights,
                tolerance,
                absolute_tolerance,
            ),
        )
        .with_context(|| format!("写入评分文件失败: {}", output.display()))?;
        let text = fs::read_to_string(&output)?;
        let reloaded: ScoringConfig = toml::from_str(&text)
            .with_context(|| format!("校准输出不是合法 scoring.toml: {}", output.display()))?;
        if reloaded.targets.len() != targets.len() {
            bail!(
                "校准输出回读的目标数量不一致: {} vs {}",
                reloaded.targets.len(),
                targets.len()
            );
        }
    }

    Ok(CalibrationReport {
        template: template_path,
        reference: reference_image,
        output,
        tolerance,
        absolute_tolerance,
        targets,
        issues_before: diagnostic
            .issues
            .iter()
            .map(|issue| issue.kind.clone())
            .collect(),
        issues_after: after
            .issues
            .iter()
            .map(|issue| issue.kind.clone())
            .collect(),
        dry_run,
    })
}

fn calibrated_targets<'a>(
    measurements: &[VisualMeasurement],
    keys: impl Iterator<Item = &'a str>,
    tolerance: f64,
    absolute_tolerance: f64,
) -> BTreeMap<String, [f64; 2]> {
    let mut targets = BTreeMap::new();
    for key in keys {
        let Some(measurement) = measurements
            .iter()
            .find(|measurement| measurement.id == key)
        else {
            continue;
        };
        let delta = (measurement.value.abs() * tolerance).max(absolute_tolerance);
        let low = (measurement.value - delta).max(0.0);
        let high = measurement.value + delta;
        targets.insert(key.to_string(), [low, high]);
    }
    targets
}

fn render_scoring_toml(
    label: &str,
    reference: &Path,
    targets: &BTreeMap<String, [f64; 2]>,
    weights: &ScoringWeights,
    tolerance: f64,
    absolute_tolerance: f64,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Harness scoring for {label}.\n"));
    out.push_str("# Generated by `press harness calibrate` from a reference render.\n");
    out.push_str(&format!("# Reference: {}\n", reference.display()));
    out.push_str(&format!(
        "# Tolerance: +/-{}% (minimum +/-{}).\n",
        fmt_number(tolerance * 100.0),
        fmt_number(absolute_tolerance)
    ));
    out.push_str(
        "# Targets snapshot the desired look; re-run calibrate after a design change.\n\n",
    );
    out.push_str("[targets]\n");
    for (key, [low, high]) in targets {
        out.push_str(&format!(
            "\"{key}\" = [{}, {}]\n",
            fmt_number(*low),
            fmt_number(*high)
        ));
    }
    out.push_str("\n[weights]\n");
    for (name, value) in [
        ("penalty", weights.penalty),
        ("change_cost", weights.change_cost),
        ("density_drift", weights.density_drift),
        ("center_drift", weights.center_drift),
        ("complexity_cost", weights.complexity_cost),
        ("left_right_balance", weights.left_right_balance),
        ("top_bottom_balance", weights.top_bottom_balance),
    ] {
        out.push_str(&format!("{name} = {}\n", fmt_number(value)));
    }
    out
}

fn calibration_backup_path(output: &Path) -> PathBuf {
    let root = find_repo_root(output).unwrap_or_else(|| {
        output
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    });
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let name = output
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("scoring.toml");
    root.join(".to_delete")
        .join(format!("calibrate-{stamp}"))
        .join(name)
}

fn build_loop_ai_prompt(
    run: &LoopRun,
    inspection: &HarnessInspection,
    diagnostic: &ImageDiagnostic,
    book_diagnostic: Option<&BookDiagnostic>,
    next_index: usize,
    vision: Option<&VisionImage>,
    reference: Option<&VisionImage>,
    scoring: &ScoringConfig,
) -> Result<String> {
    let prior_attempts = run
        .iterations
        .iter()
        .take(next_index)
        .filter_map(|iteration| {
            iteration.proposal.as_ref().map(|proposal| {
                json!({
                    "index": iteration.index,
                    "accepted": iteration.decision.accepted,
                    "decision": iteration.decision.reason,
                    "structural": proposal.plate_toml.is_some(),
                    "operations": proposal.operations,
                })
            })
        })
        .collect::<Vec<_>>();
    let controls = inspection
        .controls
        .iter()
        .filter(|control| is_supported_control(&control.id))
        .collect::<Vec<_>>();
    let supported_controls = SUPPORTED_CONTROLS
        .iter()
        .map(|control| format!("{} ({})", control.id, control.value_kind))
        .collect::<Vec<_>>()
        .join(", ");
    let structure = structural_prompt_fragment(run);

    Ok(format!(
        concat!(
            "You are operating the LumaLeaf Press AI-native layout harness.\n",
            "Your task is to produce 1 to 4 candidate patch proposals for the current template state.\n\n",
            "Return JSON only. Do not add markdown fences, explanations, or reasoning text.\n",
            "The JSON must match this schema exactly. Returning a single proposal object is also accepted for compatibility.\n",
            "{{\n",
            "  \"proposals\": [\n",
            "    {{\n",
            "      \"id\": \"string\",\n",
            "      \"summary\": \"string\",\n",
            "      \"confidence\": 0.0,\n",
            "      \"operations\": [\n",
            "        {{\"control\":\"supported control id\",\"action\":\"set\",\"current\":\"string or null\",\"proposed\":\"number, x,y, or baseline\",\"reason\":\"string\"}}\n",
            "      ],\n",
            "      \"plate_toml\": null,\n",
            "      \"evidence\": [{{\"source\":\"string\",\"metric\":\"string\",\"value\":0.0,\"target\":\"string or null\"}}]\n",
            "    }}\n",
            "  ]\n",
            "}}\n\n",
            "Supported control ids and proposed value formats: {supported_controls}\n\n",
            "Rules:\n",
            "1. Propose at most 2 operations per proposal.\n",
            "2. Only use the listed supported controls.\n",
            "3. If the baseline is already acceptable or no better move is defensible, return one operation with control=sample-regression.baseline and proposed=baseline.\n",
            "4. Do not repeat a previously rejected proposal.\n",
            "5. Prefer the smallest change that can improve the measured issue.\n\n",
            "6. In whole-book mode, prioritize improvements that reduce both mean_penalty and max_penalty; never optimize one sample at the expense of the worst page.\n\n",
            "7. A proposal may include a complete replacement plate.toml in plate_toml (applied before any numeric operations); use at most one structural proposal per response.\n\n",
            "{structure}",
            "{vision}",
            "Current working template:\n{template}\n\n",
            "Supported controls:\n{controls}\n\n",
            "Current inspection:\n{inspection}\n\n",
            "Current diagnostic:\n{diagnostic}\n\n",
            "{scoring_rules}",
            "Whole-book diagnostic (null in single-sample mode):\n{book_diagnostic}\n\n",
            "Prior attempts:\n{prior_attempts}\n"
        ),
        template = run.working_template.display(),
        supported_controls = supported_controls,
        controls = serde_json::to_string_pretty(&controls)?,
        inspection = serde_json::to_string_pretty(inspection)?,
        diagnostic = serde_json::to_string_pretty(diagnostic)?,
        book_diagnostic = serde_json::to_string_pretty(&book_diagnostic.map(book_prompt_summary),)?,
        prior_attempts = serde_json::to_string_pretty(&prior_attempts)?,
        structure = structure,
        vision = vision_prompt_fragment(vision, reference),
        scoring_rules = scoring_prompt_fragment(scoring),
    ))
}

fn scoring_prompt_fragment(scoring: &ScoringConfig) -> String {
    let mut out = String::from(
        "Scoring rules: the loop's penalty is 0 when every measurement is inside its band and grows with the distance outside it; the weights show how the candidate score combines the terms (lower is better).\n",
    );
    let mut keys: Vec<&String> = scoring.targets.keys().collect();
    keys.sort();
    for key in keys {
        let [low, high] = scoring.targets[key];
        out.push_str(&format!(
            "- `{key}`: [{}, {}]\n",
            fmt_number(low),
            fmt_number(high)
        ));
    }
    let weights = &scoring.weights;
    out.push_str(&format!(
        "Weights: penalty={}, change_cost={}, density_drift={}, center_drift={}, complexity_cost={}, left_right_balance={}, top_bottom_balance={}\n\n",
        fmt_number(weights.penalty),
        fmt_number(weights.change_cost),
        fmt_number(weights.density_drift),
        fmt_number(weights.center_drift),
        fmt_number(weights.complexity_cost),
        fmt_number(weights.left_right_balance),
        fmt_number(weights.top_bottom_balance),
    ));
    out
}

fn structural_prompt_fragment(run: &LoopRun) -> String {
    let plate_path = run.working_template.join("plate.toml");
    let Ok(plate) = fs::read_to_string(&plate_path) else {
        return String::new();
    };
    format!(
        concat!(
            "Structural proposals:\n",
            "Instead of (or in addition to) numeric operations, a proposal may include `plate_toml` with the complete replacement plate.toml text. ",
            "It must be valid TOML with a [plate] table; the engine rewrites [plate].id to the template id and backfills name/version. ",
            "Structural candidates are rendered, diagnosed and scored exactly like numeric ones; invalid TOML or an invalid package is skipped and recorded. ",
            "Use it to change page size, safe_area, layers, frames, grid columns/rows, center_gap or borders when the image shows a structural mismatch that the scalar controls cannot fix.\n\n",
            "Coordinate convention: plate.toml rect y values are measured from the bottom edge (PDF style), while template.toml margins and decorations.fish_tail positions are measured from the top edge; read the image with that in mind.\n\n",
            "Current plate.toml:\n```toml\n{}\n```\n\n"
        ),
        plate.trim()
    )
}

fn vision_prompt_fragment(vision: Option<&VisionImage>, reference: Option<&VisionImage>) -> String {
    let Some(image) = vision else {
        return String::new();
    };
    let Some(reference) = reference else {
        return format!(
            concat!(
                "A rendered sample image is attached: {}x{} px, {} KiB JPEG, downscaled from the ",
                "full-resolution diagnostic image. Use it for qualitative layout judgement that the ",
                "numeric measurements cannot capture: overall balance, crowding, ornament placement, ",
                "collisions with the 版框, and reading rhythm. The numeric diagnostic remains the ",
                "authoritative measurement; do not invent numbers from the image.\n\n"
            ),
            image.width,
            image.height,
            image.byte_len().div_ceil(1024),
        );
    };
    format!(
        concat!(
            "Two images are attached in this order: (1) the reference scan ({}x{} px, {} KiB) and ",
            "(2) the current render ({}x{} px, {} KiB). Compare them for structure (frame position ",
            "and proportions, column/row rhythm, 版心 placement, ornaments) and for typographic ",
            "weight. Use the differences to propose patches that move the render toward the ",
            "reference; the numeric diagnostic remains authoritative for measurements.\n\n"
        ),
        reference.width,
        reference.height,
        reference.byte_len().div_ceil(1024),
        image.width,
        image.height,
        image.byte_len().div_ceil(1024),
    )
}

fn book_prompt_summary(book: &BookDiagnostic) -> Value {
    json!({
        "page_count": book.page_count,
        "sampled_pages": book.sampled_pages,
        "mean_penalty": book.mean_penalty,
        "max_penalty": book.max_penalty,
        "worst_page": book.worst_page,
        "aggregate": book.aggregate,
        "pages": book.pages.iter().map(|page| json!({
            "page": page.page,
            "penalty": page.penalty,
            "issues": page.diagnostic.issues,
        })).collect::<Vec<_>>(),
    })
}

fn request_ai_loop_proposal(
    config: &LoopAiConfig,
    prompt: &str,
    vision: Option<&VisionImage>,
    reference: Option<&VisionImage>,
) -> Result<AiResponse> {
    let provider = match config.provider {
        HarnessAiProvider::OpenAi => AiProvider::OpenAi,
        HarnessAiProvider::Anthropic => AiProvider::Anthropic,
        HarnessAiProvider::DeepSeek => AiProvider::DeepSeek,
    };
    let ai_config = ai::config_from_env(provider, config.model.clone())?;
    let mut images = Vec::new();
    if let Some(reference) = reference {
        images.push(AiImage::from_base64(
            reference.media_type.clone(),
            reference.data_base64.clone(),
        ));
    }
    if let Some(image) = vision {
        images.push(AiImage::from_base64(
            image.media_type.clone(),
            image.data_base64.clone(),
        ));
    }
    let user_message = if images.is_empty() {
        AiMessage::text(AiRole::User, prompt.to_string())
    } else {
        AiMessage::with_images(AiRole::User, prompt.to_string(), images)
    };
    ai::complete(
        ai_config,
        AiRequest {
            messages: vec![
                AiMessage::text(
                    AiRole::System,
                    "You are a strict JSON generator for the LumaLeaf layout harness. Return JSON only.",
                ),
                user_message,
            ],
            temperature: Some(config.temperature),
            max_tokens: Some(config.max_tokens),
        },
    )
}

struct LoopVisionImages {
    render: VisionImage,
    reference: Option<VisionImage>,
}

/// Build and persist the prompt for this iteration. Shared by the provider path
/// and the external-proposal path (so an offline model can consume the exact
/// same prompt and images).
fn write_loop_prompt(
    run: &LoopRun,
    iter_dir: &Path,
    inspection: &HarnessInspection,
    diagnostic: &ImageDiagnostic,
    book_diagnostic: Option<&BookDiagnostic>,
    next_index: usize,
    vision_images: Option<&LoopVisionImages>,
    scoring: &ScoringConfig,
) -> Result<String> {
    let prompt = build_loop_ai_prompt(
        run,
        inspection,
        diagnostic,
        book_diagnostic,
        next_index,
        vision_images.map(|images| &images.render),
        vision_images.and_then(|images| images.reference.as_ref()),
        scoring,
    )?;
    fs::write(iter_dir.join("ai-prompt.txt"), &prompt)
        .with_context(|| format!("写入 AI prompt 失败: {}", iter_dir.display()))?;
    Ok(prompt)
}

/// Encode the current rendered sample (and the optional reference scan) for the
/// model when the loop run has vision enabled. The exact JPEGs and their
/// metadata are written next to the prompt so the iteration stays reproducible.
fn prepare_loop_vision(
    run: &LoopRun,
    iter_dir: &Path,
    baseline_image: &Path,
) -> Result<Option<LoopVisionImages>> {
    let Some(ai_config) = run.ai.as_ref() else {
        return Ok(None);
    };
    if !ai_config.vision {
        return Ok(None);
    }
    let render = vision::prepare_vision_image(baseline_image, vision::DEFAULT_VISION_MAX_SIDE)?;
    fs::write(iter_dir.join("ai-image.jpg"), &render.jpeg)
        .with_context(|| format!("写入 AI 样张失败: {}", iter_dir.display()))?;
    write_json(
        &iter_dir.join("ai-image.json"),
        &json!({
            "source": baseline_image.display().to_string(),
            "media_type": render.media_type,
            "width": render.width,
            "height": render.height,
            "bytes": render.byte_len(),
        }),
        true,
    )?;
    let reference = match run.reference_image.as_ref() {
        Some(path) => {
            let reference = vision::prepare_vision_image(path, vision::DEFAULT_VISION_MAX_SIDE)?;
            fs::write(iter_dir.join("ai-reference.jpg"), &reference.jpeg)
                .with_context(|| format!("写入 AI 参考样张失败: {}", iter_dir.display()))?;
            write_json(
                &iter_dir.join("ai-reference.json"),
                &json!({
                    "source": path.display().to_string(),
                    "media_type": reference.media_type,
                    "width": reference.width,
                    "height": reference.height,
                    "bytes": reference.byte_len(),
                }),
                true,
            )?;
            Some(reference)
        }
        None => None,
    };
    Ok(Some(LoopVisionImages { render, reference }))
}

/// Prompt for the single repair retry when the provider returned unparseable
/// proposals. The original prompt is included because provider calls are
/// stateless: the model needs the schema, controls and measurements again.
fn build_repair_prompt(
    original_prompt: &str,
    invalid_response: &str,
    error: &anyhow::Error,
) -> String {
    format!(
        concat!(
            "Your previous response could not be parsed as the harness proposal JSON.\n",
            "Parser error: {error:#}\n\n",
            "Previous response:\n{invalid}\n\n",
            "Return ONLY the corrected JSON object with the proposals array, following the schema in the original prompt below exactly. ",
            "No markdown fences, no explanations. Keep the same intent and controls; fix only what made it invalid.\n\n",
            "Original prompt:\n{original}\n"
        ),
        invalid = invalid_response,
        original = original_prompt,
        error = error,
    )
}

fn parse_ai_proposals(
    text: &str,
    inspection: &HarnessInspection,
    diagnostic: &ImageDiagnostic,
) -> Result<Vec<PatchProposal>> {
    let json_text = extract_json_object(text)?;
    let mut value = parse_ai_json_value(&json_text)?;
    normalize_patch_value(&mut value);
    let mut proposals = if value.get("proposals").is_some() {
        serde_json::from_value::<PatchProposalSet>(value)
            .with_context(|| format!("AI proposal set was not valid proposal JSON: {json_text}"))?
            .proposals
    } else {
        vec![
            serde_json::from_value::<PatchProposal>(value)
                .with_context(|| format!("AI proposal was not valid proposal JSON: {json_text}"))?,
        ]
    };
    if proposals.len() > 4 {
        bail!("AI proposal set exceeded the current loop limit of 4 proposals");
    }
    for proposal in &mut proposals {
        normalize_ai_proposal(proposal, inspection, diagnostic)?;
    }
    Ok(dedupe_proposals(proposals))
}

fn parse_ai_json_value(json_text: &str) -> Result<Value> {
    match serde_json::from_str::<Value>(json_text) {
        Ok(value) => Ok(value),
        Err(first_err) => {
            let repaired = repair_json_tail(json_text);
            serde_json::from_str::<Value>(&repaired).with_context(|| {
                format!(
                    "AI response was not JSON: {json_text}; repair also failed after: {first_err}"
                )
            })
        }
    }
}

fn repair_json_tail(json_text: &str) -> String {
    let mut stack = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for ch in json_text.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_string {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_string = !in_string;
            continue;
        }
        if in_string {
            continue;
        }
        match ch {
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' => {
                if stack.last().copied() == Some(ch) {
                    stack.pop();
                }
            }
            _ => {}
        }
    }
    let mut repaired = json_text.trim_end().trim_end_matches(',').to_string();
    while let Some(ch) = stack.pop() {
        repaired.push(ch);
    }
    repaired
}

fn normalize_patch_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for key in ["current", "proposed", "target"] {
                if let Some(slot) = map.get_mut(key) {
                    if let Some(number) = slot.as_f64() {
                        *slot = Value::String(fmt_number(number));
                    }
                }
            }
            for value in map.values_mut() {
                normalize_patch_value(value);
            }
        }
        Value::Array(items) => {
            for value in items {
                normalize_patch_value(value);
            }
        }
        _ => {}
    }
}

fn extract_json_object(text: &str) -> Result<String> {
    if let Some(fenced) = extract_fenced_json(text) {
        return Ok(fenced);
    }
    let start = text
        .find('{')
        .context("AI response did not contain JSON object start")?;
    let end = text
        .rfind('}')
        .context("AI response did not contain JSON object end")?;
    if end < start {
        bail!("AI response JSON object bounds were invalid");
    }
    Ok(text[start..=end].to_string())
}

fn extract_fenced_json(text: &str) -> Option<String> {
    let start = text.find("```")?;
    let rest = &text[start + 3..];
    let rest = if let Some(stripped) = rest.strip_prefix("json") {
        stripped
    } else {
        rest
    };
    let rest = rest.strip_prefix('\n').unwrap_or(rest);
    let end = rest.find("```")?;
    Some(rest[..end].trim().to_string())
}

fn normalize_ai_proposal(
    proposal: &mut PatchProposal,
    inspection: &HarnessInspection,
    diagnostic: &ImageDiagnostic,
) -> Result<()> {
    if proposal.id.trim().is_empty() {
        proposal.id = "harness-ai-proposal-001".to_string();
    }
    if proposal.summary.trim().is_empty() {
        proposal.summary = "AI-generated structured layout proposal".to_string();
    }
    proposal.confidence = proposal.confidence.clamp(0.0, 1.0);
    if proposal.operations.is_empty() && proposal.plate_toml.is_none() {
        bail!("AI proposal did not contain any operations or plate_toml");
    }
    if proposal.operations.len() > 2 {
        bail!("AI proposal exceeded the current loop limit of 2 operations");
    }
    if let Some(plate) = proposal.plate_toml.as_mut() {
        *plate = strip_code_fences(plate);
        if plate.trim().is_empty() {
            proposal.plate_toml = None;
        }
    }
    if let Some(plate) = &proposal.plate_toml {
        if plate.len() > MAX_PLATE_PROPOSAL_BYTES {
            bail!(
                "AI plate proposal exceeded {} bytes",
                MAX_PLATE_PROPOSAL_BYTES
            );
        }
        let _: toml::Value =
            toml::from_str(plate).context("AI plate proposal was not valid TOML")?;
    }

    for operation in &mut proposal.operations {
        match operation.control.as_str() {
            BASELINE_CONTROL => {
                operation.action = PatchAction::Set;
                operation.proposed = "baseline".to_string();
            }
            control_id if is_supported_control(control_id) => {
                operation.action = PatchAction::Set;
                let control = control(inspection, &operation.control).with_context(|| {
                    format!(
                        "AI proposal referenced unknown control: {}",
                        operation.control
                    )
                })?;
                if operation.current.is_none() {
                    operation.current = Some(control.current.clone());
                }
                operation.proposed =
                    normalize_proposed_value(&operation.control, &operation.proposed)?;
            }
            _ => bail!(
                "AI proposal referenced unsupported control: {}",
                operation.control
            ),
        }
        if operation.reason.trim().is_empty() {
            bail!("AI proposal operation reason must not be empty");
        }
    }

    if proposal.evidence.is_empty() {
        proposal.evidence = default_evidence(diagnostic);
    }

    Ok(())
}

fn dedupe_proposals(proposals: Vec<PatchProposal>) -> Vec<PatchProposal> {
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for proposal in proposals {
        let signature = proposal_signature(&proposal);
        if !seen.iter().any(|candidate| candidate == &signature) {
            seen.push(signature);
            out.push(proposal);
        }
    }
    out
}

fn default_evidence(diagnostic: &ImageDiagnostic) -> Vec<ProposalEvidence> {
    ["center-spine.dark-ratio", "page.dark-ratio"]
        .into_iter()
        .filter_map(|metric| {
            measurement(diagnostic, metric).map(|value| ProposalEvidence {
                source: diagnostic.target.display().to_string(),
                metric: metric.to_string(),
                value,
                target: Some(match metric {
                    "center-spine.dark-ratio" => "<= 0.09".to_string(),
                    "page.dark-ratio" => "<= 0.085".to_string(),
                    _ => String::new(),
                }),
            })
        })
        .collect()
}

fn diagnostic_is_acceptable(diagnostic: &ImageDiagnostic, scoring: &ScoringConfig) -> bool {
    diagnostic.issues.is_empty() && diagnostic_penalty(diagnostic, scoring) <= 0.0
}

fn baseline_proposal(diagnostic: &ImageDiagnostic) -> PatchProposal {
    PatchProposal {
        id: "sample-regression-baseline".to_string(),
        summary: "Current rendered sample satisfies harness targets".to_string(),
        confidence: 1.0,
        operations: vec![PatchOperation {
            control: BASELINE_CONTROL.to_string(),
            action: PatchAction::Set,
            current: None,
            proposed: "baseline".to_string(),
            reason: "diagnostic issues are empty and weighted penalty is zero".to_string(),
        }],
        plate_toml: None,
        evidence: default_evidence(diagnostic),
    }
}

#[derive(Debug, Clone, Serialize)]
struct CandidateEvaluation {
    proposal: PatchProposal,
    diagnostic: ImageDiagnostic,
    book_diagnostic: Option<BookDiagnostic>,
    template: PathBuf,
    project: PathBuf,
    image: PathBuf,
    images: Vec<PathBuf>,
    penalty: f64,
    score: f64,
    score_breakdown: CandidateScoreBreakdown,
}

#[derive(Debug, Clone, Serialize)]
struct CandidateScoreBreakdown {
    penalty: f64,
    change_cost: f64,
    density_drift: f64,
    center_drift: f64,
    left_right_balance: f64,
    top_bottom_balance: f64,
    complexity_cost: f64,
}

fn evaluate_candidate_proposal(
    run: &LoopRun,
    proposal: &PatchProposal,
    candidate_dir: &Path,
    baseline: &ImageDiagnostic,
    scoring: &ScoringConfig,
) -> Result<CandidateEvaluation> {
    let candidate_template = duplicate_template_package(&run.working_template, candidate_dir)?;
    apply_proposal_to_template(&candidate_template, proposal)?;
    let candidate_project =
        derive_candidate_project(&run.working_project, &candidate_template, candidate_dir)?;
    let output_pdf = project_render::run(ProjectRenderArgs {
        manifest_path: candidate_project.clone(),
        from: run.render_from,
        to: run.render_to,
        test_pages: if run.whole_book { None } else { run.test_pages },
        verbose: false,
        dry_run: false,
        compress: false,
        date: None,
        quiet: true,
        page_unit: PageUnit::Plate,
        scope: None,
    })?
    .context("candidate render did not produce a PDF output path")?;
    let book_diagnostic = if run.whole_book {
        let first_body_page = sample_page_index(&candidate_project)?;
        Some(diagnose_book_pdf(
            &output_pdf,
            &candidate_template,
            &candidate_dir.join("book-samples"),
            first_body_page,
            run.sample_pages,
            scoring,
        )?)
    } else {
        None
    };
    let image = if let Some(book) = &book_diagnostic {
        book.pages
            .iter()
            .find(|page| page.page == book.worst_page)
            .or_else(|| book.pages.first())
            .map(|page| page.image.clone())
            .context("候选整书诊断没有生成样张")?
    } else {
        let sample_page = sample_page_index(&candidate_project)?;
        render_pdf_page_to_png(
            &output_pdf,
            sample_page,
            &candidate_dir.join("candidate-page.png"),
        )?
    };
    let diagnostic = book_diagnostic
        .as_ref()
        .map(|book| book.aggregate.clone())
        .unwrap_or(diagnose_image_for_template(
            &image,
            &candidate_template,
            scoring,
        )?);
    let penalty = book_diagnostic
        .as_ref()
        .map(book_objective)
        .unwrap_or_else(|| diagnostic_penalty(&diagnostic, scoring));
    let score_breakdown = candidate_score_breakdown(baseline, &diagnostic, proposal, penalty);
    let score = candidate_score(&score_breakdown, scoring);
    Ok(CandidateEvaluation {
        proposal: proposal.clone(),
        diagnostic,
        book_diagnostic: book_diagnostic.clone(),
        template: candidate_template,
        project: candidate_project,
        image,
        images: book_diagnostic
            .map(|book| book.pages.into_iter().map(|page| page.image).collect())
            .unwrap_or_default(),
        penalty,
        score,
        score_breakdown,
    })
}

fn candidate_is_acceptable(
    baseline: &ImageDiagnostic,
    baseline_book: Option<&BookDiagnostic>,
    candidate: &CandidateEvaluation,
    scoring: &ScoringConfig,
) -> bool {
    if let (Some(before), Some(after)) = (baseline_book, candidate.book_diagnostic.as_ref()) {
        return book_objective(after) + 0.000_001 < book_objective(before)
            && after.max_penalty <= before.max_penalty + 0.000_001;
    }
    let baseline_penalty = diagnostic_penalty(baseline, scoring);
    if candidate.penalty + 0.000_001 < baseline_penalty {
        return true;
    }
    baseline_penalty > 0.0 && candidate.penalty <= 0.0
}

fn candidate_score_breakdown(
    baseline: &ImageDiagnostic,
    candidate: &ImageDiagnostic,
    proposal: &PatchProposal,
    penalty: f64,
) -> CandidateScoreBreakdown {
    let density_drift = measurement_pair_delta(baseline, candidate, "page.dark-ratio");
    let center_drift = measurement_pair_delta(baseline, candidate, "center-spine.dark-ratio");
    let left_right_balance = measurement(candidate, "density.balance.left-right").unwrap_or(0.0);
    let top_bottom_balance = measurement(candidate, "density.balance.top-bottom").unwrap_or(0.0);
    let change_cost = proposal_change_cost(proposal);
    let complexity_cost = proposal
        .operations
        .iter()
        .filter(|operation| operation.control != BASELINE_CONTROL)
        .count() as f64
        * 0.002;
    CandidateScoreBreakdown {
        penalty,
        change_cost,
        density_drift,
        center_drift,
        left_right_balance,
        top_bottom_balance,
        complexity_cost,
    }
}

fn candidate_score(score: &CandidateScoreBreakdown, scoring: &ScoringConfig) -> f64 {
    score.penalty * scoring.weights.penalty
        + score.change_cost * scoring.weights.change_cost
        + score.density_drift * scoring.weights.density_drift
        + score.center_drift * scoring.weights.center_drift
        + score.complexity_cost * scoring.weights.complexity_cost
        + score.left_right_balance * scoring.weights.left_right_balance
        + score.top_bottom_balance * scoring.weights.top_bottom_balance
}

fn resolve_baseline_image(run: &LoopRun, loop_dir: &Path) -> Result<PathBuf> {
    let path = run.sample_image.as_ref().context(
        "loop step currently requires --sample-image or a previously accepted candidate sample",
    )?;
    resolve_path(loop_dir, path)
}

fn evaluate_working_book(
    run: &LoopRun,
    output_dir: &Path,
    template_path: &Path,
    project_path: &Path,
    scoring: &ScoringConfig,
) -> Result<BookDiagnostic> {
    let project = derive_candidate_project(project_path, template_path, output_dir)?;
    let output_pdf = project_render::run(ProjectRenderArgs {
        manifest_path: project.clone(),
        from: run.render_from,
        to: run.render_to,
        test_pages: None,
        verbose: false,
        dry_run: false,
        compress: false,
        date: None,
        quiet: true,
        page_unit: PageUnit::Plate,
        scope: None,
    })?
    .context("整书基线渲染没有生成 PDF")?;
    let first_body_page = sample_page_index(&project)?;
    diagnose_book_pdf(
        &output_pdf,
        template_path,
        &output_dir.join("book-samples"),
        first_body_page,
        run.sample_pages,
        scoring,
    )
}

fn diagnose_book_pdf(
    pdf_path: &Path,
    template_path: &Path,
    output_dir: &Path,
    first_body_page: usize,
    sample_count: usize,
    scoring: &ScoringConfig,
) -> Result<BookDiagnostic> {
    fs::create_dir_all(output_dir)
        .with_context(|| format!("创建整书采样目录失败: {}", output_dir.display()))?;
    let document = lopdf::Document::load(pdf_path)
        .with_context(|| format!("读取整书 PDF 失败: {}", pdf_path.display()))?;
    let page_count = document.get_pages().len();
    if page_count < first_body_page {
        bail!(
            "整书 PDF 没有正文页: total {}, first body {}",
            page_count,
            first_body_page
        );
    }
    let sampled_pages = evenly_sample_pages(first_body_page, page_count, sample_count.max(1));
    let mut pages = Vec::with_capacity(sampled_pages.len());
    for page in &sampled_pages {
        let image_path = output_dir.join(format!("page-{page:04}.png"));
        let image = render_pdf_page_to_png(pdf_path, *page, &image_path)?;
        let diagnostic = diagnose_image_for_template(&image, template_path, scoring)?;
        let penalty = diagnostic_penalty(&diagnostic, scoring);
        pages.push(BookPageDiagnostic {
            page: *page,
            image,
            diagnostic,
            penalty,
        });
    }
    let aggregate = aggregate_book_diagnostics(pdf_path, &pages, scoring)?;
    let mean_penalty = pages.iter().map(|page| page.penalty).sum::<f64>() / pages.len() as f64;
    let (worst_page, max_penalty) = pages
        .iter()
        .max_by(|left, right| left.penalty.total_cmp(&right.penalty))
        .map(|page| (page.page, page.penalty))
        .context("整书采样结果为空")?;
    Ok(BookDiagnostic {
        pdf: pdf_path.to_path_buf(),
        page_count,
        sampled_pages,
        pages,
        aggregate,
        mean_penalty,
        max_penalty,
        worst_page,
    })
}

fn aggregate_book_diagnostics(
    pdf_path: &Path,
    pages: &[BookPageDiagnostic],
    scoring: &ScoringConfig,
) -> Result<ImageDiagnostic> {
    let first = pages.first().context("无法聚合空的整书诊断")?;
    let mut values = HashMap::<String, Vec<f64>>::new();
    for page in pages {
        for measurement in &page.diagnostic.measurements {
            values
                .entry(measurement.id.clone())
                .or_default()
                .push(measurement.value);
        }
    }
    let mut ids = values.keys().cloned().collect::<Vec<_>>();
    ids.sort();
    let measurements = ids
        .into_iter()
        .map(|id| {
            let mut metric_values = values.remove(&id).unwrap_or_default();
            metric_values.sort_by(f64::total_cmp);
            let value = percentile(&metric_values, 0.5);
            measurement_value(&id, value)
        })
        .collect::<Vec<_>>();
    let mut issues = Vec::new();
    for measurement in &measurements {
        if let Some(target) = scoring.targets.get(&measurement.id) {
            if measurement.value < target[0] {
                issues.push(issue_for_measurement(
                    &measurement.id,
                    DiagnosticSeverity::Warning,
                    measurement.value,
                    target[0],
                    false,
                ));
            } else if measurement.value > target[1] {
                issues.push(issue_for_measurement(
                    &measurement.id,
                    DiagnosticSeverity::Warning,
                    measurement.value,
                    target[1],
                    true,
                ));
            }
        }
    }
    Ok(ImageDiagnostic {
        target: pdf_path.to_path_buf(),
        width: first.diagnostic.width,
        height: first.diagnostic.height,
        measurements,
        issues,
    })
}

fn evenly_sample_pages(first: usize, last: usize, count: usize) -> Vec<usize> {
    let available = last - first + 1;
    if count >= available {
        return (first..=last).collect();
    }
    if count == 1 {
        return vec![first + (available - 1) / 2];
    }
    let mut pages = (0..count)
        .map(|index| {
            first + ((index as f64 * (available - 1) as f64) / (count - 1) as f64).round() as usize
        })
        .collect::<Vec<_>>();
    pages.dedup();
    pages
}

fn percentile(values: &[f64], quantile: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let index = ((values.len() - 1) as f64 * quantile.clamp(0.0, 1.0)).round() as usize;
    values[index]
}

fn book_objective(book: &BookDiagnostic) -> f64 {
    book.mean_penalty + book.max_penalty
}

fn resolve_path(base: &Path, path: &Path) -> Result<PathBuf> {
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        absolutize(&base.join(path))?
    };
    if !resolved.exists() {
        bail!("path does not exist: {}", resolved.display());
    }
    Ok(resolved)
}

fn has_actionable_operations(proposal: &PatchProposal) -> bool {
    proposal.plate_toml.is_some()
        || proposal.operations.iter().any(|operation| {
            operation.control != BASELINE_CONTROL && validate_operation_value(operation).is_ok()
        })
}

fn proposal_was_rejected(run: &LoopRun, next_index: usize, proposal: &PatchProposal) -> bool {
    let signature = proposal_signature(proposal);
    run.iterations
        .iter()
        .take(next_index)
        .filter(|iteration| !iteration.decision.accepted)
        .filter_map(|iteration| iteration.proposal.as_ref())
        .any(|candidate| proposal_signature(candidate) == signature)
}

fn proposal_signature(proposal: &PatchProposal) -> String {
    let operations = proposal
        .operations
        .iter()
        .map(|operation| format!("{}={}", operation.control, operation.proposed))
        .collect::<Vec<_>>()
        .join("|");
    match proposal.plate_toml.as_deref() {
        Some(plate) => format!("{operations}#plate:{:016x}", hash_text(plate)),
        None => operations,
    }
}

fn hash_text(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn strip_code_fences(text: &str) -> String {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("```") else {
        return trimmed.to_string();
    };
    let rest = rest
        .strip_prefix("toml")
        .or_else(|| rest.strip_prefix("TOML"))
        .unwrap_or(rest);
    let rest = rest.strip_prefix('\n').unwrap_or(rest);
    match rest.rfind("```") {
        Some(end) => rest[..end].trim().to_string(),
        None => rest.trim().to_string(),
    }
}

fn duplicate_template_package(source: &Path, iter_dir: &Path) -> Result<PathBuf> {
    if !source.is_dir() {
        bail!(
            "loop step currently requires a directory template package: {}",
            source.display()
        );
    }
    let name = source
        .file_name()
        .and_then(|name| name.to_str())
        .context("template package directory must have a UTF-8 name")?;
    let dest = iter_dir.join(name);
    if dest.exists() {
        fs::remove_dir_all(&dest)
            .with_context(|| format!("清理旧 iteration 模板失败: {}", dest.display()))?;
    }
    copy_dir_recursive(source, &dest)?;
    absolutize(&dest)
}

fn copy_dir_recursive(source: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest).with_context(|| format!("创建目录失败: {}", dest.display()))?;
    for entry in
        fs::read_dir(source).with_context(|| format!("读取目录失败: {}", source.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        let target = dest.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else {
            fs::copy(&path, &target).with_context(|| {
                format!("复制文件失败: {} -> {}", path.display(), target.display())
            })?;
        }
    }
    Ok(())
}

fn apply_proposal_to_template(template_root: &Path, proposal: &PatchProposal) -> Result<()> {
    if let Some(plate_text) = &proposal.plate_toml {
        apply_plate_toml(template_root, plate_text)?;
    }
    for operation in &proposal.operations {
        match operation.control.as_str() {
            "composition.typography.text.size" => {
                set_template_scalar(template_root, "typography.text", "size", operation)?;
            }
            "composition.typography.comment.size" => {
                set_template_scalar(template_root, "typography.comment", "size", operation)?;
            }
            "composition.typography.title.size" => {
                set_template_scalar(template_root, "typography.title", "size", operation)?;
            }
            "composition.typography.pager.size" => {
                set_template_scalar(template_root, "typography.pager", "size", operation)?;
            }
            "composition.grid.center-gap" => {
                let value = parse_scalar(&operation.proposed)?;
                set_frame_scalar(
                    &template_root.join("plate.toml"),
                    "main-text",
                    "center_gap",
                    value,
                )?;
            }
            "composition.grid.row-offset" => {
                let value = parse_scalar(&operation.proposed)?;
                set_frame_scalar(
                    &template_root.join("plate.toml"),
                    "main-text",
                    "row_offset",
                    value,
                )?;
            }
            "composition.punctuation.inline-offset" => {
                let (x, y) = parse_vector2(&operation.proposed)?;
                set_section_scalar(
                    &template_root.join("template.toml"),
                    "punctuation",
                    "inline_x",
                    x,
                )?;
                set_section_scalar(
                    &template_root.join("template.toml"),
                    "punctuation",
                    "inline_y",
                    y,
                )?;
            }
            "composition.punctuation.comment-inline-offset" => {
                let (x, y) = parse_vector2(&operation.proposed)?;
                set_section_scalar(
                    &template_root.join("template.toml"),
                    "punctuation",
                    "comment_inline_x",
                    x,
                )?;
                set_section_scalar(
                    &template_root.join("template.toml"),
                    "punctuation",
                    "comment_inline_y",
                    y,
                )?;
            }
            "decorations.fish-tail.top-y" => {
                set_template_scalar(template_root, "decorations.fish_tail", "top_y", operation)?;
            }
            "decorations.fish-tail.bottom-y" => {
                set_template_scalar(
                    template_root,
                    "decorations.fish_tail",
                    "bottom_y",
                    operation,
                )?;
            }
            BASELINE_CONTROL => {}
            _ => {}
        }
    }
    Ok(())
}

/// Replace the candidate's plate with a structural proposal.
///
/// The engine owns the identity fields: `[plate].id` is always rewritten to the
/// template id, and `name`/`version` are backfilled from the current plate when
/// the proposal omits them. A proposal that does not parse into a valid package
/// is rejected here, so the candidate loop can skip it instead of aborting.
fn apply_plate_toml(template_root: &Path, plate_text: &str) -> Result<()> {
    let plate_path = template_root.join("plate.toml");
    let current = fs::read_to_string(&plate_path)
        .with_context(|| format!("读取当前 plate 失败: {}", plate_path.display()))?;
    let mut value: toml::Value = toml::from_str(plate_text).context("plate_toml 不是合法 TOML")?;
    let current_value: toml::Value =
        toml::from_str(&current).context("当前 plate.toml 不是合法 TOML")?;
    let template = TemplatePackage::load(template_root)
        .with_context(|| format!("加载候选模板失败: {}", template_root.display()))?;
    let template_id = template.spec.template.id.clone();
    let plate = value
        .get_mut("plate")
        .and_then(toml::Value::as_table_mut)
        .context("plate_toml 缺少 [plate] 表")?;
    plate.insert("id".to_string(), toml::Value::String(template_id.clone()));
    for key in ["name", "version"] {
        let missing = plate.get(key).is_none();
        if missing {
            if let Some(current) = current_value.get("plate").and_then(|plate| plate.get(key)) {
                plate.insert(key.to_string(), current.clone());
            } else if key == "version" {
                plate.insert(key.to_string(), toml::Value::Integer(1));
            } else {
                plate.insert(
                    key.to_string(),
                    toml::Value::String(format!("{template_id} structural proposal")),
                );
            }
        }
    }
    let rendered = toml::to_string_pretty(&value).context("序列化 plate_toml 失败")?;
    fs::write(&plate_path, rendered)
        .with_context(|| format!("写入候选 plate 失败: {}", plate_path.display()))?;
    let updated = TemplatePackage::load(template_root).context("结构提案生成的 plate 无法加载")?;
    updated
        .validate_package()
        .context("结构提案生成的 plate 未通过模板校验")?;
    Ok(())
}

fn set_template_scalar(
    template_root: &Path,
    section: &str,
    key: &str,
    operation: &PatchOperation,
) -> Result<()> {
    let value = parse_scalar(&operation.proposed)?;
    set_section_scalar(&template_root.join("template.toml"), section, key, value)
}

fn set_section_scalar(path: &Path, section: &str, key: &str, value: f64) -> Result<()> {
    let original = fs::read_to_string(path)
        .with_context(|| format!("读取模板文件失败: {}", path.display()))?;
    let mut current_section = String::new();
    let mut replaced = false;
    let mut output = Vec::new();

    for line in original.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            current_section = trimmed.trim_matches(&['[', ']'][..]).to_string();
        }
        if current_section == section && trimmed.starts_with(&format!("{key} =")) {
            output.push(format!("{key} = {}", fmt_number(value)));
            replaced = true;
            continue;
        }
        output.push(line.to_string());
    }

    if !replaced {
        bail!("did not find {section}.{key} in {}", path.display());
    }

    write_text_preserving_newline(path, &original, &output.join("\n"))
}

fn set_frame_scalar(path: &Path, frame_id: &str, key: &str, value: f64) -> Result<()> {
    let original = fs::read_to_string(path)
        .with_context(|| format!("读取底版文件失败: {}", path.display()))?;
    let mut output = Vec::new();
    let mut in_frame = false;
    let mut current_id: Option<String> = None;
    let mut replaced = false;

    for line in original.lines() {
        let trimmed = line.trim();
        if trimmed == "[[frames]]" {
            in_frame = true;
            current_id = None;
        } else if trimmed.starts_with("[[") || (trimmed.starts_with('[') && trimmed != "[[frames]]")
        {
            in_frame = false;
            current_id = None;
        }
        if in_frame && trimmed.starts_with("id = ") {
            current_id = parse_string_value(trimmed);
        }
        if in_frame
            && current_id.as_deref() == Some(frame_id)
            && trimmed.starts_with(&format!("{key} ="))
        {
            output.push(format!("{key} = {}", fmt_number(value)));
            replaced = true;
            continue;
        }
        output.push(line.to_string());
    }

    if !replaced {
        bail!("did not find frame {frame_id}.{key} in {}", path.display());
    }

    write_text_preserving_newline(path, &original, &output.join("\n"))
}

fn parse_string_value(line: &str) -> Option<String> {
    let (_, value) = line.split_once('=')?;
    let value = value.trim();
    Some(value.trim_matches('"').to_string())
}

fn write_text_preserving_newline(path: &Path, original: &str, text: &str) -> Result<()> {
    let mut rendered = text.to_string();
    if original.ends_with('\n') {
        rendered.push('\n');
    }
    fs::write(path, rendered).with_context(|| format!("写入文件失败: {}", path.display()))
}

fn derive_candidate_project(
    source_project: &Path,
    template_root: &Path,
    iter_dir: &Path,
) -> Result<PathBuf> {
    let mut project = ProjectSpec::load(source_project)?;
    project.project.template = template_root.to_path_buf();
    project.output.dir = iter_dir.join("output");
    project.output.compress = false;
    let output = toml::to_string_pretty(&project).context("序列化候选项目清单失败")?;
    let manifest_path = iter_dir.join("candidate.project.toml");
    fs::write(&manifest_path, output)
        .with_context(|| format!("写入候选项目清单失败: {}", manifest_path.display()))?;
    absolutize(&manifest_path)
}

fn sample_page_index(project_path: &Path) -> Result<usize> {
    let project = ProjectSpec::load(project_path)?;
    Ok(if project.source.cover.is_some() { 2 } else { 1 })
}

fn render_pdf_page_to_png(pdf_path: &Path, page: usize, output_path: &Path) -> Result<PathBuf> {
    let prefix = output_path.with_extension("");
    let status = Command::new("pdftoppm")
        .arg("-png")
        .arg("-singlefile")
        .arg("-f")
        .arg(page.to_string())
        .arg("-l")
        .arg(page.to_string())
        .arg(pdf_path)
        .arg(&prefix)
        .status();
    match status {
        Ok(status) if status.success() => {
            let png = prefix.with_extension("png");
            if !png.is_file() {
                bail!("pdftoppm did not produce {}", png.display());
            }
            return Ok(png);
        }
        Ok(_) | Err(_) => {}
    }

    let status = Command::new("mutool")
        .arg("draw")
        .arg("-q")
        .arg("-F")
        .arg("png")
        .arg("-o")
        .arg(output_path)
        .arg(pdf_path)
        .arg(page.to_string())
        .status();
    match status {
        Ok(status) if status.success() && output_path.is_file() => {
            return Ok(output_path.to_path_buf());
        }
        Ok(_) | Err(_) => {}
    }

    // Ghostscript fallback: it is the common rasteriser on Windows setups
    // without poppler/mupdf, and -r72 keeps one page unit per pixel.
    for binary in ["gswin64c", "gswin32c", "gs"] {
        let status = Command::new(binary)
            .arg("-q")
            .arg("-dNOPAUSE")
            .arg("-dBATCH")
            .arg("-dSAFER")
            .arg("-sDEVICE=png16m")
            .arg("-r72")
            .arg(format!("-dFirstPage={page}"))
            .arg(format!("-dLastPage={page}"))
            .arg(format!("-sOutputFile={}", output_path.display()))
            .arg(pdf_path)
            .status();
        if let Ok(status) = status {
            if status.success() && output_path.is_file() {
                return Ok(output_path.to_path_buf());
            }
        }
    }
    bail!("failed to render PDF page with pdftoppm/mutool/gswin64c/gswin32c/gs")
}

fn write_json<T: Serialize>(path: &Path, value: &T, pretty: bool) -> Result<()> {
    let text = if pretty {
        serde_json::to_string_pretty(value)?
    } else {
        serde_json::to_string(value)?
    };
    fs::write(path, text).with_context(|| format!("写入 JSON 失败: {}", path.display()))
}

fn measurement_value(id: &str, value: f64) -> VisualMeasurement {
    VisualMeasurement {
        id: id.to_string(),
        value,
        unit: "ratio".to_string(),
    }
}

fn dark_ratio_in_rect(
    image: &image::RgbImage,
    x_min: f64,
    y_min: f64,
    x_max: f64,
    y_max: f64,
) -> f64 {
    let (width, height) = image.dimensions();
    let x_start = ((width as f64) * x_min).floor().clamp(0.0, width as f64) as u32;
    let y_start = ((height as f64) * y_min).floor().clamp(0.0, height as f64) as u32;
    let x_end = ((width as f64) * x_max).ceil().clamp(0.0, width as f64) as u32;
    let y_end = ((height as f64) * y_max).ceil().clamp(0.0, height as f64) as u32;
    dark_ratio_by_predicate(image, |x, y| {
        x >= x_start && x < x_end && y >= y_start && y < y_end
    })
}

fn dark_ratio_outside_rect(
    image: &image::RgbImage,
    x_min: f64,
    y_min: f64,
    x_max: f64,
    y_max: f64,
) -> f64 {
    let (width, height) = image.dimensions();
    let x_start = ((width as f64) * x_min).floor().clamp(0.0, width as f64) as u32;
    let y_start = ((height as f64) * y_min).floor().clamp(0.0, height as f64) as u32;
    let x_end = ((width as f64) * x_max).ceil().clamp(0.0, width as f64) as u32;
    let y_end = ((height as f64) * y_max).ceil().clamp(0.0, height as f64) as u32;
    dark_ratio_by_predicate(image, |x, y| {
        !(x >= x_start && x < x_end && y >= y_start && y < y_end)
    })
}

fn dark_geometry_in_rect(
    image: &image::RgbImage,
    x_min: f64,
    y_min: f64,
    x_max: f64,
    y_max: f64,
) -> Option<DarkGeometry> {
    let (width, height) = image.dimensions();
    let x_start = ((width as f64) * x_min).floor().clamp(0.0, width as f64) as u32;
    let y_start = ((height as f64) * y_min).floor().clamp(0.0, height as f64) as u32;
    let x_end = ((width as f64) * x_max).ceil().clamp(0.0, width as f64) as u32;
    let y_end = ((height as f64) * y_max).ceil().clamp(0.0, height as f64) as u32;
    if x_end <= x_start || y_end <= y_start {
        return None;
    }

    let mut dark_pixels = 0u64;
    let mut sum_x = 0.0;
    let mut sum_y = 0.0;
    for y in y_start..y_end {
        for x in x_start..x_end {
            let pixel = image.get_pixel(x, y);
            if pixel[0] < 45 && pixel[1] < 45 && pixel[2] < 45 {
                dark_pixels += 1;
                sum_x += x as f64 + 0.5;
                sum_y += y as f64 + 0.5;
            }
        }
    }
    if dark_pixels == 0 {
        return None;
    }

    let region_width = (x_end - x_start) as f64;
    let region_height = (y_end - y_start) as f64;
    let total_pixels = u64::from(x_end - x_start) * u64::from(y_end - y_start);
    Some(DarkGeometry {
        dark_ratio: ratio(dark_pixels, total_pixels),
        center_x: ((sum_x / dark_pixels as f64) - x_start as f64) / region_width,
        center_y: ((sum_y / dark_pixels as f64) - y_start as f64) / region_height,
    })
}

fn center_offset(x: f64, y: f64) -> f64 {
    ((x - 0.5).powi(2) + (y - 0.5).powi(2)).sqrt()
}

fn dark_ratio_by_predicate(image: &image::RgbImage, predicate: impl Fn(u32, u32) -> bool) -> f64 {
    let mut dark_pixels = 0u64;
    let mut total_pixels = 0u64;
    for (x, y, pixel) in image.enumerate_pixels() {
        if !predicate(x, y) {
            continue;
        }
        total_pixels += 1;
        if pixel[0] < 45 && pixel[1] < 45 && pixel[2] < 45 {
            dark_pixels += 1;
        }
    }
    ratio(dark_pixels, total_pixels)
}

fn issue_for_measurement(
    id: &str,
    severity: DiagnosticSeverity,
    value: f64,
    target: f64,
    high: bool,
) -> DiagnosticIssue {
    let direction = if high { "above" } else { "below" };
    DiagnosticIssue {
        kind: format!(
            "{}-{}",
            id.replace('.', "-"),
            if high { "high" } else { "low" }
        ),
        severity,
        confidence: 0.72,
        message: format!(
            "{id} is {direction} target: value {}, target {}",
            fmt_number(value),
            fmt_number(target)
        ),
        suggested_controls: suggested_controls_for_metric(id),
    }
}

fn suggested_controls_for_metric(id: &str) -> Vec<String> {
    match id {
        "center-spine.dark-ratio" => vec![
            "composition.grid.center-gap".to_string(),
            "composition.typography.text.size".to_string(),
            "composition.typography.title.size".to_string(),
            "decorations.fish-tail.top-y".to_string(),
            "decorations.fish-tail.bottom-y".to_string(),
        ],
        "page.dark-ratio" | "text-area.dark-ratio" => vec![
            "composition.typography.text.size".to_string(),
            "composition.typography.comment.size".to_string(),
        ],
        "title-band.dark-ratio" => vec![
            "composition.typography.title.size".to_string(),
            "decorations.fish-tail.top-y".to_string(),
        ],
        "pager-band.dark-ratio" => vec!["composition.typography.pager.size".to_string()],
        "title-band.center-x-offset" => vec![
            "composition.typography.title.size".to_string(),
            "composition.grid.center-gap".to_string(),
        ],
        "pager-band.center-x-offset" | "pager-band.center-y-offset" => {
            vec!["composition.typography.pager.size".to_string()]
        }
        "ornament.anchor-offset.max" => vec![
            "decorations.fish-tail.top-y".to_string(),
            "decorations.fish-tail.bottom-y".to_string(),
        ],
        "density.balance.left-right" => vec![
            "composition.grid.center-gap".to_string(),
            "composition.grid.row-offset".to_string(),
        ],
        "density.balance.top-bottom" | "top-band.dark-ratio" | "bottom-band.dark-ratio" => vec![
            "composition.grid.row-offset".to_string(),
            "decorations.fish-tail.top-y".to_string(),
            "decorations.fish-tail.bottom-y".to_string(),
        ],
        _ => vec!["composition.typography.text.size".to_string()],
    }
}

fn absolutize(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    Ok(std::env::current_dir()
        .context("读取当前工作目录失败")?
        .join(path))
}

fn load_scoring_config(template_path: &Path) -> Result<ScoringConfig> {
    let root = if template_path.is_dir() {
        template_path.to_path_buf()
    } else {
        template_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    };
    let path = root.join("scoring.toml");
    if !path.is_file() {
        return Ok(ScoringConfig::default());
    }
    let text = fs::read_to_string(&path)
        .with_context(|| format!("读取评分配置失败: {}", path.display()))?;
    let mut config = toml::from_str::<ScoringConfig>(&text)
        .with_context(|| format!("解析评分配置失败: {}", path.display()))?;
    let defaults = default_targets();
    for (key, value) in defaults {
        config.targets.entry(key).or_insert(value);
    }
    Ok(config)
}

fn diagnostic_penalty(diagnostic: &ImageDiagnostic, scoring: &ScoringConfig) -> f64 {
    diagnostic
        .measurements
        .iter()
        .filter_map(|measurement| {
            scoring
                .targets
                .get(&measurement.id)
                .map(|target| measurement_target_penalty(measurement.value, *target))
        })
        .sum()
}

fn measurement_target_penalty(value: f64, target: [f64; 2]) -> f64 {
    over(target[0], value) + over(value, target[1])
}

fn over(value: f64, limit: f64) -> f64 {
    (value - limit).max(0.0)
}

fn ratio(value: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    value as f64 / total as f64
}

fn measurement(diagnostic: &ImageDiagnostic, id: &str) -> Option<f64> {
    diagnostic
        .measurements
        .iter()
        .find(|measurement| measurement.id == id)
        .map(|measurement| measurement.value)
}

fn measurement_pair_delta(
    baseline: &ImageDiagnostic,
    candidate: &ImageDiagnostic,
    id: &str,
) -> f64 {
    let baseline = measurement(baseline, id).unwrap_or(0.0);
    let candidate = measurement(candidate, id).unwrap_or(baseline);
    (candidate - baseline).abs()
}

fn control<'a>(inspection: &'a HarnessInspection, id: &str) -> Option<&'a HarnessControl> {
    inspection.controls.iter().find(|control| control.id == id)
}

fn is_supported_control(id: &str) -> bool {
    SUPPORTED_CONTROLS.iter().any(|control| control.id == id)
}

fn supported_control(id: &str) -> Option<SupportedControl> {
    SUPPORTED_CONTROLS
        .iter()
        .copied()
        .find(|control| control.id == id)
}

fn normalize_proposed_value(control: &str, value: &str) -> Result<String> {
    match supported_control(control)
        .with_context(|| format!("unsupported control: {control}"))?
        .value_kind
    {
        "number" => Ok(fmt_number(parse_scalar(value)?)),
        "x,y" => {
            let (x, y) = parse_vector2(value)?;
            Ok(format!("{},{}", fmt_number(x), fmt_number(y)))
        }
        kind => bail!("unsupported control value kind: {kind}"),
    }
}

fn validate_operation_value(operation: &PatchOperation) -> Result<()> {
    normalize_proposed_value(&operation.control, &operation.proposed).map(|_| ())
}

fn proposal_change_cost(proposal: &PatchProposal) -> f64 {
    let structural = if proposal.plate_toml.is_some() {
        0.25
    } else {
        0.0
    };
    structural
        + proposal
            .operations
            .iter()
            .filter(|operation| operation.control != BASELINE_CONTROL)
            .map(operation_change_cost)
            .sum::<f64>()
}

fn operation_change_cost(operation: &PatchOperation) -> f64 {
    let Some(current) = operation.current.as_deref() else {
        return 0.02;
    };
    match supported_control(&operation.control).map(|control| control.value_kind) {
        Some("number") => {
            let Ok(current) = parse_scalar(current) else {
                return 0.02;
            };
            let Ok(proposed) = parse_scalar(&operation.proposed) else {
                return 0.02;
            };
            ((proposed - current).abs() / current.abs().max(1.0)).min(1.0) * 0.05
        }
        Some("x,y") => {
            let Ok((current_x, current_y)) = parse_vector2(current) else {
                return 0.02;
            };
            let Ok((proposed_x, proposed_y)) = parse_vector2(&operation.proposed) else {
                return 0.02;
            };
            let distance =
                ((proposed_x - current_x).powi(2) + (proposed_y - current_y).powi(2)).sqrt();
            distance.min(1.0) * 0.03
        }
        _ => 0.02,
    }
}

fn parse_scalar(value: &str) -> Result<f64> {
    value
        .trim()
        .parse::<f64>()
        .with_context(|| format!("expected numeric scalar value, got {value}"))
}

fn parse_vector2(value: &str) -> Result<(f64, f64)> {
    let (x, y) = value
        .split_once(',')
        .with_context(|| format!("expected vector2 value in x,y format, got {value}"))?;
    Ok((parse_scalar(x)?, parse_scalar(y)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_handles_zero_total() {
        assert_eq!(ratio(1, 0), 0.0);
        assert_eq!(ratio(1, 4), 0.25);
    }

    #[test]
    fn diagnostic_rect_converts_layout_origin_to_image_origin() {
        let page = PagePlan {
            width: 200.0,
            height: 100.0,
            unit: "px".to_string(),
            bleed: 0.0,
        };
        let rect = Rect {
            x: 50.0,
            y: 20.0,
            width: 40.0,
            height: 30.0,
        };
        let diagnostic = DiagnosticRect::from_layout_rect(&rect, &page);

        assert_eq!(diagnostic.x_min, 0.25);
        assert_eq!(diagnostic.x_max, 0.45);
        assert_eq!(diagnostic.y_min, 0.5);
        assert_eq!(diagnostic.y_max, 0.8);
    }

    #[test]
    fn dark_geometry_reports_region_relative_centroid() {
        let mut image = image::RgbImage::from_pixel(10, 10, image::Rgb([255, 255, 255]));
        image.put_pixel(6, 4, image::Rgb([0, 0, 0]));
        image.put_pixel(7, 5, image::Rgb([0, 0, 0]));

        let geometry = dark_geometry_in_rect(&image, 0.5, 0.2, 0.9, 0.8).expect("dark geometry");

        assert!((geometry.dark_ratio - (2.0 / 24.0)).abs() < 1e-9);
        assert!((geometry.center_x - 0.5).abs() < 1e-9);
        assert!((geometry.center_y - 0.5).abs() < 1e-9);
    }

    #[test]
    fn finds_measurement_by_id() {
        let diagnostic = ImageDiagnostic {
            target: "sample.png".into(),
            width: 1,
            height: 1,
            measurements: vec![VisualMeasurement {
                id: "page.dark-ratio".to_string(),
                value: 0.5,
                unit: "ratio".to_string(),
            }],
            issues: Vec::new(),
        };

        assert_eq!(measurement(&diagnostic, "page.dark-ratio"), Some(0.5));
        assert_eq!(measurement(&diagnostic, "missing"), None);
    }

    #[test]
    fn loop_plan_tracks_working_paths() {
        let run = plan_loop(
            "loop-1".to_string(),
            PathBuf::from("templates/classic-threadbound"),
            PathBuf::from("examples/basic.project.toml"),
            None,
            Some(PathBuf::from("sample.png")),
            Some(PathBuf::from("scan.png")),
            false,
            9,
            1,
            1,
            Some(1),
            2,
        );

        assert_eq!(run.template, run.working_template);
        assert_eq!(run.project, run.working_project);
        assert_eq!(run.iterations.len(), 2);
        assert!(
            run.reference_image
                .as_ref()
                .is_some_and(|path| path.ends_with("scan.png"))
        );
    }

    #[test]
    fn penalty_drops_when_metrics_improve() {
        let before = ImageDiagnostic {
            target: "before.png".into(),
            width: 1,
            height: 1,
            measurements: vec![
                VisualMeasurement {
                    id: "page.dark-ratio".to_string(),
                    value: 0.09,
                    unit: "ratio".to_string(),
                },
                VisualMeasurement {
                    id: "center-spine.dark-ratio".to_string(),
                    value: 0.11,
                    unit: "ratio".to_string(),
                },
            ],
            issues: Vec::new(),
        };
        let after = ImageDiagnostic {
            target: "after.png".into(),
            width: 1,
            height: 1,
            measurements: vec![
                VisualMeasurement {
                    id: "page.dark-ratio".to_string(),
                    value: 0.085,
                    unit: "ratio".to_string(),
                },
                VisualMeasurement {
                    id: "center-spine.dark-ratio".to_string(),
                    value: 0.09,
                    unit: "ratio".to_string(),
                },
            ],
            issues: Vec::new(),
        };

        let scoring = ScoringConfig::default();
        assert!(diagnostic_penalty(&after, &scoring) < diagnostic_penalty(&before, &scoring));
    }

    #[test]
    fn parses_string_values_from_toml_assignments() {
        assert_eq!(
            parse_string_value("id = \"main-text\"").as_deref(),
            Some("main-text")
        );
    }

    #[test]
    fn extracts_json_from_fenced_response() {
        let text = "```json\n{\"id\":\"x\",\"summary\":\"y\",\"confidence\":0.5,\"operations\":[],\"evidence\":[]}\n```";
        let json = extract_json_object(text).expect("json");
        assert!(json.starts_with('{'));
        assert!(json.ends_with('}'));
    }

    #[test]
    fn repairs_truncated_json_tail() {
        let repaired = repair_json_tail(r#"{"proposals":[{"id":"x"}"#);
        let value = serde_json::from_str::<Value>(&repaired).expect("valid repaired json");
        assert!(value.get("proposals").is_some());
    }

    #[test]
    fn change_cost_prefers_smaller_scalar_move() {
        let small = PatchProposal {
            id: "small".to_string(),
            summary: "small".to_string(),
            confidence: 1.0,
            operations: vec![PatchOperation {
                control: "composition.typography.text.size".to_string(),
                action: PatchAction::Set,
                current: Some("60".to_string()),
                proposed: "58".to_string(),
                reason: "test".to_string(),
            }],
            plate_toml: None,
            evidence: Vec::new(),
        };
        let large = PatchProposal {
            id: "large".to_string(),
            summary: "large".to_string(),
            confidence: 1.0,
            operations: vec![PatchOperation {
                control: "composition.typography.text.size".to_string(),
                action: PatchAction::Set,
                current: Some("60".to_string()),
                proposed: "48".to_string(),
                reason: "test".to_string(),
            }],
            plate_toml: None,
            evidence: Vec::new(),
        };

        assert!(proposal_change_cost(&small) < proposal_change_cost(&large));
    }

    #[test]
    fn candidate_score_prioritizes_penalty_over_style_cost() {
        let good = CandidateScoreBreakdown {
            penalty: 0.0,
            change_cost: 0.05,
            density_drift: 0.01,
            center_drift: 0.01,
            left_right_balance: 0.0,
            top_bottom_balance: 0.0,
            complexity_cost: 0.002,
        };
        let bad = CandidateScoreBreakdown {
            penalty: 0.01,
            change_cost: 0.0,
            density_drift: 0.0,
            center_drift: 0.0,
            left_right_balance: 0.0,
            top_bottom_balance: 0.0,
            complexity_cost: 0.0,
        };

        let scoring = ScoringConfig::default();
        assert!(candidate_score(&good, &scoring) < candidate_score(&bad, &scoring));
    }

    #[test]
    fn target_penalty_counts_outside_range() {
        assert_eq!(measurement_target_penalty(0.5, [0.25, 0.75]), 0.0);
        assert!((measurement_target_penalty(0.8, [0.25, 0.75]) - 0.05).abs() < 1e-9);
        assert!((measurement_target_penalty(0.2, [0.25, 0.75]) - 0.05).abs() < 1e-9);
    }

    #[test]
    fn samples_first_middle_and_last_book_pages_evenly() {
        assert_eq!(evenly_sample_pages(2, 10, 3), vec![2, 6, 10]);
        assert_eq!(evenly_sample_pages(2, 4, 9), vec![2, 3, 4]);
        assert_eq!(evenly_sample_pages(2, 10, 1), vec![6]);
    }

    #[test]
    fn percentile_uses_sorted_nearest_rank() {
        let values = [0.1, 0.2, 0.3, 0.4, 0.5];
        assert_eq!(percentile(&values, 0.0), 0.1);
        assert_eq!(percentile(&values, 0.5), 0.3);
        assert_eq!(percentile(&values, 1.0), 0.5);
    }

    #[test]
    fn vision_prompt_mentions_reference_before_render() {
        let image = |width, height| VisionImage {
            media_type: "image/jpeg".to_string(),
            jpeg: vec![0xff, 0xd8],
            data_base64: "AA==".to_string(),
            width,
            height,
        };
        let render = image(1600, 1459);
        let reference = image(1200, 1000);
        let fragment = vision_prompt_fragment(Some(&render), Some(&reference));
        assert!(fragment.contains("reference scan"));
        assert!(fragment.contains("current render"));
        assert!(fragment.contains("1200x1000"));
        assert!(fragment.contains("1600x1459"));
        assert!(
            fragment.find("reference scan").unwrap() < fragment.find("current render").unwrap()
        );
        assert!(vision_prompt_fragment(Some(&render), None).contains("rendered sample"));
        assert!(vision_prompt_fragment(None, Some(&reference)).is_empty());
    }

    #[test]
    fn strips_toml_code_fences() {
        assert_eq!(
            strip_code_fences("```toml\n[plate]\nid = \"x\"\n```"),
            "[plate]\nid = \"x\""
        );
        assert_eq!(strip_code_fences("```\n[plate]\n```"), "[plate]");
        assert_eq!(strip_code_fences("  [plate]  "), "[plate]");
    }

    #[test]
    fn proposal_signature_tracks_plate_text() {
        let proposal = |plate: &str| PatchProposal {
            id: "structural".to_string(),
            summary: "structural".to_string(),
            confidence: 1.0,
            operations: Vec::new(),
            plate_toml: Some(plate.to_string()),
            evidence: Vec::new(),
        };
        let first = proposal("[plate]\nid = \"a\"");
        let second = proposal("[plate]\nid = \"b\"");
        assert_ne!(proposal_signature(&first), proposal_signature(&second));
        assert_eq!(
            proposal_signature(&first),
            proposal_signature(&first.clone())
        );
    }

    #[test]
    fn structural_plate_proposal_is_applied_and_validated() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/shuowen-jichuan");
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let parent = std::env::temp_dir().join(format!("luma-structural-{nanos}"));
        let root = parent.join("shuowen-jichuan");
        fs::create_dir_all(&root).expect("create temp package");
        for file in ["template.toml", "plate.toml", "preview.toml"] {
            fs::copy(source.join(file), root.join(file)).expect("copy template file");
        }

        let original = fs::read_to_string(root.join("plate.toml")).expect("read plate");
        let replacement = original
            .replace("center_gap = 260", "center_gap = 310")
            .replace(
                "id = \"shuowen-jichuan\"",
                "id = \"wrong-id-that-must-be-rewritten\"",
            );
        let proposal = PatchProposal {
            id: "structural-test".to_string(),
            summary: "structural test".to_string(),
            confidence: 1.0,
            operations: Vec::new(),
            plate_toml: Some(replacement),
            evidence: Vec::new(),
        };

        apply_proposal_to_template(&root, &proposal).expect("apply plate proposal");

        let package = TemplatePackage::load(&root).expect("load updated package");
        package
            .validate_package()
            .expect("validate updated package");
        assert_eq!(
            package.plate.as_ref().expect("plate").plate.id,
            "shuowen-jichuan"
        );
        let updated = fs::read_to_string(root.join("plate.toml")).expect("read updated plate");
        assert!(updated.contains("center_gap = 310"));
        assert!(!updated.contains("wrong-id-that-must-be-rewritten"));

        fs::remove_dir_all(parent).expect("remove temp package");
    }

    #[test]
    fn promotes_accepted_template_with_backup() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let parent = std::env::temp_dir().join(format!("luma-promote-{nanos}"));
        let repo = parent.join("repo");
        let source_template =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/shuowen-jichuan");
        fs::create_dir_all(repo.join("templates")).expect("create repo");
        fs::write(repo.join("Cargo.toml"), "[package]\nname = \"x\"\n").expect("write manifest");

        let destination = repo.join("templates").join("shuowen-jichuan");
        let source = parent.join("loop").join("iter-001").join("shuowen-jichuan");
        for root in [&destination, &source] {
            fs::create_dir_all(root).expect("create package");
            for file in ["template.toml", "plate.toml", "preview.toml"] {
                fs::copy(source_template.join(file), root.join(file)).expect("copy template file");
            }
        }
        let plate = fs::read_to_string(source.join("plate.toml")).expect("read source plate");
        fs::write(
            source.join("plate.toml"),
            plate.replace("center_gap = 260", "center_gap = 310"),
        )
        .expect("write source plate");

        let loop_json = serde_json::json!({
            "id": "loop-promote-test",
            "status": "complete",
            "template": destination.display().to_string(),
            "project": parent.join("project.toml").display().to_string(),
            "working_template": source.display().to_string(),
            "working_project": parent.join("candidate.project.toml").display().to_string(),
            "sample_image": null,
            "render_from": 1,
            "render_to": 1,
            "test_pages": 1,
            "iterations": [{
                "index": 1,
                "state": "evaluated",
                "diagnostic": null,
                "proposal": null,
                "candidate_diagnostic": null,
                "candidate_template": source.display().to_string(),
                "candidate_project": parent.join("candidate.project.toml").display().to_string(),
                "candidate_image": null,
                "decision": {"accepted": true, "reason": "test acceptance"}
            }]
        });
        let loop_path = parent.join("loop").join("loop.json");
        fs::write(
            &loop_path,
            serde_json::to_string_pretty(&loop_json).expect("serialize loop"),
        )
        .expect("write loop");

        let dry = promote_loop_run(&loop_path, None, false, true, false).expect("dry run");
        assert!(dry.dry_run);
        assert!(dry.backup.is_some());
        assert_eq!(dry.accepted_iteration, Some(1));
        assert!(
            fs::read_to_string(destination.join("plate.toml"))
                .expect("destination plate")
                .contains("center_gap = 260"),
            "dry run must not modify the destination"
        );

        let report = promote_loop_run(&loop_path, None, true, false, false).expect("promote");
        assert!(!report.dry_run);
        assert_eq!(report.template_id, "shuowen-jichuan");
        assert_eq!(report.files, 3);
        let backup = report.backup.clone().expect("backup");
        assert!(backup.is_dir(), "backup directory should exist");
        assert!(
            fs::read_to_string(backup.join("plate.toml"))
                .expect("backup plate")
                .contains("center_gap = 260"),
            "backup should keep the previous plate"
        );
        assert!(
            fs::read_to_string(destination.join("plate.toml"))
                .expect("promoted plate")
                .contains("center_gap = 310"),
            "destination should receive the accepted plate"
        );

        let second = promote_loop_run(&loop_path, None, false, false, false);
        assert!(second.is_err(), "existing destination requires --force");

        fs::remove_dir_all(parent).expect("remove temp repo");
    }

    #[test]
    fn calibrated_targets_wrap_measurements_with_tolerance() {
        let measurements = vec![
            VisualMeasurement {
                id: "page.dark-ratio".to_string(),
                value: 0.08,
                unit: "ratio".to_string(),
            },
            VisualMeasurement {
                id: "top-band.dark-ratio".to_string(),
                value: 0.0,
                unit: "ratio".to_string(),
            },
            VisualMeasurement {
                id: "title-band.center-x-offset".to_string(),
                value: 0.02,
                unit: "ratio".to_string(),
            },
        ];
        let targets = calibrated_targets(
            &measurements,
            [
                "page.dark-ratio",
                "top-band.dark-ratio",
                "title-band.center-x-offset",
                "missing",
            ]
            .into_iter(),
            0.1,
            0.003,
        );
        let page = targets.get("page.dark-ratio").expect("page target");
        assert!((page[0] - 0.072).abs() < 1e-9);
        assert!((page[1] - 0.088).abs() < 1e-9);
        let top = targets.get("top-band.dark-ratio").expect("top target");
        assert_eq!(top[0], 0.0);
        assert!((top[1] - 0.003).abs() < 1e-9);
        assert!(!targets.contains_key("missing"));
    }

    #[test]
    fn rendered_scoring_toml_round_trips() {
        let mut targets = BTreeMap::new();
        targets.insert("page.dark-ratio".to_string(), [0.07, 0.09]);
        targets.insert("top-band.dark-ratio".to_string(), [0.0, 0.003]);
        let weights = ScoringConfig::default().weights;
        let text = render_scoring_toml(
            "Test (test-id)",
            Path::new("render.png"),
            &targets,
            &weights,
            0.12,
            0.003,
        );
        let parsed: ScoringConfig = toml::from_str(&text).expect("parse scoring");
        assert_eq!(parsed.targets.len(), 2);
        assert_eq!(parsed.targets["page.dark-ratio"], [0.07, 0.09]);
        assert_eq!(parsed.weights.penalty, weights.penalty);
    }

    #[test]
    fn loop_report_summarizes_decisions() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("luma-loop-report-{nanos}"));
        fs::create_dir_all(&dir).expect("create dir");
        let loop_json = json!({
            "id": "loop-report-test",
            "status": "complete",
            "template": "templates/a",
            "project": "p.toml",
            "working_template": "templates/a",
            "working_project": "p.toml",
            "sample_image": null,
            "render_from": 1,
            "render_to": 1,
            "test_pages": 1,
            "iterations": [{
                "index": 1,
                "state": "evaluated",
                "diagnostic": {
                    "target": "before.png",
                    "width": 10,
                    "height": 10,
                    "measurements": [
                        {"id": "page.dark-ratio", "value": 0.05, "unit": "ratio"},
                        {"id": "text-area.dark-ratio", "value": 0.06, "unit": "ratio"}
                    ],
                    "issues": []
                },
                "proposal": {
                    "id": "grow-type",
                    "summary": "grow the type",
                    "confidence": 0.8,
                    "operations": [{
                        "control": "composition.typography.text.size",
                        "action": "set",
                        "current": "128",
                        "proposed": "156",
                        "reason": "density"
                    }],
                    "plate_toml": null,
                    "evidence": []
                },
                "candidate_diagnostic": {
                    "target": "after.png",
                    "width": 10,
                    "height": 10,
                    "measurements": [
                        {"id": "page.dark-ratio", "value": 0.07, "unit": "ratio"},
                        {"id": "text-area.dark-ratio", "value": 0.09, "unit": "ratio"}
                    ],
                    "issues": []
                },
                "candidate_template": "templates/candidate",
                "candidate_project": "candidate.toml",
                "candidate_image": "candidate.png",
                "decision": {"accepted": true, "reason": "penalty 0.1 -> 0"}
            }]
        });
        let path = dir.join("loop.json");
        fs::write(
            &path,
            serde_json::to_string_pretty(&loop_json).expect("serialize"),
        )
        .expect("write loop");
        let iter_dir = dir.join("iter-001");
        fs::create_dir_all(&iter_dir).expect("iter dir");
        let ranking = json!([
            {
                "proposal": {"id": "grow-type", "summary": "grow", "plate_toml": null},
                "penalty": 0.05,
                "score": 5.0,
                "image": "candidate.png"
            },
            {
                "proposal": {"id": "widen-gap", "summary": "gap", "plate_toml": "[plate]"},
                "penalty": 0.07,
                "score": 7.0,
                "image": "other.png"
            }
        ]);
        fs::write(
            iter_dir.join("candidate-ranking.json"),
            serde_json::to_string_pretty(&ranking).expect("serialize ranking"),
        )
        .expect("write ranking");
        let markdown = loop_report_markdown(&path).expect("markdown report");
        assert!(markdown.contains("grow the type"));
        assert!(markdown.contains("accepted"));
        assert!(markdown.contains("0.05 → 0.07"));
        assert!(markdown.contains("candidate.png"));
        assert!(markdown.contains("candidates evaluated: 2"));
        assert!(
            markdown.contains("`grow-type` — penalty 0.05, score 5 (structural: false) (selected)")
        );
        assert!(markdown.contains("`widen-gap` — penalty 0.07, score 7 (structural: true)"));
        let report = loop_report_json(&path).expect("json report");
        assert_eq!(report["iterations"][0]["accepted"], json!(true));
        assert_eq!(
            report["iterations"][0]["candidates"][0]["proposal"],
            json!("grow-type")
        );
        assert_eq!(
            report["iterations"][0]["candidates"][1]["structural"],
            json!(true)
        );
        assert_eq!(
            report["iterations"][0]["metrics"]["text-area.dark-ratio"],
            json!([0.06, 0.09])
        );
        assert_eq!(report["provider"], Value::Null);
        fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn repair_prompt_carries_error_and_original_prompt() {
        let error = anyhow::anyhow!("AI response was not JSON: nope");
        let prompt = build_repair_prompt("ORIGINAL-PROMPT", "not json", &error);
        assert!(prompt.contains("ORIGINAL-PROMPT"));
        assert!(prompt.contains("not json"));
        assert!(prompt.contains("Parser error"));
        assert!(prompt.contains("Return ONLY the corrected JSON"));
    }

    #[test]
    fn plate_diff_reports_scalar_and_frame_changes() {
        let before = concat!(
            "[plate]\nid = \"demo\"\nname = \"Demo\"\nversion = 1\n",
            "[page]\nwidth = 100\nheight = 100\n",
            "[safe_area]\ntop = 30\nbottom = 10\n",
            "[[frames]]\nid = \"main\"\nkind = \"text-flow\"\nx = 1\ny = 2\nwidth = 10\nheight = 20\n",
        );
        let after = concat!(
            "[plate]\nid = \"renamed\"\nname = \"Demo\"\nversion = 1\n",
            "[page]\nwidth = 120\nheight = 100\n",
            "[safe_area]\ntop = 10\nbottom = 30\n",
            "[[frames]]\nid = \"main\"\nkind = \"text-flow\"\nx = 1\ny = 42\nwidth = 10\nheight = 20\n",
        );
        let changes = plate_diff(before, after);
        assert!(
            changes.iter().any(|line| line == "page.width: 100 -> 120"),
            "{changes:?}"
        );
        assert!(
            changes.iter().any(|line| line == "safe_area.top: 30 -> 10"),
            "{changes:?}"
        );
        assert!(
            changes.iter().any(|line| line == "frames[main].y: 2 -> 42"),
            "{changes:?}"
        );
        assert!(
            !changes.iter().any(|line| line.starts_with("plate.")),
            "plate metadata is excluded: {changes:?}"
        );
    }

    #[test]
    fn empty_proposal_set_is_not_a_parse_error() {
        let inspection = HarnessInspection {
            target: PathBuf::from("template"),
            summary: String::new(),
            controls: Vec::new(),
            capabilities: Vec::new(),
            warnings: Vec::new(),
        };
        let diagnostic = ImageDiagnostic {
            target: PathBuf::from("page.png"),
            width: 10,
            height: 10,
            measurements: Vec::new(),
            issues: Vec::new(),
        };
        let proposals = parse_ai_proposals(r#"{"proposals": []}"#, &inspection, &diagnostic)
            .expect("empty set");
        assert!(proposals.is_empty());
    }

    #[test]
    fn scoring_prompt_lists_targets_and_weights() {
        let mut targets = HashMap::new();
        targets.insert("page.dark-ratio".to_string(), [0.065, 0.09]);
        targets.insert("text-area.dark-ratio".to_string(), [0.08, 0.115]);
        let config = ScoringConfig {
            targets,
            weights: ScoringConfig::default().weights,
        };
        let fragment = scoring_prompt_fragment(&config);
        assert!(fragment.contains("`page.dark-ratio`: [0.065, 0.09]"));
        assert!(fragment.contains("`text-area.dark-ratio`: [0.08, 0.115]"));
        assert!(fragment.contains("Weights: penalty="));
    }
}
