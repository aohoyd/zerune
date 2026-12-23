use super::{Author, Comment, Placement, Publication, Snapshot, Store, sync};

impl Comment {
    // Both map entries and boxed rows own the comment itself.
    pub(in crate::line_comments) fn estimated_bytes(&self) -> usize {
        let snapshot = match &self.snapshot {
            Snapshot::Local { local } => {
                local.server.capacity() + local.session.capacity() + local.repository.capacity()
            }
            Snapshot::Hosted { review, base, head } => {
                review.server.capacity() + review.session.capacity() + review.url.capacity()
                    + base.capacity() + head.capacity()
            }
        };
        let author = match &self.author {
            Author::User => 0,
            Author::Agent { label, .. } => label.capacity(),
        };
        let placement = match &self.placement {
            Placement::General => 0,
            Placement::Reply { thread_id } => thread_id.len(),
            Placement::File { path } => path.capacity(),
            Placement::Line { path, excerpt, source_version, quote, .. } => {
                path.capacity() + excerpt.capacity() + source_version.as_ref().map_or(0, String::capacity)
                    + quote.as_deref().map_or(0, str::len)
            }
            Placement::Inline { old_path, new_path, .. } => old_path.capacity() + new_path.capacity(),
        };
        let publication = match &self.publication {
            Publication::Local => 0,
            Publication::Preview { body }
            | Publication::Submitting { body, .. }
            | Publication::Uncertain { body, .. } => body.capacity(),
            Publication::Posted { url } => url.capacity(),
        };
        size_of::<Self>() + self.id.capacity() + self.source_id.as_deref().map_or(0, str::len)
            + self.after_id.as_deref().map_or(0, str::len)
            + self.body.capacity() + snapshot + author + placement + publication
    }
}

impl Store {
    pub(in crate::line_comments) fn estimated_bytes(&self) -> usize {
        let live = self.comments.iter().map(|(id, comment)| {
            size_of::<String>() + id.capacity() + comment.estimated_bytes()
        }).sum::<usize>();
        live + self.pending.capacity() * size_of::<sync::Change>()
            + self.pending.iter().map(sync::Change::heap_bytes).sum::<usize>()
    }
}
