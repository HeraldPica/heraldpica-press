use crate::config::{self, CommentStyle, Config};
use crate::font::FontResolver;
use crate::layout::{BookLayoutSpec, LayoutPlan, MultiRowsSpec, Point};
use crate::pdf::PdfRenderer;
use crate::pdf_compress::compress_pdf;
use anyhow::{Context, Result, bail};
use clap::Parser;
use ferrous_opencc::{OpenCC, config::BuiltinConfig};
use regex::Regex;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

const SOFTWARE: &str = "LumaLeaf Press";

#[derive(Parser, Debug, Clone)]
pub struct Cli {
    #[arg(short = 'c')]
    pub compress: bool,
    #[arg(short = 'v')]
    pub verbose: bool,
    #[arg(short = 'z')]
    pub test_pages: Option<usize>,
    #[arg(short = 'b')]
    pub book_id: String,
    #[arg(short = 'f', default_value_t = 1)]
    pub from: usize,
    #[arg(short = 't', default_value_t = 1)]
    pub to: usize,
}

#[derive(Clone, Copy)]
pub enum BookMode {
    Normal,
    MultiRows,
}

impl BookMode {
    fn version(self) -> &'static str {
        match self {
            BookMode::Normal => "v1.4",
            BookMode::MultiRows => "v1.4(Multirows)",
        }
    }

    fn dir(self) -> &'static str {
        match self {
            BookMode::Normal => "books",
            BookMode::MultiRows => "books_mr",
        }
    }
}

#[derive(Clone)]
struct FontStyle {
    text_size: f64,
    comment_size: f64,
    rotate: f64,
}

struct Layout {
    plan: LayoutPlan,
    cw: f64,
    rh: f64,
    row_num: usize,
    page_chars_num: usize,
    multirows_num: usize,
    pos_l: Vec<Point>,
    pos_r: Vec<Point>,
}

impl Layout {
    fn from_plan(plan: LayoutPlan) -> Result<Self> {
        let (cw, rh, row_num, page_chars_num, multirows_num, pos_l, pos_r) = {
            let grid = plan
                .text_grid()
                .context("layout plan does not contain a text grid")?;
            let mut pos_l = vec![Point { x: 0.0, y: 0.0 }];
            let mut pos_r = vec![Point { x: 0.0, y: 0.0 }];
            pos_l.extend(grid.positions.iter().map(|position| position.left));
            pos_r.extend(grid.positions.iter().map(|position| position.right));
            (
                grid.cell_width,
                grid.cell_height,
                grid.rows,
                grid.capacity,
                grid.bands,
                pos_l,
                pos_r,
            )
        };

        Ok(Self {
            plan,
            cw,
            rh,
            row_num,
            page_chars_num,
            multirows_num,
            pos_l,
            pos_r,
        })
    }

    fn page_width(&self) -> f64 {
        self.plan.page.width
    }

    fn page_height(&self) -> f64 {
        self.plan.page.height
    }

    fn margin_top(&self) -> f64 {
        self.plan.page.height - self.plan.safe_area.y - self.plan.safe_area.height
    }

    fn margin_bottom(&self) -> f64 {
        self.plan.safe_area.y
    }
}

struct TextBundle {
    dats: Vec<String>,
    has_text000: bool,
    has_text999: bool,
}

struct StConverters {
    s2t: OpenCC,
    t2s: OpenCC,
}

struct BookContext {
    root: PathBuf,
    mode: BookMode,
    cli: Cli,
    zhnums: HashMap<usize, String>,
    book: Config,
    canvas: Config,
    layout: Layout,
    title: String,
    author: String,
    font_names: Vec<String>,
    text_fonts: Vec<String>,
    comment_fonts: Vec<String>,
    font_styles: HashMap<String, FontStyle>,
}

pub fn run(mode: BookMode, cli: Cli) -> Result<()> {
    let root = find_project_root()?;
    validate_inputs(&root, mode, &cli)?;
    print_welcome(mode);

    if let Some(pages) = cli.test_pages {
        println!("注意：-z 测试模式，仅输出{pages}页用于调试排版参数！");
    }

    let zhnums = config::read_num_map(&root.join("db").join("num2zh_jid.txt"))?;
    let book_path = root.join(mode.dir()).join(&cli.book_id).join("book.cfg");
    println!("读取书籍排版配置文件'{}'...", rel(&root, &book_path));
    let book = config::read_config(&book_path, CommentStyle::HashComment)?;
    println!("\t标题：{}", config::get(&book, "title"));
    println!("\t作者：{}", config::get(&book, "author"));
    println!("\t背景：{}", config::get(&book, "canvas_id"));
    println!("\t每列字数：{}", config::get(&book, "row_num"));
    println!("\t是否无标点：{}", config::get(&book, "if_nocomma"));
    println!("\t标点归一化：{}", config::get(&book, "if_onlyperiod"));

    let canvas_id = config::get(&book, "canvas_id").to_string();
    let canvas_path = root.join("canvas").join(format!("{canvas_id}.cfg"));
    println!("读取背景图配置文件'{}'...", rel(&root, &canvas_path));
    let canvas = config::read_config(&canvas_path, CommentStyle::HashComment)?;
    println!(
        "\t尺寸：{} x {}",
        config::get(&canvas, "canvas_width"),
        config::get(&canvas, "canvas_height")
    );
    println!("\t列数：{}", config::get(&canvas, "leaf_col"));

    let (font_names, text_fonts, comment_fonts, font_styles) = collect_fonts(&book)?;
    let mut ctx = BookContext {
        root,
        mode,
        cli,
        zhnums,
        layout: build_layout(mode, &book, &canvas)?,
        title: config::get(&book, "title").to_string(),
        author: config::get(&book, "author").to_string(),
        book,
        canvas,
        font_names,
        text_fonts,
        comment_fonts,
        font_styles,
    };

    let texts = read_texts(&ctx)?;
    render_pdf(&mut ctx, &texts)
}

