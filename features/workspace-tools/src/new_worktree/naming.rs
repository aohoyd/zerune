//! Local extension to packages/desktop/features/workspace-tools/src/new_worktree/mod.rs.
//! Keep the selected source separate from the branch checked out in the new directory.
use super::{NewWorktreeHost, draft_base, draft_creates};
use opencode_i18n::t;
use opencode_kit::client::worktrees::{Branch, LocalBranch};
use opencode_ui::{
    palette::Pal,
    style::{UI, field},
};
use rune::{El, Key, TextEdit, Tx, row, text};
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

impl super::NewWorktree {
    pub fn has_local_draft(&self, id: &str) -> bool {
        self.drafts.get(id).is_some_and(|d| d.name.is_some())
    }
}

#[derive(Default)]
pub(super) struct Draft {
    pub(super) base: Option<String>,
    name: Option<Box<Name>>,
}

impl Draft {
    pub(super) fn select(&mut self, base: Option<String>) {
        if self.base != base {
            self.base = base;
            if let Some(name) = &mut self.name {
                name.step(Event::Retarget);
            }
        }
    }
}

struct Name {
    edit: TextEdit,
    suggestion: String,
    state: State,
    reuse: Reuse,
}

enum Reuse {
    Idle,
    Checking(Arc<()>),
}

