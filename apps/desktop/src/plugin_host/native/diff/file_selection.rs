use crate::plugin_host::services::with_app;
use opencode_plugin_runtime::js::{HostCtx, JsError, Val, method};

pub(in crate::plugin_host::native) fn install(ctx: &mut HostCtx<'_>, obj: Val, sid: &str, path: &str) {
    let (s_selection, p_selection) = (sid.to_owned(), path.to_owned());
    method(ctx, obj, "SelectedLines", move |ctx, _| {
        with_app("CodeDocument.SelectedLines", |app| {
            let doc = app
                .kernel
                .slots
                .get(&crate::files::FILES)
                .sessions
                .get(&s_selection)
                .filter(|_| app.active_session_id() == Some(&s_selection))
                .and_then(|ws| ws.docs.get(&p_selection));
            let Some((doc, (start, end))) = doc.and_then(|d| Some((d, d.selection()?.ordered()))) else {
                return Ok(Val::NULL);
            };
            if end - start >= 128 {
                return Err(JsError::runtime("Select up to 128 lines"));
            }
            let mut excerpt = String::new();
            for n in start..=end {
                let Some(line) = doc.line(n) else { return Ok(Val::NULL) };
                if excerpt.len() + line.len() + 1 > 16 * 1024 {
                    return Err(JsError::runtime("Selected text exceeds 16 KiB"));
                }
                if n != start {
                    excerpt.push('\n');
                }
                excerpt.push_str(line);
            }
            Ok(opencode_plugin_runtime::js::json_to_val(
                ctx,
                &serde_json::json!({"startLine":start,"endLine":end,"excerpt":excerpt,
                "sourceVersion":crate::review::context::selected_source_version(doc.text())}),
            ))
        })
    });
}
