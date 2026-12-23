use std::cell::{Cell, RefCell};
use std::rc::Rc;

use opencode_feature_terminal_surface::{
    PaintedTheme, TerminalSurfaceHost, grid,
    input::{DispatchCtx, DispatchMode, KeyOutcome, Preedit},
    paste::{self, Paste},
    theme_from_pal,
};
use opencode_i18n::t;
use opencode_ui::{
    focus::FocusExt,
    keycap::{self, Size, Tone},
    palette::Pal,
    style::{UI_MED, UI_SMALL},
};
use rune::{El, Ime, Key, KeyEvent, Tx, WheelEvent, col, icon, row, spacer, text};
use terminal::{CapturePhase, GhosttyKey, KeyInput, ScrollOp, TerminalSession};

use super::{
    Event, FOCUS, State, TERMINALS, current, finish, labels, machine::Input, session, transition,
};
use crate::{App, status_toast};

#[derive(Default)]
pub(super) struct Surface {
    identity: Rc<()>,
    theme: Cell<Option<PaintedTheme>>,
    scroll: Cell<f32>,
    preedit: RefCell<Option<Preedit>>,
}

impl Surface {
    pub(super) fn new(theme: Option<PaintedTheme>) -> Self {
        Self {
            theme: Cell::new(theme),
            ..Self::default()
        }
    }
}

pub(crate) fn stamp(app: &App) -> Option<(u64, usize, u32)> {
    let owned = app
        .kernel
        .slots
        .try_untracked(&TERMINALS)?
        .iter()
        .find(|t| t.current(app))?;
    Some((
        app.kernel.slots.version(&TERMINALS),
        Rc::as_ptr(&owned.surface.identity).addr(),
        width().to_bits(),
    ))
}

fn width() -> f32 {
    rune::memo::layout_with(FOCUS, |r| r[2]).unwrap_or_else(|| session_view::style::dock_w() - 28.0)
}

pub(crate) fn face(app: &App, p: &Pal) -> Option<Vec<El>> {
    // Like packages/desktop/features/terminal-surface/src/side_ops.rs, use the
    // resolved window appearance. The composer can precede the first terminal tab.
    let painted = PaintedTheme {
        dark: p.dark,
        theme: p.theme,
        generation: p.generation,
    };
    app.kernel
        .slots
        .untracked(&super::COMPOSER_THEME)
        .set(Some(painted));
    let t = current(app)?;
    let (screen, ch, hint, phase) = match &t.state {
        State::Opening(_, _) => (
            col().w_full().h(180.0).center().child(
                text(t!("rune.inlineTerminal.opening"))
                    .font(UI_MED)
                    .color(p.faint),
            ),
            18.0,
            None,
            None,
        ),
        State::Attached(pty, _) => {
            let session = pty.session();
            if t.surface.theme.replace(Some(painted)) != Some(painted) {
                session.set_theme(theme_from_pal(p));
            }
            let phase = session.capture_phase();
            let hint = match phase {
                CapturePhase::Running | CapturePhase::Awaiting => {
                    Some(t!("rune.inlineTerminal.running"))
                }
                CapturePhase::Unknown => Some(t!("rune.inlineTerminal.unknown")),
                CapturePhase::Review => Some(t!("rune.inlineTerminal.review")),
                CapturePhase::Rejected => Some(t!("rune.inlineTerminal.inputBusy")),
                CapturePhase::Full => Some(t!("rune.inlineTerminal.full")),
                CapturePhase::Prompt => None,
            };
            let (screen, ch) = grid::inline::screen(
                app,
                session,
                p,
                width(),
                session_view::scroller::device_scale(),
                t.surface.preedit.borrow().as_ref(),
            );
            (screen, ch, hint, Some(phase))
        }
        _ => return None,
    };
    let hint = if matches!(
        t.state,
        State::Opening(_, Input::RejectLine) | State::Attached(_, Input::RejectLine)
    ) {
        Some(t!("rune.inlineTerminal.discard"))
    } else {
        hint
    };
    let (shell, cwd) = labels(app).unwrap_or((t!("rune.inlineTerminal.open"), &t.cwd));
    let header = row()
        .w_full()
        .h(32.0)
        .center_y()
        .gap(7.0)
        .child(icon(&grid::TERMINAL_ICON, 16.0).color(p.icon_muted))
        .child(text(shell.to_owned()).font(UI_MED).color(p.text))
        .child(text("·").font(UI_SMALL).color(p.faint))
        .child(
            text(app.tilde(&t.server, cwd))
                .font(UI_SMALL)
                .color(p.muted)
                .truncate_fade()
                .shrink(),
        );
    let viewport = screen
        .key(FOCUS)
        .focusable(true)
        .no_focus_ring()
        .label_static(t!("rune.inlineTerminal.open"))
        .on_key(key)
        .on_key_up(key_up)
        .on_press(|_: &mut App, tx: &mut Tx| tx.focus(FOCUS, false))
        .on_wheel(move |app: &mut App, ev: WheelEvent, tx: &mut Tx| scroll(app, ev, ch, tx));
    let enabled = !matches!(phase, Some(CapturePhase::Running | CapturePhase::Awaiting));
    let label = t!("rune.inlineTerminal.return");
    let back = row()
        .key("inline-terminal-return")
        .role("button")
        .label_static(label)
        .h(26.0)
        .px(6.0)
        .gap(6.0)
        .center_y()
        .radius(5.0)
        .focus_inset(p)
        .child(
            text(label)
                .font(UI_MED)
                .color(if enabled { p.muted } else { p.faint }),
        )
        .children(
            (enabled && phase != Some(CapturePhase::Unknown))
                .then(|| keycap::chord(p, [t!("common.key.esc")], Size::Sm, Tone::Row)),
        );
    let back = if enabled {
        back.hover(p.hover).press(p.pressed).on_press(finish)
    } else {
        back.disabled(true)
    };
    let footer = row()
        .w_full()
        .min_h(32.0)
        .gap(8.0)
        .center_y()
        .children(hint.map(|s| text(s).font(UI_SMALL).color(p.faint).shrink()))
        .child(spacer())
        .child(back);
    Some(vec![
        col()
            .w_full()
            .px(14.0)
            .py(6.0)
            .gap(4.0)
            .child(header)
            .child(viewport)
            .child(footer),
    ])
}

