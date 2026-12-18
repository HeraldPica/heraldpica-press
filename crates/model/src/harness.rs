use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesignIntent {
    pub id: String,
    pub style: String,
    #[serde(default)]
    pub reading_order: ReadingOrder,
    #[serde(default)]
    pub density: Density,
    #[serde(default)]
    pub constraints: IntentConstraints,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReadingOrder {
    #[default]
    VerticalRtl,
    VerticalLtr,
    HorizontalLtr,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Density {
    Sparse,
    Medium,
    #[default]
    Dense,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IntentConstraints {
    #[serde(default)]
    pub preserve_page_rhythm: bool,
    #[serde(default)]
    pub avoid_orphan_annotations: bool,
    #[serde(default)]
    pub prefer_visual_balance: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessInspection {
    pub target: PathBuf,
    pub summary: String,
    pub controls: Vec<HarnessControl>,
    pub capabilities: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessControl {
    pub id: String,
    pub kind: String,
    pub current: String,
    pub affects: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageDiagnostic {
    pub target: PathBuf,
    pub width: u32,
    pub height: u32,
    pub measurements: Vec<VisualMeasurement>,
    pub issues: Vec<DiagnosticIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchProposal {
    pub id: String,
    pub summary: String,
    pub confidence: f64,
    pub operations: Vec<PatchOperation>,
    /// Complete `plate.toml` text for a structural proposal. When present the
    /// engine replaces the candidate plate instead of only patching scalars.
    #[serde(default)]
    pub plate_toml: Option<String>,
    pub evidence: Vec<ProposalEvidence>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchProposalSet {
    pub proposals: Vec<PatchProposal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoopRun {
    pub id: String,
    pub status: LoopStatus,
    pub template: PathBuf,
    pub project: PathBuf,
    pub working_template: PathBuf,
    pub working_project: PathBuf,
    #[serde(default)]
    pub ai: Option<LoopAiConfig>,
    #[serde(default)]
    pub whole_book: bool,
    #[serde(default = "default_loop_sample_pages")]
    pub sample_pages: usize,
    pub sample_image: Option<PathBuf>,
    /// Optional reference scan shown to a vision model next to the render.
    #[serde(default)]
    pub reference_image: Option<PathBuf>,
    #[serde(default)]
    pub sample_images: Vec<PathBuf>,
    pub render_from: usize,
    pub render_to: usize,
    pub test_pages: Option<usize>,
    pub iterations: Vec<LoopIteration>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoopAiConfig {
    pub provider: HarnessAiProvider,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default = "default_ai_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_ai_temperature")]
    pub temperature: f64,
    /// Send the rendered sample to the provider as an image, so a multimodal
    /// model can judge the page instead of only reading diagnostic numbers.
    #[serde(default)]
    pub vision: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessAiProvider {
    OpenAi,
    Anthropic,
    DeepSeek,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoopStatus {
    Planned,
    Running,
    Complete,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoopIteration {
    pub index: usize,
    pub state: LoopIterationState,
    pub diagnostic: Option<ImageDiagnostic>,
    #[serde(default)]
    pub book_diagnostic: Option<BookDiagnostic>,
    pub proposal: Option<PatchProposal>,
    pub candidate_diagnostic: Option<ImageDiagnostic>,
    #[serde(default)]
    pub candidate_book_diagnostic: Option<BookDiagnostic>,
    pub candidate_template: Option<PathBuf>,
    pub candidate_project: Option<PathBuf>,
    pub candidate_image: Option<PathBuf>,
    pub decision: LoopDecision,
    /// Human-readable changes when the proposal replaced `plate.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural_diff: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookDiagnostic {
    pub pdf: PathBuf,
    pub page_count: usize,
    pub sampled_pages: Vec<usize>,
    pub pages: Vec<BookPageDiagnostic>,
    pub aggregate: ImageDiagnostic,
    pub mean_penalty: f64,
    pub max_penalty: f64,
    pub worst_page: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookPageDiagnostic {
    pub page: usize,
    pub image: PathBuf,
    pub diagnostic: ImageDiagnostic,
    pub penalty: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoopIterationState {
    Planned,
    Diagnosed,
    Proposed,
    Rendered,
    Evaluated,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoopDecision {
    pub accepted: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchOperation {
    pub control: String,
    pub action: PatchAction,
    pub current: Option<String>,
    pub proposed: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PatchAction {
    Set,
    Increase,
    Decrease,
    Move,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProposalEvidence {
    pub source: String,
    pub metric: String,
    pub value: f64,
    pub target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualMeasurement {
    pub id: String,
    pub value: f64,
    pub unit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticIssue {
    pub kind: String,
    pub severity: DiagnosticSeverity,
    pub confidence: f64,
    pub message: String,
    pub suggested_controls: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Error,
}

fn default_ai_max_tokens() -> u32 {
    2048
}

fn default_ai_temperature() -> f64 {
    0.2
}

fn default_loop_sample_pages() -> usize {
    9
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_ai_config_defaults_to_text_only() {
        let config: LoopAiConfig = serde_json::from_str(
            r#"{"provider":"deep-seek","model":"deepseek-v4.1-flash","max_tokens":2048,"temperature":0.1}"#,
        )
        .expect("loop ai config");
        assert!(!config.vision);
        assert_eq!(config.max_tokens, 2048);
        assert_eq!(config.temperature, 0.1);
    }

    #[test]
    fn loop_ai_config_can_enable_vision() {
        let config: LoopAiConfig =
            serde_json::from_str(r#"{"provider":"deep-seek","vision":true}"#)
                .expect("loop ai config");
        assert!(config.vision);
        assert_eq!(config.max_tokens, 2048);
        assert_eq!(config.temperature, 0.2);
    }

    #[test]
    fn loop_run_round_trips_the_vision_flag() {
        let run = LoopRun {
            id: "loop-test".to_string(),
            status: LoopStatus::Planned,
            template: "templates/a".into(),
            project: "p.toml".into(),
            working_template: "templates/a".into(),
            working_project: "p.toml".into(),
            ai: Some(LoopAiConfig {
                provider: HarnessAiProvider::DeepSeek,
                model: Some("deepseek-v4.1-flash".to_string()),
                max_tokens: 1024,
                temperature: 0.2,
                vision: true,
            }),
            whole_book: false,
            sample_pages: 9,
            sample_image: None,
            reference_image: Some("scan.jpg".into()),
            sample_images: Vec::new(),
            render_from: 1,
            render_to: 1,
            test_pages: Some(1),
            iterations: Vec::new(),
        };
        let json = serde_json::to_string(&run).expect("serialize");
        assert!(json.contains("\"vision\":true"));
        let parsed: LoopRun = serde_json::from_str(&json).expect("parse");
        assert!(parsed.ai.expect("ai").vision);
        assert_eq!(parsed.reference_image, Some("scan.jpg".into()));
    }

    #[test]
    fn patch_proposal_carries_optional_plate_toml() {
        let proposal: PatchProposal = serde_json::from_str(
            r#"{"id":"x","summary":"s","confidence":0.5,"operations":[],"plate_toml":"[plate]\nid = \"x\"","evidence":[]}"#,
        )
        .expect("proposal");
        assert_eq!(proposal.plate_toml.as_deref(), Some("[plate]\nid = \"x\""));

        let legacy: PatchProposal = serde_json::from_str(
            r#"{"id":"x","summary":"s","confidence":0.5,"operations":[],"evidence":[]}"#,
        )
        .expect("legacy proposal");
        assert!(legacy.plate_toml.is_none());
    }
}