fn find_project_root() -> Result<PathBuf> {
    let current = std::env::current_dir().context("读取当前目录失败")?;
    for dir in current.ancestors() {
        if dir.join("books").is_dir() && dir.join("canvas").is_dir() && dir.join("fonts").is_dir() {
            return Ok(dir.to_path_buf());
        }
    }
    bail!("无法定位项目根目录：需要包含 books、canvas、fonts 目录")
}

fn validate_inputs(root: &Path, mode: BookMode, cli: &Cli) -> Result<()> {
    let book_dir = root.join(mode.dir()).join(&cli.book_id);
    let text_dir = book_dir.join("text");
    let cfg = book_dir.join("book.cfg");
    if !book_dir.is_dir() {
        bail!("错误：未发现该书籍目录'{}'！", rel(root, &book_dir));
    }
    if !text_dir.is_dir() {
        bail!("错误: 未发现该书籍文本目录'{}'！", rel(root, &text_dir));
    }
    if !cfg.is_file() {
        bail!("错误：未发现该书籍排版配置文件'{}'！", rel(root, &cfg));
    }
    Ok(())
}

fn collect_fonts(
    book: &Config,
) -> Result<(
    Vec<String>,
    Vec<String>,
    Vec<String>,
    HashMap<String, FontStyle>,
)> {
    let mut fonts = Vec::new();
    let mut styles = HashMap::new();
    for idx in 1..=5 {
        let font = config::get(book, &format!("font{idx}")).to_string();
        if font.is_empty() {
            continue;
        }
        let text_size = config::f64_value(book, &format!("text_font{idx}_size"));
        let comment_size = config::f64_value(book, &format!("comment_font{idx}_size"));
        let rotate = config::f64_value(book, &format!("font{idx}_rotate"));
        styles.insert(
            font.clone(),
            FontStyle {
                text_size,
                comment_size,
                rotate,
            },
        );
        fonts.push(font);
    }
    if fonts.is_empty() {
        bail!("错误：主字体'font1'未定义！");
    }

    let text_fonts = font_array(config::get(book, "text_fonts_array"), &fonts);
    let comment_fonts = font_array(config::get(book, "comment_fonts_array"), &fonts);
    Ok((fonts, text_fonts, comment_fonts, styles))
}

fn font_array(spec: &str, fonts: &[String]) -> Vec<String> {
    spec.chars()
        .filter_map(|ch| ch.to_digit(10))
        .filter_map(|idx| fonts.get(idx as usize - 1).cloned())
        .collect()
}

fn build_layout(mode: BookMode, book: &Config, canvas: &Config) -> Result<Layout> {
    let rows = config::usize_value(book, "row_num");
    let multirows = if matches!(mode, BookMode::MultiRows) && config::truthy(canvas, "if_multirows")
    {
        let bands = config::usize_value(canvas, "multirows_num").max(1);
        if bands > 1 {
            if rows % bands != 0 {
                bail!("错误：多横栏模式下，每列字数应是栏数的倍数！");
            }
            Some(MultiRowsSpec {
                bands,
                horizontal_layout: config::usize_value(book, "multirows_horizontal_layout"),
            })
        } else {
            None
        }
    } else {
        None
    };

    let spec = BookLayoutSpec {
        page_width: config::f64_value(canvas, "canvas_width"),
        page_height: config::f64_value(canvas, "canvas_height"),
        margin_top: config::f64_value(canvas, "margins_top"),
        margin_bottom: config::f64_value(canvas, "margins_bottom"),
        margin_left: config::f64_value(canvas, "margins_left"),
        margin_right: config::f64_value(canvas, "margins_right"),
        columns: config::usize_value(canvas, "leaf_col"),
        rows,
        center_gap: config::f64_value(canvas, "leaf_center_width"),
        row_offset: config::f64_value(book, "row_delta_y"),
        multirows,
    };

    Layout::from_plan(LayoutPlan::from_book_spec(&spec)?)
}

fn read_texts(ctx: &BookContext) -> Result<TextBundle> {
    let text_dir = ctx
        .root
        .join(ctx.mode.dir())
        .join(&ctx.cli.book_id)
        .join("text");
    print!(
        "读取该书籍全部文本文件'{}/*.txt'...",
        rel(&ctx.root, &text_dir)
    );
    let mut files = fs::read_dir(&text_dir)
        .with_context(|| format!("读取文本目录失败: {}", text_dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    !name.starts_with('.') && name.to_ascii_lowercase().ends_with(".txt")
                })
        })
        .collect::<Vec<_>>();
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));

    let mut dats = vec![String::new()];
    let mut has_text000 = false;
    let mut has_text999 = false;
    for path in files {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if is_text000_name(name) {
            has_text000 = true;
        }
        if name == "999.txt" {
            has_text999 = true;
        }
        dats.push(read_one_text(ctx, &path)?);
    }
    println!("{}个文本文件", dats.len().saturating_sub(1));

    Ok(TextBundle {
        dats,
        has_text000,
        has_text999,
    })
}