fn reject_line(app: &mut App, enter: bool, tx: &mut Tx) {
    let Some(i) = app
        .kernel
        .slots
        .get(&TERMINALS)
        .iter()
        .position(|t| t.current(app))
    else {
        return;
    };
    transition(
        app,
        i,
        if enter {
            Event::DiscardLine
        } else {
            Event::EarlyInput
        },
    );
    if enter {
        status_toast::say(app, t!("rune.inlineTerminal.discarded"), "");
    }
    tx.instant();
}

fn key(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if crate::keys::covers_input(app) || !app.allows_terminal_input() {
        return false;
    }
    let Some(t) = current(app) else {
        return false;
    };
    let escape = crate::keys::is_bare_escape(ev, tx);
    let State::Attached(pty, Input::Clear) = &t.state else {
        if escape {
            finish(app, tx);
            return true;
        }
        // Navigation (including Alt+Down) remains live while a remote PTY opens.
        if ev.key != Key::Enter && crate::keymap::takes_from_pane(ev, tx) {
            return false;
        }
        reject_line(app, ev.key == Key::Enter, tx);
        return true;
    };
    let phase = pty.session().capture_phase();
    if escape && phase.can_escape() {
        finish(app, tx);
        return true;
    }
    if phase.frozen() {
        return ev.key == Key::Enter || !crate::keymap::takes_from_pane(ev, tx);
    }
    if let Key::Text(s) = &ev.key
        && !TerminalSession::input_fits(s.len())
    {
        pty.session().reject_input();
        tx.instant();
        return true;
    }
    let ctx = DispatchCtx {
        viewport_rows: pty.session().peek().rows,
        option_meta: app.terminal_option_meta(),
        plugin_takes_chord: false,
        mode: if ev.key == Key::Enter && ev.mods != rune::Mods::SHIFT {
            DispatchMode::ForceTerminal
        } else {
            DispatchMode::Standard
        },
        ctrl_latched: false,
    };
    let outcome = pty.key(ev, ctx, tx);
    if pty.session().capture_phase() != phase {
        app.kernel.slots.touch(&TERMINALS);
        tx.instant();
    }
    match outcome {
        KeyOutcome::Ignored | KeyOutcome::OpenFind => false,
        KeyOutcome::Paste => {
            let target = Rc::clone(&t.surface.identity);
            tx.read_clipboard(move |app: &mut App, content, tx| {
                if current(app).is_some_and(|t| Rc::ptr_eq(&target, &t.surface.identity)) {
                    paste_text(app, content.text(), tx);
                }
            });
            true
        }
        _ => true,
    }
}

