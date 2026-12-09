//! Model and effort selections owned by a local agent harness.
use super::{Kind, PickerHost, Selection};

pub(super) fn selection(host: &(impl PickerHost + ?Sized), mut selected: Selection) -> Selection {
    if let Some(mode) = host.picker_local_mode() { selected.agent = mode.into(); }
    if let Some(model) = host.picker_model_override() { selected.model = model; }
    selected
}

pub(super) fn choose(host: &mut (impl PickerHost + ?Sized), kind: Kind, key: &str) -> bool {
    if kind == Kind::Model {
        let effort = host.pickers().staged.get(key).cloned();
        if host.picker_choose_model(key, effort.as_deref()) { return true; }
    }
    if kind == Kind::Effort && let Some(model) = host.picker_model_override() {
        let effort = if key == "default" { "" } else { key };
        if host.picker_choose_model(&model.key(), Some(effort)) { return true; }
    }
    false
}
