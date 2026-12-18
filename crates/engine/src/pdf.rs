use anyhow::{Context, Result};
use chrono::Local;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use image::GenericImageView;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use ttf_parser::Face;

#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy)]
struct Color(f64, f64, f64);

#[derive(Clone, Copy)]
struct ObjRef(usize);

struct PdfObjectStore {
    objects: Vec<Option<Vec<u8>>>,
}

impl PdfObjectStore {
    fn new() -> Self {
        Self {
            objects: vec![None],
        }
    }

    fn reserve(&mut self) -> ObjRef {
        let id = self.objects.len();
        self.objects.push(None);
        ObjRef(id)
    }

    fn set(&mut self, r: ObjRef, body: Vec<u8>) {
        self.objects[r.0] = Some(body);
    }

    fn add(&mut self, body: Vec<u8>) -> ObjRef {
        let r = self.reserve();
        self.set(r, body);
        r
    }

    fn add_stream(&mut self, dict: &str, bytes: &[u8]) -> ObjRef {
        let mut body = Vec::new();
        body.extend_from_slice(
            format!("<< {} /Length {} >>\nstream\n", dict, bytes.len()).as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\nendstream");
        self.add(body)
    }

    fn add_compressed_stream(&mut self, dict: &str, bytes: &[u8]) -> ObjRef {
        let compressed = deflate(bytes);
        let full_dict = format!("{} /Filter /FlateDecode /Length {}", dict, compressed.len());
        let mut body = Vec::new();
        body.extend_from_slice(format!("<< {} >>\nstream\n", full_dict).as_bytes());
        body.extend_from_slice(&compressed);
        body.extend_from_slice(b"\nendstream");
        self.add(body)
    }

    fn finish(&self, root: ObjRef, info: ObjRef) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
        let mut offsets = vec![0usize; self.objects.len()];
        for id in 1..self.objects.len() {
            offsets[id] = out.len();
            out.extend_from_slice(format!("{} 0 obj\n", id).as_bytes());
            out.extend_from_slice(self.objects[id].as_ref().expect("missing pdf object"));
            out.extend_from_slice(b"\nendobj\n");
        }

        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n", self.objects.len()).as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets.iter().skip(1) {
            out.extend_from_slice(format!("{:010} 00000 n \n", offset).as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root {} 0 R /Info {} 0 R >>\nstartxref\n{}\n%%EOF\n",
                self.objects.len(),
                root.0,
                info.0,
                xref
            )
            .as_bytes(),
        );
        out
    }
}

struct PageData {
    content: Vec<u8>,
}

struct PdfFont {
    resource: String,
    bytes: Vec<u8>,
    used: BTreeMap<char, u16>,
    next_cid: u16,
}

impl PdfFont {
    fn new(resource: String, bytes: Vec<u8>) -> Self {
        Self {
            resource,
            bytes,
            used: BTreeMap::new(),
            next_cid: 1,
        }
    }

    fn cid_for(&mut self, ch: char) -> u16 {
        if let Some(cid) = self.used.get(&ch) {
            return *cid;
        }
        let cid = self.next_cid;
        self.next_cid = self.next_cid.wrapping_add(1);
        if self.next_cid == 0 {
            eprintln!(
                "warning: font '{}' CID counter wrapped at 65535",
                self.resource
            );
        }
        self.used.insert(ch, cid);
        cid
    }
}

struct PdfImage {
    name: String,
    path: PathBuf,
    width: u32,
    height: u32,
    obj_ref: Option<ObjRef>,
}

pub struct PdfRenderer {
    width: f64,
    height: f64,
    title: String,
    author: String,
    creator: String,
    producer: String,
    /// Pinned `CreationDate` (`YYYYMMDD`); `None` falls back to the local clock.
    creation_date: Option<String>,
    pages: Vec<PageData>,
    current: Option<usize>,
    image_name: Option<String>,
    image_ref: Option<ObjRef>,
    image_width: u32,
    image_height: u32,
    extra_images: Vec<PdfImage>,
    fonts: HashMap<String, PdfFont>,
    font_order: Vec<String>,
    outlines: Vec<(String, usize)>,
}