fn read_one_text(ctx: &BookContext, path: &Path) -> Result<String> {
    let text =
        fs::read_to_string(path).with_context(|| format!("读取文本失败: {}", path.display()))?;
    let mut dat = String::new();
    for raw in text.lines() {
        if raw.trim().is_empty() {
            continue;
        }
        let mut line = raw
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>();
        line = replace_pairs(&line, config::get(&ctx.book, "exp_replace_comma"));
        line = replace_pairs(&line, config::get(&ctx.book, "exp_replace_number"));
        line = regex_replace(&line, config::get(&ctx.book, "exp_delete_comma"), "");
        if config::i64_value(&ctx.book, "if_nocomma") == 1 {
            line = regex_replace(&line, config::get(&ctx.book, "exp_nocomma"), "");
        }
        if config::i64_value(&ctx.book, "if_onlyperiod") == 1 {
            line = regex_replace(&line, config::get(&ctx.book, "exp_onlyperiod"), "。");
            line = regex_replace(&line, "。+", "。");
            if let Some(stripped) = line.strip_prefix('。') {
                line = stripped.to_string();
            }
        }
        line = line.replace('@', " ");

        let tmp = line.clone();
        let mut count_line = regex_replace(&line, config::get(&ctx.book, "text_comma_nop"), "");
        count_line = regex_replace(&count_line, config::get(&ctx.book, "comment_comma_nop"), "");
        if config::i64_value(&ctx.book, "if_book_vline") == 1 {
            count_line = count_line.replace(['《', '》'], "");
        }

        let rnum = comment_occupancy(&count_line);
        let body = strip_comments(&count_line);
        let body_len = body.chars().count();
        let used = body_len + rnum;
        let spaces_num = ctx.layout.row_num as isize - used as isize
            + ((used / ctx.layout.row_num) * ctx.layout.row_num) as isize;
        dat.push_str(&tmp);
        if spaces_num > 0 && spaces_num < ctx.layout.row_num as isize {
            dat.push_str(&" ".repeat(spaces_num as usize));
        }
    }
    Ok(dat)
}

fn is_text000_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix(".txt") else {
        return false;
    };
    !stem.is_empty() && stem.chars().all(|ch| ch == '0')
}

fn replace_pairs(input: &str, rules: &str) -> String {
    if rules.is_empty() {
        return input.to_string();
    }
    let mut out = input.to_string();
    for kv in rules.split('|') {
        let mut chars = kv.chars();
        if let (Some(k), Some(v)) = (chars.next(), chars.next()) {
            out = out.replace(k, &v.to_string());
        }
    }
    out
}

fn regex_replace(input: &str, pattern: &str, replacement: &str) -> String {
    if pattern.is_empty() {
        return input.to_string();
    }
    match Regex::new(pattern) {
        Ok(re) => re.replace_all(input, replacement).into_owned(),
        Err(_) => input.to_string(),
    }
}

fn comment_occupancy(line: &str) -> usize {
    let re = Regex::new("【(.*?)】").expect("static regex");
    re.captures_iter(line)
        .map(|cap| {
            let len = cap.get(1).map(|m| m.as_str().chars().count()).unwrap_or(0);
            if len % 2 == 0 { len / 2 } else { len / 2 + 1 }
        })
        .sum()
}

fn strip_comments(line: &str) -> String {
    Regex::new("【.*?】")
        .expect("static regex")
        .replace_all(line, "")
        .into_owned()
}

fn render_pdf(ctx: &mut BookContext, texts: &TextBundle) -> Result<()> {
    let mut fonts = FontResolver::new(&ctx.root);
    fonts.load_all(ctx.font_names.iter())?;
    let canvas_id = config::get(&ctx.book, "canvas_id");
    let bg_path = ctx.root.join("canvas").join(format!("{canvas_id}.jpg"));
    let logo_text = config::get(&ctx.canvas, "logo_text").to_string();
    let producer = format!(
        "{} {}，古籍刻本直排电子书制作工具",
        SOFTWARE,
        ctx.mode.version()
    );
    let mut pdf = PdfRenderer::new(
        ctx.layout.page_width(),
        ctx.layout.page_height(),
        ctx.title.clone(),
        ctx.author.clone(),
        logo_text,
        producer,
    );
    pdf.set_background_jpeg(&bg_path)?;
    for font in &ctx.font_names {
        let bytes = fonts
            .bytes(font)
            .with_context(|| format!("字体未加载: {font}"))?;
        pdf.add_font(font, bytes);
    }

    draw_cover(ctx, &mut pdf, &mut fonts)?;
    draw_text_pages(ctx, texts, &mut pdf, &mut fonts)?;

    let mut pdf_name = format!("《{}》文本{}至{}", ctx.title, ctx.cli.from, ctx.cli.to);
    if ctx.cli.test_pages.is_some() {
        pdf_name.push_str("_test");
    }
    let out = ctx
        .root
        .join(ctx.mode.dir())
        .join(&ctx.cli.book_id)
        .join(format!("{pdf_name}.pdf"));
    print!("生成PDF文件'{}'...", rel(&ctx.root, &out));
    pdf.save(&out, Some(&bg_path))?;
    println!("完成！");
    if ctx.cli.compress {
        let compressed = ctx
            .root
            .join(ctx.mode.dir())
            .join(&ctx.cli.book_id)
            .join(format!("{pdf_name}_已压缩.pdf"));
        print!("压缩PDF文件'{}'...", rel(&ctx.root, &compressed));
        compress_pdf(&out, &compressed)?;
        fs::remove_file(&out).with_context(|| format!("删除未压缩 PDF 失败: {}", out.display()))?;
        println!("完成！");
    } else {
        println!("建议：使用'-c'参数对PDF文件进行压缩！");
    }
    Ok(())
}

