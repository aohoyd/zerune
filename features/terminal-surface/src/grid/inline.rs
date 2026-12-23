//! A small Ghostty viewport outside the tab strip. Use the same cell renderer
//! without retaining rows under a tab ID after the draft releases its PTY.

use std::rc::Rc;

use opencode_ui::palette::Pal;
use rune::{El, el};
use terminal::TerminalSession;

use super::{PAD_X, PAD_Y, compute_pane_layout, paint, rows};
use crate::{TerminalSurfaceHost, input::Preedit};

pub fn screen(
    host: &dyn TerminalSurfaceHost,
    session: &TerminalSession,
    p: &Pal,
    width: f32,
    scale: f32,
    preedit: Option<&Preedit>,
) -> (El, f32) {
    let layout = compute_pane_layout(host, (width + 2.0 * PAD_X, 180.0 + 2.0 * PAD_Y), scale);
    let snap = session.snapshot();
    let (cw, ch) = (layout.cell_w, layout.cell_h);
    if (snap.cols, snap.rows) != (layout.fit_cols, layout.fit_rows) {
        session.resize(layout.fit_cols, layout.fit_rows, layout.cw_px, layout.ch_px);
    }
    let rows = snap
        .screen_rows
        .iter()
        .map(|row| Rc::new(rows::grid_row(row, p, cw, ch, scale, layout.style).0))
        .collect();
    let mut grid = rune::grid(snap.cols, cw, ch, rows)
        .w(f32::from(snap.cols) * cw)
        .h(f32::from(snap.rows) * ch);
    let mut canvas = el()
        .w_full()
        .h(f32::from(layout.fit_rows) * ch)
        .clip_soft(0.0);
    if snap.cursor.visible && snap.cursor.in_viewport {
        grid = grid.grid_caret(snap.cursor.col, snap.cursor.row);
        canvas = canvas
            .child(grid)
            .child(paint::render_cursor(p, &snap, cw, ch, 0, true, true));
    } else {
        canvas = canvas.child(grid);
    }
    if !snap.cursor.password_input {
        let x = f32::from(snap.cursor.col) * cw;
        let y = f32::from(snap.cursor.row) * ch;
        canvas =
            canvas
                .child(
                    el().absolute(x, y)
                        .size(cw, ch)
                        .a11y_hidden()
                        .ime_cursor()
                        // Same input purpose as packages/desktop/features/terminal-surface/src/grid/shell.rs.
                        .ime_purpose(rune::ImePurpose::Terminal)
                        .ime_option_as_alt(host.terminal_option_meta()),
                )
                .children(preedit.map(|ime| {
                    paint::render_preedit(ime, &snap, (x, y), ch, width, cw, layout.style)
                }));
    }
    (canvas, ch)
}
