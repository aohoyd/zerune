//! Settings → Extensions → MCP. The local settings connection is independent of
//! the selected server. Its lifetime follows this tab, including pop-out windows.
use super::connection::{self, Connection};
use crate::App;
use crate::settings::{
    SETTINGS_PAGES,
    pages::{ExtensionsTab, Page},
};
use opencode_kernel::{KernelBuilder, Slot};
use opencode_ui::palette::{Pal, kit};
use opencode_ui::style::{UI, UI_MED};
use rune::{El, Tx, col, row, rule, text};
use rune_kit::{ButtonVariant, ControlSize};
use serde_json::{Value, json};

static PANEL: Slot<State> = Slot::new();

pub(super) fn register(b: &mut KernelBuilder<App>) {
    b.register_slot(&PANEL);
    b.schedule(
        crate::tick::stage::REACT_STATUS,
        "settings.agent_integrations",
        |s, _, tx| poll(s, tx),
    );
}

struct Panel {
    link: Connection,
    data: Value,
}

#[derive(Default)]
enum State {
    #[default]
    Hidden,
    Loading(Box<Panel>),
    Ready(Box<Panel>),
    Saving(Box<Panel>),
    Failed(String),
}

enum Event {
    Open,
    Connected(Box<Connection>),
    Update(Value),
    Request(Value),
    Fail(String),
    Close,
}

enum Effect {
    None,
    Connect,
    Send(Value),
}

impl State {
    fn panel(&self) -> Option<&Panel> {
        match self {
            Self::Loading(panel) | Self::Ready(panel) | Self::Saving(panel) => Some(panel),
            Self::Hidden | Self::Failed(_) => None,
        }
    }

    fn step(&mut self, event: Event) -> Effect {
        match event {
            Event::Open => return Effect::Connect,
            Event::Connected(link) => {
                *self = Self::Loading(Box::new(Panel {
                    link: *link,
                    data: Value::Null,
                }))
            }
            Event::Close => *self = Self::Hidden,
            Event::Fail(message) => *self = Self::Failed(message),
            Event::Request(request) if matches!(self, Self::Ready(_)) => {
                if let Self::Ready(panel) = std::mem::take(self) {
                    *self = Self::Saving(panel);
                    return Effect::Send(request);
                }
            }
            Event::Request(_) => {}
            Event::Update(data) if data["disconnected"] == true => {
                *self =
                    Self::Failed("Agent engine disconnected. Check the installed version.".into());
            }
            Event::Update(data) if data.get("mode").is_some() => {
                if let Self::Loading(mut panel) | Self::Ready(mut panel) | Self::Saving(mut panel) =
                    std::mem::take(self)
                {
                    panel.data = data;
                    *self = Self::Ready(panel);
                }
            }
            Event::Update(mut data) => {
                if let Self::Ready(panel) | Self::Saving(panel) = self {
                    panel.data["live"] = data["live"].take();
                }
            }
        }
        Effect::None
    }
}

fn connect(s: &App) -> Result<Connection, String> {
    let exe = connection::executable().ok_or("Agent engine unavailable")?;
    let db = connection::database().ok_or("Agent data directory unavailable")?;
    let mut command = std::process::Command::new(exe);
    command.arg("mcp-settings").arg(db);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x08000000);
    connection::connect(command, Default::default(), (*s.waker).clone())
}

fn dispatch(s: &mut App, event: Event) {
    let result = match s.kernel.slots.get_mut(&PANEL).step(event) {
        Effect::None => return,
        Effect::Connect => connect(s).map(Box::new).map(Event::Connected),
        Effect::Send(request) => {
            let Some(panel) = s.kernel.slots.untracked(&PANEL).panel() else {
                return;
            };
            if let Err(e) = panel.link.send(request, None) {
                dispatch(s, Event::Fail(e));
            }
            return;
        }
    };
    dispatch(s, result.unwrap_or_else(Event::Fail));
}

fn poll(s: &mut App, tx: &mut Tx) -> bool {
    let visible = s.settings_open()
        && s.persists()
        && s.kernel
            .slots
            .try_untracked(&SETTINGS_PAGES)
            .is_some_and(|pages| {
                pages.page == Page::Extensions && pages.tab == ExtensionsTab::Mcps
            });
    let hidden = matches!(s.kernel.slots.untracked(&PANEL), State::Hidden);
    if !visible {
        if !hidden {
            dispatch(s, Event::Close);
        }
        return false;
    }
    if hidden {
        dispatch(s, Event::Open);
        return true;
    }
    for i in 0..16 {
        let Some(panel) = s.kernel.slots.untracked(&PANEL).panel() else {
            return i != 0;
        };
        let Ok(value) = panel.link.events.try_recv() else {
            return i != 0;
        };
        dispatch(s, Event::Update(value));
    }
    tx.wake_after(std::time::Duration::ZERO);
    true
}

fn button(
    p: &Pal,
    key: &str,
    label: &'static str,
    disabled: bool,
    action: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    crate::widgets::button(label, ButtonVariant::GhostMuted)
        .control_size(ControlSize::Regular)
        .disabled(disabled)
        .on_press(action)
        .build(&kit(p))
        .key(format!("agent-mcp-{key}"))
}

