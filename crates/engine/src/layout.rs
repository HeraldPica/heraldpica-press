use crate::utils::fmt_number;
use anyhow::{Result, bail};
use model::plate::{PlateFrameSpec, PlateSpec};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize)]
pub struct LayoutPlan {
    pub page: PagePlan,
    pub safe_area: Rect,
    pub background: Option<BackgroundPlan>,
    pub layers: Vec<LayerPlan>,
    pub frames: Vec<FramePlan>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PagePlan {
    pub width: f64,
    pub height: f64,
    pub unit: String,
    pub bleed: f64,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackgroundPlan {
    pub color: Option<String>,
    pub image: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LayerPlan {
    pub id: String,
    pub kind: String,
    pub rect: Rect,
    pub color: Option<String>,
    pub line_width: Option<f64>,
    pub image: Option<PathBuf>,
    pub opacity: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FramePlan {
    pub id: String,
    pub kind: String,
    pub role: Option<String>,
    pub direction: String,
    /// True when the plate declared `direction` explicitly, so frame text may
    /// follow it (for example a vertically stacked page number).
    pub explicit_direction: bool,
    pub rect: Rect,
    pub grid: Option<GridPlan>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GridPlan {
    pub columns: usize,
    pub rows: usize,
    pub bands: usize,
    pub center_gap: f64,
    pub cell_width: f64,
    pub cell_height: f64,
    pub capacity: usize,
    pub positions: Vec<CellPosition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Face {
    /// Right half of the leaf.
    #[serde(rename = "R")]
    Right,
    /// Left half of the leaf.
    #[serde(rename = "L")]
    Left,
}

impl Face {
    pub fn parse(text: &str) -> Option<Face> {
        match text.to_ascii_uppercase().as_str() {
            "R" | "RIGHT" => Some(Face::Right),
            "L" | "LEFT" => Some(Face::Left),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Face::Right => "R",
            Face::Left => "L",
        }
    }
}

/// Which half of the plate a cell belongs to, decided by its horizontal center.
pub fn face_of_cell(grid: &GridPlan, page_width: f64, cell: usize) -> Option<Face> {
    let position = grid.positions.get(cell)?;
    let center = position.left.x + grid.cell_width / 2.0;
    Some(if center >= page_width / 2.0 {
        Face::Right
    } else {
        Face::Left
    })
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct CellPosition {
    pub index: usize,
    pub column: usize,
    pub row: usize,
    pub left: Point,
    pub right: Point,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BookLayoutSpec {
    pub page_width: f64,
    pub page_height: f64,
    pub margin_top: f64,
    pub margin_bottom: f64,
    pub margin_left: f64,
    pub margin_right: f64,
    pub columns: usize,
    pub rows: usize,
    pub center_gap: f64,
    pub row_offset: f64,
    pub multirows: Option<MultiRowsSpec>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct MultiRowsSpec {
    pub bands: usize,
    pub horizontal_layout: usize,
}

impl LayoutPlan {
    pub fn from_plate(plate: &PlateSpec) -> Result<Self> {
        let page = PagePlan {
            width: plate.page.width,
            height: plate.page.height,
            unit: plate.page.unit.clone(),
            bleed: plate.page.bleed,
        };
        let safe_area = Rect {
            x: plate.safe_area.left,
            y: plate.safe_area.bottom,
            width: plate.page.width - plate.safe_area.left - plate.safe_area.right,
            height: plate.page.height - plate.safe_area.top - plate.safe_area.bottom,
        };
        let background = plate.background.as_ref().map(|background| BackgroundPlan {
            color: background.color.clone(),
            image: background.image.clone(),
        });
        let layers = plate
            .layers
            .iter()
            .map(|layer| LayerPlan {
                id: layer.id.clone(),
                kind: layer.kind.clone(),
                rect: Rect {
                    x: layer.x,
                    y: layer.y,
                    width: layer.width.unwrap_or(0.0),
                    height: layer.height.unwrap_or(0.0),
                },
                color: layer.color.clone(),
                line_width: layer.line_width,
                image: layer.image.clone(),
                opacity: layer.opacity,
            })
            .collect::<Vec<_>>();
        let frames = plate
            .frames
            .iter()
            .map(FramePlan::from_spec)
            .collect::<Result<Vec<_>>>()?;

        Ok(Self {
            page,
            safe_area,
            background,
            layers,
            frames,
        })
    }

    pub fn text_grid(&self) -> Option<&GridPlan> {
        self.frames
            .iter()
            .find(|frame| {
                frame.kind == "text-flow"
                    || frame.role.as_deref().is_some_and(|role| role == "text")
            })
            .and_then(|frame| frame.grid.as_ref())
    }

    pub fn from_book_spec(spec: &BookLayoutSpec) -> Result<Self> {
        spec.validate()?;
        let page = PagePlan {
            width: spec.page_width,
            height: spec.page_height,
            unit: "px".to_string(),
            bleed: 0.0,
        };
        let safe_area = Rect {
            x: spec.margin_left,
            y: spec.margin_bottom,
            width: spec.page_width - spec.margin_left - spec.margin_right,
            height: spec.page_height - spec.margin_top - spec.margin_bottom,
        };
        let grid = build_book_grid(spec, safe_area)?;
        let frames = vec![FramePlan {
            id: "main-text".to_string(),
            kind: "text-flow".to_string(),
            role: Some("text".to_string()),
            direction: "vertical-rtl".to_string(),
            explicit_direction: false,
            rect: safe_area,
            grid: Some(grid),
        }];

        Ok(Self {
            page,
            safe_area,
            background: None,
            layers: Vec::new(),
            frames,
        })
    }

    pub fn summary(&self) -> String {
        let text = self
            .text_grid()
            .map(|grid| {
                format!(
                    ", text grid {}x{} ({} cells)",
                    grid.columns, grid.rows, grid.capacity
                )
            })
            .unwrap_or_default();
        format!(
            "{}x{} {}, {} layer(s), {} frame(s){}",
            fmt_number(self.page.width),
            fmt_number(self.page.height),
            self.page.unit,
            self.layers.len(),
            self.frames.len(),
            text
        )
    }
}

impl BookLayoutSpec {
    fn validate(&self) -> Result<()> {
        require_positive("page_width", self.page_width)?;
        require_positive("page_height", self.page_height)?;
        require_nonnegative("margin_top", self.margin_top)?;
        require_nonnegative("margin_bottom", self.margin_bottom)?;
        require_nonnegative("margin_left", self.margin_left)?;
        require_nonnegative("margin_right", self.margin_right)?;
        if self.margin_left + self.margin_right >= self.page_width {
            bail!("horizontal margins must be smaller than page width");
        }
        if self.margin_top + self.margin_bottom >= self.page_height {
            bail!("vertical margins must be smaller than page height");
        }
        require_positive_usize("columns", self.columns)?;
        require_positive_usize("rows", self.rows)?;
        require_nonnegative("center_gap", self.center_gap)?;
        require_finite("row_offset", self.row_offset)?;
        let safe_width = self.page_width - self.margin_left - self.margin_right;
        if self.center_gap >= safe_width {
            bail!("center_gap must be smaller than safe area width");
        }
        if let Some(multirows) = self.multirows {
            require_positive_usize("multirows.bands", multirows.bands)?;
            if multirows.bands > 1 && self.rows % multirows.bands != 0 {
                bail!("rows must be divisible by multirows.bands");
            }
            if !matches!(multirows.horizontal_layout, 1 | 2) {
                bail!("multirows.horizontal_layout must be 1 or 2");
            }
        }
        Ok(())
    }
}

impl FramePlan {
    fn from_spec(frame: &PlateFrameSpec) -> Result<Self> {
        let direction = frame
            .direction
            .clone()
            .unwrap_or_else(|| "vertical-rtl".to_string());
        let rect = Rect {
            x: frame.x,
            y: frame.y,
            width: frame.width,
            height: frame.height,
        };
        let grid = match (frame.columns, frame.rows) {
            (Some(columns), Some(rows)) => {
                Some(build_grid(frame, rect, &direction, columns, rows)?)
            }
            (None, None) => None,
            _ => bail!(
                "frame {} must define both columns and rows to build a grid",
                frame.id
            ),
        };

        Ok(Self {
            id: frame.id.clone(),
            kind: frame.kind.clone(),
            role: frame.role.clone(),
            direction,
            explicit_direction: frame.direction.is_some(),
            rect,
            grid,
        })
    }
}

fn build_grid(
    frame: &PlateFrameSpec,
    rect: Rect,
    direction: &str,
    columns: usize,
    rows: usize,
) -> Result<GridPlan> {
    let usable_width = rect.width - frame.center_gap;
    if usable_width <= 0.0 {
        bail!("frame {} has no usable grid width", frame.id);
    }
    let cell_width = usable_width / columns as f64;
    let cell_height = rect.height / rows as f64;
    let capacity = columns * rows;
    let mut positions = Vec::with_capacity(capacity);
    match direction {
        "vertical-rtl" => {
            for column in 1..=columns {
                for row in 1..=rows {
                    let gap = if crosses_center_gap(column, columns) {
                        frame.center_gap
                    } else {
                        0.0
                    };
                    let x = rect.x + rect.width - gap - cell_width * column as f64;
                    let y = rect.y + rect.height - cell_height * row as f64 + frame.row_offset;
                    push_position(&mut positions, column, row, cell_width, x, y);
                }
            }
        }
        "vertical-ltr" => {
            for column in 1..=columns {
                for row in 1..=rows {
                    let gap = if crosses_center_gap(column, columns) {
                        frame.center_gap
                    } else {
                        0.0
                    };
                    let x = rect.x + cell_width * (column - 1) as f64 + gap;
                    let y = rect.y + rect.height - cell_height * row as f64 + frame.row_offset;
                    push_position(&mut positions, column, row, cell_width, x, y);
                }
            }
        }
        _ => bail!("frame {} uses unsupported direction: {direction}", frame.id),
    }

    Ok(GridPlan {
        columns,
        rows,
        bands: 1,
        center_gap: frame.center_gap,
        cell_width,
        cell_height,
        capacity,
        positions,
    })
}

fn build_book_grid(spec: &BookLayoutSpec, rect: Rect) -> Result<GridPlan> {
    let usable_width = rect.width - spec.center_gap;
    if usable_width <= 0.0 {
        bail!("book layout has no usable grid width");
    }
    let cell_width = usable_width / spec.columns as f64;
    let full_row_height = rect.height / spec.rows as f64;
    let multirows = spec.multirows.filter(|multirows| multirows.bands > 1);
    let (rows_per_band, bands, positions) = if let Some(multirows) = multirows {
        let rows_per_band = spec.rows / multirows.bands;
        (
            rows_per_band,
            multirows.bands,
            build_multirow_positions(
                spec,
                rect,
                cell_width,
                full_row_height,
                rows_per_band,
                multirows,
            )?,
        )
    } else {
        (
            spec.rows,
            1,
            build_vertical_rtl_positions(
                spec.columns,
                spec.rows,
                1,
                rect,
                spec.center_gap,
                cell_width,
                full_row_height,
                spec.row_offset,
            ),
        )
    };

    Ok(GridPlan {
        columns: spec.columns,
        rows: rows_per_band,
        bands,
        center_gap: spec.center_gap,
        cell_width,
        cell_height: full_row_height,
        capacity: positions.len(),
        positions,
    })
}

fn build_multirow_positions(
    spec: &BookLayoutSpec,
    rect: Rect,
    cell_width: f64,
    cell_height: f64,
    rows_per_band: usize,
    multirows: MultiRowsSpec,
) -> Result<Vec<CellPosition>> {
    match multirows.horizontal_layout {
        1 => Ok(build_vertical_rtl_positions(
            spec.columns,
            rows_per_band,
            multirows.bands,
            rect,
            spec.center_gap,
            cell_width,
            cell_height,
            spec.row_offset,
        )),
        2 => {
            let mut positions = Vec::with_capacity(spec.columns * rows_per_band * multirows.bands);
            for band in 1..=multirows.bands {
                for column in 1..=spec.columns / 2 {
                    for row in 1..=rows_per_band {
                        let x = rtl_x(rect, spec.columns, column, spec.center_gap, cell_width);
                        let y =
                            banded_y(rect, rows_per_band, band, row, cell_height, spec.row_offset);
                        push_position(&mut positions, column, row, cell_width, x, y);
                    }
                }
            }
            for band in 1..=multirows.bands {
                for column in (spec.columns / 2 + 1)..=spec.columns {
                    for row in 1..=rows_per_band {
                        let x = rtl_x(rect, spec.columns, column, spec.center_gap, cell_width);
                        let y =
                            banded_y(rect, rows_per_band, band, row, cell_height, spec.row_offset);
                        push_position(&mut positions, column, row, cell_width, x, y);
                    }
                }
            }
            Ok(positions)
        }
        _ => bail!("multirows.horizontal_layout must be 1 or 2"),
    }
}

fn build_vertical_rtl_positions(
    columns: usize,
    rows: usize,
    bands: usize,
    rect: Rect,
    center_gap: f64,
    cell_width: f64,
    cell_height: f64,
    row_offset: f64,
) -> Vec<CellPosition> {
    let mut positions = Vec::with_capacity(columns * rows * bands);
    for band in 1..=bands {
        for column in 1..=columns {
            for row in 1..=rows {
                let x = rtl_x(rect, columns, column, center_gap, cell_width);
                let y = banded_y(rect, rows, band, row, cell_height, row_offset);
                push_position(&mut positions, column, row, cell_width, x, y);
            }
        }
    }
    positions
}

fn rtl_x(rect: Rect, columns: usize, column: usize, center_gap: f64, cell_width: f64) -> f64 {
    let gap = if crosses_center_gap(column, columns) {
        center_gap
    } else {
        0.0
    };
    rect.x + rect.width - gap - cell_width * column as f64
}

fn banded_y(
    rect: Rect,
    rows_per_band: usize,
    band: usize,
    row: usize,
    cell_height: f64,
    row_offset: f64,
) -> f64 {
    rect.y + rect.height
        - rows_per_band as f64 * (band - 1) as f64 * cell_height
        - cell_height * row as f64
        + row_offset
}

fn crosses_center_gap(column: usize, columns: usize) -> bool {
    columns > 1 && column > columns / 2
}

fn push_position(
    positions: &mut Vec<CellPosition>,
    column: usize,
    row: usize,
    cell_width: f64,
    x: f64,
    y: f64,
) {
    positions.push(CellPosition {
        index: positions.len() + 1,
        column,
        row,
        left: Point { x, y },
        right: Point {
            x: x + cell_width / 2.0,
            y,
        },
    });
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

fn require_finite(name: &str, value: f64) -> Result<()> {
    if !value.is_finite() {
        bail!("{name} must be finite");
    }
    Ok(())
}

fn require_positive_usize(name: &str, value: usize) -> Result<()> {
    if value == 0 {
        bail!("{name} must be positive");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASSIC_PLATE: &str = r##"
[plate]
id = "classic-threadbound"
name = "Classic Threadbound Baseplate"
version = 1

[page]
width = 2480
height = 1860
unit = "px"
bleed = 0

[safe_area]
top = 200
bottom = 50
left = 50
right = 50

[background]
color = "#f7f1e8"

[[frames]]
id = "main-text"
kind = "text-flow"
x = 50
y = 50
width = 2380
height = 1610
role = "text"
direction = "vertical-rtl"
columns = 24
rows = 30
center_gap = 120
"##;

    #[test]
    fn face_of_cell_splits_at_the_page_center() {
        let plate: PlateSpec = toml::from_str(
            r#"
[plate]
id = "t"
name = "T"
version = 1

[page]
width = 400
height = 300

[[frames]]
id = "main-text"
kind = "text-flow"
x = 0
y = 0
width = 400
height = 300
role = "text"
columns = 4
rows = 3
"#,
        )
        .expect("plate");
        let layout = LayoutPlan::from_plate(&plate).expect("layout");
        let grid = layout.text_grid().expect("grid");
        // 4 columns of 3 rows: columns 1-2 are right of center, 3-4 left.
        assert_eq!(face_of_cell(grid, 400.0, 0), Some(Face::Right));
        assert_eq!(face_of_cell(grid, 400.0, 3), Some(Face::Right));
        assert_eq!(face_of_cell(grid, 400.0, 6), Some(Face::Left));
        assert_eq!(face_of_cell(grid, 400.0, 9), Some(Face::Left));
        assert_eq!(face_of_cell(grid, 400.0, 12), None);
    }

    #[test]
    fn builds_classic_vertical_text_grid_from_plate() {
        let plate = toml::from_str::<PlateSpec>(CLASSIC_PLATE).expect("valid plate");
        let plan = LayoutPlan::from_plate(&plate).expect("layout plan");
        let grid = plan.text_grid().expect("text grid");

        assert_eq!(grid.columns, 24);
        assert_eq!(grid.rows, 30);
        assert_eq!(grid.bands, 1);
        assert_eq!(grid.capacity, 720);
        assert_close(grid.cell_width, 94.166_666_666_7);
        assert_close(grid.cell_height, 53.666_666_666_7);
        assert_close(grid.positions[0].left.x, 2335.833_333_333_3);
        assert_close(grid.positions[0].left.y, 1606.333_333_333_3);
        assert_close(grid.positions[0].right.x, 2382.916_666_666_7);
        assert_close(grid.positions[360].left.x, 1085.833_333_333_3);
    }

    #[test]
    fn rejects_unsupported_grid_direction() {
        let mut plate = toml::from_str::<PlateSpec>(CLASSIC_PLATE).expect("valid plate");
        plate.frames[0].direction = Some("horizontal-ltr".to_string());

        assert!(LayoutPlan::from_plate(&plate).is_err());
    }

    #[test]
    fn builds_book_layout_plan_matching_legacy_normal_grid() {
        let spec = classic_book_spec(None);
        let plan = LayoutPlan::from_book_spec(&spec).expect("layout plan");
        let grid = plan.text_grid().expect("text grid");

        assert_eq!(grid.columns, 24);
        assert_eq!(grid.rows, 30);
        assert_eq!(grid.bands, 1);
        assert_eq!(grid.capacity, 720);
        assert_close(grid.cell_width, 94.166_666_666_7);
        assert_close(grid.cell_height, 53.666_666_666_7);
        assert_close(grid.positions[0].left.x, 2335.833_333_333_3);
        assert_close(grid.positions[0].left.y, 1606.333_333_333_3);
        assert_close(grid.positions[360].left.x, 1085.833_333_333_3);
    }

    #[test]
    fn builds_book_layout_plan_matching_legacy_multirow_grid() {
        let spec = classic_book_spec(Some(MultiRowsSpec {
            bands: 2,
            horizontal_layout: 1,
        }));
        let plan = LayoutPlan::from_book_spec(&spec).expect("layout plan");
        let grid = plan.text_grid().expect("text grid");

        assert_eq!(grid.columns, 24);
        assert_eq!(grid.rows, 15);
        assert_eq!(grid.bands, 2);
        assert_eq!(grid.capacity, 720);
        assert_close(grid.cell_height, 53.666_666_666_7);
        assert_close(grid.positions[0].left.x, 2335.833_333_333_3);
        assert_close(grid.positions[0].left.y, 1606.333_333_333_3);
        assert_close(grid.positions[360].left.x, 2335.833_333_333_3);
        assert_close(grid.positions[360].left.y, 801.333_333_333_3);
    }

    #[test]
    fn repository_templates_load_and_validate() {
        let template_root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&template_root).expect("templates directory") {
            let path = entry.expect("template entry").path();
            if !path.join("template.toml").is_file() {
                continue;
            }
            let package = model::template_package::TemplatePackage::load(&path)
                .unwrap_or_else(|err| panic!("{}: {err:#}", path.display()));
            package
                .validate_package()
                .unwrap_or_else(|err| panic!("{}: {err:#}", path.display()));
            found.push(path.file_name().unwrap().to_string_lossy().to_string());
        }
        assert!(found.iter().any(|name| name == "classic-threadbound"));
        assert!(found.iter().any(|name| name == "shuowen-jichuan"));
    }

    #[test]
    fn repository_shuowen_plate_matches_contribution() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/shuowen-jichuan");
        let package = model::template_package::TemplatePackage::load(&root)
            .expect("shuowen template package");
        let warnings = package.validate_package().expect("template validates");
        assert!(warnings.is_empty(), "template warnings: {warnings:?}");
        let plate = package.plate.as_ref().expect("plate");
        let plan = LayoutPlan::from_plate(plate).expect("layout plan");
        let grid = plan.text_grid().expect("text grid");

        assert_eq!(grid.columns, 24);
        assert_eq!(grid.rows, 20);
        assert_eq!(grid.capacity, 480);
        assert_close(grid.cell_width, 218.0);
        assert_close(grid.cell_height, 174.5);
        assert_close(grid.center_gap, 260.0);
        assert_close(plan.page.width / plan.page.height, 5944.0 / 5422.0);
        assert_close(plan.safe_area.x, 226.0);
        assert_close(plan.safe_area.y, 666.0);
        assert_close(plan.safe_area.width, 5492.0);
        assert_close(plan.safe_area.height, 3490.0);

        // The title and page number frames have to sit inside the center strip (2842..3102).
        for role in ["title", "pager"] {
            let frame = plan
                .frames
                .iter()
                .find(|frame| frame.role.as_deref() == Some(role))
                .unwrap_or_else(|| panic!("missing {role} frame"));
            assert!(frame.rect.x >= 2842.0 - 0.0001);
            assert!(frame.rect.x + frame.rect.width <= 3102.0 + 0.0001);
        }
    }

    fn classic_book_spec(multirows: Option<MultiRowsSpec>) -> BookLayoutSpec {
        BookLayoutSpec {
            page_width: 2480.0,
            page_height: 1860.0,
            margin_top: 200.0,
            margin_bottom: 50.0,
            margin_left: 50.0,
            margin_right: 50.0,
            columns: 24,
            rows: 30,
            center_gap: 120.0,
            row_offset: 0.0,
            multirows,
        }
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 0.0001,
            "expected {expected}, got {actual}"
        );
    }
}
