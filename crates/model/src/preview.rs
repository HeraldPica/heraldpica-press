use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Serialize, Deserialize)]
pub struct PreviewSpec {
    pub preview: PreviewConfig,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PreviewConfig {
    pub sample_text: String,
    #[serde(default)]
    pub sample_comment: String,
    #[serde(default = "default_pages")]
    pub pages: usize,
    #[serde(default)]
    pub show_guides: bool,
}

impl PreviewSpec {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("读取预览配置失败: {}", path.display()))?;
        let spec = toml::from_str::<Self>(&text)
            .with_context(|| format!("解析预览配置失败: {}", path.display()))?;
        spec.validate()
            .with_context(|| format!("预览配置校验失败: {}", path.display()))?;
        Ok(spec)
    }

    pub fn validate(&self) -> Result<()> {
        require_nonempty("preview.sample_text", &self.preview.sample_text)?;
        if self.preview.pages == 0 {
            bail!("preview.pages must be positive");
        }
        Ok(())
    }

    pub fn summary(&self) -> String {
        format!(
            "{} preview page(s), guides {}",
            self.preview.pages,
            if self.preview.show_guides {
                "on"
            } else {
                "off"
            }
        )
    }
}

fn default_pages() -> usize {
    1
}

fn require_nonempty(name: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        bail!("{name} must not be empty");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_preview() {
        let spec = toml::from_str::<PreviewSpec>(
            r#"
[preview]
sample_text = "Sample text"
"#,
        )
        .expect("valid preview");
        spec.validate().expect("preview validates");
        assert_eq!(spec.preview.pages, 1);
        assert!(!spec.preview.show_guides);
    }
}