fn line(p: &Pal, title: &'static str, detail: String, action: Option<El>) -> El {
    row()
        .w_full()
        .min_h(56.0)
        .py(10.0)
        .gap(12.0)
        .center_y()
        .wrap()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(4.0)
                .child(text(title).font(UI_MED).color(p.text))
                .child(text(detail).font(UI).color(p.muted)),
        )
        .children(action)
}

fn status(data: &Value, id: &str) -> String {
    let Some(protocols) = data["live"][id].as_object() else {
        return data["live"]["last"][id]
            .as_str()
            .map_or_else(|| "Offline".into(), |v| format!("Offline · last seen {v}"));
    };
    protocols
        .iter()
        .map(|(label, n)| {
            if n == 1 {
                label.clone()
            } else {
                format!("{label} × {n}")
            }
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn external(p: &Pal, data: &Value, client: &'static str, name: &'static str, busy: bool) -> El {
    let (info, action) = match data[client].as_str() {
        Some("registered") => ("Registered", Some(("remove", "Remove"))),
        Some("available") => ("Not registered", Some(("add", "Register"))),
        Some("missing") => ("CLI unavailable", None),
        Some("conflict") => ("Existing rune entry managed outside Zerune", None),
        _ => ("Configuration unavailable · use Copy JSON", None),
    };
    let detail = format!("{info} · {}", status(data, &format!("external-{client}")));
    line(
        p,
        name,
        detail,
        action.map(|(op, label)| {
            button(p, client, label, busy, move |s, _| {
                dispatch(s, Event::Request(json!({"op":op,"client":client})));
            })
        }),
    )
}

// Extra settings rows follow packages/desktop/features/settings/src/pages/extensions.rs.
pub(crate) fn view(s: &App, p: &Pal) -> Option<El> {
    if !s.persists() {
        return None;
    }
    let state = s.kernel.slots.get(&PANEL);
    let mut body = col().w_full().gap(8.0);
    let title = text("Agent integrations")
        .font(UI_MED)
        .color(p.text)
        .grow(1.0);
    let busy = matches!(state, State::Saving(_));
    let refresh = button(
        p,
        "refresh",
        if busy { "Updating…" } else { "Refresh" },
        busy || matches!(state, State::Loading(_) | State::Hidden),
        |s, _| {
            let retry = matches!(s.kernel.slots.untracked(&PANEL), State::Failed(_));
            dispatch(
                s,
                if retry {
                    Event::Open
                } else {
                    Event::Request(json!({"op":"refresh"}))
                },
            );
        },
    );
    body = body.child(row().w_full().center_y().child(title).child(refresh));
    let panel = match state {
        State::Failed(reason) => {
            return Some(body.child(text(reason.clone()).font(UI).color(p.muted)));
        }
        State::Hidden | State::Loading(_) => {
            return Some(body.child(text("Reading local settings…").font(UI).color(p.muted)));
        }
        State::Ready(panel) | State::Saving(panel) => panel,
    };
    let data = &panel.data;
    if data["watching"] == false {
        body = body.child(
            text("Live updates unavailable. Refresh to see the latest connections.")
                .font(UI)
                .color(p.muted),
        );
    }
    let mut modes = row().gap(4.0).wrap();
    for (mode, label) in [
        ("auto", "Prefer v2"),
        ("strict", "Require v2"),
        ("legacy", "Legacy"),
    ] {
        let selected = data["mode"] == mode;
        let item = button(p, mode, label, busy || selected, move |s, _| {
            dispatch(s, Event::Request(json!({"op":mode})));
        });
        modes = modes.child(if selected { item.fill(p.layer3) } else { item });
    }
    let hint = match data["mode"].as_str() {
        Some("strict") => "New managed sessions reject legacy MCP clients.",
        Some("legacy") => "New managed sessions request the legacy handshake.",
        _ => "New managed sessions prefer v2 and allow legacy fallback.",
    };
    body = body.child(line(p, "Managed agents", hint.into(), Some(modes)))
        .child(line(p, "Codex", status(data,"codex"), None))
        .child(line(p, "Claude Code", status(data,"claude-code"), None))
        .child(rule(0.5,p.border))
        .child(line(p, "External clients",
            "Register rune for your user account. Each registered CLI has its own database. All Copy JSON clients use the ‘other’ database and share child chats when launched in the same directory. Use a separate mcp-standalone database per trust boundary.".into(),
            Some(button(p,"copy","Copy JSON",false,|s,tx| {
                if let Some(panel) = s.kernel.slots.untracked(&PANEL).panel()
                    && let Ok(config) = serde_json::to_string_pretty(&panel.data["config"]) {
                    tx.copy(config);
                    crate::status_toast::say(s, "MCP configuration copied", "Paste it into a trusted local client.");
                }
            }))))
        .child(external(p,data,"codex","Codex CLI",busy))
        .child(external(p,data,"claude-code","Claude Code CLI",busy));
    if data["live"].get("external-other").is_some()
        || data["live"]["last"].get("external-other").is_some()
    {
        body = body.child(line(
            p,
            "Other clients",
            status(data, "external-other"),
            None,
        ));
    }
    if let Some(error) = data["error"].as_str() {
        body = body.child(text(error.to_owned()).role("alert").font(UI).color(p.muted));
    }
    Some(body)
}
