//! Vision payload preparation for the AI-native layout harness.
//!
//! Renders are large (a spread can be 6000 px wide), so they are downscaled and
//! JPEG-encoded before being sent to a multimodal provider. The encoded bytes
//! are kept alongside the base64 payload so the exact image can be written to
//! the loop directory for audit.

use crate::ai::base64_encode;
use anyhow::{Context, Result};
use image::{DynamicImage, ExtendedColorType, ImageEncoder};
use std::path::Path;

/// Longest side of the image sent to the model. 1600 px keeps fine detail
/// (glyphs, column rules, fish tails) while staying well inside provider limits.
pub const DEFAULT_VISION_MAX_SIDE: u32 = 1600;
pub const VISION_JPEG_QUALITY: u8 = 82;

#[derive(Debug, Clone)]
pub struct VisionImage {
    pub media_type: String,
    pub jpeg: Vec<u8>,
    pub data_base64: String,
    pub width: u32,
    pub height: u32,
}

impl VisionImage {
    pub fn byte_len(&self) -> usize {
        self.jpeg.len()
    }
}

pub fn prepare_vision_image(path: &Path, max_side: u32) -> Result<VisionImage> {
    let image = image::open(path).with_context(|| format!("读取样张失败: {}", path.display()))?;
    encode_vision_image(&image, max_side)
}

pub fn encode_vision_image(image: &DynamicImage, max_side: u32) -> Result<VisionImage> {
    let max_side = max_side.max(64);
    let fitted = fit_within(image, max_side);
    let rgb = fitted.to_rgb8();
    let (width, height) = (rgb.width(), rgb.height());
    let mut jpeg = Vec::new();
    let encoder =
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, VISION_JPEG_QUALITY);
    encoder
        .write_image(rgb.as_raw(), width, height, ExtendedColorType::Rgb8)
        .context("编码样张为 JPEG 失败")?;
    let data_base64 = base64_encode(&jpeg);
    Ok(VisionImage {
        media_type: "image/jpeg".to_string(),
        jpeg,
        data_base64,
        width,
        height,
    })
}

fn fit_within(image: &DynamicImage, max_side: u32) -> DynamicImage {
    let (width, height) = (image.width(), image.height());
    let longest = width.max(height);
    if longest <= max_side {
        return image.clone();
    }
    let scale = max_side as f64 / longest as f64;
    let target_width = ((width as f64 * scale).round() as u32).max(1);
    let target_height = ((height as f64 * scale).round() as u32).max(1);
    image.resize_exact(
        target_width,
        target_height,
        image::imageops::FilterType::Lanczos3,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn sample_image(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_pixel(width, height, Rgb([210, 200, 180])))
    }

    #[test]
    fn caps_the_longest_side_and_keeps_aspect_ratio() {
        let image = sample_image(3000, 1500);
        let vision = encode_vision_image(&image, 1600).expect("vision image");
        assert_eq!(vision.width, 1600);
        assert_eq!(vision.height, 800);
        assert_eq!(vision.media_type, "image/jpeg");
        assert_eq!(vision.data_base64, base64_encode(&vision.jpeg));
        assert!(vision.byte_len() > 0);
    }

    #[test]
    fn keeps_small_images_unchanged() {
        let image = sample_image(800, 600);
        let vision = encode_vision_image(&image, 1600).expect("vision image");
        assert_eq!((vision.width, vision.height), (800, 600));
    }

    #[test]
    fn produces_a_decodable_jpeg() {
        let image = sample_image(1200, 900);
        let vision = encode_vision_image(&image, 1600).expect("vision image");
        assert!(vision.jpeg.starts_with(&[0xff, 0xd8, 0xff]));
        let decoded = image::load_from_memory(&vision.jpeg).expect("decode jpeg");
        assert_eq!((decoded.width(), decoded.height()), (1200, 900));
    }

    #[test]
    fn enforces_a_minimum_side() {
        let image = sample_image(200, 100);
        let vision = encode_vision_image(&image, 10).expect("vision image");
        // max_side is clamped to 64, so a 200x100 image is downscaled to 64x32.
        assert_eq!((vision.width, vision.height), (64, 32));
    }
}