fn draw_cover(ctx: &BookContext, pdf: &mut PdfRenderer, fonts: &mut FontResolver) -> Result<()> {
    pdf.new_page();
    let canvas_width = ctx.layout.page_width();
    let canvas_height = ctx.layout.page_height();
    let cover_path = ctx
        .root
        .join(ctx.mode.dir())
        .join(&ctx.cli.book_id)
        .join("cover.jpg");
    if cover_path.is_file() {
        println!("发现封面图片'{}' ...", rel(&ctx.root, &cover_path));
        let (width, height) = pdf.add_jpeg_image("ImCover", &cover_path)?;
        pdf.draw_image("ImCover", 0.0, 0.0, width as f64, height as f64);
        return Ok(());
    }
    println!(
        "未发现封面文件'{}，创建简易封面...",
        rel(&ctx.root, &cover_path)
    );
    let mut plx = canvas_width / 2.0;
    if canvas_width < canvas_height {
        plx = canvas_width;
    }
    pdf.line(plx - 50.0, canvas_height, plx - 50.0, 0.0, 1.0, "#cccccc");
    pdf.line(plx + 50.0, canvas_height, plx + 50.0, 0.0, 1.0, "#cccccc");
    for lid in 0..=(canvas_height / 200.0) as usize {
        let y = canvas_height - 200.0 * lid as f64;
        pdf.line(plx - 50.0, y, plx + 50.0, y, 1.0, "#cccccc");
    }
    pdf.line(plx, canvas_height, plx, 0.0, 20.0, "gray");

    let cover_color = config::get(&ctx.book, "cover_font_color");
    let title_size = config::f64_value(&ctx.book, "cover_title_font_size");
    let title_y = config::f64_value(&ctx.book, "cover_title_y");
    for (i, ch) in ctx.title.chars().enumerate() {
        let font = choose_text_font(ctx, fonts, ch);
        let x = title_size;
        let y = canvas_height - title_y - title_size * i as f64 * 1.2;
        pdf.text(x, y, &font, title_size, &ch.to_string(), 0.0, cover_color)?;
    }

    let author_size = config::f64_value(&ctx.book, "cover_author_font_size");
    let author_y = config::f64_value(&ctx.book, "cover_author_y");
    for (i, ch) in ctx.author.chars().enumerate() {
        let font = choose_text_font(ctx, fonts, ch);
        let x = author_size / 2.0;
        let y = canvas_height - author_y - author_size * i as f64 * 1.2;
        pdf.text(x, y, &font, author_size, &ch.to_string(), 0.0, cover_color)?;
    }
    Ok(())
}

