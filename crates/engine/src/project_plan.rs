use crate::layout::LayoutPlan;
use crate::utils::resolve_path;
use anyhow::{Context, Result};
use model::{
    project::ProjectSpec,
    template_package::{EffectiveGrid, TemplatePackage},
};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
pub struct ProjectPlan {
    pub manifest_path: PathBuf,
    pub project: ProjectSpec,
    pub template_path: PathBuf,
    pub template_id: String,
    pub template_name: String,
    pub layout: LayoutPlan,
    /// Grid geometry resolved from the plate (single source of truth).
    pub effective_grid: Option<EffectiveGrid>,
    pub warnings: Vec<String>,
}

impl ProjectPlan {
    pub fn load(manifest_path: &Path) -> Result<Self> {
        let project = ProjectSpec::load(manifest_path)?;
        let project_base = manifest_path.parent().unwrap_or_else(|| Path::new("."));
        let mut warnings = project.validate_paths(manifest_path)?;

        let template_path = resolve_path(project_base, &project.project.template);
        let template = TemplatePackage::load(&template_path)
            .with_context(|| format!("加载项目模板失败: {}", template_path.display()))?;
        warnings.extend(
            template
                .validate_package()?
                .into_iter()
                .map(|warning| format!("template: {warning}")),
        );

        let plate = template
            .plate
            .as_ref()
            .context("project template does not define a plate")?;
        let layout = LayoutPlan::from_plate(plate)?;
        let effective_grid = template.effective_grid();

        Ok(Self {
            manifest_path: manifest_path.to_path_buf(),
            project,
            template_path,
            template_id: template.spec.template.id.clone(),
            template_name: template.spec.template.name.clone(),
            layout,
            effective_grid,
            warnings,
        })
    }

    pub fn summary(&self) -> String {
        format!(
            "{} using {} ({}) -> {}",
            self.project.project.name,
            self.template_name,
            self.template_id,
            self.layout.summary()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    const PROJECT: &str = r#"
[project]
name = "sample"
template = "../templates/classic-threadbound"

[source]
book_id = "01"
text_dir = "../books/01/text"

[fonts]
text = "../fonts/HanaMinA.ttf"

[output]
dir = "output"
format = "pdf"
compress = false
"#;

    const TEMPLATE: &str = r#"
[template]
id = "classic-threadbound"
name = "Classic Threadbound"
version = 1
plate = "plate.toml"

[page]
width = 2480
height = 1860

[grid]
columns = 24
rows = 30
center_gap = 120
margin_top = 200
margin_bottom = 50
margin_left = 50
margin_right = 50

[typography.text]
font_role = "text"
size = 42
color = "black"

[typography.comment]
font_role = "comment"
size = 24
color = "black"

[typography.title]
font_role = "text"
size = 54
color = "black"

[typography.pager]
font_role = "text"
size = 30
color = "black"
"#;

    const PLATE: &str = r##"
[plate]
id = "classic-threadbound"
name = "Classic Baseplate"
version = 1

[page]
width = 2480
height = 1860

[safe_area]
top = 200
bottom = 50
left = 50
right = 50

[[frames]]
id = "main-text"
kind = "text-flow"
x = 50
y = 50
width = 2380
height = 1610
role = "text"
direction = "vertical-rtl"
columns = 24
rows = 30
center_gap = 120
"##;

    #[test]
    fn loads_project_template_and_layout_plan() {
        let root = temp_root();
        let project_dir = root.join("projects");
        let template_dir = root.join("templates").join("classic-threadbound");
        fs::create_dir_all(&project_dir).expect("create project dir");
        fs::create_dir_all(&template_dir).expect("create template dir");
        let manifest_path = project_dir.join("sample.project.toml");
        fs::write(&manifest_path, PROJECT).expect("write project");
        fs::write(template_dir.join("template.toml"), TEMPLATE).expect("write template");
        fs::write(template_dir.join("plate.toml"), PLATE).expect("write plate");

        let plan = ProjectPlan::load(&manifest_path).expect("project plan");

        assert_eq!(plan.project.project.name, "sample");
        assert_eq!(plan.template_id, "classic-threadbound");
        assert_eq!(plan.layout.text_grid().expect("text grid").capacity, 720);
        assert!(
            plan.warnings
                .iter()
                .any(|warning| warning.contains("source.text_dir"))
        );

        fs::remove_dir_all(root).expect("remove temp root");
    }

    fn temp_root() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        std::env::temp_dir().join(format!("luma-project-plan-{nanos}"))
    }
}
