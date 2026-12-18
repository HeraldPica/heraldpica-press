use anyhow::{Context, Result};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use ttf_parser::Face as TtfFace;

struct ParsedFont {
    bytes: Vec<u8>,
    glyph_cache: HashMap<char, Option<u16>>,
}

pub struct FontResolver {
    root: PathBuf,
    fonts: HashMap<String, ParsedFont>,
}

impl FontResolver {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
            fonts: HashMap::new(),
        }
    }

    pub fn load(&mut self, font: &str) -> Result<()> {
        if font.is_empty() || self.fonts.contains_key(font) {
            return Ok(());
        }
        let path = self.root.join("fonts").join(font);
        self.load_path(font, &path)
    }

    pub fn load_path(&mut self, name: &str, path: &Path) -> Result<()> {
        if name.is_empty() || self.fonts.contains_key(name) {
            return Ok(());
        }
        let bytes = fs::read(&path).with_context(|| format!("读取字体失败: {}", path.display()))?;
        TtfFace::parse(&bytes, 0).with_context(|| format!("解析字体失败: {}", path.display()))?;
        self.fonts.insert(
            name.to_string(),
            ParsedFont {
                bytes,
                glyph_cache: HashMap::new(),
            },
        );
        Ok(())
    }

    pub fn load_all<'a>(&mut self, fonts: impl IntoIterator<Item = &'a String>) -> Result<()> {
        for font in fonts {
            self.load(font)?;
        }
        Ok(())
    }

    pub fn bytes(&self, font: &str) -> Option<&[u8]> {
        self.fonts.get(font).map(|f| f.bytes.as_slice())
    }

    pub fn supports(&mut self, font: &str, ch: char) -> bool {
        if font.is_empty() {
            return false;
        }
        self.glyph_id(font, ch).is_some()
    }

    pub fn glyph_id(&mut self, font: &str, ch: char) -> Option<u16> {
        let parsed = self.fonts.get_mut(font)?;
        if let Some(cached) = parsed.glyph_cache.get(&ch) {
            return *cached;
        }
        let gid = TtfFace::parse(&parsed.bytes, 0)
            .ok()
            .and_then(|face| face.glyph_index(ch))
            .map(|id| id.0);
        parsed.glyph_cache.insert(ch, gid);
        gid
    }

    /// Horizontal ink bounds of a glyph in page units: `(left, width)`.
    ///
    /// Used to center glyphs whose advance width is not the em width (latin
    /// text in vertical lines would otherwise sit off-centre).
    pub fn glyph_ink_box(&mut self, font: &str, ch: char, size: f64) -> Option<(f64, f64)> {
        let gid = self.glyph_id(font, ch)?;
        let parsed = self.fonts.get(font)?;
        let face = TtfFace::parse(&parsed.bytes, 0).ok()?;
        let bbox = face.glyph_bounding_box(ttf_parser::GlyphId(gid))?;
        let scale = size / face.units_per_em() as f64;
        let left = bbox.x_min as f64 * scale;
        let width = (bbox.x_max - bbox.x_min) as f64 * scale;
        if width <= 0.0 {
            return None;
        }
        Some((left, width))
    }

    pub fn choose_font(&mut self, ch: char, fonts: &[String]) -> Option<String> {
        for font in fonts {
            if self.supports(font, ch) {
                return Some(font.clone());
            }
        }
        None
    }
}
