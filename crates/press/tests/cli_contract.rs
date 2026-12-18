//! End-to-end contract tests for the agent-facing CLI.
//!
//! These lock the JSON envelope, the exit-code taxonomy and the fact that the
//! layout plan is emitted as the documented `LayoutPlan` document.
use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_press");

fn run(args: &[&str]) -> (i32, Value) {
    let output = Command::new(BIN)
        .args(args)
        .output()
        .expect("spawn lumaleaf-press");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let parsed: Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|err| {
        panic!("stdout is not exactly one JSON document ({err}):\n{stdout}\nstderr:\n{stderr}")
    });
    (output.status.code().unwrap_or(-1), parsed)
}

fn shuowen_template() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../templates/shuowen-jichuan")
        .to_string_lossy()
        .to_string()
}

fn sample_project() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/sample.project.toml")
        .to_string_lossy()
        .to_string()
}

fn make_pdf(dir: &std::path::Path, width: f64, height: f64) -> PathBuf {
    let path = dir.join("artifact.pdf");
    let mut pdf = engine::pdf::PdfRenderer::new(
        width,
        height,
        "artifact".to_string(),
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

#[test]
fn capabilities_is_self_describing_json() {
    let (code, value) = run(&["capabilities", "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["ok"], true);
    let commands = value["data"]["commands"]
        .as_array()
        .expect("commands array");
    assert!(commands.len() >= 8);
    let global_args = value["data"]["global_args"]
        .as_array()
        .expect("global args");
    assert!(global_args.iter().any(|arg| arg["long"] == "--json"));
    assert_eq!(value["data"]["exit_codes"]["3"], "input");
    assert_eq!(value["data"]["exit_codes"]["4"], "dependency");
    assert!(
        value["data"]["diagnostics"]
            .as_array()
            .expect("diagnostics table")
            .iter()
            .any(|entry| entry["code"] == "E_PAGE_MEDIABOX_MISMATCH")
    );
    assert!(
        value["data"]["diagnostics"]
            .as_array()
            .expect("diagnostics table")
            .iter()
            .any(|entry| entry["code"] == "W_OPEN_PUSHED" && entry["stage"] == "typeset"),
        "typeset-stage diagnostics must be published too"
    );
}

#[test]
fn template_plan_emits_a_layout_plan() {
    let template = shuowen_template();
    let (code, value) = run(&["template", "plan", &template, "--json"]);
    assert_eq!(code, 0, "{value}");
    let layout = &value["data"]["layout"];
    assert_eq!(layout["page"]["width"], 5944.0);
    let frames = layout["frames"].as_array().expect("frames");
    assert_eq!(frames.len(), 3);
    let grid = &frames
        .iter()
        .find(|frame| frame["grid"].is_object())
        .expect("text grid")["grid"];
    assert_eq!(grid["positions"].as_array().expect("cells").len(), 480);
    let first = &grid["positions"][0];
    assert!(first["column"].is_number() && first["row"].is_number());
}

#[test]
fn template_plan_hash_is_stable_across_runs() {
    let template = shuowen_template();
    let (_, first) = run(&["template", "plan", &template, "--json"]);
    let (_, second) = run(&["template", "plan", &template, "--json"]);
    let hash = first["data"]["layout_hash"]
        .as_str()
        .expect("layout_hash present");
    assert!(hash.starts_with("sha256:"), "unexpected hash: {hash}");
    assert_eq!(hash, second["data"]["layout_hash"]);
    assert_eq!(hash, first["data"]["mu_hash"]);
    assert!(first["data"]["layout_hash_legacy"]
        .as_str()
        .unwrap()
        .starts_with("fnv1a64:"));
}

#[test]
fn missing_template_exits_with_dependency_code() {
    let (code, value) = run(&["template", "plan", "templates/does-not-exist", "--json"]);
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "E_DEPENDENCY");
    assert!(value["error"]["hint"].is_string());
}

#[test]
fn unsupported_json_is_rejected_before_running() {
    let (code, value) = run(&["background", "canvas", "--canvas", "24_paper", "--json"]);
    assert_eq!(code, 3, "{value}");
    assert_eq!(value["error"]["code"], "E_INPUT");
}

#[test]
fn schema_document_is_published() {
    let (code, value) = run(&["schema", "--kind", "layout-plan", "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(
        value["data"]["schema"]["$id"],
        "https://lumaleaf.press/schema/layout-plan/1"
    );
    assert_eq!(value["data"]["kind"], "layout-plan");
}

#[test]
fn render_dry_run_keeps_stdout_json_only() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/basic.project.toml")
        .to_string_lossy()
        .to_string();
    let output = Command::new(BIN)
        .args(["render", "--project", &manifest, "--dry-run", "--json"])
        .output()
        .expect("spawn lumaleaf-press");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(
        output.status.success(),
        "render failed: {stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|err| {
        panic!("stdout must be exactly one JSON document ({err}):\n{stdout}")
    });
    assert_eq!(value["ok"], true);
    assert_eq!(value["data"]["dry_run"], true);
    assert_eq!(value["data"]["mode"], "project");
}

#[test]
fn typeset_emits_placed_glyph_summary() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("lumaleaf-typeset-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("text")).expect("temp dir");
    let template = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../templates/classic-threadbound")
        .to_string_lossy()
        .replace('\\', "/");
    fs::write(
        dir.join("project.toml"),
        format!(
            "[project]\nname = \"t\"\ntemplate = \"{template}\"\n\n[source]\nbook_id = \"t\"\ntext_dir = \"text\"\n\n[fonts]\ntext = \"font.ttf\"\n\n[output]\ndir = \"out\"\nformat = \"pdf\"\n"
        ),
    )
    .expect("manifest");
    fs::write(
        dir.join("text/001.txt"),
        "天地玄黃，宇宙洪荒。《春秋》左氏傳【注文測試】",
    )
    .expect("text");
    let manifest = dir.join("project.toml").to_string_lossy().to_string();

    let (code, value) = run(&["typeset", "--project", &manifest, "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["ok"], true);
    assert_eq!(value["data"]["page_count"], 1);
    assert!(value["data"]["item_count"].as_u64().expect("item count") >= 10);

    let (full_code, full) = run(&["typeset", "--project", &manifest, "--json", "--full"]);
    assert_eq!(full_code, 0, "{full}");
    let items = full["data"]["typeset"]["pages"][0]["items"]
        .as_array()
        .expect("items");
    assert!(items.iter().any(|item| item["role"] == "comment"));
    assert!(items.iter().any(|item| item["kind"] == "book-line"));
    assert!(items.iter().any(|item| item["kind"] == "glyph"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn inspect_resolves_a_cell_address() {
    let project = sample_project();
    let (code, value) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "page:1/cell:0",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["address"]["page"], 1);
    assert_eq!(value["data"]["address"]["cell"], 0);
    assert!(value["data"]["address"]["column"].is_number());
    assert!(value["data"]["address"]["row"].is_number());
    assert!(value["data"]["item_count"].as_u64().expect("count") >= 1);
    assert!(value["data"]["items"][0]["ch"].is_string());
}

#[test]
fn inspect_summarizes_a_page() {
    let project = sample_project();
    let (code, value) = run(&["inspect", "--project", &project, "--at", "page:1", "--json"]);
    assert_eq!(code, 0, "{value}");
    assert!(value["data"]["page_item_count"].as_u64().expect("items") > 0);
    assert!(value["data"]["counts"]["glyph.text"].is_number());
}

#[test]
fn inspect_rejects_bad_addresses() {
    let project = sample_project();
    let (code, value) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "page:1/cell:999999",
        "--json",
    ]);
    assert_eq!(code, 3, "{value}");
    assert_eq!(value["error"]["code"], "E_INPUT");

    let (bad_code, _) = run(&["inspect", "--project", &project, "--at", "nonsense", "--json"]);
    assert_eq!(bad_code, 3);
}

#[test]
fn verify_accepts_a_structural_pdf() {
    let dir = std::env::temp_dir().join(format!("lumaleaf-verify-ok-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let pdf = make_pdf(&dir, 100.0, 200.0).to_string_lossy().to_string();
    let (code, value) = run(&["verify", &pdf, "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["passed"], true);
    assert_eq!(value["data"]["page_count"], 1);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn verify_rejects_page_box_mismatch_with_details() {
    let dir = std::env::temp_dir().join(format!("lumaleaf-verify-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let pdf = make_pdf(&dir, 100.0, 200.0).to_string_lossy().to_string();
    let project = sample_project();
    let (code, value) = run(&["verify", &pdf, "--project", &project, "--json"]);
    assert_eq!(code, 6, "{value}");
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "E_PAGE_MEDIABOX_MISMATCH");
    assert!(value["error"]["details"]["checks"].is_array());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn verify_reports_missing_pdf_as_dependency() {
    let dir = std::env::temp_dir().join(format!("lumaleaf-verify-missing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let missing = dir.join("nope.pdf").to_string_lossy().to_string();
    let (code, value) = run(&["verify", &missing, "--json"]);
    assert_eq!(code, 4, "{value}");
    assert_eq!(value["error"]["code"], "E_DEPENDENCY");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn template_show_reports_the_effective_grid_from_the_plate() {
    let template = shuowen_template();
    let (code, value) = run(&["template", "show", &template, "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["effective_grid"]["source"], "plate");
    assert_eq!(value["data"]["effective_grid"]["columns"], 24);
    assert_eq!(value["data"]["effective_grid"]["rows"], 20);
    let warnings = value["warnings"].as_array().cloned().unwrap_or_default();
    assert!(
        warnings.iter().all(|warning| !warning["message"]
            .as_str()
            .unwrap_or_default()
            .contains("W_GRID_MISMATCH")),
        "repo template should agree with its plate: {warnings:?}"
    );
}

#[test]
fn inspect_resolves_column_and_row_addresses() {
    let project = sample_project();
    let (_, by_cell) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "page:1/cell:0",
        "--json",
    ]);
    let (code, by_grid) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "page:1/column:1/row:1",
        "--json",
    ]);
    assert_eq!(code, 0, "{by_grid}");
    assert_eq!(
        by_grid["data"]["address"]["cell"],
        by_cell["data"]["address"]["cell"]
    );
    assert_eq!(
        by_grid["data"]["item_count"],
        by_cell["data"]["item_count"]
    );

    let (bad_code, _) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "page:1/column:1",
        "--json",
    ]);
    assert_eq!(bad_code, 3);
}

#[test]
fn human_output_still_works_without_json() {
    let template = shuowen_template();
    let output = Command::new(BIN)
        .args(["template", "plan", &template])
        .output()
        .expect("spawn lumaleaf-press");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("layout plan:"), "unexpected output: {stdout}");
    assert!(!stdout.trim_start().starts_with('{'), "human mode must not emit JSON");
}

fn sample_text_dir() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/sample-text")
        .to_string_lossy()
        .to_string()
}

#[test]
fn split_reports_paragraph_spans() {
    let text_dir = sample_text_dir();
    let (code, value) = run(&["split", &text_dir, "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["ok"], true);
    let data = &value["data"];
    assert!(data["chars"].as_u64().unwrap() > 100);
    assert_eq!(data["files"].as_array().unwrap().len(), 1);
    let paragraphs = data["paragraphs"].as_array().unwrap();
    assert_eq!(paragraphs.len(), 1);
    assert_eq!(paragraphs[0]["start"], 0);
    assert!(paragraphs[0]["end"].as_u64().unwrap() > 100);
    assert!(paragraphs[0]["preview"]
        .as_str()
        .unwrap()
        .contains("春秋"));
}

#[test]
fn inspect_resolves_leaf_and_face_addresses() {
    let project = sample_project();

    let (code, value) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "leaf:1/face:R",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["address"]["leaf"], 1);
    assert_eq!(value["data"]["face"]["side"], "R");
    assert!(value["data"]["face"]["cells"].as_u64().unwrap() > 0);

    // Cell 360 is the first cell of column 13, i.e. the left half.
    let (code, value) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "leaf:1/face:L/cell:360",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["address"]["face"], "L");
    assert_eq!(value["data"]["address"]["column"], 13);

    let (bad_code, bad) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "leaf:1/face:R/cell:360",
        "--json",
    ]);
    assert_eq!(bad_code, 3, "{bad}");
    assert_eq!(bad["error"]["code"], "E_INPUT");

    let (face_code, face_error) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "leaf:1/face:X",
        "--json",
    ]);
    assert_eq!(face_code, 3);
    assert!(face_error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("face must be R or L"));
}

#[test]
fn diff_reports_cell_level_changes() {
    let project = sample_project();
    let (code, value) = run(&["diff", "--a", &project, "--b", &project, "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["layout_changed"], false);
    assert_eq!(value["data"]["template_changed"], false);
    assert_eq!(value["data"]["diff"]["summary"]["added"], 0);
    assert_eq!(value["data"]["diff"]["summary"]["removed"], 0);
    assert_eq!(value["data"]["diff"]["summary"]["moved"], 0);
    assert!(value["data"]["diff"]["summary"]["same"].as_u64().unwrap() > 0);

    let base = std::env::temp_dir().join(format!("lumaleaf-diff-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for (name, text) in [("a", "甲乙丙"), ("b", "甲丙丁")] {
        std::fs::create_dir_all(base.join(name)).expect("text dir");
        std::fs::write(base.join(name).join("001.txt"), text).expect("text file");
        let manifest = format!(
            "[project]\nname = \"diff-{name}\"\ntemplate = \"{}\"\n\n[source]\nbook_id = \"diff\"\ntext_dir = \"{}\"\n\n[fonts]\ntext = \"fonts/none.ttf\"\n\n[output]\ndir = \"out\"\nformat = \"pdf\"\n",
            shuowen_template().replace('\\', "/"),
            base.join(name)
                .to_string_lossy()
                .replace('\\', "/"),
        );
        std::fs::write(base.join(format!("{name}.toml")), manifest).expect("manifest");
    }
    let (code, value) = run(&[
        "diff",
        "--a",
        base.join("a.toml").to_str().unwrap(),
        "--b",
        base.join("b.toml").to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    let summary = &value["data"]["diff"]["summary"];
    assert_eq!(summary["added"], 1, "{value}");
    assert_eq!(summary["removed"], 1);
    assert_eq!(summary["moved"], 1);
    assert_eq!(summary["same"], 1);
    assert_eq!(value["data"]["layout_changed"], false);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn split_reports_units_with_file_titles() {
    let text_dir = sample_text_dir();
    let (code, value) = run(&["split", &text_dir, "--json"]);
    assert_eq!(code, 0, "{value}");
    let units = value["data"]["units"].as_array().unwrap();
    assert_eq!(units.len(), 1);
    assert_eq!(units[0]["title"], "001");
    assert_eq!(units[0]["start"], 0);
    assert_eq!(units[0]["end"], 123);
    assert_eq!(units[0]["paragraphs"], 1);
}

#[test]
fn inspect_unit_returns_the_file_span() {
    let project = sample_project();
    let (code, value) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "unit:1",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["title"], "001");
    assert_eq!(value["data"]["start"], 0);
    assert_eq!(value["data"]["end"], 123);
    assert_eq!(value["data"]["paragraphs"].as_array().unwrap().len(), 1);

    let (bad_code, bad) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "unit:2",
        "--json",
    ]);
    assert_eq!(bad_code, 3, "{bad}");
    assert_eq!(bad["error"]["code"], "E_INPUT");
}

#[test]
fn scope_limits_split_and_diff_ranges() {
    let text_dir = sample_text_dir();
    let (code, value) = run(&["split", &text_dir, "--scope", "unit:1", "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["scope"]["kind"], "unit");
    assert_eq!(value["data"]["units"].as_array().unwrap().len(), 1);
    assert_eq!(value["data"]["chars"], 123);

    let (code, value) = run(&["split", &text_dir, "--scope", "unit:2", "--json"]);
    assert_eq!(code, 3, "{value}");
    assert_eq!(value["error"]["code"], "E_INPUT");

    let project = sample_project();
    let (code, value) = run(&[
        "diff",
        "--a",
        &project,
        "--b",
        &project,
        "--scope",
        "leaf:1",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["scope"]["kind"], "leaf");
    assert_eq!(value["data"]["diff"]["pages"].as_array().unwrap().len(), 1);
    assert!(value["data"]["diff"]["summary"]["same"].as_u64().unwrap() > 0);

    let (code, value) = run(&[
        "diff",
        "--a",
        &project,
        "--b",
        &project,
        "--scope",
        "leaf:2",
        "--json",
    ]);
    assert_eq!(code, 3, "{value}");
    assert_eq!(value["error"]["code"], "E_INPUT");

    let (code, value) = run(&["split", &text_dir, "--scope", "banana:1", "--json"]);
    assert_eq!(code, 3, "{value}");
    assert!(value["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unknown scope kind"));
}

#[test]
fn typeset_scope_slices_pages() {
    let project = sample_project();
    let (code, value) = run(&[
        "typeset",
        "--project",
        &project,
        "--scope",
        "leaf:1",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["page_count"], 1);
    assert_eq!(value["data"]["scope"]["kind"], "leaf");
    assert_eq!(value["data"]["pages"][0]["no"], 1);

    let (bad_code, bad) = run(&[
        "typeset",
        "--project",
        &project,
        "--scope",
        "leaf:2",
        "--json",
    ]);
    assert_eq!(bad_code, 3, "{bad}");
    assert_eq!(bad["error"]["code"], "E_INPUT");
}

#[test]
fn typeset_outline_maps_units_to_leaves() {
    let project = sample_project();
    let (code, value) = run(&["typeset", "--project", &project, "--json"]);
    assert_eq!(code, 0, "{value}");
    let outline = value["data"]["outline"].as_array().unwrap();
    assert_eq!(outline.len(), 1);
    assert_eq!(outline[0]["title"], "001");
    assert_eq!(outline[0]["leaves"][0], 1);
    assert_eq!(outline[0]["paragraphs"], 1);

    let (code, value) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "unit:1",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["leaves"][0], 1);
}

#[test]
fn inspect_source_reports_placements() {
    let project = sample_project();
    let (code, value) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "source:5",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["placement_count"], 1);
    assert_eq!(value["data"]["placements"][0]["ch"], "氏");
    assert_eq!(value["data"]["placements"][0]["page"], 1);
    assert_eq!(value["data"]["placements"][0]["face"], "R");

    let (code, value) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "source:0-10",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["placement_count"], 7);
    assert_eq!(value["data"]["truncated"], false);

    let (bad_code, bad) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "source:9-2",
        "--json",
    ]);
    assert_eq!(bad_code, 3, "{bad}");
    assert_eq!(bad["error"]["code"], "E_INPUT");
}

#[test]
fn typeset_reports_plan_warnings() {
    let project = sample_project();
    let (code, value) = run(&["typeset", "--project", &project, "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["plan_warnings"].as_array().unwrap().len(), 0);

    let base = std::env::temp_dir().join(format!("lumaleaf-warn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("t")).expect("text dir");
    std::fs::write(base.join("t/001.txt"), "甲%乙").expect("text");
    let manifest = format!(
        "[project]\nname = \"warn\"\ntemplate = \"{}\"\n\n[source]\nbook_id = \"warn\"\ntext_dir = \"{}\"\n\n[fonts]\ntext = \"fonts/none.ttf\"\n\n[output]\ndir = \"out\"\nformat = \"pdf\"\n",
        shuowen_template().replace('\\', "/"),
        base.join("t").to_string_lossy().replace('\\', "/"),
    );
    std::fs::write(base.join("project.toml"), manifest).expect("manifest");

    let (code, value) = run(&[
        "typeset",
        "--project",
        base.join("project.toml").to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    let warnings = value["data"]["plan_warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{value}");
    assert_eq!(warnings[0]["code"], "W_FORCED_PAGE_BREAK");
    assert_eq!(warnings[0]["page"], 1);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn render_dry_run_reports_the_full_preview() {
    let project = sample_project();
    let (code, value) = run(&["render", "--project", &project, "--dry-run", "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["dry_run"], true);
    let preview = &value["data"]["preview"];
    assert_eq!(preview["available"], true);
    assert_eq!(preview["page_unit"], "plate");
    assert_eq!(preview["plan_pages"], 1);
    assert_eq!(preview["output_pages"], 1);
    assert_eq!(preview["glyphs"], 119);
    assert_eq!(preview["output_name"], "sample.pdf");
    assert_eq!(preview["outline"][0]["leaves"][0], 1);
    assert_eq!(preview["plan_warnings"].as_array().unwrap().len(), 0);

    let (code, value) = run(&[
        "render",
        "--project",
        &project,
        "--dry-run",
        "--scope",
        "leaf:1",
        "--page-unit",
        "face",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    let preview = &value["data"]["preview"];
    assert_eq!(preview["page_unit"], "face");
    assert_eq!(preview["output_pages"], 2);
    assert_eq!(preview["output_name"], "sample_face_scope1-1.pdf");
}

#[test]
fn diff_compares_plan_snapshots() {
    let project = sample_project();
    let (code, typed) = run(&["typeset", "--project", &project, "--json", "--full"]);
    assert_eq!(code, 0, "{typed}");
    let plan = typed["data"]["typeset"].clone();

    let base = std::env::temp_dir().join(format!("lumaleaf-plan-diff-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("temp dir");
    let path = base.join("plan.json");
    std::fs::write(&path, serde_json::to_string(&plan).expect("plan json")).expect("write plan");

    let (code, value) = run(&[
        "diff",
        "--plan-a",
        path.to_str().unwrap(),
        "--plan-b",
        path.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["mode"], "plan");
    assert_eq!(value["data"]["diff"]["summary"]["added"], 0);
    assert_eq!(value["data"]["diff"]["summary"]["removed"], 0);
    assert!(value["data"]["diff"]["summary"]["same"].as_u64().unwrap() > 0);

    let mut changed = plan;
    changed["pages"][0]["items"][0]["ch"] = serde_json::json!("改");
    let changed_path = base.join("plan-changed.json");
    std::fs::write(
        &changed_path,
        serde_json::to_string(&changed).expect("changed json"),
    )
    .expect("write changed plan");
    let (code, value) = run(&[
        "diff",
        "--plan-a",
        path.to_str().unwrap(),
        "--plan-b",
        changed_path.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["diff"]["summary"]["added"], 1);
    assert_eq!(value["data"]["diff"]["summary"]["removed"], 1);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn split_reads_project_source_files() {
    let project = sample_project();
    let (code, value) = run(&["split", "--project", &project, "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["units"][0]["title"], "001");
    assert_eq!(value["data"]["chars"], 123);
    assert!(value["data"]["files"][0]["path"]
        .as_str()
        .unwrap()
        .contains("001.txt"));

    let (bad_code, bad) = run(&[
        "split",
        "--project",
        &project,
        "-f",
        "2",
        "-t",
        "2",
        "--json",
    ]);
    assert_eq!(bad_code, 3, "{bad}");
    assert_eq!(bad["error"]["code"], "E_INPUT");

    let (none_code, none) = run(&["split", "--json"]);
    assert_eq!(none_code, 3, "{none}");
    assert!(none["error"]["message"]
        .as_str()
        .unwrap()
        .contains("either PATH or --project"));
}

#[test]
fn inspect_page_reports_spine_faces_and_warnings() {
    let project = sample_project();
    let (code, value) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "page:1",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["faces"]["R"]["cells"], 360);
    assert_eq!(value["data"]["faces"]["R"]["glyphs"], 119);
    assert_eq!(value["data"]["faces"]["L"]["glyphs"], 0);
    assert_eq!(value["data"]["spine_text"][0]["role"], "title");
    assert_eq!(value["data"]["spine_text"][1]["text"], "一");
    assert_eq!(value["data"]["plan_warnings"].as_array().unwrap().len(), 0);
}

#[test]
fn plans_include_the_mu_projection() {
    let template = shuowen_template();
    let (code, value) = run(&["template", "plan", &template, "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["mu"]["unit"], 1000);
    let width = value["data"]["layout"]["page"]["width"].as_f64().unwrap();
    let width_mu = value["data"]["mu"]["page"]["width"].as_i64().unwrap();
    assert_eq!(width_mu, (width * 1000.0).round() as i64);

    let frame = &value["data"]["mu"]["frames"][0];
    let frame_width = frame["rect"]["width"].as_i64().unwrap();
    let gap = frame["grid"]["center_gap"].as_i64().unwrap();
    let columns: i64 = frame["grid"]["cell_widths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_i64().unwrap())
        .sum();
    assert_eq!(columns, frame_width - gap);
    let rows: i64 = frame["grid"]["cell_heights"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_i64().unwrap())
        .sum();
    assert_eq!(rows, frame["rect"]["height"].as_i64().unwrap());

    let project = sample_project();
    let (code, value) = run(&["project", "plan", &project, "--json"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["mu"]["page"]["width"], 2_480_000);
    assert_eq!(value["data"]["mu"]["page"]["height"], 1_860_000);
}

#[test]
fn plans_publish_stable_mu_hashes() {
    let template = shuowen_template();
    let (code, first) = run(&["template", "plan", &template, "--json"]);
    assert_eq!(code, 0, "{first}");
    let (code, second) = run(&["template", "plan", &template, "--json"]);
    assert_eq!(code, 0, "{second}");

    let first_hash = first["data"]["mu_hash"].as_str().expect("mu_hash");
    assert!(first_hash.starts_with("sha256:"), "{first_hash}");
    assert_eq!(first_hash, second["data"]["mu_hash"]);
    assert!(first["data"]["layout_hash"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
    assert_eq!(first["data"]["layout_hash"], first["data"]["mu_hash"]);
    assert!(first["data"]["layout_hash_legacy"]
        .as_str()
        .unwrap()
        .starts_with("fnv1a64:"));

    let project = sample_project();
    let (code, value) = run(&["project", "plan", &project, "--json"]);
    assert_eq!(code, 0, "{value}");
    assert!(value["data"]["mu_hash"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
}

#[test]
fn inspect_reports_mu_coordinates() {
    let project = sample_project();
    let (code, page) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "page:1",
        "--json",
    ]);
    assert_eq!(code, 0, "{page}");
    assert_eq!(page["data"]["mu"]["width"], 2_480_000);
    assert_eq!(page["data"]["mu"]["height"], 1_860_000);
    let cell_width = page["data"]["mu"]["cell_width"].as_i64().unwrap();
    let cell_height = page["data"]["mu"]["cell_height"].as_i64().unwrap();
    assert!(cell_width > 0 && cell_height > 0);

    let (code, cell) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "page:1/cell:0",
        "--json",
    ]);
    assert_eq!(code, 0, "{cell}");
    assert_eq!(cell["data"]["address"]["mu"]["width"], cell_width);
    assert_eq!(cell["data"]["address"]["mu"]["height"], cell_height);
    assert!(cell["data"]["address"]["mu"]["x"].as_i64().unwrap() > 0);
}

#[test]
fn verify_reports_text_count_mismatch() {
    let dir = std::env::temp_dir().join(format!("lumaleaf-verify-text-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    // Same page box as the sample plan, but the page draws no text.
    let pdf = make_pdf(&dir, 2480.0, 1860.0).to_string_lossy().to_string();
    let project = sample_project();
    let (code, value) = run(&["verify", &pdf, "--project", &project, "--json"]);
    assert_eq!(code, 6, "{value}");
    assert_eq!(value["error"]["code"], "E_TEXT_COUNT_MISMATCH");
    let checks = value["error"]["details"]["checks"].as_array().unwrap();
    assert!(checks
        .iter()
        .any(|check| check["code"] == "E_TEXT_COUNT_MISMATCH"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn typeset_skips_ruby_markers_with_a_warning() {
    let base = std::env::temp_dir().join(format!("lumaleaf-ruby-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("t")).expect("text dir");
    std::fs::write(base.join("t/001.txt"), "甲^^乙").expect("text");
    let manifest = format!(
        "[project]\nname = \"ruby\"\ntemplate = \"{}\"\n\n[source]\nbook_id = \"ruby\"\ntext_dir = \"{}\"\n\n[fonts]\ntext = \"fonts/none.ttf\"\n\n[output]\ndir = \"out\"\nformat = \"pdf\"\n",
        shuowen_template().replace('\\', "/"),
        base.join("t").to_string_lossy().replace('\\', "/"),
    );
    std::fs::write(base.join("project.toml"), manifest).expect("manifest");

    let (code, value) = run(&[
        "typeset",
        "--project",
        base.join("project.toml").to_str().unwrap(),
        "--json",
        "--full",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["item_count"], 2);
    assert_eq!(
        value["data"]["plan_warnings"][0]["code"],
        "W_RUBY_UNSUPPORTED"
    );
    let glyphs: Vec<&str> = value["data"]["typeset"]["pages"][0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["kind"] == "glyph")
        .map(|item| item["ch"].as_str().unwrap())
        .collect();
    assert_eq!(glyphs, vec!["甲", "乙"]);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn diff_scopes_by_unit() {
    let project = sample_project();
    let (code, value) = run(&[
        "diff",
        "--a",
        &project,
        "--b",
        &project,
        "--scope",
        "unit:1",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["scope"]["kind"], "unit");
    assert_eq!(value["data"]["scope_pages"][0], 1);
    assert_eq!(value["data"]["diff"]["pages"].as_array().unwrap().len(), 1);
    assert!(value["data"]["diff"]["summary"]["same"].as_u64().unwrap() > 0);

    let (bad_code, bad) = run(&[
        "diff",
        "--a",
        &project,
        "--b",
        &project,
        "--scope",
        "unit:2",
        "--json",
    ]);
    assert_eq!(bad_code, 3, "{bad}");
    assert_eq!(bad["error"]["code"], "E_INPUT");
}

#[test]
fn typeset_scopes_by_unit() {
    let project = sample_project();
    let (code, value) = run(&[
        "typeset",
        "--project",
        &project,
        "--scope",
        "unit:1",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["scope"]["kind"], "unit");
    assert_eq!(value["data"]["scope_pages"][0], 1);
    assert_eq!(value["data"]["page_count"], 1);
    assert!(value["data"]["outline"][0]["leaves"][0] == 1);

    let (bad_code, bad) = run(&[
        "typeset",
        "--project",
        &project,
        "--scope",
        "unit:2",
        "--json",
    ]);
    assert_eq!(bad_code, 3, "{bad}");
    assert_eq!(bad["error"]["code"], "E_INPUT");
}

#[test]
fn render_dry_run_scopes_by_unit() {
    let project = sample_project();
    let (code, value) = run(&[
        "render",
        "--project",
        &project,
        "--dry-run",
        "--scope",
        "unit:1",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["scope"]["kind"], "unit");
    let preview = &value["data"]["preview"];
    assert_eq!(preview["scope_label"], "unit1-1");
    assert_eq!(preview["scope_pages"][0], 1);
    assert_eq!(preview["output_name"], "sample_unit1-1.pdf");
    assert_eq!(preview["output_pages"], 1);
}

#[test]
fn render_rejects_verify_with_dry_run() {
    let project = sample_project();
    let (code, value) = run(&[
        "render",
        "--project",
        &project,
        "--dry-run",
        "--verify",
        "--json",
    ]);
    assert_eq!(code, 3, "{value}");
    assert_eq!(value["error"]["code"], "E_INPUT");
}

#[test]
fn inspect_source_returns_the_containing_paragraph() {
    let project = sample_project();
    let (code, value) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "source:5",
        "--json",
    ]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["paragraph"]["start"], 0);
    assert!(value["data"]["text"].as_str().unwrap().contains("春秋"));

    let (bad_code, bad) = run(&[
        "inspect",
        "--project",
        &project,
        "--at",
        "source:9999",
        "--json",
    ]);
    assert_eq!(bad_code, 3);
    assert_eq!(bad["error"]["code"], "E_INPUT");
}
