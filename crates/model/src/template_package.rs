use crate::{plate::PlateSpec, preview::PreviewSpec, template::TemplateSpec};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

/// Grid geometry resolved to a single source of truth.
#[derive(Debug, Clone, Serialize)]
pub struct EffectiveGrid {
    pub columns: usize,
    pub rows: usize,
    pub center_gap: f64,
    pub margin_top: f64,
    pub margin_bottom: f64,
    pub margin_left: f64,
    pub margin_right: f64,
    pub direction: String,
    /// `plate` when the numbers come from the baseplate frame, `template` when
    /// they fall back to the deprecated `[grid]` table.
    pub source: &'static str,
}

#[derive(Debug)]
pub struct TemplatePackage {
    pub root: PathBuf,
    pub spec_path: PathBuf,
    pub spec: TemplateSpec,
    pub plate_path: Option<PathBuf>,
    pub plate: Option<PlateSpec>,
    pub preview_path: Option<PathBuf>,
    pub preview: Option<PreviewSpec>,
    pub from_directory: bool,
}

impl TemplatePackage {
    /// Codes emitted by `validate_package` (also published by `capabilities`).
    pub fn warning_codes() -> Vec<(&'static str, &'static str, &'static str)> {
        vec![
            (
                "W_GRID_MISMATCH",
                "warn",
                "deprecated template.grid disagrees with the plate frame; the plate wins",
            ),
            (
                "W_DEPRECATED_FIELD",
                "warn",
                "a v1 field was read but is ignored for layout",
            ),
        ]
    }

    pub fn discover_in(dir: &Path) -> Result<Vec<PathBuf>> {
        if dir.join("template.toml").is_file() {
            return Ok(vec![dir.to_path_buf()]);
        }

        let mut packages = fs::read_dir(dir)
            .with_context(|| format!("读取模板目录失败: {}", dir.display()))?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| is_template_entry(path))
            .collect::<Vec<_>>();
        packages.sort();
        Ok(packages)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let from_directory = path.is_dir();
        let root = if from_directory {
            path.to_path_buf()
        } else {
            path.parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf()
        };
        let spec_path = if from_directory {
            root.join("template.toml")
        } else {
            path.to_path_buf()
        };
        let spec = TemplateSpec::load(&spec_path)?;

        let plate_path = resolve_declared_path(
            &root,
            spec.template.plate.as_deref(),
            from_directory.then_some("plate.toml"),
        );
        let plate = match &plate_path {
            Some(path) => Some(PlateSpec::load(path)?),
            None => None,
        };

        let preview_path = resolve_declared_path(&root, spec.template.preview.as_deref(), None)
            .or_else(|| {
                let default = root.join("preview.toml");
                default.is_file().then_some(default)
            });
        let preview = match &preview_path {
            Some(path) => Some(PreviewSpec::load(path)?),
            None => None,
        };

        Ok(Self {
            root,
            spec_path,
            spec,
            plate_path,
            plate,
            preview_path,
            preview,
            from_directory,
        })
    }

    pub fn validate_package(&self) -> Result<Vec<String>> {        if self.from_directory {
            let dir_name = self
                .root
                .file_name()
                .and_then(|name| name.to_str())
                .context("template package directory must have a valid UTF-8 name")?;
            if self.spec.template.id != dir_name {
                bail!(
                    "template.id must match package directory name: expected {dir_name}, got {}",
                    self.spec.template.id
                );
            }
        }

        if let Some(plate) = &self.plate {
            if plate.plate.id != self.spec.template.id {
                bail!(
                    "plate.id must match template.id: expected {}, got {}",
                    self.spec.template.id,
                    plate.plate.id
                );
            }
        }

        let mut warnings = Vec::new();
        if let Some(logo) = &self.spec.logo {
            if let Some(image) = &logo.image {
                check_asset(&self.root, "logo.image", Path::new(image), &mut warnings);
            }
        }
        if let Some(plate) = &self.plate {
            for (name, path) in plate.asset_paths() {
                check_asset(&self.root, name, path, &mut warnings);
            }
        }
        if let Some(declared) = &self.spec.grid {
            if let Some(effective) = self.effective_grid() {
                if effective.source == "plate" {
                    if declared.columns != effective.columns
                        || declared.rows != effective.rows
                        || (declared.center_gap - effective.center_gap).abs() > 0.5
                    {
                        warnings.push(format!(
                            "W_GRID_MISMATCH: template.grid is {}/{}/{} (columns/rows/center_gap) but the plate frame is {}/{}/{}; the plate wins",
                            declared.columns,
                            declared.rows,
                            declared.center_gap,
                            effective.columns,
                            effective.rows,
                            effective.center_gap,
                        ));
                    } else {
                        warnings.push(
                            "W_DEPRECATED_FIELD: [grid] is ignored for layout when the plate defines a text frame; remove it"
                                .to_string(),
                        );
                    }
                }
            }
        }
        Ok(warnings)
    }

    /// Resolve grid geometry to one source of truth.
    ///
    /// The plate's text frame wins; the deprecated `template.grid` table is only
    /// a fallback for templates that have no plate frame with columns/rows.
    pub fn effective_grid(&self) -> Option<EffectiveGrid> {        if let Some(plate) = &self.plate {
            let frame = plate.frames.iter().find(|frame| {
                frame.kind == "text-flow" || frame.role.as_deref() == Some("text")
            });
            if let Some(frame) = frame {
                if let (Some(columns), Some(rows)) = (frame.columns, frame.rows) {
                    return Some(EffectiveGrid {
                        columns,
                        rows,
                        center_gap: frame.center_gap,
                        margin_top: plate.safe_area.top,
                        margin_bottom: plate.safe_area.bottom,
                        margin_left: plate.safe_area.left,
                        margin_right: plate.safe_area.right,
                        direction: frame
                            .direction
                            .clone()
                            .unwrap_or_else(|| "vertical-rtl".to_string()),
                        source: "plate",
                    });
                }
            }
        }
        self.spec.grid.as_ref().map(|grid| EffectiveGrid {
            columns: grid.columns,
            rows: grid.rows,
            center_gap: grid.center_gap,
            margin_top: grid.margin_top,
            margin_bottom: grid.margin_bottom,
            margin_left: grid.margin_left,
            margin_right: grid.margin_right,
            direction: grid.direction.clone(),
            source: "template",
        })
    }

    pub fn summary(&self) -> String {
        match &self.plate {
            Some(plate) => format!("{} | plate: {}", self.spec.summary(), plate.summary()),
            None => self.spec.summary(),
        }
    }
}

