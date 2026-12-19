use std::ops::Range;

use crate::file_mentions::escape_mention_label;

pub const CHAT_MENTION_SCHEME: &str = "zeron-chat:";

pub struct ChatMentionLink {
    pub range: Range<usize>,
    pub title: String,
    pub chat_id: String,
}

fn valid_chat_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn clean_title(title: &str) -> String {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        "Untitled chat".into()
    } else {
        title
    }
}

pub fn chat_mention_link(chat_id: &str, title: &str) -> Option<String> {
    valid_chat_id(chat_id).then(|| {
        format!(
            "[{}]({CHAT_MENTION_SCHEME}{chat_id})",
            escape_mention_label(&clean_title(title))
        )
    })
}

pub fn chat_mention_links(text: &str) -> Vec<ChatMentionLink> {
    if !text.contains(CHAT_MENTION_SCHEME) {
        return Vec::new();
    }
    let mut image_depth = 0;
    let mut open: Option<(Range<usize>, String)> = None;
    let mut title = String::new();
    let mut links = Vec::new();
    for (event, range) in pulldown_cmark::Parser::new(text).into_offset_iter() {
        match &event {
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Image { .. }) => image_depth += 1,
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Image) => image_depth -= 1,
            _ => {}
        }
        if image_depth > 0 {
            continue;
        }
        match event {
            pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { dest_url, .. }) => {
                if let Some(id) = dest_url.strip_prefix(CHAT_MENTION_SCHEME)
                    && valid_chat_id(id)
                {
                    open = Some((range, id.to_owned()));
                    title.clear();
                }
            }
            pulldown_cmark::Event::Text(text) | pulldown_cmark::Event::Code(text)
                if open.is_some() =>
            {
                title.push_str(&text);
            }
            pulldown_cmark::Event::End(pulldown_cmark::TagEnd::Link) => {
                if let Some((range, chat_id)) = open.take()
                    && chat_mention_link(&chat_id, &title).as_deref() == Some(&text[range.clone()])
                {
                    links.push(ChatMentionLink {
                        range,
                        title: clean_title(&title),
                        chat_id,
                    });
                }
            }
            _ => {}
        }
    }
    links
}

pub fn chat_mention_prompt(text: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for link in chat_mention_links(text) {
        out.push_str(&text[at..link.range.start]);
        out.push_str(&format!(
            "the Zeron chat \"{}\" (chat id {}; read it with the Zeron read_chat tool)",
            link.title, link.chat_id
        ));
        at = link.range.end;
    }
    out.push_str(&text[at..]);
    out
}
