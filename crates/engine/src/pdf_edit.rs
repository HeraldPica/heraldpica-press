use anyhow::{Context, Result};
use image::GenericImageView;
use lopdf::{Dictionary, Document, Object, Stream, dictionary};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct ImagePlacement {
    pub page: u32,
    pub image_path: std::path::PathBuf,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: Option<f64>,
    pub white_rect: Option<(f64, f64, f64, f64)>,
}

pub fn place_images(
    input_pdf: &Path,
    output_pdf: &Path,
    placements: &[ImagePlacement],
) -> Result<()> {
    let mut doc = Document::load(input_pdf)
        .with_context(|| format!("打开 PDF 失败: {}", input_pdf.display()))?;
    let pages = doc.get_pages();

    for (idx, placement) in placements.iter().enumerate() {
        let page_id = *pages
            .get(&placement.page)
            .with_context(|| format!("PDF 页码不存在: {}", placement.page))?;
        let image_id = add_image_xobject(&mut doc, &placement.image_path)?;
        let image_name = format!("Im{}", idx + 1);
        doc.add_xobject(page_id, image_name.as_bytes(), image_id)?;

        let (intrinsic_w, intrinsic_h) = image::image_dimensions(&placement.image_path)
            .with_context(|| format!("读取图片尺寸失败: {}", placement.image_path.display()))?;
        let height = placement
            .height
            .unwrap_or_else(|| placement.width * intrinsic_h as f64 / intrinsic_w as f64);
        let mut content = String::new();
        if let Some((x, y, w, h)) = placement.white_rect {
            content.push_str(&format!(
                "q 1 w 1 1 1 RG 1 1 1 rg {} {} {} {} re B Q\n",
                n(x),
                n(y),
                n(w),
                n(h)
            ));
        }
        content.push_str(&format!(
            "q {} 0 0 {} {} {} cm /{} Do Q\n",
            n(placement.width),
            n(height),
            n(placement.x),
            n(placement.y),
            image_name
        ));
        doc.add_page_contents(page_id, content.into_bytes())?;
    }

    doc.save(output_pdf)
        .with_context(|| format!("保存 PDF 失败: {}", output_pdf.display()))?;
    Ok(())
}

fn add_image_xobject(doc: &mut Document, path: &Path) -> Result<lopdf::ObjectId> {
    let img = image::open(path).with_context(|| format!("读取图片失败: {}", path.display()))?;
    let (width, height) = img.dimensions();
    let rgba = img.to_rgba8();
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    let mut alpha = Vec::with_capacity((width * height) as usize);
    let mut has_alpha = false;
    for pixel in rgba.pixels() {
        rgb.extend_from_slice(&[pixel[0], pixel[1], pixel[2]]);
        alpha.push(pixel[3]);
        if pixel[3] < 255 {
            has_alpha = true;
        }
    }

    let smask_id = if has_alpha {
        let smask = Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => width as i64,
                "Height" => height as i64,
                "ColorSpace" => "DeviceGray",
                "BitsPerComponent" => 8,
            },
            alpha,
        );
        Some(doc.add_object(Object::Stream(smask)))
    } else {
        None
    };

    let mut dict = Dictionary::new();
    dict.set("Type", "XObject");
    dict.set("Subtype", "Image");
    dict.set("Width", width as i64);
    dict.set("Height", height as i64);
    dict.set("ColorSpace", "DeviceRGB");
    dict.set("BitsPerComponent", 8);
    if let Some(smask_id) = smask_id {
        dict.set("SMask", Object::Reference(smask_id));
    }
    Ok(doc.add_object(Object::Stream(Stream::new(dict, rgb))))
}

fn n(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded.fract().abs() < 0.0001 {
        format!("{}", rounded as i64)
    } else {
        let mut s = format!("{rounded:.3}");
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
        s
    }
}
