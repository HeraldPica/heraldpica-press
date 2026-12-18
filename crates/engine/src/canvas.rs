use crate::config::{self, CommentStyle};
use anyhow::{Context, Result};
use clap::Parser;
use fontdue::{Font, FontSettings};
use image::{DynamicImage, GenericImageView, Rgba, RgbaImage, imageops};
use rand::Rng;
use std::path::{Path, PathBuf};

const BAMBOO_PAPER: &str = "rgb(210,200,190)";
const BAMBOO_SLIP: &str = "rgb(233,189,96)";
const BAMBOO_BINDING: &str = "rgb(148,112,55)";

#[derive(Parser, Debug)]
pub struct CanvasCli {
    #[arg(short = 'c')]
    pub canvas_id: String,
}

pub fn run_canvas(cli: CanvasCli) -> Result<()> {
    let cwd = std::env::current_dir().context("读取当前目录失败")?;
    let cid = cli.canvas_id;
    let cfg_path = cwd.join(format!("{cid}.cfg"));
    let canvas = config::read_config(&cfg_path, CommentStyle::CanvasScript)?;

    let ifmr = config::truthy(&canvas, "if_multirows");
    let mrn = config::usize_value(&canvas, "multirows_num");
    let mrlw = config::f64_value(&canvas, "multirows_linewidth");
    let mrcc = config::get(&canvas, "multirows_colcolor");
    let bg = config::get(&canvas, "canvas_background_image");
    let cw = config::f64_value(&canvas, "canvas_width");
    let ch = config::f64_value(&canvas, "canvas_height");
    let cc = if config::get(&canvas, "canvas_color").is_empty() {
        "white"
    } else {
        config::get(&canvas, "canvas_color")
    };
    let mt = config::f64_value(&canvas, "margins_top");
    let mb = config::f64_value(&canvas, "margins_bottom");
    let ml = config::f64_value(&canvas, "margins_left");
    let mr = config::f64_value(&canvas, "margins_right");
    let cln = config::usize_value(&canvas, "leaf_col");
    let lcw = config::f64_value(&canvas, "leaf_center_width");
    let fty = config::f64_value(&canvas, "fish_top_y");
    let ftc = config::get(&canvas, "fish_top_color");
    let ftrh = config::f64_value(&canvas, "fish_top_rectheight");
    let ftth = config::f64_value(&canvas, "fish_top_triaheight");
    let ftlw = config::f64_value(&canvas, "fish_top_linewidth");
    let fbd = config::i64_value(&canvas, "fish_btm_direction");
    let fby = config::f64_value(&canvas, "fish_btm_y");
    let fbc = config::get(&canvas, "fish_btm_color");
    let fbrh = config::f64_value(&canvas, "fish_btm_rectheight");
    let fbth = config::f64_value(&canvas, "fish_btm_triaheight");
    let fblw = config::f64_value(&canvas, "fish_btm_linewidth");
    let flw = config::f64_value(&canvas, "fish_line_width");
    let flm = config::f64_value(&canvas, "fish_line_margin");
    let flc = config::get(&canvas, "fish_line_color");
    let iff = config::truthy(&canvas, "if_fishflower");
    let ffi = config::get(&canvas, "fish_flower_image");
    let ilw = config::f64_value(&canvas, "inline_width");
    let ilc = config::get(&canvas, "inline_color");
    let olw = config::f64_value(&canvas, "outline_width");
    let olc = config::get(&canvas, "outline_color");
    let moh = config::f64_value(&canvas, "outline_hmargin");
    let mov = config::f64_value(&canvas, "outline_vmargin");
    let lgi = config::get(&canvas, "logo_image");
    let lgt = config::get(&canvas, "logo_text");
    let lgy = config::f64_value(&canvas, "logo_y");
    let lgc = config::get(&canvas, "logo_color");
    let lgf = config::get(&canvas, "logo_font");
    let lgs = config::f64_value(&canvas, "logo_font_size");

    let clw = (cw - ml - mr - lcw) / cln as f64;
    println!("{}", "-".repeat(60));
    println!("创建 '{cid}' 背景图 ... ");
    println!("{}", "-".repeat(60));
    println!("\t背景尺寸：{} x {}", cw as i64, ch as i64);
    println!(
        "\t背景颜色：{}\t背景图片：{}",
        cc,
        if bg.is_empty() { "无" } else { bg }
    );
    println!("\t整叶列数：{cln}\t版心宽度：{}", lcw as i64);
    println!("{}", "-".repeat(60));

    let mut image = if !bg.is_empty() && Path::new(bg).is_file() {
        let img = image::open(bg).with_context(|| format!("读取背景图失败: {bg}"))?;
        resize_canvas_background(img, cw as u32, ch as u32).to_rgba8()
    } else {
        RgbaImage::from_pixel(cw as u32, ch as u32, parse_color(cc))
    };
    let mut line_layer = RgbaImage::from_pixel(cw as u32, ch as u32, Rgba([0, 0, 0, 0]));

    let delta = 5.0;
    draw_hollow_rect(
        &mut line_layer,
        ml - olw / 2.0 - moh - delta,
        mt - olw / 2.0 - mov - delta,
        cw - mr + olw / 2.0 + moh + delta,
        ch - mb + olw / 2.0 + mov + delta,
        parse_color(olc),
        olw,
    );
    draw_hollow_rect(
        &mut line_layer,
        ml - delta,
        mt - delta,
        cw - mr + delta,
        ch - mb + delta,
        parse_color(ilc),
        ilw,
    );

    for col_id in 1..=cln {
        let mut tilc = if ifmr && mrn > 1 { mrcc } else { ilc };
        if col_id == cln / 2 || col_id == cln / 2 + 1 {
            tilc = ilc;
        }
        let wd = if col_id > cln / 2 { lcw - clw } else { 0.0 };
        let x = ml + wd + clw * col_id as f64;
        draw_line(&mut line_layer, x, mt, x, ch - mb, parse_color(tilc), ilw);
    }

    if ifmr && mrn > 1 {
        let mrh = (ch - mt - mb) / mrn as f64;
        for rid in 1..mrn {
            let y = mt + rid as f64 * mrh;
            draw_line(
                &mut line_layer,
                ml,
                y,
                cw / 2.0 - lcw / 2.0,
                y,
                parse_color(ilc),
                mrlw,
            );
            draw_line(
                &mut line_layer,
                cw - mr,
                y,
                cw / 2.0 + lcw / 2.0,
                y,
                parse_color(ilc),
                mrlw,
            );
        }
    }

    draw_fishtop_canvas(
        &mut line_layer,
        cw,
        mt,
        mb,
        lcw,
        fty,
        ftrh,
        ftth,
        ftc,
        flc,
        flw,
        flm,
        iff,
    );
    if fbd == 0 {
        draw_fishbtm_down_canvas(
            &mut line_layer,
            cw,
            ch,
            mb,
            lcw,
            fby,
            fbrh,
            fbth,
            fbc,
            flc,
            flw,
            flm,
            iff,
        );
    } else {
        draw_fishbtm_up_canvas(
            &mut line_layer,
            cw,
            lcw,
            fby,
            fbrh,
            fbth,
            fbc,
            flc,
            flw,
            flm,
            iff,
        );
    }
    if ftlw > 0.0 {
        draw_line(
            &mut line_layer,
            cw / 2.0,
            mt - mov - delta,
            cw / 2.0,
            fty - flm,
            parse_color(flc),
            ftlw,
        );
    }
    if fblw > 0.0 {
        draw_line(
            &mut line_layer,
            cw / 2.0,
            fby + flm,
            cw / 2.0,
            ch - mb + mov + delta,
            parse_color(flc),
            fblw,
        );
    }
    if iff {
        if !ffi.is_empty() && Path::new(ffi).is_file() {
            overlay_fish_flower_image(
                &mut line_layer,
                Path::new(ffi),
                cw,
                lcw,
                ftrh,
                fty,
                fby,
                fbrh,
                fbd,
            )?;
        }
        draw_flower_fish_curves(
            &mut line_layer,
            cw,
            lcw,
            fty,
            ftrh,
            ftth,
            fby,
            fbrh,
            fbth,
            fbd,
            parse_color(ftc),
        );
    }

    overlay(&mut image, &line_layer);

    if !lgi.is_empty() && Path::new(lgi).is_file() {
        let logo = image::open(lgi).with_context(|| format!("读取 logo 失败: {lgi}"))?;
        let (lw, lh) = logo.dimensions();
        let logo = logo
            .resize_exact(
                (lw / 3).max(1),
                (lh / 3).max(1),
                imageops::FilterType::Triangle,
            )
            .to_rgba8();
        overlay_at(
            &mut image,
            &logo,
            (cw / 2.0 + lcw / 4.0 - lw as f64 / 3.0 / 2.0) as i32,
            (ch - mb - lh as f64 / 3.0) as i32,
        );
    } else if !lgt.is_empty() {
        draw_vertical_text(
            &mut image,
            lgt,
            Path::new("..").join("fonts").join(lgf),
            cw / 2.0 - lgs / 2.0,
            lgy,
            lgs,
            parse_color(lgc),
            true,
        )?;
    }

    DynamicImage::ImageRgba8(image)
        .to_rgb8()
        .save(cwd.join(format!("{cid}.jpg")))
        .with_context(|| format!("保存到 '{cid}.jpg' 失败"))?;
    println!("保存到 '{cid}.jpg'！");
    println!("{}", "-".repeat(60));
    Ok(())
}

