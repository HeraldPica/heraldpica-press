use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSpec {
    pub project: ProjectMeta,
    pub source: SourceSpec,
    pub fonts: FontSpec,
    pub output: OutputSpec,
    #[serde(default)]
    pub render: RenderSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectMeta {
    pub name: String,
    pub template: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceSpec {
    pub book_id: String,
    pub text_dir: PathBuf,
    #[serde(default)]
    pub cover: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontSpec {
    pub text: PathBuf,
    #[serde(default)]
    pub fallback: Vec<PathBuf>,
    #[serde(default)]
    pub logo: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputSpec {
    pub dir: PathBuf,
    #[serde(default = "default_format")]
    pub format: String,
    #[serde(default)]
    pub compress: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RenderSpec {
    #[serde(default)]
    pub try_st: bool,
    #[serde(default)]
    pub title_postfix: Option<String>,
}

impl ProjectSpec {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("读取项目清单失败: {}", path.display()))?;
        let spec = toml::from_str::<Self>(&text)
            .with_context(|| format!("解析项目清单失败: {}", path.display()))?;
        spec.validate()
            .with_context(|| format!("项目清单校验失败: {}", path.display()))?;
        Ok(spec)
    }

    pub fn validate(&self) -> Result<()> {
        require_nonempty("project.name", &self.project.name)?;
        require_path("project.template", &self.project.template)?;
        require_nonempty("source.book_id", &self.source.book_id)?;
        require_path("source.text_dir", &self.source.text_dir)?;
        require_path("fonts.text", &self.fonts.text)?;
        for (idx, font) in self.fonts.fallback.iter().enumerate() {
            require_path(&format!("fonts.fallback[{idx}]"), font)?;
        }
        if let Some(logo) = &self.fonts.logo {
            require_path("fonts.logo", logo)?;
        }
        require_path("output.dir", &self.output.dir)?;
        if self.output.format != "pdf" {
            bail!("output.format currently supports only pdf");
        }
        Ok(())
    }

    pub fn validate_paths(&self, manifest_path: &Path) -> Result<Vec<String>> {
        let base = manifest_path.parent().unwrap_or_else(|| Path::new("."));
        let mut warnings = Vec::new();
        check_existing(
            base,
            "project.template",
            &self.project.template,
            &mut warnings,
        );
        check_existing(
            base,
            "source.text_dir",
            &self.source.text_dir,
            &mut warnings,
        );
        if let Some(cover) = &self.source.cover {
            check_existing(base, "source.cover", cover, &mut warnings);
        }
        check_existing(base, "fonts.text", &self.fonts.text, &mut warnings);
        for (idx, font) in self.fonts.fallback.iter().enumerate() {
            check_existing(base, &format!("fonts.fallback[{idx}]"), font, &mut warnings);
        }
        if let Some(logo) = &self.fonts.logo {
            check_existing(base, "fonts.logo", logo, &mut warnings);
        }
        Ok(warnings)
    }

    pub fn summary(&self) -> String {
        format!(
            "{}: book {}, template {}, output {} ({})",
            self.project.name,
            self.source.book_id,
            self.project.template.display(),
            self.output.dir.display(),
            self.output.format
        )
    }
}

fn default_format() -> String {
    "pdf".to_string()
}

fn require_nonempty(name: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        bail!("{name} must not be empty");
    }
    Ok(())
}

fn require_path(name: &str, path: &Path) -> Result<()> {
    if path.as_os_str().is_empty() {
        bail!("{name} must not be empty");
    }
    Ok(())
}

fn check_existing(base: &Path, name: &str, path: &Path, warnings: &mut Vec<String>) {
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    };
    if !full.exists() {
        warnings.push(format!("{name} does not exist: {}", full.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_PROJECT: &str = r#"
[project]
name = "sample"
template = "../templates/classic.toml"

[source]
book_id = "01"
text_dir = "../books/01/text"
cover = "../books/01/cover.jpg"

[fonts]
text = "../fonts/HanaMinA.ttf"
fallback = ["../fonts/HanaMinB.ttf"]
logo = "../fonts/qiji-combo.ttf"

[output]
dir = "../output"
format = "pdf"
compress = false

[render]
try_st = true
"#;

    #[test]
    fn parses_valid_project_manifest() {
        let spec = toml::from_str::<ProjectSpec>(VALID_PROJECT).expect("valid project");
        spec.validate().expect("project validates");
        assert_eq!(
            spec.summary(),
            "sample: book 01, template ../templates/classic.toml, output ../output (pdf)"
        );
        assert!(spec.render.try_st);
    }

    #[test]
    fn defaults_render_options() {
        let spec = toml::from_str::<ProjectSpec>(
            r#"
[project]
name = "sample"
template = "../templates/classic.toml"

[source]
book_id = "01"
text_dir = "../books/01/text"

[fonts]
text = "../fonts/HanaMinA.ttf"

[output]
dir = "../output"
format = "pdf"
"#,
        )
        .expect("valid project");

        assert!(!spec.render.try_st);
    }

    #[test]
    fn rejects_unsupported_output_format() {
        let mut spec = toml::from_str::<ProjectSpec>(VALID_PROJECT).expect("valid project");
        spec.output.format = "png".to_string();
        assert!(spec.validate().is_err());
    }
}
