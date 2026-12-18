use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize, Deserialize)]
pub struct TemplateSpec {
    pub template: TemplateMeta,
    pub page: PageSpec,
    /// Deprecated: the plate frame owns grid geometry. Kept optional for
    /// reading v1 templates; `TemplatePackage::effective_grid` prefers the
    /// plate and warns when the two disagree.
    #[serde(default)]
    pub grid: Option<GridSpec>,
    pub typography: TypographySpec,
    #[serde(default)]
    pub punctuation: PunctuationSpec,
    #[serde(default)]
    pub decorations: DecorationSpec,
    /// Source markup characters (comment brackets, book-title brackets, space
    /// marker, forced column/page breaks). Configurable per edited edition.
    #[serde(default)]
    pub tags: TagsSpec,
    #[serde(default)]
    pub logo: Option<LogoSpec>,
}

/// Markup characters used in the source text.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagsSpec {
    /// Opening and closing comment markers (inline note), exactly two characters.
    #[serde(default = "default_comment_tag")]
    pub comment: String,
    /// Book-title markers, exactly two characters.
    #[serde(default = "default_title_tag")]
    pub title: String,
    /// One character that occupies a cell without ink.
    #[serde(default = "default_space_tag")]
    pub space: String,
    /// One character that forces a new page (leaf break).
    #[serde(default = "default_newleaf_tag")]
    pub newleaf: String,
    /// One character that forces a new column (column break).
    #[serde(default = "default_newcol_tag")]
    pub newcol: String,
    /// Ruby markers (reserved; not typeset yet).
    #[serde(default = "default_ruby_tag")]
    pub ruby: String,
}

impl Default for TagsSpec {
    fn default() -> Self {
        TagsSpec {
            comment: default_comment_tag(),
            title: default_title_tag(),
            space: default_space_tag(),
            newleaf: default_newleaf_tag(),
            newcol: default_newcol_tag(),
            ruby: default_ruby_tag(),
        }
    }
}

impl TagsSpec {
    fn nth(value: &str, index: usize) -> Option<char> {
        value.chars().nth(index)
    }

    pub fn comment_open(&self) -> char {
        Self::nth(&self.comment, 0).unwrap_or('【')
    }

    pub fn comment_close(&self) -> char {
        Self::nth(&self.comment, 1).unwrap_or('】')
    }

    pub fn title_open(&self) -> char {
        Self::nth(&self.title, 0).unwrap_or('《')
    }

    pub fn title_close(&self) -> char {
        Self::nth(&self.title, 1).unwrap_or('》')
    }

    pub fn space_char(&self) -> char {
        Self::nth(&self.space, 0).unwrap_or('@')
    }

    pub fn newleaf_char(&self) -> char {
        Self::nth(&self.newleaf, 0).unwrap_or('%')
    }

    pub fn newcol_char(&self) -> char {
        Self::nth(&self.newcol, 0).unwrap_or('&')
    }

    /// Opening ruby marker (first char of `ruby`).
    pub fn ruby_open(&self) -> char {
        Self::nth(&self.ruby, 0).unwrap_or('^')
    }

    /// Closing ruby marker (second char of `ruby`).
    pub fn ruby_close(&self) -> char {
        Self::nth(&self.ruby, 1).unwrap_or('^')
    }

    /// Validate marker shapes; `path` is the TOML prefix used in messages.
    pub fn validate(&self, path: &str) -> Result<()> {
        for (name, value, expected) in [
            ("comment", &self.comment, 2usize),
            ("title", &self.title, 2usize),
            ("ruby", &self.ruby, 2usize),
            ("space", &self.space, 1usize),
            ("newleaf", &self.newleaf, 1usize),
            ("newcol", &self.newcol, 1usize),
        ] {
            if value.chars().count() != expected {
                bail!("{path}.{name} must be {expected} character(s), got `{value}`");
            }
        }
        if self.comment_open() == self.comment_close() {
            bail!("{path}.comment must use two different markers");
        }
        if self.title_open() == self.title_close() {
            bail!("{path}.title must use two different markers");
        }
        Ok(())
    }
}

