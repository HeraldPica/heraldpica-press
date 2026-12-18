//! Fixed-point layout units (`mu`).
//!
//! `1 mu = 1/1000` of a layout unit (the `px` used by templates). The kernel
//! renders from `f64` px today; this module produces the integer projection so
//! agents and future renderers share exact, drift-free geometry.
//!
//! Conversion at the boundary is round-half-away-from-zero:
//! `mu = round(unit * 1000)`.
use serde::Serialize;

pub const MU_PER_UNIT: i64 = 1000;

/// Convert a layout-unit value to `mu`.
pub fn to_mu(value: f64) -> i64 {
    (value * MU_PER_UNIT as f64).round() as i64
}

/// Convert `mu` back to layout units.
pub fn from_mu(mu: i64) -> f64 {
    mu as f64 / MU_PER_UNIT as f64
}

/// Split `length` mu into `parts` integers using the full coverage rule:
/// `base = length / parts`, `rem = length % parts`, and part `i` (0-based,
/// writing order) is `base + (i < rem ? 1 : 0)`.
///
/// The order is part of the contract: the first `rem` parts get the extra mu.
pub fn tile(length: i64, parts: usize) -> Vec<i64> {
    if parts == 0 {
        return Vec::new();
    }
    let parts_i = parts as i64;
    let base = length / parts_i;
    let rem = length % parts_i;
    (0..parts)
        .map(|index| base + i64::from((index as i64) < rem))
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct MuSize {
    pub width: i64,
    pub height: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MuPoint {
    pub x: i64,
    pub y: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MuRect {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

/// Integer grid projection: per-column widths and per-row heights, following
/// the full coverage rule for their remainder.
#[derive(Debug, Clone, Serialize)]
pub struct MuGrid {
    pub columns: usize,
    pub rows: usize,
    pub center_gap: i64,
    pub cell_widths: Vec<i64>,
    pub cell_heights: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MuFrame {
    pub id: String,
    pub rect: MuRect,
    pub grid: Option<MuGrid>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MuPlan {
    pub schema_version: u32,
    /// `1 mu = 1/1000` layout unit.
    pub unit: i64,
    pub page: MuSize,
    pub frames: Vec<MuFrame>,
}

pub const MU_SCHEMA_VERSION: u32 = 1;

/// SHA-256 over the canonical JSON of a `MuPlan`, prefixed with `sha256:`.
///
/// The projection is all-integer and its field order is fixed by the struct, so
/// this hash is stable across machines and runs.
pub fn mu_hash(plan: &MuPlan) -> String {
    let json = serde_json::to_string(plan).expect("mu plan serializes");
    format!("sha256:{}", sha256_hex(json.as_bytes()))
}

/// Plain SHA-256 (FIPS 180-4), used to avoid a dependency just for the hash.
fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let mut message = input.to_vec();
    let bit_length = (input.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_length.to_be_bytes());

    for chunk in message.chunks(64) {
        let mut words = [0u32; 64];
        for (index, word) in words.iter_mut().take(16).enumerate() {
            *word = u32::from_be_bytes([
                chunk[4 * index],
                chunk[4 * index + 1],
                chunk[4 * index + 2],
                chunk[4 * index + 3],
            ]);
        }
        for index in 16..64 {
            let s0 = words[index - 15].rotate_right(7)
                ^ words[index - 15].rotate_right(18)
                ^ (words[index - 15] >> 3);
            let s1 = words[index - 2].rotate_right(17)
                ^ words[index - 2].rotate_right(19)
                ^ (words[index - 2] >> 10);
            words[index] = words[index - 16]
                .wrapping_add(s0)
                .wrapping_add(words[index - 7])
                .wrapping_add(s1);
        }

        let mut a = state[0];
        let mut b = state[1];
        let mut c = state[2];
        let mut d = state[3];
        let mut e = state[4];
        let mut f = state[5];
        let mut g = state[6];
        let mut h = state[7];

        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[index])
                .wrapping_add(words[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    state
        .iter()
        .map(|word| format!("{word:08x}"))
        .collect::<String>()
}

/// Project a layout plan onto integer `mu` coordinates.
pub fn mu_plan(layout: &crate::layout::LayoutPlan) -> MuPlan {
    let frames = layout
        .frames
        .iter()
        .map(|frame| MuFrame {
            id: frame.id.clone(),
            rect: MuRect {
                x: to_mu(frame.rect.x),
                y: to_mu(frame.rect.y),
                width: to_mu(frame.rect.width),
                height: to_mu(frame.rect.height),
            },
            grid: frame.grid.as_ref().map(|grid| {
                let usable_width =
                    to_mu(frame.rect.width) - to_mu(grid.center_gap);
                let cell_heights = tile(to_mu(frame.rect.height), grid.rows);
                MuGrid {
                    columns: grid.columns,
                    rows: grid.rows,
                    center_gap: to_mu(grid.center_gap),
                    cell_widths: tile(usable_width.max(0), grid.columns),
                    cell_heights,
                }
            }),
        })
        .collect();

    MuPlan {
        schema_version: MU_SCHEMA_VERSION,
        unit: MU_PER_UNIT,
        page: MuSize {
            width: to_mu(layout.page.width),
            height: to_mu(layout.page.height),
        },
        frames,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn mu_hash_is_stable_and_prefixed() {
        use crate::layout::LayoutPlan;
        use model::plate::PlateSpec;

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
columns = 3
rows = 2
"#,
        )
        .expect("plate");
        let layout = LayoutPlan::from_plate(&plate).expect("layout");
        let mu = mu_plan(&layout);
        let first = mu_hash(&mu);
        assert!(first.starts_with("sha256:"), "{first}");
        assert_eq!(first, mu_hash(&mu_plan(&layout)));
        assert_ne!(first, format!("sha256:{}", "0".repeat(64)));
    }

    #[test]
    fn converts_at_mu_resolution() {
        assert_eq!(to_mu(174.5), 174_500);
        assert_eq!(to_mu(0.0), 0);
        assert_eq!(from_mu(174_500), 174.5);
        assert!((from_mu(to_mu(103.333)) - 103.333).abs() < 0.001);
    }

    #[test]
    fn tiles_exact_divisions() {
        assert_eq!(tile(3_490_000, 20), vec![174_500; 20]);
    }

    #[test]
    fn tiles_put_the_remainder_on_the_first_parts() {
        let parts = tile(1000, 3);
        assert_eq!(parts, vec![334, 333, 333]);
        assert_eq!(parts.iter().sum::<i64>(), 1000);

        let parts = tile(7, 4);
        assert_eq!(parts, vec![2, 2, 2, 1]);
        assert_eq!(parts.iter().sum::<i64>(), 7);
    }

    #[test]
    fn tile_handles_zero_and_empty() {
        assert!(tile(1000, 0).is_empty());
        assert_eq!(tile(0, 3), vec![0, 0, 0]);
    }

    #[test]
    fn projects_page_and_frame_rects() {
        use crate::layout::LayoutPlan;
        use model::plate::PlateSpec;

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
x = 10
y = 20
width = 400
height = 300
role = "text"
columns = 3
rows = 2
"#,
        )
        .expect("plate");
        let layout = LayoutPlan::from_plate(&plate).expect("layout");
        let mu = mu_plan(&layout);
        assert_eq!(mu.unit, 1000);
        assert_eq!(mu.page.width, 400_000);
        assert_eq!(mu.page.height, 300_000);
        assert_eq!(mu.frames.len(), 1);
        assert_eq!(mu.frames[0].rect.x, 10_000);
        let grid = mu.frames[0].grid.as_ref().expect("grid");
        assert_eq!(grid.cell_heights.iter().sum::<i64>(), 300_000);
        assert_eq!(grid.cell_widths.len(), 3);
        // 400 px over 3 columns: 133333, 133333, 133334? The rule puts the
        // remainder on the first parts, so 133334, 133333, 133333.
        assert_eq!(grid.cell_widths.iter().sum::<i64>(), 400_000);
        assert_eq!(grid.cell_widths[0], grid.cell_widths[1] + 1);
    }
}
