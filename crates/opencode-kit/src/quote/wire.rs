use super::{CommentOrigin, DiffSide, FileComment, NoteComment, PromptComment, Quote, Value};

/// Raw fields streamed from one `metadata.comments[]` JSON object without building a `Value` DOM.
#[derive(Default)]
pub(crate) struct WireCommentFields {
    pub(crate) ty: Option<String>,
    pub(crate) ty_non_null: bool,
    pub(crate) review_comment_id: Option<String>,
    pub(crate) origin: Option<String>,
    pub(crate) label: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) subtitle: Option<String>,
    pub(crate) icon: Option<String>,
    pub(crate) subject: Option<String>,
    pub(crate) href: Option<String>,
    pub(crate) text: Option<String>,
    pub(crate) comment: Option<String>,
    pub(crate) source: Option<Value>,
    pub(crate) path: Option<String>,
    pub(crate) preview: Option<String>,
    pub(crate) lines: Option<(u32, u32)>,
    pub(crate) side: Option<DiffSide>,
    pub(crate) end_side: Option<DiffSide>,
}

impl PromptComment {
    /// Zero-DOM counterpart to [`PromptComment::parse`] over streamed [`WireCommentFields`].
    pub(crate) fn from_wire_fields(f: WireCommentFields) -> Option<PromptComment> {
        match f.ty.as_deref() {
            Some("note") => Some(PromptComment::Note(NoteComment {
                review_comment_id: f.review_comment_id.filter(|_| f.origin.as_deref() == Some("review")),
                origin: f.origin?,
                label: f.label?,
                title: f.title,
                subtitle: f.subtitle,
                icon: f.icon,
                subject: f.subject?,
                comment: f.comment.unwrap_or_default(),
                href: f.href,
                review_draft: None,
                live_subject: None,
                live_href: None,
            })),
            Some("quote") => Some(PromptComment::Quote(Quote {
                text: f.text?,
                comment: f.comment,
                source: f.source,
            })),
            _ if !f.ty_non_null || f.ty.as_deref() == Some("file") => {
                let origin = match f.origin.as_deref() {
                    Some("review") => Some(CommentOrigin::Review),
                    Some("file") => Some(CommentOrigin::File),
                    _ => None,
                };
                Some(PromptComment::File(FileComment {
                    path: f.path?,
                    lines: f.lines,
                    side: f.lines.and(f.side),
                    end_side: f.lines.and(f.end_side),
                    comment: f.comment?,
                    preview: f.preview,
                    origin,
                    id: None,
                }))
            }
            _ => None,
        }
    }
}
