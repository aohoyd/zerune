use serde_json::Value;

/// Draft-only state of a review selection. The Diff host owns the opaque location. Keeping
/// it beside the note lets the existing editor park, restore, remove and queue the right draft.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReviewSelectionDraft {
    pub gesture: String,
    pub location: Value,
    pub phase: ReviewSelectionPhase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReviewSelectionPhase {
    Preview,
    NeedsReselection,
}
