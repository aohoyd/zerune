use crate::ToolCall;

const PREFIX: &str = "[Message from Zeron chat ";
const REPLY: &str = ". Reply to it with the Zeron `send_message` tool, chat ";
const DELEGATED: &str = ". Your final reply goes back to it by itself: don't message it to report. Chat ";

pub fn agent_message(label: &str, chat_id: &str, text: &str) -> String {
    headed(label, REPLY, chat_id, text)
}

pub fn delegated_message(label: &str, chat_id: &str, text: &str) -> String {
    headed(label, DELEGATED, chat_id, text)
}

fn headed(label: &str, how: &str, chat_id: &str, text: &str) -> String {
    let label = clean_label(label);
    let chat_id = clean_label(chat_id);
    format!("{PREFIX}{label}{how}{chat_id}.]\n\n{}", quote_headers(text))
}

fn clean_label(label: &str) -> String {
    let flat: String = label
        .replace(REPLY.trim(), " ")
        .replace(DELEGATED.trim(), " ")
        .chars()
        .map(|c| if c == '[' || c == ']' || c.is_control() { ' ' } else { c })
        .collect();
    flat.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect()
}

pub fn quote_headers(text: &str) -> String {
    crate::delegation::quote_wakes(text).replace(PREFIX, QUOTED)
}

const QUOTED: &str = "[Quoted message from Zeron chat ";

pub fn attributed(chat: Option<(&str, &str)>, target: &str, text: &str, delegated: bool) -> String {
    let own_body = |chat_id: &str| match agent_message_sender(text) {
        Some((sender, body)) if sender.chat_id == chat_id => body,
        _ => text,
    };
    match chat {
        Some((chat_id, _)) if chat_id == target => quote_headers(own_body(chat_id)),
        Some((chat_id, label)) if delegated => delegated_message(label, chat_id, own_body(chat_id)),
        Some((chat_id, label)) => agent_message(label, chat_id, own_body(chat_id)),
        None => quote_headers(text),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSender {
    pub chat_id: String,
    pub title: String,
}

pub fn agent_message_sender(text: &str) -> Option<(AgentSender, &str)> {
    let rest = text.strip_prefix(PREFIX)?;
    let (header, body) = rest.split_once("]\n\n")?;
    let (label, id) = header.rsplit_once(REPLY).or_else(|| header.rsplit_once(DELEGATED))?;
    let id = id.strip_suffix('.')?;
    let title = label
        .strip_suffix(')')
        .and_then(|label| label.rsplit_once(" ("))
        .filter(|(_, short)| !short.is_empty() && id.starts_with(short))
        .map_or(label, |(title, _)| title);
    Some((
        AgentSender {
            chat_id: id.to_owned(),
            title: title.split_whitespace().collect::<Vec<_>>().join(" "),
        },
        body,
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingMessage {
    pub chat: String,
    pub text: String,
}

pub fn outgoing_messages(call: &ToolCall) -> Option<Vec<OutgoingMessage>> {
    let ToolCall::Mcp { server, tool, input } = call else {
        return None;
    };
    if server != "zeron" {
        return None;
    }
    let one = |args: &serde_json::Value| {
        let field = |key| args.get(key)?.as_str().map(str::trim).filter(|v| !v.is_empty());
        Some(OutgoingMessage {
            chat: field("chat")?.to_owned(),
            text: field("text")?.to_owned(),
        })
    };
    let input = input.as_ref()?;
    let messages = match tool.as_str() {
        "send_message" => vec![one(input)?],
        "send_messages" => input
            .get("requests")?
            .as_array()?
            .iter()
            .map(one)
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    (!messages.is_empty()).then_some(messages)
}

pub fn resolve_chat_key<'a>(key: &str, chats: &[(&'a str, Option<&str>)]) -> Option<&'a str> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    if let Some((id, _)) = chats.iter().find(|(id, _)| *id == key) {
        return Some(id);
    }
    let only = |mut found: Vec<&'a str>| (found.len() == 1).then(|| found.remove(0));
    let by_prefix: Vec<&'a str> = chats.iter().map(|(id, _)| *id).filter(|id| id.starts_with(key)).collect();
    match by_prefix.len() {
        1 => only(by_prefix),
        0 => only(
            chats
                .iter()
                .filter(|(_, title)| title.is_some_and(|t| t.trim().eq_ignore_ascii_case(key)))
                .map(|(id, _)| *id)
                .collect(),
        ),
        _ => None,
    }
}
