//! Zerune on the six-unit square grid of the official UI logo (packages/ui/src/components/logo.tsx).

pub const COLS: f64 = 58.0;
pub const ROWS: f64 = 14.0;
pub(crate) const PIN_UNITS: u8 = 3;
pub const W: f64 = COLS * PIN_UNITS as f64;
pub(crate) const H: f64 = ROWS * PIN_UNITS as f64;
pub(crate) const OFFICIAL_WIDTH: f64 = 234.0;

const LETTER_PITCH: u8 = 30;
pub(crate) const LETTER_COUNT: usize = 6;
pub(crate) const LAST_LETTER: usize = LETTER_COUNT - 1;

/// Each letter's bottom-centre pivot.
pub const LETTER_CX: [f64; LETTER_COUNT] = [12.0, 42.0, 72.0, 102.0, 132.0, 162.0];
pub const GROUND: f64 = 36.0;
pub const HOLE: [f64; 2] = [LETTER_CX[LAST_LETTER], 15.0];
pub const REST: [f64; 2] = [HOLE[0], 21.0];
pub const HOME: f64 = W + 12.0;
pub(crate) const HOP_X: f64 = W - 1.0;
pub(crate) const HIDDEN_GRIP: [f64; 4] = [153.0, 8.0, 18.0, 14.0];
pub(crate) const IDLE_GRIP: [f64; 4] = [W, 18.0, 24.0, 24.0];

pub(crate) const WAVE_SPAN: f64 = COLS - 2.0;
pub(crate) const STARTER_COL: f64 = (PIN_SLOT[0] / PIN_UNITS as f64).floor();
pub(crate) const STARTER_ROW: f64 = (PIN_SLOT[1] / PIN_UNITS as f64).floor();
pub(crate) const SNAP_COL: f64 = LAST_LETTER as f64 * LETTER_PITCH as f64 / PIN_UNITS as f64;
pub const PIN_SLOT: [f64; 2] = [166.5, 10.5];
const SLOT_PIN_SIZE: f64 = 3.8;
pub(crate) const NOTCH: [f64; 4] = [164.6, 8.6, SLOT_PIN_SIZE, SLOT_PIN_SIZE];
pub(crate) const SLOT_PIN: [f64; 4] = [-1.9, -1.9, SLOT_PIN_SIZE, SLOT_PIN_SIZE];

/// Each rectangle is (x, y, width, height, counter shadow) in logo units.
pub(crate) const RECTS: &[(u8, u8, u8, u8, bool)] = &[
    // z
    (0, 6, 24, 6, false), (18, 12, 6, 6, false), (6, 18, 12, 6, false),
    (0, 24, 6, 6, false), (0, 30, 24, 6, false), (6, 24, 18, 6, true),
    // e
    (30, 6, 24, 6, false), (30, 12, 6, 24, false), (48, 12, 6, 12, false),
    (36, 18, 12, 6, false), (36, 30, 18, 6, false), (36, 24, 18, 6, true),
    // r
    (60, 6, 6, 30, false), (66, 12, 6, 6, false), (72, 6, 12, 6, false),
    // u
    (90, 6, 6, 24, false), (108, 6, 6, 30, false), (96, 30, 12, 6, false),
    (96, 18, 12, 12, true),
    // n
    (120, 6, 18, 6, false), (120, 12, 6, 24, false), (138, 12, 6, 24, false),
    (126, 18, 12, 18, true),
    // e
    (150, 6, 24, 6, false), (150, 12, 6, 24, false), (168, 12, 6, 12, false),
    (156, 18, 12, 6, false), (156, 30, 18, 6, false), (156, 24, 18, 6, true),
];

pub(crate) fn letter_at(x: u8) -> usize {
    usize::from(x / LETTER_PITCH)
}

/// Pin columns, rows, and palette levels in reveal order.
pub(crate) fn pins() -> impl Iterator<Item = (u8, u8, u8)> {
    let mut grid = [[0; COLS as usize]; ROWS as usize];
    for &(x, y, w, h, shadow) in RECTS {
        let level = if shadow { 1 } else if letter_at(x) < LETTER_COUNT / 2 { 2 } else { 3 };
        for row in &mut grid[usize::from(y / PIN_UNITS)..usize::from((y + h) / PIN_UNITS)] {
            row[usize::from(x / PIN_UNITS)..usize::from((x + w) / PIN_UNITS)].fill(level);
        }
    }
    grid.into_iter().enumerate().flat_map(|(r, row)| {
        row.into_iter().enumerate()
            .filter(|&(_, level)| level != 0)
            .map(move |(c, level)| (c as u8, r as u8, level))
    })
}

/// Fit the pin grid at whole-point pitch with its origin rounded in the panel.
pub(crate) fn fit([x, y, w, h]: [f64; 4]) -> (f64, f64, f64) {
    let pitch = (w / COLS).round().max(f64::from(PIN_UNITS));
    let x = (x + (w - pitch * COLS) / 2.0).round();
    let y = (y + (h - pitch * ROWS) / 2.0).round();
    (x, y, pitch)
}
