//! Branch Review adds a provider action beside Discuss. The plugin owns the
//! operation and hands the native card only the current display and press target.
use super::{El, Icon, Pal, button, el, icon, icons, over, text, you_ink};

static REQUEST: Icon = Icon {
    name: "review-choose-request",
    view: 16.,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="3" cy="3" r="1.75"/><circle cx="3" cy="13" r="1.75"/><circle cx="13" cy="13" r="1.75"/><path d="M3 5v6M13 11V6q0-3-3-3H8m2-2L8 3l2 2"/></g>"#,
};

static GITLAB: Icon = Icon {
    name: "review-gitlab",
    view: 24.,
    body: r##"<path fill="#E24329" d="M1 13 4.5 2l3.3 7h8.4l3.3-7L23 13 12 22Z"/><path fill="#FC6D26" d="M1 13l6.8-4L12 22Zm22 0-6.8-4L12 22Z"/><path fill="#FCA326" d="M1 13l5 2 6 7Zm22 0-5 2-6 7Z"/>"##,
};
static GITLAB_ACTION: Icon = Icon {
    name: "review-gitlab-action",
    view: 24.,
    body: r#"<path fill="currentColor" d="M1 13 4.5 2l3.3 7h8.4l3.3-7L23 13 12 22Z"/>"#,
};
static CHECK: Icon = Icon {
    name: "review-confirm-post",
    view: 16.,
    body: r#"<path d="m2.5 8 3.5 3.5L13.5 4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" stroke-linecap="round"/>"#,
};

pub(crate) fn logo(p: &Pal, forge: &str) -> El {
    if forge == "gitlab" {
        icon(&GITLAB, 16.)
    } else {
        icon(&icons::GITHUB, 16.).color(p.text)
    }
}

#[derive(serde::Deserialize, Hash)]
pub(crate) struct Control {
    forge: String,
    label: String,
    #[serde(flatten)]
    state: State,
}

#[derive(serde::Deserialize, Hash)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum State {
    Ready,
    Choose,
    Busy,
    Confirming {
        ticket: String,
        disabled: bool,
        help: String,
        caption: String,
        cancel: String,
    },
    Posted,
}

pub(crate) trait Controls {
    fn control(&self, id: &str) -> Option<&Control>;
    fn bind(&self, button: El, id: &str, action: &str) -> El;
}

impl Control {
    pub(crate) fn ticket(&self) -> Option<&str> {
        match &self.state {
            State::Confirming { ticket, .. } => Some(ticket),
            _ => None,
        }
    }

    fn actions(
        &self,
        p: &Pal,
        id: &str,
        controls: &dyn Controls,
        resolve: Option<El>,
    ) -> El {
        let post = format!("review-post-{id}");
        let ink = you_ink(p);
        let mut tools = super::tools();
        if let State::Confirming {
            cancel,
            help,
            disabled,
            ..
        } = &self.state
        {
            let close = button(
                p,
                format!("review-cancel-{id}"),
                cancel,
                &icons::XMARK_SMALL,
            );
            let check = el()
                .key(post)
                .size(24., 24.)
                .center()
                .radius(5.)
                .role("button")
                .focusable(true)
                .label(self.label.clone())
                .help(help.clone())
                .opacity(if *disabled { 0.5 } else { 1. })
                .fill(over(p.layer1, ink, 0.2))
                .hover(over(p.layer1, ink, 0.32))
                .child(icon(&CHECK, 16.).color(ink));
            tools = tools
                .child(controls.bind(close, id, "cancel"))
                .child(controls.bind(check, id, "confirm").disabled(*disabled));
        } else {
            tools = tools.children(resolve);
            if !matches!(self.state, State::Posted) {
                let mark = if matches!(self.state, State::Choose) {
                    &REQUEST
                } else if self.forge == "gitlab" {
                    &GITLAB_ACTION
                } else {
                    &icons::GITHUB
                };
                let send = button(p, post, &self.label, mark);
                tools = tools.child(if matches!(self.state, State::Busy) {
                    send.disabled(true)
                } else {
                    controls.bind(
                        send,
                        id,
                        if matches!(self.state, State::Choose) {
                            "choose"
                        } else {
                            "post"
                        },
                    )
                });
            }
        }
        tools
    }

    pub(crate) fn finding_actions(
        &self,
        p: &Pal,
        id: &str,
        controls: &dyn Controls,
        resolve: Option<El>,
    ) -> El {
        let actions = self.actions(p, id, controls, resolve);
        match &self.state {
            State::Ready | State::Choose => actions,
            State::Confirming { caption, help, .. } => super::tools()
                .child(super::meta(p, caption).help(help.clone()))
                .child(actions),
            _ => super::tools()
                .child(super::meta(p, &self.label))
                .child(actions),
        }
    }

    pub(crate) fn card(
        &self,
        p: &Pal,
        id: &str,
        controls: &dyn Controls,
        resolve: El,
        discuss: El,
        menu: El,
    ) -> El {
        let key = format!("line-comment-{id}");
        let ink = you_ink(p);
        let tools = self.actions(p, id, controls, Some(resolve));
        let tools = tools.child(discuss).child(menu);
        let details = match &self.state {
            State::Ready | State::Choose => return super::local(p, key, tools),
            State::Confirming { caption, help, .. } => text(caption.clone())
                .font(super::META)
                .color(ink)
                .min_w(0.)
                .shrink()
                .truncate_fade()
                .help(help.clone()),
            State::Posted | State::Busy => super::meta(p, &self.label).help(self.label.clone()),
        };
        super::frame(
            p,
            key,
            ink,
            logo(p, &self.forge),
            super::you(),
            details,
            tools,
        )
    }
}