pub fn run_vintage(cli: CanvasCli) -> Result<()> {
    let cwd = std::env::current_dir().context("读取当前目录失败")?;
    let cid = cli.canvas_id;
    let cfg_path = cwd.join(format!("{cid}.cfg"));
    let canvas = config::read_config(&cfg_path, CommentStyle::HashComment)?;

    let cw = config::f64_value(&canvas, "canvas_width");
    let ch = config::f64_value(&canvas, "canvas_height");
    let mt = config::f64_value(&canvas, "margins_top");
    let mb = config::f64_value(&canvas, "margins_bottom");
    let ml = config::f64_value(&canvas, "margins_left");
    let mr = config::f64_value(&canvas, "margins_right");
    let cln = config::usize_value(&canvas, "leaf_col");
    let lcw = config::f64_value(&canvas, "leaf_center_width");
    let fty = config::f64_value(&canvas, "fish_top_y");
    let ftrh = config::f64_value(&canvas, "fish_top_rectheight");
    let ftth = config::f64_value(&canvas, "fish_top_triaheight");
    let ftlw = config::f64_value(&canvas, "fish_top_linewidth");
    let fbd = config::i64_value(&canvas, "fish_btm_direction");
    let fby = config::f64_value(&canvas, "fish_btm_y");
    let fbrh = config::f64_value(&canvas, "fish_btm_rectheight");
    let fbth = config::f64_value(&canvas, "fish_btm_triaheight");
    let fblw = config::f64_value(&canvas, "fish_btm_linewidth");
    let flw = config::f64_value(&canvas, "fish_line_width");
    let flm = config::f64_value(&canvas, "fish_line_margin");
    let ilw = config::f64_value(&canvas, "inline_width");
    let olw = config::f64_value(&canvas, "outline_width");
    let moh = config::f64_value(&canvas, "outline_hmargin");
    let mov = config::f64_value(&canvas, "outline_vmargin");
    let lgt = config::get(&canvas, "logo_text");
    let lgy = config::f64_value(&canvas, "logo_y");
    let lgc = config::get(&canvas, "logo_color");
    let lgf = config::get(&canvas, "logo_font");
    let lgs = config::f64_value(&canvas, "logo_font_size");
    let clw = (cw - ml - mr - lcw) / cln as f64;
    let paper = parse_color("rgb(210,200,190)");
    let ink = parse_color("rgb(66,66,66)");

    println!("create ImageMagick ...");
    let mut base = RgbaImage::from_pixel(cw as u32, ch as u32, paper);
    add_noise(&mut base, 0.6);
    let mut base = DynamicImage::ImageRgba8(imagemagick_blur(base, 3.0, 1.5))
        .brighten(8)
        .adjust_contrast(5.0)
        .to_rgba8();
    let mut ink_layer = RgbaImage::from_pixel(cw as u32, ch as u32, Rgba([0, 0, 0, 0]));

    draw_hollow_rect(
        &mut ink_layer,
        ml - olw / 2.0 - moh,
        mt - olw / 2.0 - mov,
        cw - mr + olw / 2.0 + moh,
        ch - mb + olw / 2.0 + mov,
        ink,
        olw,
    );
    draw_hollow_rect(&mut ink_layer, ml, mt, cw - mr, ch - mb, ink, ilw);
    for col_id in 1..=cln {
        let wd = if col_id > cln / 2 { lcw - clw } else { 0.0 };
        let x = ml + wd + clw * col_id as f64;
        draw_line(&mut ink_layer, x, mt, x, ch - mb, ink, ilw);
    }
    draw_fishtop_canvas(
        &mut ink_layer,
        cw,
        mt,
        mb,
        lcw,
        fty,
        ftrh,
        ftth,
        "rgb(66,66,66)",
        "rgb(66,66,66)",
        flw,
        flm,
        false,
    );
    if fbd == 0 {
        draw_fishbtm_down_canvas(
            &mut ink_layer,
            cw,
            ch,
            mb,
            lcw,
            fby,
            fbrh,
            fbth,
            "rgb(66,66,66)",
            "rgb(66,66,66)",
            flw,
            flm,
            false,
        );
    } else {
        draw_fishbtm_up_canvas(
            &mut ink_layer,
            cw,
            lcw,
            fby,
            fbrh,
            fbth,
            "rgb(66,66,66)",
            "rgb(66,66,66)",
            flw,
            flm,
            false,
        );
    }
    if ftlw > 0.0 {
        draw_line(
            &mut ink_layer,
            cw / 2.0,
            mt - mov,
            cw / 2.0,
            fty - flm,
            ink,
            ftlw,
        );
    }
    if fblw > 0.0 {
        draw_line(
            &mut ink_layer,
            cw / 2.0,
            fby + flm,
            cw / 2.0,
            ch - mb + mov,
            ink,
            fblw,
        );
    }

    ink_layer = imagemagick_blur(ink_layer, 1.0, 0.5);
    add_vintage_spots(&mut ink_layer, cw, ch, lcw, fty, fby);
    oil_paint(&mut ink_layer, 0.8);
    if !lgt.is_empty() {
        draw_vertical_text(
            &mut ink_layer,
            lgt,
            Path::new("..").join("..").join("fonts").join(lgf),
            cw / 2.0 - lgs / 2.0,
            lgy,
            lgs,
            parse_color(lgc),
            true,
        )?;
    }
    multiply_composite(&mut base, &ink_layer);
    let image = DynamicImage::ImageRgba8(base).to_rgb8();
    print!("write '{cid}.jpg' ... ");
    image
        .save(cwd.join(format!("{cid}.jpg")))
        .with_context(|| format!("保存 '{cid}.jpg' 失败"))?;
    println!("done");
    Ok(())
}