impl PdfRenderer {
    pub fn new(
        width: f64,
        height: f64,
        title: String,
        author: String,
        creator: String,
        producer: String,
    ) -> Self {
        Self {
            width,
            height,
            title,
            author,
            creator,
            producer,
            creation_date: None,
            pages: Vec::new(),
            current: None,
            image_name: None,
            image_ref: None,
            image_width: 0,
            image_height: 0,
            extra_images: Vec::new(),
            fonts: HashMap::new(),
            font_order: Vec::new(),
            outlines: Vec::new(),
        }
    }

    /// Pin the PDF `CreationDate` (`YYYYMMDD`) so identical inputs produce
    /// identical bytes across days. `None` keeps the local-clock default.
    pub fn set_creation_date(&mut self, date: Option<String>) {
        self.creation_date = date;
    }

    pub fn add_font(&mut self, name: &str, bytes: &[u8]) {        if self.fonts.contains_key(name) {
            return;
        }
        let resource = format!("F{}", self.font_order.len() + 1);
        self.font_order.push(name.to_string());
        self.fonts
            .insert(name.to_string(), PdfFont::new(resource, bytes.to_vec()));
    }

    pub fn set_background_jpeg(&mut self, path: &Path) -> Result<()> {
        let bytes =
            fs::read(path).with_context(|| format!("读取背景图失败: {}", path.display()))?;
        let image = image::load_from_memory(&bytes)
            .with_context(|| format!("解析背景图失败: {}", path.display()))?;
        let (w, h) = image.dimensions();
        self.image_width = w;
        self.image_height = h;
        self.image_name = Some("ImBg".to_string());
        self.image_ref = Some(ObjRef(0));
        Ok(())
    }

    pub fn add_jpeg_image(&mut self, name: &str, path: &Path) -> Result<(u32, u32)> {
        if let Some(image) = self.extra_images.iter().find(|image| image.name == name) {
            return Ok((image.width, image.height));
        }
        let bytes = fs::read(path).with_context(|| format!("读取图片失败: {}", path.display()))?;
        let image = image::load_from_memory(&bytes)
            .with_context(|| format!("解析图片失败: {}", path.display()))?;
        let (width, height) = image.dimensions();
        self.extra_images.push(PdfImage {
            name: name.to_string(),
            path: path.to_path_buf(),
            width,
            height,
            obj_ref: None,
        });
        Ok((width, height))
    }

    pub fn new_page(&mut self) {
        self.pages.push(PageData {
            content: Vec::new(),
        });
        self.current = Some(self.pages.len() - 1);
    }

    pub fn add_outline(&mut self, title: String, page_number: usize) {
        if !self.outlines.iter().any(|(existing, _)| existing == &title) {
            self.outlines.push((title, page_number));
        }
    }

    pub fn draw_background(&mut self) {
        if self.image_name.is_none() {
            return;
        }
        let width = if self.image_width == 0 {
            self.width
        } else {
            self.image_width as f64
        };
        let height = if self.image_height == 0 {
            self.height
        } else {
            self.image_height as f64
        };
        self.raw(format!(
            "q {} 0 0 {} 0 0 cm /{} Do Q\n",
            n(width),
            n(height),
            self.image_name.as_ref().unwrap()
        ));
    }

    /// Draw the registered background scaled to the page box, so a template
    /// asset does not have to be generated at the exact page pixel size.
    pub fn draw_background_fit(&mut self) {
        if self.image_name.is_none() {
            return;
        }
        self.raw(format!(
            "q {} 0 0 {} 0 0 cm /{} Do Q\n",
            n(self.width),
            n(self.height),
            self.image_name.as_ref().unwrap()
        ));
    }

    /// Draw the registered background at an explicit rectangle. Half-leaf pages
    /// use this to place the whole plate and let the page box clip the slice.
    pub fn draw_background_rect(&mut self, x: f64, y: f64, width: f64, height: f64) {
        let Some(name) = self.image_name.clone() else {
            return;
        };
        self.draw_image(&name, x, y, width, height);
    }

    /// Push a translation onto the current page's graphics state. Every later
    /// drawing op on this page is offset until `pop_transform`.
    pub fn push_translate(&mut self, dx: f64, dy: f64) {
        self.raw(format!("q 1 0 0 1 {} {} cm\n", n(dx), n(dy)));
    }