fn draw_text_pages(
    ctx: &BookContext,
    texts: &TextBundle,
    pdf: &mut PdfRenderer,
    fonts: &mut FontResolver,
) -> Result<()> {
    let mut pid = 0usize;
    let mut pcnt = 0.0f64;
    let mut flag_tbook = false;
    let mut flag_rbook = false;
    let text_comma_nop = config::get(&ctx.book, "text_comma_nop").replace('|', "");
    let comment_comma_nop = config::get(&ctx.book, "comment_comma_nop").replace('|', "");
    let comment_comma_nop_tmp = config::get(&ctx.book, "comment_comma_nop").to_string();
    let text_comma_90 = config::get(&ctx.book, "text_comma_90").to_string();
    let comment_comma_90 = config::get(&ctx.book, "comment_comma_90").to_string();
    let margin_bottom = ctx.layout.margin_bottom();
    let converters = if config::i64_value(&ctx.book, "try_st") == 1 {
        Some(StConverters {
            s2t: OpenCC::from_config(BuiltinConfig::S2t).context("初始化简体到繁体转换器失败")?,
            t2s: OpenCC::from_config(BuiltinConfig::T2s).context("初始化繁体到简体转换器失败")?,
        })
    } else {
        None
    };

    'texts: for tid in ctx.cli.from..=ctx.cli.to {
        if ctx.cli.test_pages == Some(pid) {
            break;
        }
        println!(
            "读取'{}/{}'/text目录下第 {tid} 个文本文件...",
            ctx.mode.dir(),
            ctx.cli.book_id
        );
        let dat = texts.dats.get(tid).cloned().unwrap_or_default();
        let mut chars: VecDeque<char> = dat.chars().collect();
        let mut rchars: VecDeque<char> = VecDeque::new();
        let tpchars = title_chars(ctx, texts, tid);
        if config::i64_value(&ctx.book, "title_directory") == 1 {
            pdf.add_outline(tpchars.iter().collect::<String>(), pid + 2);
        }

        println!("创建新PDF页[{pid}]...");
        pdf.new_page();
        pdf.draw_background();
        draw_title(ctx, pdf, fonts, &tpchars)?;
        let mut last = Point { x: 0.0, y: 0.0 };

        'page: loop {
            if pcnt as usize == ctx.layout.page_chars_num || chars.is_empty() {
                pid += 1;
                pcnt = 0.0;
                draw_pager(ctx, pdf, pid)?;
                if chars.is_empty() {
                    break;
                }
                println!("创建新PDF页[{pid}]...");
                pdf.new_page();
                pdf.draw_background();
                draw_title(ctx, pdf, fonts, &tpchars)?;
            }

            if !rchars.is_empty() {
                let mut rctmp = rchars.iter().collect::<String>();
                rctmp = regex_replace(&rctmp, &comment_comma_nop_tmp, "");
                if config::i64_value(&ctx.book, "if_book_vline") == 1 {
                    rctmp = rctmp.replace(['《', '》'], "");
                }
                let rlen = rctmp.chars().count();
                let cnt = if rlen % 2 == 0 {
                    rlen / 2
                } else {
                    rlen / 2 + 1
                };
                let pcol = (pcnt as usize / ctx.layout.row_num) + 1;
                let end = if pcnt as usize + cnt <= pcol * ctx.layout.row_num {
                    pcnt as usize + cnt
                } else {
                    pcol * ctx.layout.row_num
                };
                let start = pcnt as usize + 1;
                let mut r_pos = VecDeque::new();
                for idx in start..=end {
                    if let Some(p) = ctx.layout.pos_r.get(idx) {
                        r_pos.push_back(*p);
                    }
                }
                for idx in start..=end {
                    if let Some(p) = ctx.layout.pos_l.get(idx) {
                        r_pos.push_back(*p);
                    }
                }
                let mut rlast = Point { x: 0.0, y: 0.0 };
                while let Some(mut rc) = rchars.pop_front() {
                    if rc == '《' {
                        flag_rbook = true;
                        if config::i64_value(&ctx.book, "if_book_vline") == 1 {
                            continue;
                        }
                    }
                    if rc == '》' {
                        flag_rbook = false;
                        if config::i64_value(&ctx.book, "if_book_vline") == 1 {
                            continue;
                        }
                    }
                    let resolved = resolve_comment_glyph(ctx, fonts, rc, converters.as_ref());
                    rc = resolved.0;
                    let font = resolved.1;
                    let style = ctx.font_styles.get(&font).expect("font style");
                    let mut fsize = style.comment_size;
                    let mut fcolor = config::get(&ctx.book, "comment_font_color").to_string();
                    let mut rotate = style.rotate;
                    let (mut fx, mut fy);
                    if contains_char(&comment_comma_nop, rc) {
                        fx = rlast.x;
                        fy = rlast.y;
                        fsize *= config::f64_value(&ctx.book, "comment_comma_nop_size");
                        fx += ctx.layout.cw / 2.0
                            * config::f64_value(&ctx.book, "comment_comma_nop_x");
                        fy -= ctx.layout.rh * config::f64_value(&ctx.book, "comment_comma_nop_y");
                        if fy - margin_bottom < 10.0 {
                            fy = margin_bottom + 10.0;
                        }
                    } else {
                        let Some(rp) = r_pos.pop_front() else {
                            rchars.push_front(rc);
                            continue 'page;
                        };
                        fx = rp.x;
                        fy = rp.y;
                        rlast = rp;
                        fx += (ctx.layout.cw - fsize * 2.0) / 4.0;
                        fy += (ctx.layout.rh - fsize) / 4.0;
                        if contains_char(&comment_comma_90, rc) {
                            rotate = -90.0;
                            fsize *= config::f64_value(&ctx.book, "comment_comma_90_size");
                            fx += ctx.layout.cw / 2.0
                                * config::f64_value(&ctx.book, "comment_comma_90_x");
                            fy +=
                                ctx.layout.rh * config::f64_value(&ctx.book, "comment_comma_90_y");
                        }
                        pcnt += 0.5;
                    }
                    if config::i64_value(&ctx.book, "if_onlyperiod") == 1 && rc == '。' {
                        let only = config::get(&ctx.book, "onlyperiod_color");
                        if !only.is_empty() {
                            fcolor = only.to_string();
                        }
                    }
                    if ctx.cli.test_pages.is_some() && font != ctx.comment_fonts[0] {
                        fcolor = "blue".to_string();
                    }
                    if ctx.cli.verbose {
                        println!("\t[{pid}/{}] {rc} -> {font}", pcnt as usize);
                    }
                    pdf.text(fx, fy, &font, fsize, &rc.to_string(), rotate, &fcolor)?;
                    if config::i64_value(&ctx.book, "if_book_vline") == 1 && flag_rbook {
                        draw_book_line(ctx, pdf, fx - 1.0, fy);
                    }
                }
                pcnt = (pcnt + 0.5).floor();
                if pcnt as usize == ctx.layout.page_chars_num {
                    continue;
                }
            }

            let Some(mut ch) = chars.pop_front() else {
                continue;
            };
            if ch == '$' {
                for _ in 1..ctx.layout.row_num {
                    chars.pop_front();
                }
                if pcnt == 0.0 || pcnt as usize == ctx.layout.page_chars_num / 2 {
                    continue;
                }
                if (pcnt as usize) < ctx.layout.page_chars_num / 2 {
                    pcnt = (ctx.layout.page_chars_num / 2) as f64;
                } else {
                    pcnt = ctx.layout.page_chars_num as f64;
                }
                continue;
            }
            if ch == '^' && matches!(ctx.mode, BookMode::MultiRows) {
                for _ in 1..ctx.layout.row_num {
                    chars.pop_front();
                }
                let band_chars = ctx.layout.page_chars_num / ctx.layout.multirows_num;
                let current = pcnt as usize;
                if band_chars == 0 || current % band_chars == 0 {
                    continue;
                }
                pcnt = ((current / band_chars + 1) * band_chars) as f64;
                continue;
            }
            if ch == '%' {
                for _ in 1..ctx.layout.row_num {
                    chars.pop_front();
                }
                pcnt = ctx.layout.page_chars_num as f64;
                continue;
            }
            if ch == '&' {
                for _ in 1..ctx.layout.row_num {
                    chars.pop_front();
                }
                if pcnt as usize <= ctx.layout.page_chars_num - ctx.layout.row_num + 1 {
                    pcnt = (ctx.layout.page_chars_num - ctx.layout.row_num) as f64;
                    continue;
                }
            }
            if ch == '《' {
                flag_tbook = true;
                if config::i64_value(&ctx.book, "if_book_vline") == 1 {
                    continue;
                }
            }
            if ch == '》' {
                flag_tbook = false;
                if config::i64_value(&ctx.book, "if_book_vline") == 1 {
                    continue;
                }
            }
            if ch == '【' {
                let mut rdat = String::new();
                while let Some(rchar) = chars.pop_front() {
                    if rchar == '】' {
                        break;
                    }
                    rdat.push(rchar);
                }
                rchars = rdat.chars().collect();
                continue;
            }

            if (pcnt as usize) < ctx.layout.page_chars_num {
                pcnt += 1.0;
            }
            if (pcnt as usize) <= ctx.layout.page_chars_num {
                let resolved = resolve_text_glyph(ctx, fonts, ch, converters.as_ref());
                ch = resolved.0;
                let font = resolved.1;
                let style = ctx.font_styles.get(&font).expect("font style");
                let mut fsize = style.text_size;
                let mut fcolor = config::get(&ctx.book, "text_font_color").to_string();
                let mut rotate = style.rotate;
                let pos = ctx.layout.pos_l[pcnt as usize];
                let (mut fx, mut fy) = (pos.x, pos.y);
                if ctx.cli.verbose {
                    println!("[{pid}/{}] {ch} -> {font}", pcnt as usize);
                }
                if contains_char(&text_comma_nop, ch) {
                    fsize *= config::f64_value(&ctx.book, "text_comma_nop_size");
                    fx = last.x;
                    fy = last.y;
                    fx += ctx.layout.cw * config::f64_value(&ctx.book, "text_comma_nop_x");
                    fy -= ctx.layout.rh * config::f64_value(&ctx.book, "text_comma_nop_y");
                    if fy - margin_bottom < 10.0 {
                        fy = margin_bottom + 10.0;
                    }
                    pcnt -= 1.0;
                } else {
                    if contains_char(&text_comma_90, ch) {
                        fsize *= config::f64_value(&ctx.book, "text_comma_90_size");
                        fx += ctx.layout.cw * config::f64_value(&ctx.book, "text_comma_90_x");
                        fy += ctx.layout.rh * config::f64_value(&ctx.book, "text_comma_90_y");
                        rotate = -90.0;
                    } else {
                        fx += (ctx.layout.cw - fsize) / 2.0;
                    }
                    last = pos;
                }
                if config::i64_value(&ctx.book, "if_onlyperiod") == 1 && ch == '。' {
                    let only = config::get(&ctx.book, "onlyperiod_color");
                    if !only.is_empty() {
                        fcolor = only.to_string();
                    }
                }
                if ctx.cli.test_pages.is_some() && font != ctx.text_fonts[0] {
                    fcolor = "blue".to_string();
                }
                pdf.text(fx, fy, &font, fsize, &ch.to_string(), rotate, &fcolor)?;
                if config::i64_value(&ctx.book, "if_book_vline") == 1 && flag_tbook {
                    draw_book_line(ctx, pdf, fx - 2.0, fy);
                }
                if pcnt as usize == ctx.layout.page_chars_num && !chars.is_empty() {
                    let next = chars.pop_front().expect("checked");
                    if contains_char(&text_comma_nop, next) {
                        let pos = ctx.layout.pos_l[pcnt as usize];
                        let fsize = fsize * config::f64_value(&ctx.book, "text_comma_nop_size");
                        let fx = pos.x
                            + ctx.layout.cw * config::f64_value(&ctx.book, "text_comma_nop_x");
                        let mut fy = pos.y
                            - ctx.layout.rh * config::f64_value(&ctx.book, "text_comma_nop_y");
                        if fy - margin_bottom < 10.0 {
                            fy = margin_bottom + 10.0;
                        }
                        pdf.text(
                            fx,
                            fy,
                            &ctx.font_names[0],
                            fsize,
                            &next.to_string(),
                            rotate,
                            &fcolor,
                        )?;
                    } else {
                        chars.push_front(next);
                    }
                }
            }
            if ctx.cli.test_pages == Some(pid) {
                break 'texts;
            }
        }
    }
    Ok(())
}

