//! Scoped shortcuts share the Settings override and conflict machinery.
use super::{Bind::*, Binding, Keybind, Section, scoped};
use opencode_i18n::key;
use rune::KeyPlatform::Mac;

impl super::Bind {
    pub const fn needs_prompt_guard(self) -> bool {
        #[cfg(target_os = "macos")]
        if matches!(self, Self::SessionOpenIn) {
            return true;
        }
        self.is_prompt() || matches!(self, Self::ReviewFocusPanel)
    }

    /// Rune's `when` condition for multi-stroke bindings. Focus shortcuts cross panes.
    pub fn chord_context(self) -> Option<&'static str> {
        if self.is_prompt() {
            Some("prompt")
        } else if self.binding().section == Section::Review
            && !matches!(self, ReviewFocusPanel | ReviewFocusChat)
        {
            Some("review")
        } else {
            None
        }
    }
}

pub(super) fn extend(rows: &mut Vec<Binding>) {
    rows.extend([
        #[cfg(target_os = "macos")]
        scoped(SessionOpenIn, "session.openIn", key!("rune.openIn.session"), Section::Session, Keybind::new("mod+e")),
        scoped(ReviewFocusPanel, "review.keys.focusPanel", key!("rune.review.keys.focusPanel"), Section::Review, Keybind::new("none").on(Mac, "mod+right")),
        scoped(ReviewFocusChat, "review.keys.focusChat", key!("rune.review.keys.focusChat"), Section::Review, Keybind::new("none").on(Mac, "mod+left")),
        scoped(ReviewUp, "review.keys.up", key!("rune.review.keys.up"), Section::Review, Keybind::new("shift+up")),
        scoped(ReviewDown, "review.keys.down", key!("rune.review.keys.down"), Section::Review, Keybind::new("shift+down")),
        scoped(ReviewPrevious, "review.keys.previous", key!("rune.review.keys.previous"), Section::Review, Keybind::new("up, k")),
        scoped(ReviewNext, "review.keys.next", key!("rune.review.keys.next"), Section::Review, Keybind::new("down, j")),
        scoped(ReviewPrevFile, "review.keys.prevFile", key!("rune.review.keys.prevFile"), Section::Review, Keybind::new("[")),
        scoped(ReviewNextFile, "review.keys.nextFile", key!("rune.review.keys.nextFile"), Section::Review, Keybind::new("]")),
        scoped(ReviewPrevUnread, "review.keys.prevUnread", key!("rune.review.keys.prevUnread"), Section::Review, Keybind::new("shift+[")),
        scoped(ReviewNextUnread, "review.keys.nextUnread", key!("rune.review.keys.nextUnread"), Section::Review, Keybind::new("shift+]")),
        scoped(ReviewOld, "review.keys.old", key!("rune.review.keys.old"), Section::Review, Keybind::new("left")),
        scoped(ReviewNew, "review.keys.new", key!("rune.review.keys.new"), Section::Review, Keybind::new("right")),
        scoped(ReviewFirst, "review.keys.first", key!("rune.review.keys.first"), Section::Review, Keybind::new("g")),
        scoped(ReviewLast, "review.keys.last", key!("rune.review.keys.last"), Section::Review, Keybind::new("shift+g")),
        scoped(ReviewVisual, "review.keys.visual", key!("rune.review.keys.visual"), Section::Review, Keybind::new("v")),
        scoped(ReviewClear, "review.keys.clear", key!("rune.review.keys.clear"), Section::Review, Keybind::new("escape")),
        scoped(ReviewComments, "review.keys.comments", key!("rune.review.keys.comments"), Section::Review, Keybind::new("alt+c")),
        scoped(ReviewSplit, "review.keys.split", key!("rune.review.keys.split"), Section::Review, Keybind::new("alt+s")),
        scoped(ReviewReading, "review.keys.reading", key!("rune.review.keys.reading"), Section::Review, Keybind::new("alt+m")),
        scoped(ReviewContext, "review.keys.context", key!("rune.review.keys.context"), Section::Review, Keybind::new("alt+h")),
        scoped(ReviewFold, "review.keys.fold", key!("rune.review.keys.fold"), Section::Review, Keybind::new("alt+z")),
        scoped(ReviewFoldAll, "review.keys.foldAll", key!("rune.review.keys.foldAll"), Section::Review, Keybind::new("alt+shift+z")),
        scoped(ReviewFilter, "review.keys.filter", key!("rune.review.keys.filter"), Section::Review, Keybind::new("/")),
        scoped(ReviewBase, "review.keys.base", key!("rune.review.keys.base"), Section::Review, Keybind::new("alt+b")),
        scoped(ReviewSource, "review.keys.source", key!("rune.review.keys.source"), Section::Review, Keybind::new("alt+t")),
        scoped(ReviewViewed, "review.keys.viewed", key!("rune.review.keys.viewed"), Section::Review, Keybind::new("none").on(Mac, "ctrl+k")),
        scoped(ReviewUnviewed, "review.keys.unviewed", key!("rune.review.keys.unviewed"), Section::Review, Keybind::new("none").on(Mac, "ctrl+shift+k")),
        scoped(ReviewComment, "review.keys.comment", key!("rune.review.keys.comment"), Section::Review, Keybind::new("c")),
        scoped(ReviewCommentContext, "review.keys.commentContext", key!("rune.review.keys.commentContext"), Section::Review, Keybind::new("shift+c")),
        scoped(ReviewAttach, "review.keys.attach", key!("rune.review.keys.attach"), Section::Review, Keybind::new("a")),
        scoped(ReviewOpen, "review.keys.open", key!("rune.review.keys.open"), Section::Review, Keybind::new("o")),
        scoped(ReviewDiscuss, "review.keys.discuss", key!("rune.review.keys.discuss"), Section::Review, Keybind::new("d")),
        scoped(ReviewReply, "review.keys.reply", key!("rune.review.keys.reply"), Section::Review, Keybind::new("r")),
        scoped(ReviewEdit, "review.keys.edit", key!("rune.review.keys.edit"), Section::Review, Keybind::new("e")),
        scoped(ReviewResolve, "review.keys.resolve", key!("rune.review.keys.resolve"), Section::Review, Keybind::new("x")),
        scoped(ReviewPin, "review.keys.pin", key!("rune.review.keys.pin"), Section::Review, Keybind::new("p")),
        scoped(ReviewMenu, "review.keys.menu", key!("rune.review.keys.menu"), Section::Review, Keybind::new("enter")),
        scoped(ReviewRefresh, "review.keys.refresh", key!("rune.review.keys.refresh"), Section::Review, Keybind::new("shift+r")),
        scoped(ReviewPost, "review.keys.post", key!("rune.review.keys.post"), Section::Review, Keybind::new("shift+p")),
        scoped(ReviewSend, "review.keys.send", key!("rune.review.keys.send"), Section::Review, Keybind::new("shift+s")),
        scoped(ReviewHelp, "review.keys.help", key!("rune.review.keys.help"), Section::Review, Keybind::new("shift+/")),
    ]);
}