    /// Pop the graphics state pushed by `push_translate`.
    pub fn pop_transform(&mut self) {
        self.raw("Q\n".to_string());
    }

    pub fn draw_image(&mut self, name: &str, x: f64, y: f64, width: f64, height: f64) {
        self.raw(format!(
            "q {} 0 0 {} {} {} cm /{} Do Q\n",
            n(width),
            n(height),
            n(x),
            n(y),
            name
        ));
    }

    pub fn text(
        &mut self,
        x: f64,
        y: f64,
        font_name: &str,
        size: f64,
        text: &str,
        rotate: f64,
        color: &str,
    ) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let color = parse_color(color);
        let mut hex = String::new();
        let resource = {
            let font = self
                .fonts
                .get_mut(font_name)
                .with_context(|| format!("PDF 字体未注册: {font_name}"))?;
            for ch in text.chars() {
                let cid = font.cid_for(ch);
                hex.push_str(&format!("{cid:04X}"));
            }
            font.resource.clone()
        };
        let radians = rotate.to_radians();
        let (a, b, c, d) = if rotate == 0.0 {
            (1.0, 0.0, 0.0, 1.0)
        } else {
            (radians.cos(), radians.sin(), -radians.sin(), radians.cos())
        };
        self.raw(format!(
            "BT /{} {} Tf {} rg {} {} {} {} {} {} Tm <{}> Tj ET\n",
            resource,
            n(size),
            fill_color(color),
            n(a),
            n(b),
            n(c),
            n(d),
            n(x),
            n(y),
            hex
        ));
        Ok(())
    }

    pub fn line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, width: f64, color: &str) {
        let color = parse_color(color);
        self.raw(format!(
            "q {} w {} RG {} {} m {} {} l S Q\n",
            n(width),
            stroke_color(color),
            n(x1),
            n(y1),
            n(x2),
            n(y2)
        ));
    }

    pub fn fill_rect(&mut self, x: f64, y: f64, width: f64, height: f64, color: &str) {
        let color = parse_color(color);
        self.raw(format!(
            "q {} rg {} {} {} {} re f Q\n",
            fill_color(color),
            n(x),
            n(y),
            n(width),
            n(height)
        ));
    }

    pub fn fill_polygon(&mut self, points: &[(f64, f64)], color: &str) {
        if points.len() < 3 {
            return;
        }
        let color = parse_color(color);
        let mut path = format!("{} {} m", n(points[0].0), n(points[0].1));
        for (x, y) in points.iter().skip(1) {
            path.push_str(&format!(" {} {} l", n(*x), n(*y)));
        }
        self.raw(format!("q {} rg {} h f Q\n", fill_color(color), path));
    }

    pub fn stroke_rect(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        line_width: f64,
        color: &str,
    ) {
        let color = parse_color(color);
        self.raw(format!(
            "q {} w {} RG {} {} {} {} re S Q\n",
            n(line_width),
            stroke_color(color),
            n(x),
            n(y),
            n(width),
            n(height)
        ));
    }

    pub fn save(mut self, path: &Path, background_path: Option<&Path>) -> Result<()> {
        let mut store = PdfObjectStore::new();

        if let Some(bg) = background_path {
            let bytes =
                fs::read(bg).with_context(|| format!("读取背景图失败: {}", bg.display()))?;
            let image_ref = store.add_stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
                    self.image_width, self.image_height
                ),
                &bytes,
            );
            self.image_ref = Some(image_ref);
        }

        for image in &mut self.extra_images {
            let bytes = fs::read(&image.path)
                .with_context(|| format!("读取图片失败: {}", image.path.display()))?;
            let decoded = image::load_from_memory(&bytes)
                .with_context(|| format!("解析图片失败: {}", image.path.display()))?
                .to_rgba8();
            let mut rgb = Vec::with_capacity((image.width * image.height * 3) as usize);
            let mut alpha = Vec::with_capacity((image.width * image.height) as usize);
            let mut has_alpha = false;
            for pixel in decoded.pixels() {
                rgb.extend_from_slice(&pixel.0[..3]);
                alpha.push(pixel.0[3]);
                has_alpha |= pixel.0[3] < 255;
            }
            let smask = if has_alpha {
                Some(store.add_compressed_stream(
                    &format!(
                        "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceGray /BitsPerComponent 8",
                        image.width, image.height
                    ),
                    &alpha,
                ))
            } else {
                None
            };
            let smask_entry = smask
                .map(|r| format!(" /SMask {} 0 R", r.0))
                .unwrap_or_default();
            let image_ref = store.add_compressed_stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8{}",
                    image.width, image.height, smask_entry
                ),
                &rgb,
            );
            image.obj_ref = Some(image_ref);
        }

        let mut font_refs = HashMap::new();
        for font_name in self.font_order.clone() {
            let font = self.fonts.get(&font_name).expect("font in order");
            let r = write_font(&mut store, &font_name, font)?;
            font_refs.insert(font.resource.clone(), r);
        }

        let pages_ref = store.reserve();
        let mut page_refs = Vec::new();
        for page in &self.pages {
            let content_ref = store.add_compressed_stream("", &page.content);
            let mut resources = String::from("<< /Font <<");
            for (resource, font_ref) in &font_refs {
                resources.push_str(&format!(" /{} {} 0 R", resource, font_ref.0));
            }
            resources.push_str(" >>");
            let mut xobjects = Vec::new();
            if let (Some(image_name), Some(image_ref)) = (&self.image_name, self.image_ref) {
                xobjects.push(format!("/{} {} 0 R", image_name, image_ref.0));
            }
            for image in &self.extra_images {
                if let Some(image_ref) = image.obj_ref {
                    xobjects.push(format!("/{} {} 0 R", image.name, image_ref.0));
                }
            }
            if !xobjects.is_empty() {
                resources.push_str(&format!(" /XObject << {} >>", xobjects.join(" ")));
            }
            resources.push_str(" >>");
            let page_ref = store.add(
                format!(
                    "<< /Type /Page /Parent {} 0 R /MediaBox [0 0 {} {}] /Resources {} /Contents {} 0 R >>",
                    pages_ref.0,
                    n(self.width),
                    n(self.height),
                    resources,
                    content_ref.0
                )
                .into_bytes(),
            );
            page_refs.push(page_ref);
        }

        let kids = page_refs
            .iter()
            .map(|r| format!("{} 0 R", r.0))
            .collect::<Vec<_>>()
            .join(" ");
        store.set(
            pages_ref,
            format!(
                "<< /Type /Pages /Kids [{}] /Count {} >>",
                kids,
                page_refs.len()
            )
            .into_bytes(),
        );

        let outlines_ref = if self.outlines.is_empty() {
            None
        } else {
            Some(write_outlines(&mut store, &self.outlines, &page_refs)?)
        };
        let catalog_body = if let Some(outlines_ref) = outlines_ref {
            format!(
                "<< /Type /Catalog /Pages {} 0 R /Outlines {} 0 R /PageMode /UseOutlines >>",
                pages_ref.0, outlines_ref.0
            )
        } else {
            format!("<< /Type /Catalog /Pages {} 0 R >>", pages_ref.0)
        };
        let catalog_ref = store.add(catalog_body.into_bytes());
        let creation_date = self
            .creation_date
            .clone()
            .unwrap_or_else(|| Local::now().format("%Y%m%d").to_string());
        let info_ref = store.add(
            format!(
                "<< /Title ({}) /Author ({}) /Creator ({}) /Producer ({}) /CreationDate (D:{}) >>",
                pdf_string(&self.title),
                pdf_string(&self.author),
                pdf_string(&self.creator),
                pdf_string(&self.producer),
                creation_date
            )
            .into_bytes(),
        );

        let bytes = store.finish(catalog_ref, info_ref);
        // Write-then-rename: a failure never leaves a half-written PDF behind.
        let temp = path.with_file_name(format!(
            "{}.tmp",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("output.pdf")
        ));
        fs::write(&temp, bytes)
            .with_context(|| format!("写入临时 PDF 失败: {}", temp.display()))?;
        if let Err(err) = fs::rename(&temp, path) {
            let _ = fs::remove_file(&temp);
            return Err(err).with_context(|| format!("安装 PDF 失败: {}", path.display()));
        }
        Ok(())
    }

    fn raw(&mut self, text: String) {
        if let Some(current) = self.current {
            self.pages[current]
                .content
                .extend_from_slice(text.as_bytes());
        }
    }
}