fn title_chars(ctx: &BookContext, texts: &TextBundle, tid: usize) -> Vec<char> {
    let mut title = ctx.title.clone();
    if config::defined(&ctx.book, "title_postfix") {
        let mut postfix = config::get(&ctx.book, "title_postfix").to_string();
        let cid = if texts.has_text000 {
            tid.saturating_sub(1)
        } else {
            tid
        };
        let cid_text = zhnum_or_empty(&ctx.zhnums, cid);
        postfix = postfix.replace('X', &cid_text);
        if cid == 0 {
            postfix = "序".to_string();
        }
        if texts.has_text999 && tid == texts.dats.len().saturating_sub(1) {
            postfix = "附".to_string();
        }
        title.push_str(&postfix);
    }
    title.chars().collect()
}

fn draw_title(
    ctx: &BookContext,
    pdf: &mut PdfRenderer,
    fonts: &mut FontResolver,
    chars: &[char],
) -> Result<()> {
    let canvas_width = ctx.layout.page_width();
    let fs = config::f64_value(&ctx.book, "title_font_size");
    let title_y = config::f64_value(&ctx.book, "title_y");
    let ydis = config::f64_value(&ctx.book, "title_ydis");
    let color = config::get(&ctx.book, "title_font_color");
    for (i, ch) in chars.iter().enumerate() {
        let font = choose_text_font(ctx, fonts, *ch);
        let mut fx = canvas_width / 2.0 - fs / 2.0;
        let fy = title_y - fs * i as f64 * ydis;
        if config::defined(&ctx.book, "if_tpcenter")
            && config::i64_value(&ctx.book, "if_tpcenter") == 0
        {
            fx = -fs / 2.0;
        }
        pdf.text(fx, fy, &font, fs, &ch.to_string(), 0.0, color)?;
    }
    Ok(())
}

