use std::ops::Range;

pub const IMAGE_MENTION_SCHEME: &str = "zeron-image:";
pub const ATTACHMENT_MENTION_SCHEME: &str = "zeron-attachment:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentMention {
    pub range: Range<usize>,
    pub index: u32,
    pub label: String,
    pub is_image: bool,
}

impl AttachmentMention {
    pub fn names_attachment(&self, path: &str) -> bool {
        if self.is_image {
            return image_index_from_name(path) == Some(self.index);
        }
        let sanitized = |name: &str| -> String {
            name.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                        c
                    } else {
                        '_'
                    }
                })
                .collect()
        };
        let name = attachment_display_name(path.rsplit(['/', '\\']).next().unwrap_or(path));
        sanitized(&self.label) == sanitized(name)
    }
}

pub fn image_label(index: u32) -> String {
    format!("Image {index}")
}

pub fn attachment_mention_link(index: u32, file_name: Option<&str>) -> String {
    match file_name {
        None => format!("[{}]({IMAGE_MENTION_SCHEME}{index})", image_label(index)),
        Some(name) => format!(
            "[{}]({ATTACHMENT_MENTION_SCHEME}{index})",
            crate::file_mentions::escape_mention_label(name)
        ),
    }
}

pub fn image_index_from_name(name: &str) -> Option<u32> {
    let name = name.rsplit(['/', '\\']).next()?;
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let digits_at = stem.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (head, digits) = stem.split_at(digits_at);
    let head = head.strip_suffix([' ', '_'])?;
    if !(head == "Image" || head.ends_with("-Image")) {
        return None;
    }
    digits.parse().ok().filter(|index| *index > 0)
}

pub fn is_image_path(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(
            extension.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "tif" | "tiff"
        )
    })
}

pub fn attachment_display_name(name: &str) -> &str {
    match name.split_once('-') {
        Some((id, rest)) if id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()) => rest,
        _ => name,
    }
}

fn unescape_label(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                escaped @ ('\\' | '[' | ']' | '`') => out.push(escaped),
                _ => return None,
            },
            '[' | ']' | '`' => return None,
            c if c.is_control() => return None,
            c => out.push(c),
        }
    }
    (!out.is_empty()).then_some(out)
}

pub fn attachment_mentions(text: &str) -> Vec<AttachmentMention> {
    if !text.contains(IMAGE_MENTION_SCHEME) && !text.contains(ATTACHMENT_MENTION_SCHEME) {
        return Vec::new();
    }
    let mut image_depth = 0;
    pulldown_cmark::Parser::new(text)
        .into_offset_iter()
        .filter_map(|(event, range)| {
            match &event {
                pulldown_cmark::Event::Start(pulldown_cmark::Tag::Image { .. }) => {
                    image_depth += 1;
                }
                pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Image) => {
                    image_depth -= 1;
                }
                _ => {}
            }
            if image_depth > 0 {
                return None;
            }
            let pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { dest_url, .. }) = event
            else {
                return None;
            };
            let (scheme, is_image) = if dest_url.starts_with(IMAGE_MENTION_SCHEME) {
                (IMAGE_MENTION_SCHEME, true)
            } else {
                (ATTACHMENT_MENTION_SCHEME, false)
            };
            let digits = dest_url.strip_prefix(scheme)?;
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let index: u32 = digits.parse().ok().filter(|index| *index > 0)?;
            let source = &text[range.clone()];
            let label = if is_image {
                (source == attachment_mention_link(index, None)).then(|| image_label(index))?
            } else {
                let tail = format!("]({scheme}{index})");
                unescape_label(source.strip_prefix('[')?.strip_suffix(&tail)?)?
            };
            Some(AttachmentMention {
                range,
                index,
                label,
                is_image,
            })
        })
        .collect()
}

pub fn attachment_mention_indices(text: &str) -> Vec<u32> {
    let mut seen = Vec::new();
    for mention in attachment_mentions(text) {
        if !seen.contains(&mention.index) {
            seen.push(mention.index);
        }
    }
    seen
}

pub fn attachment_mention_prompt(text: &str) -> String {
    replace_mentions(text, |_| true)
}

pub fn demote_unattached_mentions(text: &str, attached: &[u32]) -> String {
    replace_mentions(text, |index| !attached.contains(&index))
}

fn replace_mentions(text: &str, replace: impl Fn(u32) -> bool) -> String {
    let mut out = String::new();
    let mut at = 0;
    for mention in attachment_mentions(text) {
        if !replace(mention.index) {
            continue;
        }
        out.push_str(&text[at..mention.range.start]);
        out.push_str(&mention.label);
        at = mention.range.end;
    }
    out.push_str(&text[at..]);
    out
}
