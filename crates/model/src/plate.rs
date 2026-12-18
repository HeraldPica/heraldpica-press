use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize, Deserialize)]
pub struct PlateSpec {
    pub plate: PlateMeta,
    pub page: PlatePageSpec,
    #[serde(default)]
    pub safe_area: SafeAreaSpec,
    #[serde(default)]
    pub background: Option<PlateBackgroundSpec>,
    #[serde(default)]
    pub layers: Vec<PlateLayerSpec>,
    #[serde(default)]
    pub frames: Vec<PlateFrameSpec>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlateMeta {
    pub id: String,
    pub name: String,
    pub version: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlatePageSpec {
    pub width: f64,
    pub height: f64,
    #[serde(default = "default_unit")]
    pub unit: String,
    #[serde(default)]
    pub bleed: f64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SafeAreaSpec {
    #[serde(default)]
    pub top: f64,
    #[serde(default)]
    pub bottom: f64,
    #[serde(default)]
    pub left: f64,
    #[serde(default)]
    pub right: f64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct PlateBackgroundSpec {
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub image: Option<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlateLayerSpec {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub line_width: Option<f64>,
    #[serde(default)]
    pub image: Option<PathBuf>,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlateFrameSpec {
    pub id: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub direction: Option<String>,
    #[serde(default)]
    pub columns: Option<usize>,
    #[serde(default)]
    pub rows: Option<usize>,
    #[serde(default)]
    pub center_gap: f64,
    #[serde(default)]
    pub row_offset: f64,
}

impl PlateSpec {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("读取底版失败: {}", path.display()))?;
        let spec = toml::from_str::<Self>(&text)
            .with_context(|| format!("解析底版失败: {}", path.display()))?;
        spec.validate()
            .with_context(|| format!("底版校验失败: {}", path.display()))?;
        Ok(spec)
    }

    pub fn validate(&self) -> Result<()> {
        require_nonempty("plate.id", &self.plate.id)?;
        require_nonempty("plate.name", &self.plate.name)?;
        require_positive_u32("plate.version", self.plate.version)?;
        require_positive("page.width", self.page.width)?;
        require_positive("page.height", self.page.height)?;
        require_nonempty("page.unit", &self.page.unit)?;
        require_nonnegative("page.bleed", self.page.bleed)?;
        require_nonnegative("safe_area.top", self.safe_area.top)?;
        require_nonnegative("safe_area.bottom", self.safe_area.bottom)?;
        require_nonnegative("safe_area.left", self.safe_area.left)?;
        require_nonnegative("safe_area.right", self.safe_area.right)?;
        if self.safe_area.left + self.safe_area.right >= self.page.width {
            bail!("safe_area horizontal margins must be smaller than page.width");
        }
        if self.safe_area.top + self.safe_area.bottom >= self.page.height {
            bail!("safe_area vertical margins must be smaller than page.height");
        }
        if let Some(background) = &self.background {
            if let Some(color) = &background.color {
                require_nonempty("background.color", color)?;
            }
            if let Some(image) = &background.image {
                require_path("background.image", image)?;
            }
        }

        let mut layer_ids = HashSet::new();
        for (idx, layer) in self.layers.iter().enumerate() {
            let prefix = format!("layers[{idx}]");
            require_nonempty(&format!("{prefix}.id"), &layer.id)?;
            require_unique_id("layers", &mut layer_ids, &layer.id)?;
            require_nonempty(&format!("{prefix}.kind"), &layer.kind)?;
            require_nonnegative(&format!("{prefix}.x"), layer.x)?;
            require_nonnegative(&format!("{prefix}.y"), layer.y)?;
            let is_rule = layer.kind == "rule";
            if let Some(width) = layer.width {
                if is_rule {
                    require_nonnegative(&format!("{prefix}.width"), width)?;
                } else {
                    require_positive(&format!("{prefix}.width"), width)?;
                }
            }
            if let Some(height) = layer.height {
                if is_rule {
                    require_nonnegative(&format!("{prefix}.height"), height)?;
                } else {
                    require_positive(&format!("{prefix}.height"), height)?;
                }
            }
            if is_rule && layer.width.unwrap_or(0.0) == 0.0 && layer.height.unwrap_or(0.0) == 0.0 {
                bail!("{prefix}: rule layers need a non-zero width or height");
            }
            if let Some(color) = &layer.color {
                require_nonempty(&format!("{prefix}.color"), color)?;
            }
            if let Some(line_width) = layer.line_width {
                require_positive(&format!("{prefix}.line_width"), line_width)?;
            }
            if let Some(image) = &layer.image {
                require_path(&format!("{prefix}.image"), image)?;
            }
            if !layer.opacity.is_finite() || layer.opacity < 0.0 || layer.opacity > 1.0 {
                bail!("{prefix}.opacity must be between 0 and 1");
            }
        }

        let mut frame_ids = HashSet::new();
        for (idx, frame) in self.frames.iter().enumerate() {
            let prefix = format!("frames[{idx}]");
            require_nonempty(&format!("{prefix}.id"), &frame.id)?;
            require_unique_id("frames", &mut frame_ids, &frame.id)?;
            require_nonempty(&format!("{prefix}.kind"), &frame.kind)?;
            require_nonnegative(&format!("{prefix}.x"), frame.x)?;
            require_nonnegative(&format!("{prefix}.y"), frame.y)?;
            require_positive(&format!("{prefix}.width"), frame.width)?;
            require_positive(&format!("{prefix}.height"), frame.height)?;
            if frame.x + frame.width > self.page.width {
                bail!("{prefix} extends beyond page.width");
            }
            if frame.y + frame.height > self.page.height {
                bail!("{prefix} extends beyond page.height");
            }
            if let Some(role) = &frame.role {
                require_nonempty(&format!("{prefix}.role"), role)?;
            }
            if let Some(direction) = &frame.direction {
                require_nonempty(&format!("{prefix}.direction"), direction)?;
            }
            if let Some(columns) = frame.columns {
                require_positive_usize(&format!("{prefix}.columns"), columns)?;
            }
            if let Some(rows) = frame.rows {
                require_positive_usize(&format!("{prefix}.rows"), rows)?;
            }
            require_nonnegative(&format!("{prefix}.center_gap"), frame.center_gap)?;
            require_finite(&format!("{prefix}.row_offset"), frame.row_offset)?;
            if frame.center_gap >= frame.width {
                bail!("{prefix}.center_gap must be smaller than frame width");
            }
            if frame.center_gap > 0.0 && frame.columns.unwrap_or(0) < 2 {
                bail!("{prefix}.center_gap requires at least two columns");
            }
        }

        Ok(())
    }

    pub fn asset_paths(&self) -> Vec<(&'static str, &Path)> {
        let mut paths = Vec::new();
        if let Some(background) = &self.background {
            if let Some(image) = &background.image {
                paths.push(("background.image", image.as_path()));
            }
        }
        for layer in &self.layers {
            if let Some(image) = &layer.image {
                paths.push(("layers.image", image.as_path()));
            }
        }
        paths
    }

    pub fn summary(&self) -> String {
        format!(
            "{} ({}) v{}: {}x{} {}, {} layers, {} frames",
            self.plate.name,
            self.plate.id,
            self.plate.version,
            trim_number(self.page.width),
            trim_number(self.page.height),
            self.page.unit,
            self.layers.len(),
            self.frames.len()
        )
    }
}

fn default_unit() -> String {
    "px".to_string()
}

fn default_opacity() -> f64 {
    1.0
}

fn require_nonempty(name: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        bail!("{name} must not be empty");
    }
    Ok(())
}

fn require_path(name: &str, value: &Path) -> Result<()> {
    if value.as_os_str().is_empty() {
        bail!("{name} must not be empty");
    }
    Ok(())
}

fn require_positive(name: &str, value: f64) -> Result<()> {
    if !value.is_finite() || value <= 0.0 {
        bail!("{name} must be positive");
    }
    Ok(())
}

fn require_nonnegative(name: &str, value: f64) -> Result<()> {
    if !value.is_finite() || value < 0.0 {
        bail!("{name} must be non-negative");
    }
    Ok(())
}

fn require_finite(name: &str, value: f64) -> Result<()> {
    if !value.is_finite() {
        bail!("{name} must be finite");
    }
    Ok(())
}

fn require_positive_usize(name: &str, value: usize) -> Result<()> {
    if value == 0 {
        bail!("{name} must be positive");
    }
    Ok(())
}

fn require_positive_u32(name: &str, value: u32) -> Result<()> {
    if value == 0 {
        bail!("{name} must be positive");
    }
    Ok(())
}

fn require_unique_id<'a>(name: &str, ids: &mut HashSet<&'a str>, value: &'a str) -> Result<()> {
    if !ids.insert(value) {
        bail!("{name} id is duplicated: {value}");
    }
    Ok(())
}

fn trim_number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_PLATE: &str = r##"
[plate]
id = "classic"
name = "Classic Baseplate"
version = 1

[page]
width = 2480
height = 1860
unit = "px"
bleed = 0

[safe_area]
top = 200
bottom = 50
left = 50
right = 50

[background]
color = "#f7f1e8"
image = "assets/paper.jpg"

[[layers]]
id = "outer-border"
kind = "border"
x = 40
y = 40
width = 2400
height = 1780
color = "black"
line_width = 10

[[frames]]
id = "main-text"
kind = "text-flow"
x = 50
y = 200
width = 2380
height = 1610
role = "text"
direction = "vertical-rtl"
columns = 24
rows = 30
center_gap = 120
"##;

    #[test]
    fn parses_valid_plate() {
        let spec = toml::from_str::<PlateSpec>(VALID_PLATE).expect("valid plate");
        spec.validate().expect("plate validates");
        assert_eq!(
            spec.summary(),
            "Classic Baseplate (classic) v1: 2480x1860 px, 1 layers, 1 frames"
        );
    }

    #[test]
    fn rejects_frame_outside_page() {
        let mut spec = toml::from_str::<PlateSpec>(VALID_PLATE).expect("valid plate");
        spec.frames[0].x = 2000.0;
        assert!(spec.validate().is_err());
    }

    #[test]
    fn accepts_rule_layers_with_a_zero_axis() {
        let spec = toml::from_str::<PlateSpec>(
            r##"
[plate]
id = "classic"
name = "Classic Baseplate"
version = 1

[page]
width = 5944
height = 5422

[safe_area]
top = 1266
bottom = 666
left = 226
right = 226

[[layers]]
id = "banxin-left-rule"
kind = "rule"
x = 2842
y = 666
width = 0
height = 3490
color = "black"
line_width = 1

[[frames]]
id = "main-text"
kind = "text-flow"
x = 226
y = 666
width = 5492
height = 3490
role = "text"
direction = "vertical-rtl"
columns = 24
rows = 20
center_gap = 260
"##,
        )
        .expect("valid plate");
        spec.validate().expect("plate validates");
    }

    #[test]
    fn rejects_degenerate_rule_layers() {
        let mut spec = toml::from_str::<PlateSpec>(VALID_PLATE).expect("valid plate");
        spec.layers.clear();
        spec.layers.push(PlateLayerSpec {
            id: "empty-rule".to_string(),
            kind: "rule".to_string(),
            x: 10.0,
            y: 10.0,
            width: Some(0.0),
            height: Some(0.0),
            color: Some("black".to_string()),
            line_width: Some(1.0),
            image: None,
            opacity: 1.0,
        });
        assert!(spec.validate().is_err());
    }
}