fn key_up(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(t) = current(app) else { return false };
    let State::Attached(pty, Input::Clear) = &t.state else { return false };
    if tx.focused() != Some(FOCUS) || app.is_window_blurred() || crate::keys::covers_input(app)
        || !app.allows_terminal_input() || pty.session().capture_phase().frozen()
    {
        pty.clear_held_keys();
        return false;
    }
    pty.key_up(ev, app.terminal_option_meta(), tx)
}

fn paste_text(app: &mut App, text: &str, tx: &mut Tx) {
    if text.is_empty() || tx.focused() != Some(FOCUS) || !app.allows_terminal_input() {
        return;
    }
    let Some(pty) = session(app) else {
        return;
    };
    if pty.capture_phase().frozen() {
        return;
    }
    if !TerminalSession::input_fits(text.len()) {
        pty.reject_input();
        tx.instant();
        return;
    }
    match paste::judge(text, pty.snapshot().bracketed_paste) {
        Paste::Send(value) => {
            if !pty.try_paste(value) {
                tx.instant();
            }
        }
        Paste::Ask => {
            pty.reject_input();
            status_toast::say(app, t!("rune.inlineTerminal.paste"), "");
            tx.instant();
        }
    }
}

pub(crate) fn ime(app: &mut App, ime: &Ime, tx: &mut Tx) -> bool {
    if tx.focused() != Some(FOCUS) || !app.allows_terminal_input() || crate::keys::covers_input(app)
    {
        return false;
    }
    let Some(t) = current(app) else {
        return false;
    };
    let State::Attached(pty, Input::Clear) = &t.state else {
        if let Ime::Commit(text) = ime
            && !text.is_empty()
        {
            reject_line(app, matches!(text.as_str(), "\r" | "\n" | "\r\n"), tx);
        }
        return true;
    };
    if pty.session().capture_phase().frozen() {
        return true;
    }
    let mut preedit = t.surface.preedit.borrow_mut();
    match ime {
        Ime::Preedit(text, cursor, ..) => {
            *preedit = (!text.is_empty()).then(|| Preedit {
                text: text.clone(),
                cursor: *cursor,
            });
        }
        Ime::Commit(_) | Ime::Disabled => *preedit = None,
        _ => return false,
    }
    drop(preedit);
    app.kernel.slots.touch(&TERMINALS);
    if let Ime::Commit(text) = ime {
        if !TerminalSession::input_fits(text.len()) {
            pty.session().reject_input();
        } else if text.chars().any(char::is_control) {
            paste_text(app, text, tx);
        } else {
            pty.session().write_bytes(text.as_bytes().to_vec());
        }
    }
    tx.instant();
    true
}

fn scroll(app: &App, ev: WheelEvent, ch: f32, tx: &mut Tx) -> bool {
    let Some(t) = current(app) else {
        return false;
    };
    let State::Attached(pty, Input::Clear) = &t.state else {
        return true;
    };
    let step = if ev.precise { ch } else { ch * 0.5 };
    let pixels = t.surface.scroll.get() + ev.dy;
    let lines = (pixels / step) as isize;
    t.surface.scroll.set(pixels - lines as f32 * step);
    if pty.session().peek().alt_screen {
        let arrow = if lines > 0 {
            GhosttyKey::ArrowUp
        } else {
            GhosttyKey::ArrowDown
        };
        for _ in 0..lines.unsigned_abs().min(50) {
            pty.session().send_key(KeyInput::press(arrow));
        }
    } else if lines != 0 {
        pty.session().scroll(ScrollOp::Delta(-lines));
    }
    tx.instant();
    true
}