fn write_outlines(
    store: &mut PdfObjectStore,
    outlines: &[(String, usize)],
    page_refs: &[ObjRef],
) -> Result<ObjRef> {
    let root_ref = store.reserve();
    let item_refs = outlines.iter().map(|_| store.reserve()).collect::<Vec<_>>();

    for (idx, (title, page_number)) in outlines.iter().enumerate() {
        let page_ref = page_refs
            .get(page_number.saturating_sub(1))
            .with_context(|| format!("PDF 目录页码越界: {title} -> {page_number}"))?;
        let prev = if idx > 0 {
            format!("/Prev {} 0 R ", item_refs[idx - 1].0)
        } else {
            String::new()
        };
        let next = if idx + 1 < item_refs.len() {
            format!("/Next {} 0 R ", item_refs[idx + 1].0)
        } else {
            String::new()
        };
        store.set(
            item_refs[idx],
            format!(
                "<< /Title ({}) /Parent {} 0 R {}{} /Dest [{} 0 R /XYZ null null null] >>",
                pdf_string(title),
                root_ref.0,
                prev,
                next,
                page_ref.0
            )
            .into_bytes(),
        );
    }

    store.set(
        root_ref,
        format!(
            "<< /Type /Outlines /First {} 0 R /Last {} 0 R /Count {} >>",
            item_refs.first().expect("outline item").0,
            item_refs.last().expect("outline item").0,
            item_refs.len()
        )
        .into_bytes(),
    );
    Ok(root_ref)
}

