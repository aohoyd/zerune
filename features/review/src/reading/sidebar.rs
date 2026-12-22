//! Folders on a filtered or detached tree need not exist in the Git tree.
//! Scope folds to the displayed inventory, including unchanged discussion paths.
use super::Workflow;

#[derive(Default)]
pub(super) enum State {
    #[default]
    Open,
    Folded(Box<Folders>),
}

pub(super) struct Folders {
    scope: u64,
    paths: Vec<Box<str>>,
}

enum Event<'a> {
    Open(&'a str),
    Close(&'a str),
}

impl State {
    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::Open => 0,
            Self::Folded(f) => size_of::<Folders>() + f.paths.capacity() * size_of::<Box<str>>()
                + f.paths.iter().map(|p| p.len()).sum::<usize>(),
        }
    }

    fn step(&mut self, scope: u64, event: Event<'_>) {
        match event {
            Event::Open(path) => {
                let Self::Folded(f) = self else { return };
                if f.scope != scope { return; }
                f.paths.retain(|p| &**p != path);
                if f.paths.is_empty() { *self = Self::Open; }
            }
            Event::Close(path) => {
                if !matches!(self, Self::Folded(f) if f.scope == scope) {
                    *self = Self::Folded(Box::new(Folders { scope, paths: Vec::new() }));
                }
                let Self::Folded(f) = self else { return };
                if f.paths.iter().any(|p| &**p == path) { return; }
                // Bound the vector as well as the path text. Retire the oldest folds first.
                if f.paths.len() == 512 { f.paths.remove(0); }
                f.paths.push(path.into());
                let mut bytes = f.paths.iter().map(|p| p.len()).sum::<usize>();
                while bytes > 64 * 1024 {
                    bytes -= f.paths.remove(0).len();
                }
                if f.paths.is_empty() { *self = Self::Open; }
            }
        }
    }
}

impl Workflow {
    pub fn take_sidebar_from(&mut self, previous: &mut Self) {
        self.sidebar = std::mem::take(&mut previous.sidebar);
    }

    pub fn closed_sidebar_dirs(&self, scope: u64) -> &[Box<str>] {
        match &self.sidebar {
            State::Folded(f) if f.scope == scope => &f.paths,
            _ => &[],
        }
    }

    pub fn set_sidebar_dir(&mut self, scope: u64, path: &str, open: bool) {
        self.sidebar.step(scope, if open { Event::Open(path) } else { Event::Close(path) });
    }
}
