use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "press",
    version,
    about = "LumaLeaf Press structured book layout engine"
)]
pub(in crate::app) struct AppCli {
    #[command(subcommand)]
    pub(in crate::app) command: Command,
    /// Emit one machine-readable JSON envelope on stdout instead of human text.
    #[arg(long, global = true)]
    pub(in crate::app) json: bool,
}

#[derive(Subcommand, Debug)]
pub(in crate::app) enum Command {
    /// Render a book project from the current workspace.
    Render(RenderArgs),
    /// Generate a background image from a template/config file.
    Background(BackgroundArgs),
    /// Run maintenance tools that operate on a book directory.
    Tool {
        #[command(subcommand)]
        command: ToolCommand,
    },
    /// Inspect template packages.
    Template {
        #[command(subcommand)]
        command: TemplateCommand,
    },
    /// Inspect project manifest files.
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    /// AI-native layout harness commands.
    Harness {
        #[command(subcommand)]
        command: HarnessCommand,
    },
    /// Typeset a project into placed-glyph IR without drawing a PDF.
    Typeset(TypesetArgs),
    /// Inspect the typeset plan at an address (page:N or page:N/cell:M).
    Inspect(InspectArgs),
    /// Split a text (or a directory of texts) into paragraph spans.
    Split(SplitArgs),
    /// Compare two project typeset plans at cell level.
    Diff(DiffArgs),
    /// Verify a produced PDF against structural checks.
    Verify(VerifyArgs),
    /// Describe the CLI surface, JSON schemas and exit codes as JSON.
    Capabilities {
        #[arg(long)]
        pretty: bool,
    },
    /// Print the JSON Schema of a kernel contract document.
    Schema {
        #[arg(long, value_enum)]
        kind: SchemaKindArg,
        #[arg(long)]
        pretty: bool,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(in crate::app) enum SchemaKindArg {
    /// The `{schema_version, ok, data|error}` envelope every `--json` command prints.
    Envelope,
    /// The `LayoutPlan` document emitted by `template plan --json` / `project plan --json`.
    LayoutPlan,
    /// The `TypesetPlan` document emitted by `typeset --json --full`.
    TypesetPlan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(in crate::app) enum PageUnitArg {
    /// One PDF page per spread (printing / facsimile view).
    Plate,
    /// One PDF page per half-page: the plate is sliced at the fold (reading view).
    Face,
}

#[derive(Args, Debug)]
pub(in crate::app) struct VerifyArgs {
    /// PDF artifact to verify.
    pub(in crate::app) pdf: PathBuf,
    /// Compare page size and page count against this project's plan.
    #[arg(short = 'p', long = "project")]
    pub(in crate::app) project: Option<PathBuf>,
    /// First text file index used to build the expected plan.
    #[arg(short = 'f', long = "from", default_value_t = 1)]
    pub(in crate::app) from: usize,
    /// Last text file index used to build the expected plan.
    #[arg(short = 't', long = "to", default_value_t = 1)]
    pub(in crate::app) to: usize,
    /// Expected page count is limited to this many pages.
    #[arg(short = 'z', long = "test-pages")]
    pub(in crate::app) test_pages: Option<usize>,
    /// Expected pages: `leaf:<start>[-<end>]` or `unit:<start>[-<end>]`.
    #[arg(long)]
    pub(in crate::app) scope: Option<String>,
    /// Page unit the artifact was rendered with.
    #[arg(long, value_enum, default_value = "plate")]
    pub(in crate::app) page_unit: PageUnitArg,
    #[arg(long)]
    pub(in crate::app) pretty: bool,
}

#[derive(Args, Debug)]
pub(in crate::app) struct InspectArgs {
    /// Structured project manifest to inspect.
    #[arg(short = 'p', long = "project")]
    pub(in crate::app) project: PathBuf,
    /// First text file index.
    #[arg(short = 'f', long = "from", default_value_t = 1)]
    pub(in crate::app) from: usize,
    /// Last text file index.
    #[arg(short = 't', long = "to", default_value_t = 1)]
    pub(in crate::app) to: usize,
    /// Stop after this many pages.
    #[arg(short = 'z', long = "test-pages")]
    pub(in crate::app) test_pages: Option<usize>,
    /// Address: `page:<n>` or `leaf:<n>`, optional `/face:R|L`, then
    /// `/cell:<m>` or `/column:<c>/row:<r>`; also `source:<char-index>` for a
    /// paragraph lookup. Cell/column/row are the 0-based plan values.
    #[arg(long)]
    pub(in crate::app) at: String,
    #[arg(long)]
    pub(in crate::app) pretty: bool,
}

#[derive(Args, Debug)]
pub(in crate::app) struct SplitArgs {
    /// Text file, or a directory whose `.txt` files are split in name order.
    #[arg(value_name = "PATH", conflicts_with = "project")]
    pub(in crate::app) path: Option<PathBuf>,
    /// Structured project manifest; splits its selected source files.
    #[arg(short = 'p', long = "project", conflicts_with = "path")]
    pub(in crate::app) project: Option<PathBuf>,
    /// First source file index (with --project).
    #[arg(short = 'f', long = "from", default_value_t = 1)]
    pub(in crate::app) from: usize,
    /// Last source file index (with --project).
    #[arg(short = 't', long = "to", default_value_t = 1)]
    pub(in crate::app) to: usize,
    /// Limit to a range: `unit:<start>[-<end>]` (1-based).
    #[arg(long)]
    pub(in crate::app) scope: Option<String>,
}

#[derive(Args, Debug)]
pub(in crate::app) struct DiffArgs {
    /// First project manifest (with --b).
    #[arg(long = "a")]
    pub(in crate::app) a: Option<PathBuf>,
    /// Second project manifest (with --a).
    #[arg(long = "b")]
    pub(in crate::app) b: Option<PathBuf>,
    /// First typeset plan snapshot (`typeset --json --full` output).
    #[arg(long = "plan-a")]
    pub(in crate::app) plan_a: Option<PathBuf>,
    /// Second typeset plan snapshot.
    #[arg(long = "plan-b")]
    pub(in crate::app) plan_b: Option<PathBuf>,
    /// First text file index (manifests only).
    #[arg(short = 'f', long = "from", default_value_t = 1)]
    pub(in crate::app) from: usize,
    /// Last text file index (manifests only).
    #[arg(short = 't', long = "to", default_value_t = 1)]
    pub(in crate::app) to: usize,
    /// Limit the diff to a range: `leaf:<start>[-<end>]` (1-based).
    #[arg(long)]
    pub(in crate::app) scope: Option<String>,
    #[arg(long)]
    pub(in crate::app) pretty: bool,
}

#[derive(Args, Debug)]
pub(in crate::app) struct TypesetArgs {
    /// Structured project manifest to typeset.
    #[arg(short = 'p', long = "project")]
    pub(in crate::app) project: PathBuf,
    /// First text file index to typeset.
    #[arg(short = 'f', long = "from", default_value_t = 1)]
    pub(in crate::app) from: usize,
    /// Last text file index to typeset.
    #[arg(short = 't', long = "to", default_value_t = 1)]
    pub(in crate::app) to: usize,
    /// Stop after this many pages.
    #[arg(short = 'z', long = "test-pages")]
    pub(in crate::app) test_pages: Option<usize>,
    /// Keep only these pages: `leaf:<start>[-<end>]` or `unit:<start>[-<end>]`.
    #[arg(long)]
    pub(in crate::app) scope: Option<String>,
    /// Include every placed item; without it only a per-page summary is emitted.
    #[arg(long)]
    pub(in crate::app) full: bool,
    #[arg(long)]
    pub(in crate::app) pretty: bool,
}

#[derive(Args, Debug)]
pub(in crate::app) struct RenderArgs {
    /// Book id under books/ or books_mr/.
    #[arg(id = "book", short = 'b', long = "book", conflicts_with = "project")]
    pub(in crate::app) book_id: Option<String>,
    /// Structured project manifest to render.
    #[arg(short = 'p', long = "project", conflicts_with = "book")]
    pub(in crate::app) project: Option<PathBuf>,
    /// First text file index to render.
    #[arg(short = 'f', long = "from", default_value_t = 1)]
    pub(in crate::app) from: usize,
    /// Last text file index to render.
    #[arg(short = 't', long = "to", default_value_t = 1)]
    pub(in crate::app) to: usize,
    /// Render only this many PDF pages for layout inspection.
    #[arg(short = 'z', long = "test-pages")]
    pub(in crate::app) test_pages: Option<usize>,
    /// Use MultiRows layout mode.
    #[arg(long)]
    pub(in crate::app) multirows: bool,
    /// Build the structured render plan without writing a PDF.
    #[arg(long)]
    pub(in crate::app) dry_run: bool,
    /// Compress output when the platform backend supports it.
    #[arg(short = 'c', long)]
    pub(in crate::app) compress: bool,
    /// Print glyph/font resolution details.
    #[arg(short = 'v', long)]
    pub(in crate::app) verbose: bool,
    /// Pin the PDF CreationDate (YYYYMMDD) for reproducible output.
    #[arg(long)]
    pub(in crate::app) date: Option<String>,
    /// Output page unit: one page per spread (`plate`) or per half-page (`face`).
    #[arg(long, value_enum, default_value = "plate")]
    pub(in crate::app) page_unit: PageUnitArg,
    /// Pages to keep: `leaf:<start>[-<end>]` or `unit:<start>[-<end>]`.
    #[arg(long)]
    pub(in crate::app) scope: Option<String>,
    /// Verify the written PDF against the plan and fail on structural errors.
    #[arg(long)]
    pub(in crate::app) verify: bool,
}

#[derive(Args, Debug)]
pub(in crate::app) struct BackgroundArgs {
    /// Background generator to run.
    #[arg(value_enum)]
    pub(in crate::app) kind: BackgroundKind,
    /// Canvas/template id, for example 24_paper.
    #[arg(short = 'c', long = "canvas")]
    pub(in crate::app) canvas_id: Option<String>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(in crate::app) enum BackgroundKind {
    Canvas,
    Vintage,
    Bamboo,
}

#[derive(Subcommand, Debug)]
pub(in crate::app) enum ToolCommand {
    Fontcheck(RangeArgs),
    Chareplace(RangeArgs),
    Indentxt(IndentArgs),
    Pdfcompress(PdfCompressArgs),
    Insertimg(InsertImgArgs),
    Addyins,
}

#[derive(Args, Debug)]
pub(in crate::app) struct RangeArgs {
    #[arg(short = 'f', long = "from", default_value_t = 1)]
    pub(in crate::app) from: usize,
    #[arg(short = 't', long = "to", default_value_t = 1)]
    pub(in crate::app) to: usize,
}

#[derive(Args, Debug)]
pub(in crate::app) struct IndentArgs {
    #[arg(short = 'n')]
    pub(in crate::app) n: bool,
    #[arg(short = 'f', long = "from", default_value_t = 1)]
    pub(in crate::app) from: usize,
    #[arg(short = 't', long = "to", default_value_t = 1)]
    pub(in crate::app) to: usize,
}

#[derive(Args, Debug)]
pub(in crate::app) struct PdfCompressArgs {
    #[arg(short = 'd', long = "dir")]
    pub(in crate::app) dir: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub(in crate::app) struct InsertImgArgs {
    #[arg(short = 'i', long = "input")]
    pub(in crate::app) pdf_name: String,
}

#[derive(Subcommand, Debug)]
pub(in crate::app) enum TemplateCommand {
    /// List template packages in a directory.
    List {
        #[arg(default_value = "templates")]
        dir: PathBuf,
    },
    /// Load a template package and print its summary.
    Show { path: PathBuf },
    /// Validate a template package.
    Check { path: PathBuf },
    /// Build and inspect the layout plan generated from a template plate.
    Plan { path: PathBuf },
    /// Derive a draft template package from a scanned page.
    Draft {
        /// Scanned page image (photo or flatbed scan).
        image: PathBuf,
        /// Destination package directory (must be new or empty).
        #[arg(long)]
        out: PathBuf,
        /// Template id (defaults to the output directory name).
        #[arg(long)]
        id: Option<String>,
        /// Human-readable template name.
        #[arg(long)]
        name: Option<String>,
        /// Columns per half-page (required: read it from the page; a vision model can supply it).
        #[arg(long)]
        columns: Option<usize>,
        /// Characters per column (required: read it from the page; a vision model can supply it).
        #[arg(long)]
        rows: Option<usize>,
        /// center strip width in source pixels (defaults to the measured gutter).
        #[arg(long = "center-gap")]
        center_gap: Option<f64>,
        /// Page width in source pixels (defaults to the image width).
        #[arg(long = "page-width")]
        page_width: Option<f64>,
        /// Page height in source pixels (defaults to the image height).
        #[arg(long = "page-height")]
        page_height: Option<f64>,
        #[arg(long)]
        pretty: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(in crate::app) enum ProjectCommand {
    /// Load a project manifest and print its summary.
    Show { path: PathBuf },
    /// Validate a project manifest and report missing referenced paths.
    Check { path: PathBuf },
    /// Build and inspect the project render plan.
    Plan { path: PathBuf },
}

#[derive(Subcommand, Debug)]
pub(in crate::app) enum HarnessCommand {
    /// Inspect a template package as an AI-operable control surface.
    Inspect {
        path: PathBuf,
        #[arg(long)]
        pretty: bool,
    },
    /// Diagnose a rendered sample image.
    Diagnose {
        image: PathBuf,
        /// Use template geometry and scoring rules for structural diagnostics.
        #[arg(long)]
        template: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
    },
    /// Generate a structured patch proposal from a template and rendered sample.
    Suggest {
        template: PathBuf,
        image: PathBuf,
        #[arg(long)]
        pretty: bool,
    },
    /// Calibrate scoring targets from a reference render (a desired look).
    Calibrate {
        /// Template package whose scoring will be written.
        template: PathBuf,
        /// Rendered sample that represents the desired look.
        reference: PathBuf,
        /// Output path (defaults to <template>/scoring.toml).
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long, default_value_t = 0.12)]
        tolerance: f64,
        #[arg(long = "absolute-tolerance", default_value_t = 0.003)]
        absolute_tolerance: f64,
        #[arg(long = "dry-run")]
        dry_run: bool,
        #[arg(long)]
        pretty: bool,
    },
    /// Call an AI provider through the harness adapter.
    Ai {
        #[command(subcommand)]
        command: HarnessAiCommand,
    },
    /// Manage autonomous layout loop runs.
    Loop {
        #[command(subcommand)]
        command: HarnessLoopCommand,
    },
}

#[derive(Subcommand, Debug)]
pub(in crate::app) enum HarnessAiCommand {
    /// Send a small request and return the provider response as JSON.
    Ping {
        #[arg(value_enum)]
        provider: AiProviderArg,
        #[arg(long)]
        model: Option<String>,
        #[arg(
            long,
            default_value = "Reply with exactly: LumaLeaf AI harness online."
        )]
        prompt: String,
        #[arg(long)]
        pretty: bool,
    },
    /// Send an arbitrary prompt or prompt file through an AI provider.
    Complete {
        #[arg(value_enum)]
        provider: AiProviderArg,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, conflicts_with = "prompt_file")]
        prompt: Option<String>,
        #[arg(long = "prompt-file", conflicts_with = "prompt")]
        prompt_file: Option<PathBuf>,
        /// Attach a rendered page image (multimodal providers only).
        #[arg(long)]
        image: Option<PathBuf>,
        /// Write the provider request JSON to this path instead of sending it.
        #[arg(long = "dump-request")]
        dump_request: Option<PathBuf>,
        #[arg(long, default_value_t = 1024)]
        max_tokens: u32,
        #[arg(long)]
        pretty: bool,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(in crate::app) enum AiProviderArg {
    OpenAi,
    Anthropic,
    DeepSeek,
}

#[derive(Subcommand, Debug)]
pub(in crate::app) enum HarnessLoopCommand {
    /// Create a loop run directory and write the initial loop plan.
    Start {
        #[arg(long)]
        template: PathBuf,
        #[arg(long)]
        project: PathBuf,
        #[arg(long, value_enum)]
        provider: Option<AiProviderArg>,
        #[arg(long)]
        model: Option<String>,
        /// Token budget per proposal; full plate.toml proposals need a few thousand.
        #[arg(long, default_value_t = 2048)]
        max_tokens: u32,
        #[arg(long, default_value_t = 0.2)]
        temperature: f64,
        /// Send the rendered sample image to a multimodal provider.
        #[arg(long)]
        vision: bool,
        #[arg(long)]
        sample_image: Option<PathBuf>,
        /// Reference scan shown next to the render when vision is enabled.
        #[arg(long)]
        reference: Option<PathBuf>,
        /// Render the selected book range and evaluate evenly sampled pages.
        #[arg(long)]
        whole_book: bool,
        /// Number of body pages sampled in whole-book mode.
        #[arg(long, default_value_t = 9)]
        sample_pages: usize,
        #[arg(long, default_value_t = 1)]
        from: usize,
        #[arg(long, default_value_t = 1)]
        to: usize,
        #[arg(long)]
        test_pages: Option<usize>,
        #[arg(long, default_value = "target/harness-loop")]
        out: PathBuf,
        #[arg(long, default_value_t = 3)]
        max_iterations: usize,
        #[arg(long)]
        pretty: bool,
    },
    /// Execute the next planned loop iteration.
    Step {
        #[arg(long, default_value = "target/harness-loop/loop.json")]
        run: PathBuf,
        /// Use this proposal JSON instead of calling an AI provider.
        #[arg(long)]
        proposal: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
    },
    /// Execute planned iterations until the loop completes or blocks.
    Run {
        #[arg(long, default_value = "target/harness-loop/loop.json")]
        run: PathBuf,
        #[arg(long)]
        pretty: bool,
    },
    /// Summarize a loop run as Markdown or JSON.
    Report {
        #[arg(long, default_value = "target/harness-loop/loop.json")]
        run: PathBuf,
        /// Write the Markdown report to this path instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
    },
    /// Promote the accepted template of a loop run into a template package.
    Promote {
        #[arg(long, default_value = "target/harness-loop/loop.json")]
        run: PathBuf,
        /// Destination package (defaults to the loop's original template).
        #[arg(long = "to")]
        destination: Option<PathBuf>,
        /// Replace an existing destination after backing it up into .to_delete/.
        #[arg(long)]
        force: bool,
        #[arg(long = "dry-run")]
        dry_run: bool,
        /// Calibrate the promoted template's scoring from the accepted render.
        #[arg(long)]
        calibrate: bool,
        #[arg(long)]
        pretty: bool,
    },
}