fn write_font(store: &mut PdfObjectStore, font_name: &str, font: &PdfFont) -> Result<ObjRef> {
    let face = Face::parse(&font.bytes, 0).with_context(|| format!("解析字体失败: {font_name}"))?;
    let units = face.units_per_em() as f64;
    let scale = 1000.0 / units;
    let bbox = face.global_bounding_box();
    let ascent = face.ascender() as f64 * scale;
    let descent = face.descender() as f64 * scale;
    let bbox_pdf = format!(
        "[{} {} {} {}]",
        n(bbox.x_min as f64 * scale),
        n(bbox.y_min as f64 * scale),
        n(bbox.x_max as f64 * scale),
        n(bbox.y_max as f64 * scale)
    );

    let font_file_ref = store.add_stream("/Length1 0", &font.bytes);
    let descriptor_ref = store.add(
        format!(
            "<< /Type /FontDescriptor /FontName /{} /Flags 4 /FontBBox {} /ItalicAngle 0 /Ascent {} /Descent {} /CapHeight {} /StemV 80 /FontFile2 {} 0 R >>",
            pdf_name(font_name),
            bbox_pdf,
            n(ascent),
            n(descent),
            n(ascent),
            font_file_ref.0
        )
        .into_bytes(),
    );

    let max_cid = font.used.values().copied().max().unwrap_or(0) as usize;
    let mut cid_to_gid = vec![0u8; (max_cid + 1) * 2];
    let mut widths = vec![1000i32; max_cid + 1];
    for (ch, cid) in &font.used {
        let gid = face.glyph_index(*ch).map(|id| id.0).unwrap_or(0);
        let pos = *cid as usize * 2;
        cid_to_gid[pos] = (gid >> 8) as u8;
        cid_to_gid[pos + 1] = (gid & 0xff) as u8;
        if let Some(advance) = face.glyph_hor_advance(ttf_parser::GlyphId(gid)) {
            widths[*cid as usize] = (advance as f64 * scale).round() as i32;
        }
    }
    let cid_gid_ref = store.add_compressed_stream("", &cid_to_gid);
    let to_unicode_ref = store.add_compressed_stream("", to_unicode_cmap(&font.used).as_bytes());
    let widths_text = if max_cid == 0 {
        String::new()
    } else {
        format!(
            "/W [1 [{}]]",
            widths
                .iter()
                .skip(1)
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        )
    };
    let cid_font_ref = store.add(
        format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {} 0 R {} /CIDToGIDMap {} 0 R >>",
            pdf_name(font_name),
            descriptor_ref.0,
            widths_text,
            cid_gid_ref.0
        )
        .into_bytes(),
    );
    Ok(store.add(
        format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{} /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>",
            pdf_name(font_name),
            cid_font_ref.0,
            to_unicode_ref.0
        )
        .into_bytes(),
    ))
}