fn draw_pager(ctx: &BookContext, pdf: &mut PdfRenderer, pid: usize) -> Result<()> {
    let canvas_width = ctx.layout.page_width();
    let ps = config::f64_value(&ctx.book, "pager_font_size");
    let pager_y = config::f64_value(&ctx.book, "pager_y");
    let ydis = config::f64_value(&ctx.book, "title_ydis");
    let color = config::get(&ctx.book, "pager_font_color");
    let chars = zhnum_or_empty(&ctx.zhnums, pid).chars().collect::<Vec<_>>();
    for (i, ch) in chars.iter().enumerate() {
        let mut px = canvas_width / 2.0 - ps / 2.0;
        let py = pager_y - ps * i as f64 * ydis;
        if config::defined(&ctx.book, "if_tpcenter")
            && config::i64_value(&ctx.book, "if_tpcenter") == 0
        {
            px = -ps / 2.0;
        }
        pdf.text(px, py, &ctx.font_names[0], ps, &ch.to_string(), 0.0, color)?;
    }
    Ok(())
}

fn draw_book_line(ctx: &BookContext, pdf: &mut PdfRenderer, line_x: f64, fy: f64) {
    let canvas_height = ctx.layout.page_height();
    let margins_top = ctx.layout.margin_top();
    let mut ply = fy + ctx.layout.rh * 0.7;
    if ply >= canvas_height - margins_top {
        ply = canvas_height - margins_top - 5.0;
    }
    pdf.line(
        line_x,
        fy - ctx.layout.rh * 0.3,
        line_x,
        ply,
        config::f64_value(&ctx.book, "book_line_width"),
        config::get(&ctx.book, "book_line_color"),
    );
}

fn choose_text_font(ctx: &BookContext, fonts: &mut FontResolver, ch: char) -> String {
    fonts
        .choose_font(ch, &ctx.text_fonts)
        .or_else(|| fonts.choose_font('□', &ctx.text_fonts))
        .unwrap_or_else(|| ctx.font_names[0].clone())
}

fn resolve_text_glyph(
    ctx: &BookContext,
    fonts: &mut FontResolver,
    ch: char,
    converters: Option<&StConverters>,
) -> (char, String) {
    resolve_glyph(ctx, fonts, ch, &ctx.text_fonts, converters)
}

fn resolve_comment_glyph(
    ctx: &BookContext,
    fonts: &mut FontResolver,
    ch: char,
    converters: Option<&StConverters>,
) -> (char, String) {
    resolve_glyph(ctx, fonts, ch, &ctx.comment_fonts, converters)
}

fn resolve_glyph(
    ctx: &BookContext,
    fonts: &mut FontResolver,
    ch: char,
    font_array: &[String],
    converters: Option<&StConverters>,
) -> (char, String) {
    if let Some(font) = fonts.choose_font(ch, font_array) {
        if font != ctx.font_names[0] {
            if let Some(converters) = converters {
                if let Some(converted) = try_st_trans(ctx, fonts, ch, converters) {
                    let return_font = font_array
                        .first()
                        .cloned()
                        .unwrap_or_else(|| ctx.font_names[0].clone());
                    return (converted, return_font);
                }
            }
        }
        return (ch, font);
    }
    if let Some(converters) = converters {
        if let Some(converted) = try_st_trans(ctx, fonts, ch, converters) {
            let return_font = font_array
                .first()
                .cloned()
                .unwrap_or_else(|| ctx.font_names[0].clone());
            return (converted, return_font);
        }
    }
    let fallback = fonts
        .choose_font('□', font_array)
        .unwrap_or_else(|| ctx.font_names[0].clone());
    ('□', fallback)
}

fn try_st_trans(
    ctx: &BookContext,
    fonts: &mut FontResolver,
    ch: char,
    converters: &StConverters,
) -> Option<char> {
    let source = ch.to_string();
    let s2t = converters.s2t.convert(&source);
    if let Some(candidate) = first_hanconvert_char(&s2t) {
        if fonts.supports(&ctx.font_names[0], candidate) {
            return Some(candidate);
        }
    }
    let t2s = converters.t2s.convert(&source);
    if let Some(candidate) = first_hanconvert_char(&t2s) {
        if fonts.supports(&ctx.font_names[0], candidate) {
            return Some(candidate);
        }
    }
    None
}

fn first_hanconvert_char(converted: &str) -> Option<char> {
    converted.replace("[]", "").chars().next()
}

fn contains_char(pattern_chars: &str, ch: char) -> bool {
    pattern_chars.chars().any(|candidate| candidate == ch)
}

fn print_welcome(mode: BookMode) {
    println!("{}", "-".repeat(60));
    println!("\t{} {}，古籍刻本电子书制作工具", SOFTWARE, mode.version());
    println!("\tLumaLeaf 系列");
    println!("{}", "-".repeat(60));
}

fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn zhnum_or_empty(zhnums: &HashMap<usize, String>, n: usize) -> String {
    zhnums.get(&n).cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_ctx(row_num: usize, book: Config) -> BookContext {
        BookContext {
            root: PathBuf::new(),
            mode: BookMode::Normal,
            cli: Cli {
                compress: false,
                verbose: false,
                test_pages: None,
                book_id: "test".to_string(),
                from: 1,
                to: 1,
            },
            zhnums: HashMap::new(),
            book,
            canvas: Config::new(),
            layout: test_layout(row_num),
            title: String::new(),
            author: String::new(),
            font_names: Vec::new(),
            text_fonts: Vec::new(),
            comment_fonts: Vec::new(),
            font_styles: HashMap::new(),
        }
    }

    fn test_layout(row_num: usize) -> Layout {
        let spec = BookLayoutSpec {
            page_width: 100.0,
            page_height: row_num as f64,
            margin_top: 0.0,
            margin_bottom: 0.0,
            margin_left: 0.0,
            margin_right: 0.0,
            columns: 1,
            rows: row_num,
            center_gap: 0.0,
            row_offset: 0.0,
            multirows: None,
        };
        Layout::from_plan(LayoutPlan::from_book_spec(&spec).expect("test layout plan"))
            .expect("test layout")
    }

    fn write_temp_text(name: &str, text: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before unix epoch")
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("press-{name}-{}-{unique}.txt", std::process::id()));
        std::fs::write(&path, text).expect("write temp text");
        path
    }

    #[test]
    fn replace_pairs_matches_single_char_perl_rules() {
        assert_eq!(replace_pairs("a,b.c", ",，|.。"), "a，b。c");
        assert_eq!(replace_pairs("[x]", "[〔|]〕"), "〔x〕");
    }

    #[test]
    fn comment_occupancy_rounds_up_pairs() {
        assert_eq!(comment_occupancy("正文【甲乙】"), 1);
        assert_eq!(comment_occupancy("正文【甲乙丙】"), 2);
    }

    #[test]
    fn text000_detection_matches_perl_case_insensitive_rule() {
        assert!(is_text000_name("000.txt"));
        assert!(is_text000_name("000.TXT"));
        assert!(!is_text000_name("001.txt"));
        assert!(!is_text000_name(".txt"));
    }

    #[test]
    fn read_one_text_matches_perl_normalization_and_padding_order() {
        let mut book = Config::new();
        book.insert(
            "exp_replace_comma".to_string(),
            ",，|.。|!！|?？|(（|)）|[〔|]〕".to_string(),
        );
        book.insert("exp_replace_number".to_string(), "1一|2二|0〇".to_string());
        book.insert(
            "exp_delete_comma".to_string(),
            "．|　|-|─||〖|〗".to_string(),
        );
        book.insert("if_nocomma".to_string(), "0".to_string());
        book.insert("if_onlyperiod".to_string(), "1".to_string());
        book.insert(
            "exp_nocomma".to_string(),
            "、|，|。|：|；|！|？|〔|〕|「|」|『|』".to_string(),
        );
        book.insert(
            "exp_onlyperiod".to_string(),
            "、|，|。|：|；|！|？|〔|〕|「|」|『|』".to_string(),
        );
        book.insert(
            "text_comma_nop".to_string(),
            "、|，|。|：|；|！|？".to_string(),
        );
        book.insert(
            "comment_comma_nop".to_string(),
            "、|，|。|：|；|！|？|《|》".to_string(),
        );
        book.insert("if_book_vline".to_string(), "1".to_string());
        let ctx = text_ctx(6, book);
        let path = write_temp_text("normalization", "\n  ,1@文【甲，乙《丙》】．-〖〗\n\n");

        let result = read_one_text(&ctx, &path).expect("read one text");

        std::fs::remove_file(path).ok();
        assert_eq!(result, "一 文【甲。乙《丙》】〖〗     ");
    }

    #[test]
    fn no_comma_deletion_runs_before_onlyperiod_normalization() {
        let mut book = Config::new();
        book.insert("if_nocomma".to_string(), "1".to_string());
        book.insert("if_onlyperiod".to_string(), "1".to_string());
        book.insert("exp_nocomma".to_string(), "，|？".to_string());
        book.insert("exp_onlyperiod".to_string(), "，|？".to_string());
        let ctx = text_ctx(4, book);
        let path = write_temp_text("nocomma-order", "甲，乙？\n");

        let result = read_one_text(&ctx, &path).expect("read one text");

        std::fs::remove_file(path).ok();
        assert_eq!(result, "甲乙  ");
    }

    #[test]
    fn opencc_converters_match_try_st_directions() {
        let s2t = OpenCC::from_config(BuiltinConfig::S2t).unwrap();
        let t2s = OpenCC::from_config(BuiltinConfig::T2s).unwrap();
        assert_eq!(s2t.convert("汉"), "漢");
        assert_eq!(t2s.convert("漢"), "汉");
    }

    #[test]
    fn missing_zhnum_matches_perl_undef_stringification() {
        let mut zhnums = HashMap::new();
        zhnums.insert(1, "一".to_string());
        assert_eq!(zhnum_or_empty(&zhnums, 1), "一");
        assert_eq!(zhnum_or_empty(&zhnums, 999), "");
    }

    #[test]
    fn try_st_candidate_strips_hanconvert_empty_markers() {
        assert_eq!(first_hanconvert_char("[]漢"), Some('漢'));
        assert_eq!(first_hanconvert_char("漢[]"), Some('漢'));
        assert_eq!(first_hanconvert_char("[]"), None);
    }
}