enum State {
    Follow,
    Automatic,
    Custom,
}
enum Event<'a> {
    Source(&'a str),
    Edited(&'a str),
    Retarget,
    Verify(Arc<()>),
    Checked,
}

impl Name {
    fn new() -> Self {
        // packages/core/src/util/slug.ts uses a random adjective and noun.
        const FIRST: &[&str] = &[
            "amber", "brave", "bright", "calm", "clear", "clever", "cosmic", "crisp", "curious",
            "eager", "gentle", "golden", "happy", "hidden", "lucky", "misty", "neon", "nimble",
            "quick", "quiet", "shiny", "silent", "silver", "stellar", "sunny", "swift", "tidy",
            "wild", "witty",
        ];
        const LAST: &[&str] = &[
            "badger", "cabin", "canyon", "cedar", "comet", "eagle", "falcon", "fern", "forest",
            "fox", "garden", "harbor", "hawk", "heron", "island", "lake", "maple", "meadow",
            "moon", "orchid", "otter", "panda", "pine", "pixel", "planet", "ridge", "river",
            "rocket", "star", "tiger", "willow", "wolf",
        ];
        let seed = RandomState::new().hash_one("worktree") as usize;
        let suggestion = format!(
            "rune/{}-{}",
            FIRST[seed % FIRST.len()],
            LAST[seed / FIRST.len() % LAST.len()]
        );
        Self {
            edit: TextEdit::new(""),
            suggestion,
            state: State::Follow,
            reuse: Reuse::Idle,
        }
    }

    fn step(&mut self, event: Event<'_>) {
        self.reuse = Reuse::Idle;
        match event {
            Event::Source(base) if matches!(self.state, State::Follow) => {
                self.edit = TextEdit::new(base);
            }
            Event::Source(_) | Event::Retarget | Event::Checked => {}
            Event::Verify(ticket) => self.reuse = Reuse::Checking(ticket),
            Event::Edited(base) => {
                self.state = if self.edit.text.is_empty() {
                    State::Automatic
                } else if self.edit.text == base {
                    State::Follow
                } else {
                    State::Custom
                };
            }
        }
    }
}

fn source(host: &dyn NewWorktreeHost) -> Option<&str> {
    draft_base(host)
        .or_else(|| host.checkout_branch(host.draft_dir()))
        .filter(|b| !b.is_empty())
}

pub(super) fn begin(host: &mut dyn NewWorktreeHost, id: String) {
    host.prune_worktree_drafts();
    let mut draft = Draft::default();
    if host.local_names() {
        let mut name = Name::new();
        name.step(Event::Source(
            host.checkout_branch(host.draft_dir()).unwrap_or_default(),
        ));
        draft.name = Some(Box::new(name));
    }
    host.new_worktree_mut().drafts.insert(id, draft);
    refresh_owners(host);
}

pub(super) fn refresh_owners(host: &dyn NewWorktreeHost) {
    if host.local_names()
        && let Some(project) = host.draft_project()
        && host.new_worktree().is_listed(&project.id)
    {
        super::list_worktrees(host, &project.id);
    }
}

fn current(host: &dyn NewWorktreeHost) -> Option<&Name> {
    host.new_worktree()
        .drafts
        .get(host.draft_id()?)?
        .name
        .as_deref()
}

// A checkout's branch can arrive after the draft or change while it is open.
pub(super) fn sync(host: &mut dyn NewWorktreeHost) -> bool {
    let Some(id) = host.draft_id() else {
        return false;
    };
    let Some(draft) = host.new_worktree().drafts.get(id) else {
        return false;
    };
    if !host.local_names() {
        return false;
    }
    let base = source(host).unwrap_or_default();
    if let Some(name) = &draft.name
        && (!matches!(name.state, State::Follow) || name.edit.text == base)
    {
        return false;
    }
    let id = id.to_owned();
    let base = base.to_owned();
    if let Some(draft) = host.new_worktree_mut().drafts.get_mut(&id) {
        draft
            .name
            .get_or_insert_with(|| Box::new(Name::new()))
            .step(Event::Source(&base));
    }
    true
}

pub fn start_branch(host: &dyn NewWorktreeHost) -> Option<Branch> {
    let Some(name) = current(host).filter(|_| host.local_names()) else {
        return draft_base(host).map(|s| Branch::Base(s.to_owned()));
    };
    let base = source(host);
    let branch = match name.state {
        State::Follow => base.unwrap_or(&name.suggestion),
        State::Automatic => &name.suggestion,
        State::Custom => name.edit.text.as_str(),
    };
    let target = if !matches!(name.state, State::Automatic) && Some(branch) == base {
        LocalBranch::Checkout(branch.to_owned())
    } else {
        LocalBranch::Create {
            base: base.map(str::to_owned),
            name: branch.to_owned(),
        }
    };
    Some(Branch::Local(Box::new(target)))
}

fn occupied(host: &dyn NewWorktreeHost, branch: &str) -> Option<String> {
    let project = host.draft_project()?;
    if host.checkout_branch(&project.directory) == Some(branch) {
        return Some(project.directory.clone());
    }
    host.new_worktree()
        .listed
        .get(&project.id)?
        .as_slice()
        .iter()
        .find(|dir| host.checkout_branch(dir) == Some(branch))
        .cloned()
}

pub struct WorktreeCheck {
    draft: String,
    source: String,
    project: String,
    directory: String,
    branch: String,
    ticket: Arc<()>,
}

impl WorktreeCheck {
    fn begin(host: &mut dyn NewWorktreeHost, draft: &str, directory: &str, branch: &str) {
        if host.draft_id() != Some(draft)
            || !host.local_names()
            || source(host) != Some(branch)
            || occupied(host, branch).as_deref() != Some(directory)
        {
            return;
        }
        let Some(project) = host.draft_project() else {
            return;
        };
        let project = project.id.clone();
        let Some(name) = host
            .new_worktree_mut()
            .drafts
            .get_mut(draft)
            .and_then(|d| d.name.as_mut())
        else {
            return;
        };
        if name.edit.text != branch {
            return;
        }
        let ticket = Arc::new(());
        name.step(Event::Verify(ticket.clone()));
        host.verify_worktree(Self {
            draft: draft.to_owned(),
            source: host.draft_dir().to_owned(),
            project,
            directory: directory.to_owned(),
            branch: branch.to_owned(),
            ticket,
        });
    }

    pub fn directory(&self) -> &str {
        &self.directory
    }

    pub fn finish(self, host: &mut dyn NewWorktreeHost, head: Option<&str>, tx: &mut Tx) {
        if host.draft_id() != Some(&self.draft)
            || !host.local_names()
            || !draft_creates(host)
            || host.draft_dir() != self.source
            || host.draft_project().is_none_or(|p| p.id != self.project)
            || source(host) != Some(&self.branch)
            || !current(host).is_some_and(|name| name.edit.text == self.branch
                && matches!(&name.reuse, Reuse::Checking(ticket) if Arc::ptr_eq(ticket, &self.ticket)))
        {
            return;
        }
        if let Some(name) = host
            .new_worktree_mut()
            .drafts
            .get_mut(&self.draft)
            .and_then(|d| d.name.as_mut())
        {
            name.step(Event::Checked);
        }
        if head == Some(&self.branch)
            && occupied(host, &self.branch).as_deref() == Some(&self.directory)
        {
            host.set_draft_dir(self.directory);
            host.set_composer_focused(true);
        } else {
            super::list_worktrees(host, &self.project);
        }
        tx.instant();
    }
}

pub fn name_field<H: NewWorktreeHost + 'static>(host: &H, p: &Pal) -> Option<El> {
    let name = current(host).filter(|_| host.local_names() && draft_creates(host))?;
    let id = host.draft_id()?.to_owned();
    let edit_id = id.clone();
    let input = field(&name.edit, UI)
        .key("worktree-branch-name")
        .label_static(t!("rune.branch.worktreeName"))
        .help(t!("rune.branch.worktreeName.help"))
        .single_line()
        .spellcheck(false)
        .w(185.0)
        .min_w(0.0)
        .shrink()
        .h(26.0)
        .px(7.0)
        .py(5.0)
        .radius(5.0)
        .fill(p.layer1)
        .color(p.text)
        .placeholder(name.suggestion.clone(), p.muted)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .on_edit_opt(move |s: &mut H| {
            if s.draft_id() != Some(&edit_id) {
                return None;
            }
            Some(
                &mut s
                    .new_worktree_mut()
                    .drafts
                    .get_mut(&edit_id)?
                    .name
                    .as_mut()?
                    .edit,
            )
        })
        .on_input_change(move |s: &mut H, tx: &mut Tx| {
            let base = source(s).unwrap_or_default().to_owned();
            if let Some(n) = s
                .new_worktree_mut()
                .drafts
                .get_mut(&id)
                .and_then(|d| d.name.as_mut())
            {
                n.step(Event::Edited(&base));
            }
            tx.instant();
        })
        .on_input_key(|s: &mut H, ev, tx| {
            if !matches!(ev.key, Key::Escape | Key::Enter) {
                return false;
            }
            if let Some(id) = s.draft_id().map(str::to_owned)
                && let Some(n) = s
                    .new_worktree_mut()
                    .drafts
                    .get_mut(&id)
                    .and_then(|d| d.name.as_mut())
            {
                n.edit.focused = false;
            }
            s.set_composer_focused(true);
            tx.instant();
            true
        });
    let matching = source(host).filter(|b| *b == name.edit.text);
    let mut controls = row()
        .center_y()
        .gap(6.0)
        .min_w(0.0)
        .shrink()
        .child(text("→").font(UI).color(p.muted))
        .child(input);
    if let Some(branch) = matching
        && let Some(dir) = occupied(host, branch)
    {
        let draft = host.draft_id()?.to_owned();
        let branch = branch.to_owned();
        controls = controls.child(
            row()
                .key("use-existing-worktree")
                .role("button")
                .help(t!("rune.branch.checkedOut", dir = dir))
                .h(26.0)
                .px(5.0)
                .radius(4.0)
                .hover(p.hover)
                .shrink()
                .min_w(0.0)
                .center_y()
                .child(
                    text(t!("rune.branch.useExisting"))
                        .font(UI)
                        .color(p.text)
                        .truncate_fade(),
                )
                .on_press(move |s: &mut H, tx: &mut Tx| {
                    WorktreeCheck::begin(s, &draft, &dir, &branch);
                    tx.instant();
                }),
        );
    }
    Some(controls)
}
