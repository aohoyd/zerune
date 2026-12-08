use super::Mapping;
use serde_json::Value;
use std::path::Path;

/// Replace an opaque ID as a whole field, a tab route component or a scoped document key.
/// Never substitute a legacy ID merely because it occurs in a user's sentence.
pub fn key(value: &str, map: &Mapping) -> String {
    if let Some(new) = map.get(value) {
        return new.clone();
    }
    if let Some((before, _)) = value.split_once("ses_rune_") {
        if before.ends_with(['@', ':', '/', '\n', '\0', '.']) {
            let tail = &value[before.len()..];
            // Subagent call IDs are opaque and can themselves include punctuation.
            for end in std::iter::once(tail.len()).chain(
                tail.char_indices()
                    .filter_map(|(i, c)| {
                        matches!(c, ':' | '/' | '\n' | '?' | '#' | '\0').then_some(i)
                    })
                    .rev(),
            ) {
                if let Some(new) = map.get(&tail[..end]) {
                    return format!("{before}{new}{}", &tail[end..]);
                }
            }
        }
    }
    value.to_owned()
}

fn reference(field: &str) -> bool {
    matches!(
        field,
        "session"
            | "sessionId"
            | "sessionID"
            | "routeSessionId"
            | "parent"
            | "parentID"
            | "parentId"
            | "projectedSession"
            | "submit"
            | "archive"
            | "history"
            | "rename"
            | "delete"
            | "key"
            | "id"
            | "session_id"
            | "lastActiveUrl"
            | "href"
            | "url"
            | "bindSession"
            | "index"
            | "sessions"
            | "sessionIds"
    )
}

fn structured(value: &mut Value, field: &str, map: &Mapping, desktop: bool) -> bool {
    match value {
        Value::String(s)
            if reference(field)
                || desktop
                    && (s.starts_with("/server/")
                        || s.contains("\n/server/")
                        || s.starts_with("session:")
                        || s.contains('\0')) =>
        {
            let new = key(s, map);
            if new == *s {
                false
            } else {
                *s = new;
                true
            }
        }
        Value::Array(values) => values.iter_mut().fold(false, |changed, v| {
            structured(v, field, map, desktop) || changed
        }),
        Value::Object(obj) => {
            let mut changed = false;
            for k in obj.keys().cloned().collect::<Vec<_>>() {
                // Tool inputs, tool outputs and native identifiers belong to the provider.
                if matches!(
                    k.as_str(),
                    "native"
                        | "resume"
                        | "call"
                        | "text"
                        | "prompt"
                        | "title"
                        | "markdown"
                        | "description"
                        | "output"
                        | "input"
                        | "answers"
                        | "arguments"
                ) {
                    continue;
                }
                let child_field = if desktop && field == "notification.manual-unread" { "sessions" } else { &k };
                changed |= structured(&mut obj[&k], child_field, map, desktop);
                if desktop {
                    let replacement = key(&k, map);
                    if replacement != k {
                        let entry = obj.remove(&k).unwrap();
                        obj.insert(replacement, entry);
                        changed = true;
                    }
                }
            }
            changed
        }
        _ => false,
    }
}

pub fn desktop_value(value: &mut Value, field: &str, map: &Mapping) -> bool {
    structured(value, field, map, true)
}

pub fn wire(value: &mut Value, map: &Mapping, paths_by_hash: &Mapping, attachments: &Path) -> bool {
    let mut changed = structured(value, "", map, false);
    // Persisted user text is separate from the machine-generated attachment context.
    for key in [
        "images",
        "imageInputs",
        "metadata",
        "extras",
        "event",
        "result",
    ] {
        if let Some(field) = value.get_mut(key) {
            changed |= paths(field, key, paths_by_hash, attachments);
        }
    }
    changed
}

fn moved(s: &str, map: &Mapping, attachments: &Path) -> Option<String> {
    let relative = Path::new(s).strip_prefix(attachments).ok()?;
    let mut components = relative.components();
    let hash = components.next()?.as_os_str().to_str()?;
    let new = map.get(hash)?;
    Some(
        attachments
            .join(new)
            .join(components.as_path())
            .to_string_lossy()
            .into(),
    )
}

fn paths(v: &mut Value, field: &str, map: &Mapping, attachments: &Path) -> bool {
    match v {
        Value::String(s) if matches!(field, "path" | "imageInputs" | "images") => {
            if let Some(path) = moved(s, map, attachments) {
                *s = path;
                return true;
            }
            false
        }
        Value::String(s) if field == "context" => {
            let mut changed = false;
            let lines = s
                .split('\n')
                .map(|line| {
                    let Some(path) = line
                        .strip_prefix("Attached file: `")
                        .and_then(|l| l.strip_suffix('`'))
                        .and_then(|path| moved(path, map, attachments))
                    else {
                        return line.to_owned();
                    };
                    changed = true;
                    format!("Attached file: `{path}`")
                })
                .collect::<Vec<_>>();
            if changed {
                *s = lines.join("\n");
            }
            changed
        }
        Value::Array(a) => a
            .iter_mut()
            .fold(false, |any, x| paths(x, field, map, attachments) || any),
        Value::Object(o) => o
            .iter_mut()
            .fold(false, |any, (k, x)| paths(x, k, map, attachments) || any),
        _ => false,
    }
}
