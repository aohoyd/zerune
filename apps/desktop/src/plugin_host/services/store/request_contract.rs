//! A board and its Review consumer exchange request state within one window.
use super::{Kind, Rc, Vmx, with_app};

const PROVIDER: &str = "change-request";
const CONTRACT: &str = "change-request.review";

fn window_owner(plugin: &str, window: &str) -> String {
    format!("{plugin}@window:{window}")
}

pub(super) fn owner_for(vmx: &Vmx) -> super::JsResult<Rc<str>> {
    if vmx.half.kind == Kind::Window && &*vmx.half.id == PROVIDER {
        return with_app("Contracts", |app| Ok(Rc::from(window_owner(PROVIDER, &app.window.id))));
    }
    Ok(vmx.half.id.clone())
}

pub(super) fn key(id: String) -> super::JsResult<String> {
    if id == CONTRACT {
        return with_app("Contracts", |app| Ok(window_owner(CONTRACT, &app.window.id)));
    }
    Ok(id)
}

pub fn withdraw_window(app: &crate::App, plugin: &str, keep: Option<u64>) {
    if plugin == PROVIDER {
        super::withdraw_owner(&window_owner(plugin, &app.window.id), Kind::Window, keep);
    } else {
        super::withdraw_owner(plugin, Kind::Window, keep);
    }
}

pub fn withdraw_window_vm(app: &crate::App, plugin: &str, vm: u64) {
    if plugin == PROVIDER {
        super::withdraw_vm(&window_owner(plugin, &app.window.id), Kind::Window, vm);
    } else {
        super::withdraw_vm(plugin, Kind::Window, vm);
    }
}
