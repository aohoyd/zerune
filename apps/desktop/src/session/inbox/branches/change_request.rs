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
    pub target: Option<std::sync::Arc<Target>>,
}

/// A forge target belongs to a specific source branch and destination repository.
/// A fork can have a branch with the same name as the upstream base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub repository: String,
    pub head: String,
    pub base: String,
    pub same_repository: bool,
}
