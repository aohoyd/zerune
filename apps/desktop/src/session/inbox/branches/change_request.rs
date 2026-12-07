//! Presentation data shared with native and web fixture views.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Open,
    Draft,
    Merged,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub number: u64,
    pub gitlab: bool,
    pub title: String,
    pub url: String,
    pub status: Status,
}
