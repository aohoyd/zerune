//! An interruption after submission requires a remote lookup before another write.
use super::{Placement, Store};
use serde::{Deserialize, Serialize};

impl Placement {
    pub fn thread_id(&self) -> Option<&str> {
        match self {
            Self::Reply { thread_id } => Some(thread_id),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Publication {
    #[default]
    Local,
    Preview {
        body: String,
    },
    Submitting {
        body: String,
        inline: bool,
    },
    Uncertain {
        body: String,
        inline: bool,
    },
    Posted {
        url: String,
    },
}

#[derive(Clone)]
pub enum Event {
    Preview(String),
    Submit { body: String, inline: bool },
    Uncertain,
    Rejected,
    Confirm(String),
}

impl Publication {
    pub fn next(&self, event: Event) -> Option<Self> {
        match (self, event) {
            (Self::Local | Self::Preview { .. }, Event::Preview(body))
                if !body.trim().is_empty() =>
            {
                Some(Self::Preview { body })
            }
            (Self::Preview { body: expected }, Event::Submit { body, inline })
                if expected == &body =>
            {
                Some(Self::Submitting { body, inline })
            }
            (Self::Submitting { body, .. }, Event::Rejected) => {
                Some(Self::Preview { body: body.clone() })
            }
            (Self::Submitting { body, inline }, Event::Uncertain) => Some(Self::Uncertain {
                body: body.clone(),
                inline: *inline,
            }),
            (
                Self::Local
                | Self::Preview { .. }
                | Self::Submitting { .. }
                | Self::Uncertain { .. },
                Event::Confirm(url),
            ) => Some(Self::Posted { url }),
            _ => None,
        }
    }
}

impl Store {
    pub fn publish(&mut self, id: &str, event: Event) {
        self.change(id.to_owned(), super::sync::Edit::Publish(event));
    }
}