fn default_comment_tag() -> String {
    "【】".to_string()
}

fn default_title_tag() -> String {
    "《》".to_string()
}

fn default_space_tag() -> String {
    "@".to_string()
}

fn default_newleaf_tag() -> String {
    "%".to_string()
}

fn default_newcol_tag() -> String {
    "&".to_string()
}

fn default_ruby_tag() -> String {
    "^^".to_string()
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TemplateMeta {
    pub id: String,
    pub name: String,
    pub version: u32,
    #[serde(default)]
    pub plate: Option<PathBuf>,
    #[serde(default)]
    pub preview: Option<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PageSpec {
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub background: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GridSpec {
    pub columns: usize,
    pub rows: usize,
    #[serde(default)]
    pub center_gap: f64,
    #[serde(default)]
    pub margin_top: f64,
    #[serde(default)]
    pub margin_bottom: f64,
    #[serde(default)]
    pub margin_left: f64,
    #[serde(default)]
    pub margin_right: f64,
    #[serde(default = "default_direction")]
    pub direction: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TypographySpec {
    pub text: TextStyleSpec,
    pub comment: TextStyleSpec,
    pub title: TextStyleSpec,
    pub pager: TextStyleSpec,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TextStyleSpec {
    pub font_role: String,
    pub size: f64,
    pub color: String,
    #[serde(default)]
    pub anchor: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct PunctuationSpec {
    #[serde(default)]
    pub inline: String,
    #[serde(default = "default_inline_size")]
    pub inline_size: f64,
    #[serde(default = "default_inline_x")]
    pub inline_x: f64,
    #[serde(default = "default_inline_y")]
    pub inline_y: f64,
    #[serde(default)]
    pub rotated: String,
    #[serde(default = "default_rotated_size")]
    pub rotated_size: f64,
    #[serde(default = "default_rotated_x")]
    pub rotated_x: f64,
    #[serde(default = "default_rotated_y")]
    pub rotated_y: f64,
    #[serde(default)]
    pub comment_inline: String,
    #[serde(default = "default_comment_inline_size")]
    pub comment_inline_size: f64,
    #[serde(default = "default_comment_inline_x")]
    pub comment_inline_x: f64,
    #[serde(default = "default_comment_inline_y")]
    pub comment_inline_y: f64,
    #[serde(default)]
    pub comment_rotated: String,
    #[serde(default = "default_comment_rotated_size")]
    pub comment_rotated_size: f64,
    #[serde(default = "default_comment_rotated_x")]
    pub comment_rotated_x: f64,
    #[serde(default = "default_comment_rotated_y")]
    pub comment_rotated_y: f64,
    #[serde(default)]
    pub normalize_period: bool,
    #[serde(default)]
    pub normalize_filter: String,
    #[serde(default)]
    pub period_color: Option<String>,
}

fn default_inline_size() -> f64 {
    0.85
}
fn default_inline_x() -> f64 {
    0.58
}
fn default_inline_y() -> f64 {
    0.16
}
fn default_rotated_size() -> f64 {
    0.8
}
fn default_rotated_x() -> f64 {
    0.28
}
fn default_rotated_y() -> f64 {
    0.42
}
fn default_comment_inline_size() -> f64 {
    0.7
}
fn default_comment_inline_x() -> f64 {
    0.8
}
fn default_comment_inline_y() -> f64 {
    0.1
}
fn default_comment_rotated_size() -> f64 {
    0.8
}
fn default_comment_rotated_x() -> f64 {
    0.15
}
fn default_comment_rotated_y() -> f64 {
    0.5
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct DecorationSpec {
    #[serde(default)]
    pub border: Option<BorderSpec>,
    /// Deprecated single fish-tail pair; mapped to `items` in order
    /// (top first, then bottom).
    #[serde(default)]
    pub fish_tail: Option<FishTailSpec>,
    /// center strip element stack in drawing order.
    #[serde(default)]
    pub items: Vec<DecorItemSpec>,
}

/// One element of the center strip stack.
///
/// Position is either `at` (ratio of page height, measured from the top edge)
/// or `y` (absolute distance from the top edge, for values measured on a real
/// scan). Exactly one must be set; the legacy `top_y`/`bottom_y` numbers are
/// absolute and are converted to `y` items verbatim so output stays identical.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecorItemSpec {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub at: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    /// `down` (triangle points down, used at the top of center strip) or `up`.
    #[serde(default = "default_fish_direction")]
    pub direction: String,
    #[serde(default)]
    pub color: String,
    #[serde(default = "default_fish_tail_center_line")]
    pub center_line: bool,
    #[serde(default = "default_fish_tail_body_height")]
    pub body_height: f64,
    #[serde(default = "default_fish_tail_notch_height")]
    pub notch_height: f64,
    /// Free-form shape name kept for templates (rendering currently draws one
    /// fish-tail silhouette for every `fish` item).
    #[serde(default)]
    pub shape: Option<String>,
}

impl DecorationSpec {
    /// Resolve the center strip stack for a given page height.
    pub fn spine_items(&self, page_height: f64) -> Result<Vec<SpineItem>> {
        if !self.items.is_empty() {
            let mut resolved = Vec::with_capacity(self.items.len());
            for (index, item) in self.items.iter().enumerate() {
                let y_from_top = match (item.y, item.at) {
                    (Some(y), None) => y,
                    (None, Some(at)) => {
                        if !(0.0..=1.0).contains(&at) {
                            bail!("decor.items[{index}].at must be within 0..=1");
                        }
                        at * page_height
                    }
                    (Some(_), Some(_)) => {
                        bail!("decor.items[{index}] must set either `at` or `y`, not both")
                    }
                    (None, None) => {
                        bail!("decor.items[{index}] must set `at` (ratio) or `y` (absolute)")
                    }
                };
                if y_from_top < 0.0 || y_from_top > page_height {
                    bail!("decor.items[{index}] position is outside the page");
                }
                let direction = match item.direction.as_str() {
                    "down" | "up" => item.direction.clone(),
                    other => bail!("decor.items[{index}].direction must be `down` or `up`, got `{other}`"),
                };
                resolved.push(SpineItem {
                    kind: item.kind.clone(),
                    y_from_top,
                    direction,
                    color: if item.color.is_empty() {
                        "black".to_string()
                    } else {
                        item.color.clone()
                    },
                    center_line: item.center_line,
                    body_height: item.body_height,
                    notch_height: item.notch_height,
                });
            }
            return Ok(resolved);
        }

        if let Some(fish_tail) = &self.fish_tail {
            return Ok(vec![
                SpineItem {
                    kind: "fish".to_string(),
                    // Absolute values, passed through unchanged: rendering an
                    // existing template stays byte-identical.
                    y_from_top: fish_tail.top_y,
                    direction: "down".to_string(),
                    color: fish_tail.color.clone(),
                    center_line: fish_tail.center_line,
                    body_height: fish_tail.body_height,
                    notch_height: fish_tail.notch_height,
                },
                SpineItem {
                    kind: "fish".to_string(),
                    y_from_top: fish_tail.bottom_y,
                    direction: "up".to_string(),
                    color: fish_tail.color.clone(),
                    center_line: fish_tail.center_line,
                    body_height: fish_tail.body_height,
                    notch_height: fish_tail.notch_height,
                },
            ]);
        }

        Ok(Vec::new())
    }
}

/// Resolved center strip element (see `TypesetPlan.spine`).
#[derive(Debug, Clone, Serialize)]
pub struct SpineItem {
    pub kind: String,
    /// Distance from the top edge of the page.
    pub y_from_top: f64,
    /// `down` or `up`.
    pub direction: String,
    pub color: String,
    pub center_line: bool,
    pub body_height: f64,
    pub notch_height: f64,
}

fn default_fish_direction() -> String {
    "down".to_string()
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BorderSpec {
    pub kind: String,
    pub outer_width: f64,
    pub inner_width: f64,
    pub color: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct FishTailSpec {
    pub kind: String,
    pub top_y: f64,
    pub bottom_y: f64,
    pub color: String,
    #[serde(default = "default_fish_tail_center_line")]
    pub center_line: bool,
    #[serde(default = "default_fish_tail_body_height")]
    pub body_height: f64,
    #[serde(default = "default_fish_tail_notch_height")]
    pub notch_height: f64,
}

fn default_fish_tail_center_line() -> bool {
    true
}

fn default_fish_tail_body_height() -> f64 {
    50.0
}

fn default_fish_tail_notch_height() -> f64 {
    30.0
}

#[derive(Debug, Serialize, Deserialize)]
pub struct LogoSpec {
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub text: String,
    pub color: String,
    pub font_role: String,
    pub font_size: f64,
    pub position_y: f64,
}

impl TemplateSpec {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("读取模板失败: {}", path.display()))?;
        let spec = toml::from_str::<Self>(&text)
            .with_context(|| format!("解析模板失败: {}", path.display()))?;
        spec.validate()
            .with_context(|| format!("模板校验失败: {}", path.display()))?;
        Ok(spec)
    }

    pub fn validate(&self) -> Result<()> {
        require_nonempty("template.id", &self.template.id)?;
        require_nonempty("template.name", &self.template.name)?;
        require_positive_u32("template.version", self.template.version)?;
        if let Some(plate) = &self.template.plate {
            require_path("template.plate", plate)?;
        }
        if let Some(preview) = &self.template.preview {
            require_path("template.preview", preview)?;
        }
        require_positive("page.width", self.page.width)?;
        require_positive("page.height", self.page.height)?;
        if let Some(grid) = &self.grid {
            require_positive_usize("grid.columns", grid.columns)?;
            require_positive_usize("grid.rows", grid.rows)?;
            require_nonnegative("grid.center_gap", grid.center_gap)?;
            require_nonnegative("grid.margin_top", grid.margin_top)?;
            require_nonnegative("grid.margin_bottom", grid.margin_bottom)?;
            require_nonnegative("grid.margin_left", grid.margin_left)?;
            require_nonnegative("grid.margin_right", grid.margin_right)?;
            if grid.margin_left + grid.margin_right + grid.center_gap >= self.page.width {
                bail!("grid horizontal margins and center gap must be smaller than page.width");
            }
            if grid.margin_top + grid.margin_bottom >= self.page.height {
                bail!("grid vertical margins must be smaller than page.height");
            }
        }
        for (name, style) in [
            ("typography.text", &self.typography.text),
            ("typography.comment", &self.typography.comment),
            ("typography.title", &self.typography.title),
            ("typography.pager", &self.typography.pager),
        ] {
            require_nonempty(&format!("{name}.font_role"), &style.font_role)?;
            require_positive(&format!("{name}.size"), style.size)?;
            require_nonempty(&format!("{name}.color"), &style.color)?;
        }
        if let Some(border) = &self.decorations.border {
            require_nonempty("decorations.border.kind", &border.kind)?;
            require_nonnegative("decorations.border.outer_width", border.outer_width)?;
            require_nonnegative("decorations.border.inner_width", border.inner_width)?;
            require_nonempty("decorations.border.color", &border.color)?;
        }
        if let Some(fish_tail) = &self.decorations.fish_tail {
            require_nonempty("decorations.fish_tail.kind", &fish_tail.kind)?;
            require_nonnegative("decorations.fish_tail.top_y", fish_tail.top_y)?;
            require_nonnegative("decorations.fish_tail.bottom_y", fish_tail.bottom_y)?;
            require_nonempty("decorations.fish_tail.color", &fish_tail.color)?;
            require_nonnegative("decorations.fish_tail.body_height", fish_tail.body_height)?;
            require_nonnegative("decorations.fish_tail.notch_height", fish_tail.notch_height)?;
        }
        // center strip stack: resolve eagerly so `check` catches bad positions.
        self.decorations
            .spine_items(self.page.height)
            .context("decor.items")?;
        self.tags.validate("tags")?;
        if let Some(logo) = &self.logo {
            if let Some(image) = &logo.image {
                require_nonempty("logo.image", image)?;
            }
            require_nonempty("logo.color", &logo.color)?;
            require_nonempty("logo.font_role", &logo.font_role)?;
            require_positive("logo.font_size", logo.font_size)?;
            require_nonnegative("logo.position_y", logo.position_y)?;
        }
        Ok(())
    }

    pub fn summary(&self) -> String {
        let grid = match &self.grid {
            Some(grid) => format!(
                "{} columns x {} rows, {}",
                grid.columns, grid.rows, grid.direction
            ),
            None => "grid from plate".to_string(),
        };
        format!(
            "{} ({}) v{}: {}x{}, {}",
            self.template.name,
            self.template.id,
            self.template.version,
            trim_number(self.page.width),
            trim_number(self.page.height),
            grid
        )
    }
}

fn default_direction() -> String {
    "vertical-rtl".to_string()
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

    const VALID_TEMPLATE: &str = r##"
[template]
id = "classic"
name = "Classic"
version = 1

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
anchor = "center-spine"

[typography.pager]
font_role = "text"
size = 30
color = "black"
anchor = "center-spine"
"##;

    #[test]
    fn grid_is_optional_and_summary_points_at_the_plate() {
        let spec = toml::from_str::<TemplateSpec>(
            r##"
[template]
id = "plate-only"
name = "Plate Only"
version = 1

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
"##,
        )
        .expect("template without grid");
        spec.validate().expect("valid without grid");
        assert!(spec.grid.is_none());
        assert!(spec.summary().contains("grid from plate"));
    }

    #[test]
    fn legacy_fish_tail_maps_to_two_absolute_stack_items() {
        let toml = format!(
            "{VALID_TEMPLATE}\n[decorations.fish_tail]\nkind = \"twin\"\ntop_y = 450\nbottom_y = 1550\ncolor = \"black\"\n"
        );
        let spec = toml::from_str::<TemplateSpec>(&toml).expect("template");
        let items = spec.decorations.spine_items(spec.page.height).expect("spine");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].y_from_top, 450.0);
        assert_eq!(items[0].direction, "down");
        assert_eq!(items[1].y_from_top, 1550.0);
        assert_eq!(items[1].direction, "up");
        assert!(items[0].center_line);
        assert_eq!(items[0].body_height, 50.0);
    }

    #[test]
    fn decor_items_support_ratio_positions() {
        let toml = format!(
            "{VALID_TEMPLATE}\n[[decorations.items]]\ntype = \"fish\"\nat = 0.2\ndirection = \"down\"\n"
        );
        let spec = toml::from_str::<TemplateSpec>(&toml).expect("template");
        let items = spec.decorations.spine_items(spec.page.height).expect("spine");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].y_from_top, 0.2 * spec.page.height);
        assert_eq!(items[0].color, "black");
    }

    #[test]
    fn decor_items_reject_ambiguous_or_missing_positions() {
        let both = format!(
            "{VALID_TEMPLATE}\n[[decorations.items]]\ntype = \"fish\"\nat = 0.2\ny = 300\n"
        );
        let spec = toml::from_str::<TemplateSpec>(&both).expect("template");
        let error = spec
            .decorations
            .spine_items(spec.page.height)
            .expect_err("both positions must fail");
        assert!(format!("{error}").contains("not both"), "{error}");

        let neither = format!("{VALID_TEMPLATE}\n[[decorations.items]]\ntype = \"fish\"\n");
        let spec = toml::from_str::<TemplateSpec>(&neither).expect("template");
        let error = spec
            .decorations
            .spine_items(spec.page.height)
            .expect_err("missing position must fail");
        assert!(format!("{error}").contains("`at`"), "{error}");
    }

    #[test]
    fn tags_default_to_the_legacy_markers() {
        let spec = toml::from_str::<TemplateSpec>(VALID_TEMPLATE).expect("template");
        assert_eq!(spec.tags.comment, "【】");
        assert_eq!(spec.tags.title, "《》");
        assert_eq!(spec.tags.space, "@");
        assert_eq!(spec.tags.newleaf, "%");
        assert_eq!(spec.tags.newcol, "&");
        assert_eq!(spec.tags.comment_open(), '【');
        assert_eq!(spec.tags.comment_close(), '】');
    }

    #[test]
    fn tags_are_configurable() {
        let toml = format!(
            "{VALID_TEMPLATE}\n[tags]\ncomment = \"〖〗\"\ntitle = \"〈〉\"\nspace = \"~\"\nnewleaf = \"|\"\nnewcol = \"#\"\n"
        );
        let spec = toml::from_str::<TemplateSpec>(&toml).expect("template");
        spec.validate().expect("valid tags");
        assert_eq!(spec.tags.comment_open(), '〖');
        assert_eq!(spec.tags.comment_close(), '〗');
        assert_eq!(spec.tags.title_open(), '〈');
        assert_eq!(spec.tags.space_char(), '~');
        assert_eq!(spec.tags.newleaf_char(), '|');
        assert_eq!(spec.tags.newcol_char(), '#');
    }

    #[test]
    fn invalid_tag_shapes_are_rejected() {
        let toml = format!("{VALID_TEMPLATE}\n[tags]\ncomment = \"〚\"\n");
        let spec = toml::from_str::<TemplateSpec>(&toml).expect("template");
        let error = spec.validate().expect_err("bad tag length");
        assert!(format!("{error}").contains("tags.comment"), "{error}");
    }

    #[test]
    fn parses_valid_template() {
        let spec = toml::from_str::<TemplateSpec>(VALID_TEMPLATE).expect("valid template");
        spec.validate().expect("template validates");
        assert_eq!(
            spec.summary(),
            "Classic (classic) v1: 2480x1860, 24 columns x 30 rows, vertical-rtl"
        );
    }

    #[test]
    fn rejects_invalid_page_size() {
        let mut spec = toml::from_str::<TemplateSpec>(VALID_TEMPLATE).expect("valid template");
        spec.page.width = 0.0;
        assert!(spec.validate().is_err());
    }

    #[test]
    fn fish_tail_options_default_to_legacy_behaviour() {
        let spec = toml::from_str::<TemplateSpec>(
            r##"
[template]
id = "classic"
name = "Classic"
version = 1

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

[decorations.fish_tail]
kind = "twin"
top_y = 450
bottom_y = 1550
color = "black"
"##,
        )
        .expect("valid template");
        let fish_tail = spec.decorations.fish_tail.expect("fish tail");
        assert!(fish_tail.center_line);
        assert_eq!(fish_tail.body_height, 50.0);
        assert_eq!(fish_tail.notch_height, 30.0);
    }

    #[test]
    fn fish_tail_options_can_disable_the_center_spine_line() {
        let spec = toml::from_str::<TemplateSpec>(
            r##"
[template]
id = "classic"
name = "Classic"
version = 1

[page]
width = 2480
height = 1860

[grid]
columns = 24
rows = 20
center_gap = 260
margin_top = 1240
margin_bottom = 640
margin_left = 200
margin_right = 200

[typography.text]
font_role = "text"
size = 160
color = "black"

[typography.comment]
font_role = "comment"
size = 110
color = "black"

[typography.title]
font_role = "text"
size = 96
color = "black"

[typography.pager]
font_role = "text"
size = 80
color = "black"

[decorations.fish_tail]
kind = "black"
top_y = 2046
bottom_y = 3892
color = "black"
center_line = false
body_height = 50
notch_height = 30
"##,
        )
        .expect("valid template");
        let fish_tail = spec.decorations.fish_tail.expect("fish tail");
        assert!(!fish_tail.center_line);
        assert_eq!(fish_tail.body_height, 50.0);
        assert_eq!(fish_tail.notch_height, 30.0);
    }
}