fn to_unicode_cmap(used: &BTreeMap<char, u16>) -> String {
    let mut out = String::new();
    out.push_str("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n");
    out.push_str("/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n");
    out.push_str("/CMapName /LumaLeafUnicode def\n/CMapType 2 def\n");
    out.push_str("1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n");
    let pairs = used.iter().collect::<Vec<_>>();
    for chunk in pairs.chunks(100) {
        out.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for (ch, cid) in chunk {
            out.push_str(&format!("<{:04X}> <{}>\n", cid, utf16_hex(**ch)));
        }
        out.push_str("endbfchar\n");
    }
    out.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    out
}

fn utf16_hex(ch: char) -> String {
    let mut buf = [0u16; 2];
    ch.encode_utf16(&mut buf)
        .iter()
        .map(|u| format!("{u:04X}"))
        .collect::<Vec<_>>()
        .join("")
}

fn parse_color(color: &str) -> Color {
    let value = color.trim();
    match value.to_ascii_lowercase().as_str() {
        "black" => Color(0.0, 0.0, 0.0),
        "white" => Color(1.0, 1.0, 1.0),
        "red" => Color(1.0, 0.0, 0.0),
        "blue" => Color(0.0, 0.0, 1.0),
        "gray" | "grey" => Color(0.5, 0.5, 0.5),
        _ => {
            if let Some(hex) = value.strip_prefix('#') {
                if hex.len() == 6 {
                    let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(0) as f64 / 255.0;
                    let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(0) as f64 / 255.0;
                    let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(0) as f64 / 255.0;
                    return Color(r, g, b);
                }
            }
            if value.starts_with("rgb(") && value.ends_with(')') {
                let nums = value
                    .trim_start_matches("rgb(")
                    .trim_end_matches(')')
                    .split(',')
                    .filter_map(|n| n.trim().parse::<f64>().ok())
                    .map(|n| n / 255.0)
                    .collect::<Vec<_>>();
                if nums.len() == 3 {
                    return Color(nums[0], nums[1], nums[2]);
                }
            }
            Color(0.0, 0.0, 0.0)
        }
    }
}

fn fill_color(color: Color) -> String {
    format!("{} {} {}", n(color.0), n(color.1), n(color.2))
}

fn stroke_color(color: Color) -> String {
    format!("{} {} {}", n(color.0), n(color.1), n(color.2))
}

fn n(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let rounded = (value * 1000.0).round() / 1000.0;
    if (rounded.fract()).abs() < 0.0001 {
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

fn pdf_string(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'(' => out.push_str("\\("),
            b')' => out.push_str("\\)"),
            0x20..=0x7e => out.push(b as char),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out
}

fn pdf_name(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => out.push(b as char),
            _ => out.push_str(&format!("#{b:02X}")),
        }
    }
    if out.is_empty() {
        "Font".to_string()
    } else {
        out
    }
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(data).expect("zlib encode failed");
    encoder.finish().expect("zlib finish failed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_creation_date_is_used_and_write_is_atomic() {
        let dir = std::env::temp_dir().join(format!("lumaleaf-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("test.pdf");
        let mut pdf = PdfRenderer::new(
            100.0,
            100.0,
            "title".to_string(),
            String::new(),
            "creator".to_string(),
            "producer".to_string(),
        );
        pdf.set_creation_date(Some("20260101".to_string()));
        pdf.new_page();
        pdf.line(10.0, 10.0, 90.0, 90.0, 1.0, "black");
        pdf.save(&path, None).expect("save");

        let text = String::from_utf8_lossy(&std::fs::read(&path).expect("read")).to_string();
        assert!(
            text.contains("CreationDate (D:20260101)"),
            "pinned creation date missing"
        );
        assert!(
            !dir.join("test.pdf.tmp").exists(),
            "atomic write left a temp file behind"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}