pub fn run_bamboo() -> Result<()> {
    let cwd = std::env::current_dir().context("读取当前目录失败")?;
    let cfg_path = cwd.join("bamboo.cfg");
    let canvas = config::read_config(&cfg_path, CommentStyle::HashComment)?;

    let bg = config::get(&canvas, "canvas_background_image");
    let iw = config::usize_value(&canvas, "canvas_width") as u32;
    let ih = config::usize_value(&canvas, "canvas_height") as u32;
    let hm = config::f64_value(&canvas, "margins_left");
    let itm = config::f64_value(&canvas, "margins_top");
    let ibm = config::f64_value(&canvas, "margins_bottom");
    let cln = config::usize_value(&canvas, "leaf_col");
    let cw = (iw as f64 - hm * 2.0) / cln as f64;

    let mut image = if !bg.is_empty() && Path::new(bg).is_file() {
        let img = image::open(bg).with_context(|| format!("读取背景图失败: {bg}"))?;
        let (bw, bh) = img.dimensions();
        if bw != iw || bh != ih {
            img.resize_exact(iw, ih, imageops::FilterType::Triangle)
                .to_rgba8()
        } else {
            img.to_rgba8()
        }
    } else {
        let mut base = RgbaImage::from_pixel(iw, ih, parse_color(BAMBOO_PAPER));
        add_noise(&mut base, 0.6);
        let blurred = DynamicImage::ImageRgba8(imagemagick_blur(base, 3.0, 1.5)).brighten(12);
        blurred.adjust_contrast(5.0).to_rgba8()
    };

    let mut texture = RgbaImage::from_pixel(iw, ih, Rgba([0, 0, 0, 0]));
    let mut rng = rand::thread_rng();
    for i in 0..cln {
        let tm = itm - 50.0 - 3.0 * rng.gen_range(0.0..2.0);
        let bm = ibm - 50.0 - 3.0 * rng.gen_range(0.0..2.0);
        let x1 = hm + cw * i as f64 + cw * 0.05;
        let x2 = hm + cw * (i + 1) as f64 - cw * 0.05;
        let y1 = tm;
        let y2 = ih as f64 - bm;

        fill_rect(&mut image, x1, y1, x2, y2, parse_color(BAMBOO_SLIP));
        draw_line(&mut image, x2, y2, x2, y1, parse_color("#cccccc"), 2.0);
        draw_line(&mut image, x2, y2, x1, y2, parse_color("#cccccc"), 2.0);

        draw_binding(&mut image, hm, cw, i, itm, parse_color(BAMBOO_BINDING));
        draw_binding_bottom(
            &mut image,
            hm,
            cw,
            i,
            ih as f64 - ibm,
            parse_color(BAMBOO_BINDING),
        );

        for _ in 0..=30 {
            let ci = 220.0 + rng.gen_range(0.0..35.0);
            let color = Rgba([ci as u8, ci as u8, ci as u8, 255]);
            let rx = hm + cw * i as f64 + cw * 0.05 + cw * 0.9 * rng.gen_range(0.0..10.0) / 10.0;
            let ry1 = itm + 100.0 + (ih as f64 - itm - ibm - 100.0) * rng.gen_range(0.0..1.0);
            let ry2 = itm + 100.0 + (ih as f64 - itm - ibm - 100.0) * rng.gen_range(0.0..1.0);
            draw_line_preserve_subpixel_width(
                &mut texture,
                rx,
                ry1,
                rx,
                ry2,
                color,
                rng.gen_range(0.0..3.0),
            );
        }
    }

    add_noise(&mut texture, 0.6);
    let texture = imagemagick_blur(texture, 1.5, 1.5);
    overlay(&mut image, &texture);
    DynamicImage::ImageRgba8(image)
        .to_rgb8()
        .save(cwd.join("bamboo.jpg"))
        .context("保存 bamboo.jpg 失败")?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_fishtop_canvas(
    image: &mut RgbaImage,
    cw: f64,
    _mt: f64,
    _mb: f64,
    lcw: f64,
    fy: f64,
    dy1: f64,
    dy2: f64,
    fill: &str,
    line: &str,
    flw: f64,
    flm: f64,
    flower: bool,
) {
    let line_color = parse_color(line);
    draw_line(
        image,
        cw / 2.0 - lcw / 2.0,
        fy - flm,
        cw / 2.0 + lcw / 2.0,
        fy - flm,
        line_color,
        flw,
    );
    fill_polygon(
        image,
        &[
            (cw / 2.0 - lcw / 2.0, fy),
            (cw / 2.0 + lcw / 2.0, fy),
            (cw / 2.0 + lcw / 2.0, fy + dy1 + dy2),
            (cw / 2.0, fy + dy1),
            (cw / 2.0 - lcw / 2.0, fy + dy1 + dy2),
        ],
        parse_color(fill),
    );
    if !flower {
        draw_line(
            image,
            cw / 2.0 - lcw / 2.0,
            fy + dy1 + dy2 + flm,
            cw / 2.0,
            fy + dy1 + flm,
            line_color,
            1.0,
        );
        draw_line(
            image,
            cw / 2.0,
            fy + dy1 + flm,
            cw / 2.0 + lcw / 2.0,
            fy + dy1 + dy2 + flm,
            line_color,
            1.0,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_fishbtm_down_canvas(
    image: &mut RgbaImage,
    cw: f64,
    _ch: f64,
    _mb: f64,
    lcw: f64,
    fy: f64,
    dy1: f64,
    dy2: f64,
    fill: &str,
    line: &str,
    flw: f64,
    flm: f64,
    flower: bool,
) {
    let line_color = parse_color(line);
    draw_line(
        image,
        cw / 2.0 - lcw / 2.0,
        fy - flm,
        cw / 2.0 + lcw / 2.0,
        fy - flm,
        line_color,
        flw,
    );
    if dy1 > 0.0 || dy2 > 0.0 {
        fill_polygon(
            image,
            &[
                (cw / 2.0 - lcw / 2.0, fy),
                (cw / 2.0 + lcw / 2.0, fy),
                (cw / 2.0 + lcw / 2.0, fy + dy1 + dy2),
                (cw / 2.0, fy + dy1),
                (cw / 2.0 - lcw / 2.0, fy + dy1 + dy2),
            ],
            parse_color(fill),
        );
    }
    if !flower || (dy1 == 0.0 && dy2 == 0.0) {
        draw_line(
            image,
            cw / 2.0 - lcw / 2.0,
            fy + dy1 + dy2 + flm,
            cw / 2.0,
            fy + dy1 + flm,
            line_color,
            1.0,
        );
        draw_line(
            image,
            cw / 2.0,
            fy + dy1 + flm,
            cw / 2.0 + lcw / 2.0,
            fy + dy1 + dy2 + flm,
            line_color,
            1.0,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_fishbtm_up_canvas(
    image: &mut RgbaImage,
    cw: f64,
    lcw: f64,
    fy: f64,
    dy1: f64,
    dy2: f64,
    fill: &str,
    line: &str,
    flw: f64,
    flm: f64,
    flower: bool,
) {
    let line_color = parse_color(line);
    draw_line(
        image,
        cw / 2.0 - lcw / 2.0,
        fy + flm,
        cw / 2.0 + lcw / 2.0,
        fy + flm,
        line_color,
        flw,
    );
    if dy1 > 0.0 || dy2 > 0.0 {
        fill_polygon(
            image,
            &[
                (cw / 2.0 - lcw / 2.0, fy),
                (cw / 2.0 + lcw / 2.0, fy),
                (cw / 2.0 + lcw / 2.0, fy - dy1 - dy2),
                (cw / 2.0, fy - dy1),
                (cw / 2.0 - lcw / 2.0, fy - dy1 - dy2),
            ],
            parse_color(fill),
        );
    }
    if !flower || (dy1 == 0.0 && dy2 == 0.0) {
        draw_line(
            image,
            cw / 2.0 - lcw / 2.0,
            fy - dy1 - dy2 - flm,
            cw / 2.0,
            fy - dy1 - flm,
            line_color,
            1.0,
        );
        draw_line(
            image,
            cw / 2.0,
            fy - dy1 - flm,
            cw / 2.0 + lcw / 2.0,
            fy - dy1 - dy2 - flm,
            line_color,
            1.0,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_flower_fish_curves(
    image: &mut RgbaImage,
    cw: f64,
    lcw: f64,
    fty: f64,
    ftrh: f64,
    ftth: f64,
    fby: f64,
    fbrh: f64,
    fbth: f64,
    fbd: i64,
    color: Rgba<u8>,
) {
    let mut layer = flower_fish_curve_layer(lcw, ftth, color);
    overlay_at(
        image,
        &layer,
        (cw / 2.0 - lcw / 2.0) as i32,
        (fty + ftrh) as i32,
    );
    layer = flop_image(&layer);
    overlay_at(image, &layer, (cw / 2.0) as i32, (fty + ftrh) as i32);

    if fbrh > 0.0 && fbth > 0.0 {
        if fbd == 0 {
            overlay_at(image, &layer, (cw / 2.0) as i32, (fby + fbrh) as i32);
            layer = flop_image(&layer);
            overlay_at(
                image,
                &layer,
                (cw / 2.0 - lcw / 2.0) as i32,
                (fby + fbrh) as i32,
            );
        } else {
            layer = flip_image(&layer);
            overlay_at(
                image,
                &layer,
                (cw / 2.0) as i32,
                (fby - fbrh - fbth - 9.0) as i32,
            );
            layer = flop_image(&layer);
            overlay_at(
                image,
                &layer,
                (cw / 2.0 - lcw / 2.0) as i32,
                (fby - fbrh - fbth - 9.0) as i32,
            );
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct EllipseArc {
    cx: f64,
    cy: f64,
    radius: f64,
    start_deg: f64,
    end_deg: f64,
}

fn flower_fish_curve_layer(lcw: f64, ftth: f64, color: Rgba<u8>) -> RgbaImage {
    let half = lcw / 2.0;
    let mut layer = RgbaImage::from_pixel(
        half.ceil().max(1.0) as u32,
        (ftth + 10.0).ceil().max(1.0) as u32,
        Rgba([0, 0, 0, 0]),
    );
    let diagonal = (half.powi(2) + ftth.powi(2)).sqrt();
    if diagonal == 0.0 {
        return layer;
    }
    let dsin = ftth / diagonal;
    let dcos = half / diagonal;
    let ddr = 0.4;

    let first_fill = two_points_ellipse(
        14.0,
        half - 2.0 * dcos,
        2.0 * dsin,
        half - (diagonal * ddr - 2.0) * dcos,
        (diagonal * ddr - 2.0) * dsin,
    );
    fill_ellipse_sector(&mut layer, first_fill, color);

    let first_stroke = two_points_ellipse(
        10.0,
        half,
        0.0,
        half - diagonal * ddr * dcos,
        diagonal * ddr * dsin,
    );
    stroke_ellipse_arc(&mut layer, first_stroke, color);

    let second_fill = two_points_ellipse(
        14.0,
        half - (diagonal * ddr + 2.0) * dcos,
        (diagonal * ddr + 2.0) * dsin,
        half - (diagonal - 2.0) * dcos,
        (diagonal - 2.0) * dsin,
    );
    fill_ellipse_sector(&mut layer, second_fill, color);

    let second_stroke = two_points_ellipse(
        10.0,
        half - diagonal * ddr * dcos,
        diagonal * ddr * dsin,
        0.0,
        ftth,
    );
    stroke_ellipse_arc(&mut layer, second_stroke, color);

    layer
}

fn two_points_ellipse(cd: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> EllipseArc {
    let cx = (x1 + x2) / 2.0;
    let cy = (y1 + y2) / 2.0;
    let distance = ((x1 - x2).powi(2) + (y1 - y2).powi(2)).sqrt();
    if distance == 0.0 {
        return EllipseArc {
            cx,
            cy,
            radius: 0.0,
            start_deg: 0.0,
            end_deg: 0.0,
        };
    }
    let sin21 = ((x2 - x1) / distance).abs();
    let cos21 = ((y2 - y1) / distance).abs();
    let ncx = cx - cd * cos21;
    let ncy = cy - cd * sin21;
    let radius = ((ncx - x1).powi(2) + (ncy - y1).powi(2)).sqrt();
    let start_deg = (y1 - ncy).atan2(x1 - ncx).to_degrees();
    let end_deg = (y2 - ncy).atan2(x2 - ncx).to_degrees();
    EllipseArc {
        cx: ncx,
        cy: ncy,
        radius,
        start_deg,
        end_deg,
    }
}

fn fill_ellipse_sector(image: &mut RgbaImage, arc: EllipseArc, color: Rgba<u8>) {
    if arc.radius <= 0.0 {
        return;
    }
    let mut points = Vec::with_capacity(74);
    points.push((arc.cx, arc.cy));
    points.extend(sample_arc_points(arc, 72));
    fill_polygon(image, &points, color);
}

fn stroke_ellipse_arc(image: &mut RgbaImage, arc: EllipseArc, color: Rgba<u8>) {
    if arc.radius <= 0.0 {
        return;
    }
    let points = sample_arc_points(arc, 96);
    for pair in points.windows(2) {
        draw_line(
            image, pair[0].0, pair[0].1, pair[1].0, pair[1].1, color, 1.0,
        );
    }
}

fn sample_arc_points(arc: EllipseArc, min_steps: usize) -> Vec<(f64, f64)> {
    let mut end_deg = arc.end_deg;
    while end_deg < arc.start_deg {
        end_deg += 360.0;
    }
    let sweep = end_deg - arc.start_deg;
    let steps = ((arc.radius * sweep.to_radians()).ceil() as usize).max(min_steps);
    (0..=steps)
        .map(|step| {
            let t = step as f64 / steps as f64;
            let degrees = arc.start_deg + sweep * t;
            let radians = degrees.to_radians();
            (
                arc.cx + arc.radius * radians.cos(),
                arc.cy + arc.radius * radians.sin(),
            )
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn overlay_fish_flower_image(
    image: &mut RgbaImage,
    path: &Path,
    cw: f64,
    lcw: f64,
    ftrh: f64,
    fty: f64,
    fby: f64,
    fbrh: f64,
    fbd: i64,
) -> Result<()> {
    let gr = 0.618;
    let size = (ftrh * gr).max(1.0) as u32;
    let mut flower = image::open(path)
        .with_context(|| format!("读取鱼尾装饰图失败: {}", path.display()))?
        .resize_exact(size, size, imageops::FilterType::Lanczos3)
        .to_rgba8();
    make_white_transparent(&mut flower);
    let delta = 5.0;

    let left_top = rotate_image_nearest(&flower, -30.0);
    overlay_at(
        image,
        &left_top,
        (cw / 2.0 - lcw / 2.0 + delta) as i32,
        (fty + ftrh - left_top.height() as f64) as i32,
    );
    let right_top = rotate_image_nearest(&flower, 30.0);
    overlay_at(
        image,
        &right_top,
        (cw / 2.0 + lcw / 2.0 - right_top.width() as f64 - delta) as i32,
        (fty + ftrh - right_top.height() as f64) as i32,
    );

    if fbrh > 0.0 {
        let left_bottom = rotate_image_nearest(&flower, -150.0);
        let right_bottom = rotate_image_nearest(&flower, 150.0);
        if fbd == 0 {
            overlay_at(
                image,
                &left_bottom,
                (cw / 2.0 - lcw / 2.0 + delta) as i32,
                (fby + fbrh - left_bottom.height() as f64) as i32,
            );
            overlay_at(
                image,
                &right_bottom,
                (cw / 2.0 + lcw / 2.0 - right_bottom.width() as f64 - delta) as i32,
                (fby + fbrh - right_bottom.height() as f64) as i32,
            );
        } else {
            overlay_at(
                image,
                &left_bottom,
                (cw / 2.0 - lcw / 2.0 + delta) as i32,
                (fby - fbrh) as i32,
            );
            overlay_at(
                image,
                &right_bottom,
                (cw / 2.0 + lcw / 2.0 - right_bottom.width() as f64 - delta) as i32,
                (fby - fbrh) as i32,
            );
        }
    }
    Ok(())
}

fn draw_binding(image: &mut RgbaImage, hm: f64, cw: f64, i: usize, itm: f64, color: Rgba<u8>) {
    let l1x = hm + cw * i as f64 - cw * 0.025;
    let l2x = hm + cw * i as f64;
    let l3x = hm + cw * (i + 1) as f64;
    let l4x = hm + cw * (i + 1) as f64 + cw * 0.025;
    let ld = cw / 10.0;
    for j in 0..=9 {
        if j == 5 {
            continue;
        }
        let t1x = hm + cw * i as f64 - cw * 0.025 + ld * j as f64;
        let t2x = hm + cw * i as f64 - cw * 0.025 + ld * (j + 1) as f64;
        let t3x = hm + cw * i as f64 + ld * j as f64;
        draw_line(image, t1x, itm - 15.0, t3x, itm - 10.0, color, 2.0);
        draw_line(image, t2x, itm - 15.0, t3x, itm - 10.0, color, 2.0);
    }
    draw_line(image, l2x, itm - 10.0, l3x, itm - 10.0, color, 1.0);
    draw_line(image, l1x, itm - 15.0, l4x, itm - 15.0, color, 2.0);
}

fn draw_binding_bottom(
    image: &mut RgbaImage,
    hm: f64,
    cw: f64,
    i: usize,
    bottom_y: f64,
    color: Rgba<u8>,
) {
    let l5x = hm + cw * i as f64 - cw * 0.025;
    let l6x = hm + cw * i as f64;
    let l7x = hm + cw * (i + 1) as f64;
    let l8x = hm + cw * (i + 1) as f64 + cw * 0.025;
    let ld = cw / 10.0;
    for j in 0..=9 {
        if j == 5 {
            continue;
        }
        let t1x = hm + cw * i as f64 - cw * 0.025 + ld * j as f64;
        let t2x = hm + cw * i as f64 - cw * 0.025 + ld * (j + 1) as f64;
        let t3x = hm + cw * i as f64 + ld * j as f64;
        draw_line(
            image,
            t1x,
            bottom_y + 15.0,
            t3x,
            bottom_y + 10.0,
            color,
            2.0,
        );
        draw_line(
            image,
            t2x,
            bottom_y + 15.0,
            t3x,
            bottom_y + 10.0,
            color,
            2.0,
        );
    }
    draw_line(
        image,
        l6x,
        bottom_y + 10.0,
        l7x,
        bottom_y + 10.0,
        color,
        1.0,
    );
    draw_line(
        image,
        l5x,
        bottom_y + 15.0,
        l8x,
        bottom_y + 15.0,
        color,
        2.0,
    );
}

fn add_vintage_spots(image: &mut RgbaImage, cw: f64, ch: f64, lcw: f64, fty: f64, fby: f64) {
    let mut rng = rand::thread_rng();
    for _ in 0..2000 {
        let px = rng.gen_range(0..cw as i32);
        let py = rng.gen_range(0..ch as i32);
        let size = 10 + rng.gen_range(0..20);
        let mut point = RgbaImage::from_pixel(size as u32, size as u32, Rgba([0, 0, 0, 0]));
        if vintage_spot_allowed(px as f64, py as f64, size as f64, cw, lcw, fty, fby) {
            fill_ellipse(
                &mut point,
                size as f64 / 2.0,
                size as f64 / 2.0,
                size as f64 * 0.3,
                size as f64 * 0.2,
                Rgba([255, 255, 255, 255]),
            );
            point = rotate_image_nearest(&point, rng.gen_range(0.0..45.0) - 22.5);
            oil_paint(&mut point, 1.5);
        }
        let point = imagemagick_blur(point, size as f64, 1.0);
        composite_overlay_at(image, &point, (px as f64 - size as f64 * 0.4) as i32, py);
    }
}

fn vintage_spot_allowed(px: f64, py: f64, ps: f64, cw: f64, lcw: f64, fty: f64, fby: f64) -> bool {
    (px - cw / 2.0).abs() >= lcw || py < fty - ps || py > fby + ps
}

fn draw_vertical_text(
    image: &mut RgbaImage,
    text: &str,
    font_hint: PathBuf,
    x: f64,
    y: f64,
    size: f64,
    color: Rgba<u8>,
    stroke: bool,
) -> Result<()> {
    let font_path = resolve_font_path(&font_hint)
        .with_context(|| format!("定位 logo 字体失败: {}", font_hint.display()))?;
    let bytes = std::fs::read(&font_path)
        .with_context(|| format!("读取 logo 字体失败: {}", font_path.display()))?;
    let font = Font::from_bytes(bytes, FontSettings::default())
        .map_err(|err| anyhow::anyhow!("解析 logo 字体失败: {err:?}"))?;
    for (idx, ch) in text.chars().enumerate() {
        println!("\t{ch} -> {}", font_path.display());
        draw_glyph(
            image,
            &font,
            ch,
            size as f32,
            x,
            y + size * idx as f64,
            color,
            stroke,
        );
    }
    Ok(())
}

fn resolve_font_path(font_hint: &Path) -> Option<PathBuf> {
    if font_hint.is_file() {
        return Some(font_hint.to_path_buf());
    }
    let file = font_hint.file_name()?.to_string_lossy();
    let local_candidates = [
        PathBuf::from(file.as_ref()),
        Path::new("..").join("fonts").join(file.as_ref()),
        Path::new("..").join("..").join("fonts").join(file.as_ref()),
        Path::new("fonts").join(file.as_ref()),
    ];
    if let Some(path) = local_candidates.into_iter().find(|path| path.is_file()) {
        return Some(path);
    }

    let cwd = std::env::current_dir().ok()?;
    cwd.ancestors()
        .map(|dir| dir.join("fonts").join(file.as_ref()))
        .find(|path| path.is_file())
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph(
    image: &mut RgbaImage,
    font: &Font,
    ch: char,
    size: f32,
    x: f64,
    y: f64,
    color: Rgba<u8>,
    stroke: bool,
) {
    let (metrics, bitmap) = font.rasterize(ch, size);
    let origin_x = x as i32 + metrics.xmin;
    let origin_y = y as i32 - metrics.ymin;
    if stroke {
        for dy in -1..=1 {
            for dx in -1..=1 {
                if dx != 0 || dy != 0 {
                    blit_glyph_bitmap(
                        image,
                        &bitmap,
                        metrics.width,
                        metrics.height,
                        origin_x + dx,
                        origin_y + dy,
                        color,
                    );
                }
            }
        }
    }
    blit_glyph_bitmap(
        image,
        &bitmap,
        metrics.width,
        metrics.height,
        origin_x,
        origin_y,
        color,
    );
}

fn blit_glyph_bitmap(
    image: &mut RgbaImage,
    bitmap: &[u8],
    width: usize,
    height: usize,
    x0: i32,
    y0: i32,
    color: Rgba<u8>,
) {
    for gy in 0..height {
        for gx in 0..width {
            let alpha = bitmap[gy * width + gx];
            if alpha == 0 {
                continue;
            }
            let mut pixel = color;
            pixel[3] = ((pixel[3] as u16 * alpha as u16) / 255) as u8;
            put_blend(image, x0 + gx as i32, y0 + gy as i32, pixel);
        }
    }
}

fn parse_color(color: &str) -> Rgba<u8> {
    let value = color.trim();
    match value.to_ascii_lowercase().as_str() {
        "white" => return Rgba([255, 255, 255, 255]),
        "black" => return Rgba([0, 0, 0, 255]),
        "red" => return Rgba([255, 0, 0, 255]),
        "blue" => return Rgba([0, 0, 255, 255]),
        "gray" | "grey" => return Rgba([128, 128, 128, 255]),
        _ => {}
    }
    if let Some(hex) = value.strip_prefix('#') {
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(0);
            let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(0);
            let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(0);
            return Rgba([r, g, b, 255]);
        }
    }
    if value.starts_with("rgb(") && value.ends_with(')') {
        let nums = value
            .trim_start_matches("rgb(")
            .trim_end_matches(')')
            .split(',')
            .filter_map(|n| n.trim().parse::<u8>().ok())
            .collect::<Vec<_>>();
        if nums.len() == 3 {
            return Rgba([nums[0], nums[1], nums[2], 255]);
        }
    }
    Rgba([0, 0, 0, 255])
}

fn fill_rect(image: &mut RgbaImage, x1: f64, y1: f64, x2: f64, y2: f64, color: Rgba<u8>) {
    let min_x = x1.min(x2).max(0.0) as u32;
    let max_x = x1.max(x2).min((image.width() - 1) as f64) as u32;
    let min_y = y1.min(y2).max(0.0) as u32;
    let max_y = y1.max(y2).min((image.height() - 1) as f64) as u32;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            image.put_pixel(x, y, color);
        }
    }
}

fn draw_hollow_rect(
    image: &mut RgbaImage,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    color: Rgba<u8>,
    width: f64,
) {
    draw_line(image, x1, y1, x2, y1, color, width);
    draw_line(image, x2, y1, x2, y2, color, width);
    draw_line(image, x2, y2, x1, y2, color, width);
    draw_line(image, x1, y2, x1, y1, color, width);
}

fn fill_ellipse(image: &mut RgbaImage, cx: f64, cy: f64, rx: f64, ry: f64, color: Rgba<u8>) {
    if rx <= 0.0 || ry <= 0.0 {
        return;
    }
    let min_x = (cx - rx).floor().max(0.0) as u32;
    let max_x = (cx + rx).ceil().min((image.width() - 1) as f64) as u32;
    let min_y = (cy - ry).floor().max(0.0) as u32;
    let max_y = (cy + ry).ceil().min((image.height() - 1) as f64) as u32;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let dx = (x as f64 - cx) / rx;
            let dy = (y as f64 - cy) / ry;
            if dx * dx + dy * dy <= 1.0 {
                image.put_pixel(x, y, color);
            }
        }
    }
}

fn fill_polygon(image: &mut RgbaImage, points: &[(f64, f64)], color: Rgba<u8>) {
    if points.len() < 3 {
        return;
    }
    let min_x = points
        .iter()
        .map(|(x, _)| *x)
        .fold(f64::INFINITY, f64::min)
        .floor()
        .max(0.0) as u32;
    let max_x = points
        .iter()
        .map(|(x, _)| *x)
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil()
        .min((image.width() - 1) as f64) as u32;
    let min_y = points
        .iter()
        .map(|(_, y)| *y)
        .fold(f64::INFINITY, f64::min)
        .floor()
        .max(0.0) as u32;
    let max_y = points
        .iter()
        .map(|(_, y)| *y)
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil()
        .min((image.height() - 1) as f64) as u32;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            if point_in_polygon(x as f64 + 0.5, y as f64 + 0.5, points) {
                image.put_pixel(x, y, color);
            }
        }
    }
}

fn point_in_polygon(x: f64, y: f64, points: &[(f64, f64)]) -> bool {
    let mut inside = false;
    let mut j = points.len() - 1;
    for i in 0..points.len() {
        let (xi, yi) = points[i];
        let (xj, yj) = points[j];
        if ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn draw_line(
    image: &mut RgbaImage,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    color: Rgba<u8>,
    width: f64,
) {
    draw_line_with_min_width(image, x1, y1, x2, y2, color, width, 1.0);
}

fn draw_line_preserve_subpixel_width(
    image: &mut RgbaImage,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    color: Rgba<u8>,
    width: f64,
) {
    draw_line_with_min_width(image, x1, y1, x2, y2, color, width, 0.0);
}

#[allow(clippy::too_many_arguments)]
fn draw_line_with_min_width(
    image: &mut RgbaImage,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    color: Rgba<u8>,
    width: f64,
    min_width: f64,
) {
    if width <= 0.0 && min_width <= 0.0 {
        return;
    }
    let radius = width.max(min_width) / 2.0;
    let min_x = (x1.min(x2) - radius - 0.5).floor().max(0.0) as i32;
    let max_x = (x1.max(x2) + radius + 0.5)
        .ceil()
        .min((image.width() - 1) as f64) as i32;
    let min_y = (y1.min(y2) - radius - 0.5).floor().max(0.0) as i32;
    let max_y = (y1.max(y2) + radius + 0.5)
        .ceil()
        .min((image.height() - 1) as f64) as i32;

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let distance = point_segment_distance(x as f64, y as f64, x1, y1, x2, y2);
            let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let mut pixel = color;
            pixel[3] = ((pixel[3] as f64 * coverage).round() as u8).max(1);
            put_blend(image, x, y, pixel);
        }
    }
}

fn point_segment_distance(px: f64, py: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= f64::EPSILON {
        return ((px - x1).powi(2) + (py - y1).powi(2)).sqrt();
    }
    let t = (((px - x1) * dx + (py - y1) * dy) / len_sq).clamp(0.0, 1.0);
    let cx = x1 + t * dx;
    let cy = y1 + t * dy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn put_blend(image: &mut RgbaImage, x: i32, y: i32, color: Rgba<u8>) {
    if x < 0 || y < 0 || x >= image.width() as i32 || y >= image.height() as i32 {
        return;
    }
    let x = x as u32;
    let y = y as u32;
    let alpha = color[3] as f32 / 255.0;
    if alpha >= 1.0 {
        image.put_pixel(x, y, color);
        return;
    }
    let base = image.get_pixel(x, y);
    let base_alpha = base[3] as f32 / 255.0;
    let out_alpha = alpha + base_alpha * (1.0 - alpha);
    if out_alpha <= 0.0 {
        image.put_pixel(x, y, Rgba([0, 0, 0, 0]));
        return;
    }
    let blended = Rgba([
        ((color[0] as f32 * alpha + base[0] as f32 * base_alpha * (1.0 - alpha)) / out_alpha)
            .round() as u8,
        ((color[1] as f32 * alpha + base[1] as f32 * base_alpha * (1.0 - alpha)) / out_alpha)
            .round() as u8,
        ((color[2] as f32 * alpha + base[2] as f32 * base_alpha * (1.0 - alpha)) / out_alpha)
            .round() as u8,
        (out_alpha * 255.0).round() as u8,
    ]);
    image.put_pixel(x, y, blended);
}

fn overlay(base: &mut RgbaImage, layer: &RgbaImage) {
    for y in 0..base.height().min(layer.height()) {
        for x in 0..base.width().min(layer.width()) {
            put_blend(base, x as i32, y as i32, *layer.get_pixel(x, y));
        }
    }
}

fn multiply_composite(base: &mut RgbaImage, layer: &RgbaImage) {
    for y in 0..base.height().min(layer.height()) {
        for x in 0..base.width().min(layer.width()) {
            let src = layer.get_pixel(x, y);
            let alpha = src[3] as f32 / 255.0;
            if alpha == 0.0 {
                continue;
            }
            let dst = base.get_pixel(x, y);
            let mut out = [0u8; 4];
            for channel in 0..3 {
                let multiplied = dst[channel] as f32 * src[channel] as f32 / 255.0;
                out[channel] =
                    (dst[channel] as f32 * (1.0 - alpha) + multiplied * alpha).round() as u8;
            }
            out[3] = 255;
            base.put_pixel(x, y, Rgba(out));
        }
    }
}

fn overlay_at(base: &mut RgbaImage, layer: &RgbaImage, x0: i32, y0: i32) {
    for y in 0..layer.height() {
        for x in 0..layer.width() {
            put_blend(base, x0 + x as i32, y0 + y as i32, *layer.get_pixel(x, y));
        }
    }
}

fn composite_overlay_at(base: &mut RgbaImage, layer: &RgbaImage, x0: i32, y0: i32) {
    for y in 0..layer.height() {
        for x in 0..layer.width() {
            let bx = x0 + x as i32;
            let by = y0 + y as i32;
            if bx < 0 || by < 0 || bx >= base.width() as i32 || by >= base.height() as i32 {
                continue;
            }
            let src = layer.get_pixel(x, y);
            let alpha = src[3] as f32 / 255.0;
            if alpha <= 0.0 {
                continue;
            }
            let dst = base.get_pixel(bx as u32, by as u32);
            let mut out = [0u8; 4];
            for channel in 0..3 {
                let composed = overlay_channel(dst[channel], src[channel]);
                out[channel] =
                    (dst[channel] as f32 * (1.0 - alpha) + composed as f32 * alpha).round() as u8;
            }
            out[3] = dst[3];
            base.put_pixel(bx as u32, by as u32, Rgba(out));
        }
    }
}

fn overlay_channel(dst: u8, src: u8) -> u8 {
    let dst = dst as u16;
    let src = src as u16;
    if dst <= 127 {
        ((2 * dst * src + 127) / 255).min(255) as u8
    } else {
        (255 - ((2 * (255 - dst) * (255 - src) + 127) / 255)).min(255) as u8
    }
}

fn imagemagick_blur(image: RgbaImage, radius: f64, sigma: f64) -> RgbaImage {
    let kernel = gaussian_kernel(radius, sigma);
    if kernel.len() <= 1 {
        return image;
    }
    let half = (kernel.len() / 2) as i32;
    let width = image.width();
    let height = image.height();
    let mut horizontal = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 0]));
    for y in 0..height {
        for x in 0..width {
            let mut acc = [0.0; 4];
            for (idx, weight) in kernel.iter().enumerate() {
                let sx = (x as i32 + idx as i32 - half).clamp(0, width as i32 - 1) as u32;
                let pixel = image.get_pixel(sx, y);
                for channel in 0..4 {
                    acc[channel] += pixel[channel] as f64 * weight;
                }
            }
            horizontal.put_pixel(x, y, rounded_rgba(acc));
        }
    }

    let mut blurred = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 0]));
    for y in 0..height {
        for x in 0..width {
            let mut acc = [0.0; 4];
            for (idx, weight) in kernel.iter().enumerate() {
                let sy = (y as i32 + idx as i32 - half).clamp(0, height as i32 - 1) as u32;
                let pixel = horizontal.get_pixel(x, sy);
                for channel in 0..4 {
                    acc[channel] += pixel[channel] as f64 * weight;
                }
            }
            blurred.put_pixel(x, y, rounded_rgba(acc));
        }
    }
    blurred
}

fn gaussian_kernel(radius: f64, sigma: f64) -> Vec<f64> {
    if sigma <= 0.0 {
        return vec![1.0];
    }
    let radius = if radius > 1.0e-12 {
        radius.ceil() as i32
    } else {
        (sigma * 3.0).ceil() as i32
    }
    .max(0);
    if radius == 0 {
        return vec![1.0];
    }
    let sigma_sq = sigma * sigma;
    let mut kernel = (-radius..=radius)
        .map(|x| (-(x as f64 * x as f64) / (2.0 * sigma_sq)).exp())
        .collect::<Vec<_>>();
    let sum = kernel.iter().sum::<f64>();
    for value in &mut kernel {
        *value /= sum;
    }
    kernel
}

fn rounded_rgba(acc: [f64; 4]) -> Rgba<u8> {
    Rgba([
        acc[0].round().clamp(0.0, 255.0) as u8,
        acc[1].round().clamp(0.0, 255.0) as u8,
        acc[2].round().clamp(0.0, 255.0) as u8,
        acc[3].round().clamp(0.0, 255.0) as u8,
    ])
}

fn flop_image(image: &RgbaImage) -> RgbaImage {
    let mut out = RgbaImage::from_pixel(image.width(), image.height(), Rgba([0, 0, 0, 0]));
    for y in 0..image.height() {
        for x in 0..image.width() {
            out.put_pixel(image.width() - 1 - x, y, *image.get_pixel(x, y));
        }
    }
    out
}

fn flip_image(image: &RgbaImage) -> RgbaImage {
    let mut out = RgbaImage::from_pixel(image.width(), image.height(), Rgba([0, 0, 0, 0]));
    for y in 0..image.height() {
        for x in 0..image.width() {
            out.put_pixel(x, image.height() - 1 - y, *image.get_pixel(x, y));
        }
    }
    out
}

fn oil_paint(image: &mut RgbaImage, radius: f64) {
    let source = image.clone();
    let width = source.width() as i32;
    let height = source.height() as i32;
    let kernel_width = imagemagick_oil_paint_kernel_width(radius) as i32;
    let half_width = kernel_width / 2;
    for y in 0..height {
        for x in 0..width {
            let mut counts = [0usize; 256];
            let mut best_count = 0usize;
            let mut selected = *source.get_pixel(x as u32, y as u32);
            for dy in -half_width..=half_width {
                for dx in -half_width..=half_width {
                    let nx = (x + dx).clamp(0, width - 1);
                    let ny = (y + dy).clamp(0, height - 1);
                    let pixel = *source.get_pixel(nx as u32, ny as u32);
                    let intensity = oil_paint_intensity_bin(pixel);
                    counts[intensity] += 1;
                    if counts[intensity] > best_count {
                        best_count = counts[intensity];
                        selected = pixel;
                    }
                }
            }
            image.put_pixel(x as u32, y as u32, selected);
        }
    }
}

fn imagemagick_oil_paint_kernel_width(radius: f64) -> usize {
    if radius > 1.0e-12 {
        (2.0 * radius.ceil() + 1.0) as usize
    } else {
        3
    }
}

fn oil_paint_intensity_bin(pixel: Rgba<u8>) -> usize {
    ((pixel[0] as u16 + pixel[1] as u16 + pixel[2] as u16) / 3).min(255) as usize
}

fn make_white_transparent(image: &mut RgbaImage) {
    for pixel in image.pixels_mut() {
        if pixel[0] > 245 && pixel[1] > 245 && pixel[2] > 245 {
            pixel[3] = 0;
        }
    }
}

fn rotate_image_nearest(image: &RgbaImage, degrees: f64) -> RgbaImage {
    let radians = degrees.to_radians();
    let sin = radians.sin();
    let cos = radians.cos();
    let w = image.width() as f64;
    let h = image.height() as f64;
    let new_w = (w * cos.abs() + h * sin.abs()).ceil().max(1.0) as u32;
    let new_h = (w * sin.abs() + h * cos.abs()).ceil().max(1.0) as u32;
    let mut out = RgbaImage::from_pixel(new_w, new_h, Rgba([0, 0, 0, 0]));
    let cx = (w - 1.0) / 2.0;
    let cy = (h - 1.0) / 2.0;
    let ncx = (new_w as f64 - 1.0) / 2.0;
    let ncy = (new_h as f64 - 1.0) / 2.0;
    for y in 0..new_h {
        for x in 0..new_w {
            let dx = x as f64 - ncx;
            let dy = y as f64 - ncy;
            let sx = cos * dx + sin * dy + cx;
            let sy = -sin * dx + cos * dy + cy;
            if sx >= 0.0 && sy >= 0.0 && sx < w && sy < h {
                let px = (sx.round() as u32).min(image.width() - 1);
                let py = (sy.round() as u32).min(image.height() - 1);
                let pixel = image.get_pixel(px, py);
                out.put_pixel(x, y, *pixel);
            }
        }
    }
    out
}

fn resize_canvas_background(mut image: DynamicImage, target_w: u32, target_h: u32) -> DynamicImage {
    let (source_w, source_h) = image.dimensions();
    if source_w > target_w || source_h > target_h {
        image = image.resize_exact(target_w, target_h, imageops::FilterType::Lanczos3);
    }
    if source_w < target_w || source_h < target_h {
        image = image.resize_exact(target_w, target_h, imageops::FilterType::Triangle);
    }
    image
}

fn add_noise(image: &mut RgbaImage, attenuate: f64) {
    let mut rng = rand::thread_rng();
    for pixel in image.pixels_mut() {
        for channel in 0..3 {
            let alpha = rng.gen_range(0.0..1.0);
            let beta = rng.gen_range(0.0..1.0);
            pixel[channel] =
                imagemagick_gaussian_noise_channel(pixel[channel], attenuate, alpha, beta);
        }
    }
}

fn imagemagick_gaussian_noise_channel(pixel: u8, attenuate: f64, mut alpha: f64, beta: f64) -> u8 {
    const QUANTUM_RANGE: f64 = 255.0;
    const MAGICK_EPSILON: f64 = 1.0e-12;

    if alpha.abs() < MAGICK_EPSILON {
        alpha = 1.0;
    }

    let gamma = (-2.0 * alpha.ln()).sqrt();
    let angle = 2.0 * std::f64::consts::PI * beta;
    let sigma = gamma * angle.cos();
    let tau = gamma * angle.sin();
    let value = pixel as f64;
    let sigma_gaussian = attenuate * 0.015625;
    let tau_gaussian = attenuate * 0.078125;
    let noise = value + value.sqrt() * sigma_gaussian * sigma + QUANTUM_RANGE * tau_gaussian * tau;

    noise.clamp(0.0, QUANTUM_RANGE).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_named_colors() {
        assert_eq!(parse_color("white"), Rgba([255, 255, 255, 255]));
        assert_eq!(parse_color("black"), Rgba([0, 0, 0, 255]));
    }

    #[test]
    fn canvas_background_resize_matches_perl_branch_order() {
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(10, 20, Rgba([1, 2, 3, 255])));
        assert_eq!(
            resize_canvas_background(image, 30, 40).dimensions(),
            (30, 40)
        );

        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(50, 60, Rgba([1, 2, 3, 255])));
        assert_eq!(
            resize_canvas_background(image, 30, 40).dimensions(),
            (30, 40)
        );

        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(20, 60, Rgba([1, 2, 3, 255])));
        assert_eq!(
            resize_canvas_background(image, 30, 40).dimensions(),
            (30, 40)
        );
    }

    #[test]
    fn two_points_ellipse_matches_perl_geometry() {
        let arc = two_points_ellipse(1.0, 0.0, 0.0, 2.0, 0.0);
        assert!((arc.cx - 1.0).abs() < 0.0001);
        assert!((arc.cy + 1.0).abs() < 0.0001);
        assert!((arc.radius - 2.0_f64.sqrt()).abs() < 0.0001);
        assert!((arc.start_deg - 135.0).abs() < 0.0001);
        assert!((arc.end_deg - 45.0).abs() < 0.0001);
    }

    #[test]
    fn flip_and_flop_match_imagemagick_axis_names() {
        let mut image = RgbaImage::from_pixel(2, 2, Rgba([0, 0, 0, 0]));
        image.put_pixel(0, 0, Rgba([1, 0, 0, 255]));
        image.put_pixel(1, 0, Rgba([2, 0, 0, 255]));
        image.put_pixel(0, 1, Rgba([3, 0, 0, 255]));
        image.put_pixel(1, 1, Rgba([4, 0, 0, 255]));

        let flopped = flop_image(&image);
        assert_eq!(flopped.get_pixel(0, 0)[0], 2);
        assert_eq!(flopped.get_pixel(1, 0)[0], 1);

        let flipped = flip_image(&image);
        assert_eq!(flipped.get_pixel(0, 0)[0], 3);
        assert_eq!(flipped.get_pixel(0, 1)[0], 1);
    }

    #[test]
    fn put_blend_preserves_transparent_layer_alpha() {
        let mut layer = RgbaImage::from_pixel(1, 1, Rgba([0, 0, 0, 0]));
        put_blend(&mut layer, 0, 0, Rgba([255, 255, 255, 64]));

        assert_eq!(*layer.get_pixel(0, 0), Rgba([255, 255, 255, 64]));
    }

    #[test]
    fn draw_line_width_one_does_not_stamp_three_pixel_blocks() {
        let mut image = RgbaImage::from_pixel(5, 5, Rgba([0, 0, 0, 0]));
        draw_line(&mut image, 1.0, 2.0, 3.0, 2.0, Rgba([9, 0, 0, 255]), 1.0);

        assert_eq!(image.get_pixel(1, 2)[3], 255);
        assert_eq!(image.get_pixel(2, 2)[3], 255);
        assert_eq!(image.get_pixel(3, 2)[3], 255);
        assert_eq!(image.get_pixel(2, 1)[3], 0);
        assert_eq!(image.get_pixel(2, 3)[3], 0);
    }

    #[test]
    fn subpixel_line_width_is_not_promoted_to_full_pixel() {
        let mut image = RgbaImage::from_pixel(5, 5, Rgba([0, 0, 0, 0]));
        draw_line_preserve_subpixel_width(
            &mut image,
            2.0,
            1.0,
            2.0,
            3.0,
            Rgba([255, 255, 255, 255]),
            0.4,
        );

        assert!(image.get_pixel(2, 2)[3] > 0);
        assert!(image.get_pixel(2, 2)[3] < 255);
    }

    #[test]
    fn oil_paint_kernel_width_matches_imagemagick_radius_rule() {
        assert_eq!(imagemagick_oil_paint_kernel_width(0.8), 3);
        assert_eq!(imagemagick_oil_paint_kernel_width(1.5), 5);
    }

    #[test]
    fn oil_paint_copies_modal_intensity_pixel() {
        let mut image = RgbaImage::from_pixel(3, 3, Rgba([200, 200, 200, 255]));
        for &(x, y) in &[(0, 0), (1, 0), (2, 0), (0, 1), (1, 1)] {
            image.put_pixel(x, y, Rgba([10, 10, 10, 255]));
        }

        oil_paint(&mut image, 0.8);

        assert_eq!(*image.get_pixel(1, 1), Rgba([10, 10, 10, 255]));
    }

    #[test]
    fn overlay_channel_matches_overlay_compose_rule() {
        assert_eq!(overlay_channel(64, 255), 128);
        assert_eq!(overlay_channel(200, 255), 255);
        assert_eq!(overlay_channel(200, 0), 145);
    }

    #[test]
    fn fill_ellipse_draws_center_without_corners() {
        let mut image = RgbaImage::from_pixel(9, 9, Rgba([0, 0, 0, 0]));
        fill_ellipse(&mut image, 4.0, 4.0, 3.0, 2.0, Rgba([255, 255, 255, 255]));

        assert_eq!(image.get_pixel(4, 4)[3], 255);
        assert_eq!(image.get_pixel(1, 1)[3], 0);
        assert_eq!(image.get_pixel(7, 7)[3], 0);
    }

    #[test]
    fn gaussian_kernel_uses_explicit_radius() {
        assert_eq!(gaussian_kernel(1.0, 0.5).len(), 3);
        assert_eq!(gaussian_kernel(3.0, 1.5).len(), 7);
    }

    #[test]
    fn imagemagick_blur_spreads_alpha_from_center() {
        let mut image = RgbaImage::from_pixel(3, 3, Rgba([0, 0, 0, 0]));
        image.put_pixel(1, 1, Rgba([255, 255, 255, 255]));

        let blurred = imagemagick_blur(image, 1.0, 0.5);

        assert!(blurred.get_pixel(1, 1)[3] > blurred.get_pixel(0, 1)[3]);
        assert!(blurred.get_pixel(0, 1)[3] > 0);
    }

    #[test]
    fn gaussian_noise_channel_matches_imagemagick_formula() {
        let alpha = (-0.5_f64).exp();
        assert_eq!(
            imagemagick_gaussian_noise_channel(100, 0.6, alpha, 0.25),
            112
        );
        assert_eq!(
            imagemagick_gaussian_noise_channel(100, 0.6, alpha, 0.75),
            88
        );
    }

    #[test]
    fn multiply_composite_respects_source_alpha() {
        let mut base = RgbaImage::from_pixel(3, 1, Rgba([200, 150, 100, 255]));
        let mut layer = RgbaImage::from_pixel(3, 1, Rgba([0, 0, 0, 0]));
        layer.put_pixel(1, 0, Rgba([255, 255, 255, 255]));
        layer.put_pixel(2, 0, Rgba([64, 128, 255, 255]));

        multiply_composite(&mut base, &layer);

        assert_eq!(*base.get_pixel(0, 0), Rgba([200, 150, 100, 255]));
        assert_eq!(*base.get_pixel(1, 0), Rgba([200, 150, 100, 255]));
        assert_eq!(*base.get_pixel(2, 0), Rgba([50, 75, 100, 255]));
    }
}