fn is_template_entry(path: &Path) -> bool {
    if path.is_dir() {
        return path.join("template.toml").is_file();
    }
    if !path.extension().is_some_and(|ext| ext == "toml") {
        return false;
    }
    !matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some("plate.toml" | "preview.toml")
    )
}

fn resolve_declared_path(
    root: &Path,
    declared: Option<&Path>,
    default: Option<&str>,
) -> Option<PathBuf> {
    declared
        .map(|path| resolve_path(root, path))
        .or_else(|| default.map(|path| root.join(path)))
}

fn resolve_path(root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

fn check_asset(root: &Path, name: &str, path: &Path, warnings: &mut Vec<String>) {
    let full = resolve_path(root, path);
    if !full.exists() {
        warnings.push(format!("{name} does not exist: {}", full.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    const VALID_TEMPLATE: &str = r##"
[template]
id = "classic-threadbound"
name = "Classic Threadbound"
version = 1
plate = "plate.toml"
preview = "preview.toml"

[page]
width = 2480
height = 1860
background = "paper"

[grid]
columns = 24
rows = 30
center_gap = 120
margin_top = 200
margin_bottom = 50
margin_left = 50
margin_right = 50
direction = "vertical-rtl"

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
"##;

    const VALID_PLATE: &str = r##"
[plate]
id = "classic-threadbound"
name = "Classic Baseplate"
version = 1

[page]
width = 2480
height = 1860

[[frames]]
id = "main-text"
kind = "text-flow"
x = 50
y = 200
width = 2380
height = 1610
"##;

    const VALID_PREVIEW: &str = r#"
[preview]
sample_text = "Sample text"
pages = 1
show_guides = true
"#;

    #[test]
    fn loads_directory_template_package() {
        let parent = temp_package_parent_dir();
        let root = parent.join("classic-threadbound");
        fs::create_dir_all(&root).expect("create temp package");
        fs::write(root.join("template.toml"), VALID_TEMPLATE).expect("write template");
        fs::write(root.join("plate.toml"), VALID_PLATE).expect("write plate");
        fs::write(root.join("preview.toml"), VALID_PREVIEW).expect("write preview");

        let package = TemplatePackage::load(&root).expect("load package");
        let warnings = package.validate_package().expect("validate package");

        assert!(warnings.is_empty());
        assert!(package.plate.is_some());
        assert!(package.preview.is_some());

        fs::remove_dir_all(parent).expect("remove temp package");
    }

    const PLATE_WITH_GRID: &str = r##"
[plate]
id = "grid-package"
name = "Grid Package"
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
y = 200
width = 2380
height = 1610
role = "text"
columns = 24
rows = 30
center_gap = 120
"##;

    const TEMPLATE_PLATE_ONLY: &str = r##"
[template]
id = "grid-package"
name = "Grid Package"
version = 1
plate = "plate.toml"

[page]
width = 2480
height = 1860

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
"##;

    fn load_grid_package(template: &str) -> (PathBuf, TemplatePackage) {
        let parent = temp_package_parent_dir();
        let root = parent.join("grid-package");
        fs::create_dir_all(&root).expect("create temp package");
        fs::write(root.join("template.toml"), template).expect("write template");
        fs::write(root.join("plate.toml"), PLATE_WITH_GRID).expect("write plate");
        let package = TemplatePackage::load(&root).expect("load package");
        (parent, package)
    }

    #[test]
    fn effective_grid_prefers_the_plate_frame() {
        let (parent, package) = load_grid_package(TEMPLATE_PLATE_ONLY);
        let warnings = package.validate_package().expect("validate");
        assert!(warnings.is_empty(), "{warnings:?}");
        let grid = package.effective_grid().expect("effective grid");
        assert_eq!(grid.source, "plate");
        assert_eq!(grid.columns, 24);
        assert_eq!(grid.rows, 30);
        assert_eq!(grid.center_gap, 120.0);
        assert_eq!(grid.margin_top, 200.0);
        fs::remove_dir_all(parent).ok();
    }

    #[test]
    fn mismatched_template_grid_warns_and_the_plate_wins() {
        let declared = format!(
            "{TEMPLATE_PLATE_ONLY}\n[grid]\ncolumns = 12\nrows = 20\ncenter_gap = 0\nmargin_top = 10\nmargin_bottom = 10\nmargin_left = 10\nmargin_right = 10\n"
        );
        let (parent, package) = load_grid_package(&declared);
        let warnings = package.validate_package().expect("validate");
        assert!(
            warnings.iter().any(|warning| warning.contains("W_GRID_MISMATCH")),
            "{warnings:?}"
        );
        let grid = package.effective_grid().expect("effective grid");
        assert_eq!(grid.source, "plate");
        assert_eq!(grid.columns, 24);
        fs::remove_dir_all(parent).ok();
    }

    fn temp_package_parent_dir() -> PathBuf {        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        std::env::temp_dir().join(format!("luma-template-package-{nanos}"))
    }
}
