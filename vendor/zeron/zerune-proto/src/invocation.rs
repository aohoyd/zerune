use serde::{Deserialize, Serialize};
use std::ops::Range;

pub const INVOCATION_SCHEME: &str = "zeron-invoke:";

fn escape_label(label: &str) -> String {
    label
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('`', "\\`")
}

pub fn native_skill_identity(path: &str) -> bool {
    path.starts_with("opencode-skill:") || path.starts_with("harness-skill:")
}

pub fn valid_invocation_name(name: &str) -> bool {
    !name.is_empty() && !name.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub fn valid_skill_path(path: &str) -> bool {
    !path.is_empty() && !path.chars().any(char::is_control)
}

pub fn valid_skill_command_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillCommand {
    pub name: String,
    pub harness: crate::HarnessId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    pub name: String,
    pub path: String,
    pub description: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<SkillCommand>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Invocation {
    Command {
        name: String,
    },
    Skill {
        name: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<SkillCommand>,
    },
}

impl Invocation {
    pub fn name(&self) -> &str {
        match self {
            Self::Command { name } | Self::Skill { name, .. } => name,
        }
    }
    pub fn prefix(&self) -> char {
        match self {
            Self::Command { .. } => '/',
            Self::Skill { .. } => '$',
        }
    }
    pub fn detail(&self) -> String {
        match self {
            Self::Command { name } => format!("/{name}"),
            Self::Skill { path, .. } => path.clone(),
        }
    }
    pub fn link(&self) -> String {
        let json = serde_json::to_vec(self).expect("invocation serializes");
        let payload: String = json.iter().map(|b| format!("{b:02x}")).collect();
        let label = escape_label(self.name());
        format!("[{}{label}]({INVOCATION_SCHEME}{payload})", self.prefix())
    }
    pub fn prompt_text(&self) -> String {
        match self {
            Self::Command { name } => format!("/{name}"),
            Self::Skill { name, path, .. } => {
                if native_skill_identity(path) {
                    return name.clone();
                }
                let path: String = path
                    .bytes()
                    .map(|b| {
                        if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
                            (b as char).to_string()
                        } else {
                            format!("%{b:02X}")
                        }
                    })
                    .collect();
                format!("[${}]({path})", escape_label(name))
            }
        }
    }
}

pub fn invocation_links(text: &str) -> Vec<(Range<usize>, Invocation)> {
    if !text.contains(INVOCATION_SCHEME) {
        return Vec::new();
    }
    let mut links = Vec::new();
    let mut image_depth = 0;
    for (event, range) in pulldown_cmark::Parser::new(text).into_offset_iter() {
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
            continue;
        }
        let pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { dest_url, .. }) = event else {
            continue;
        };
        let Some(hex) = dest_url.strip_prefix(INVOCATION_SCHEME) else {
            continue;
        };
        let (start, end) = (range.start, range.end);
        if hex.len() % 2 != 0 || !hex.is_ascii() {
            continue;
        }
        let bytes: Option<Vec<u8>> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
            .collect();
        let Some(invocation) = bytes.and_then(|b| serde_json::from_slice::<Invocation>(&b).ok())
        else {
            continue;
        };
        if !valid_invocation_name(invocation.name()) {
            continue;
        }
        if let Invocation::Skill { path, command, .. } = &invocation
            && (!valid_skill_path(path)
                || command
                    .as_ref()
                    .is_some_and(|command| !valid_skill_command_name(&command.name)))
        {
            continue;
        }
        let canonical = invocation.link();
        let source = &text[start..end];
        if (canonical == source || canonical.replace("\\`", "`") == source)
            && links
                .last()
                .is_none_or(|(r, _): &(Range<usize>, Invocation)| r.end <= start)
        {
            links.push((start..end, invocation));
        }
    }
    links
}

pub fn validate_harness_invocations(text: &str, harness: crate::HarnessId) -> Result<(), String> {
    for (_, invocation) in invocation_links(text) {
        if let Invocation::Skill {
            name,
            path,
            command: Some(command),
        } = invocation
            && native_skill_identity(&path)
            && command.harness != harness
        {
            return Err(format!(
                "Skill ${name} is native to {:?} and cannot be sent to {:?}",
                command.harness, harness
            ));
        }
    }
    Ok(())
}

pub fn harness_prompt(text: &str, harness: crate::HarnessId) -> String {
    let text = crate::annotation::annotation_prompt(&crate::file_mentions::file_mention_prompt(
        &crate::attachment_mentions::attachment_mention_prompt(
            &crate::chat_mentions::chat_mention_prompt(text),
        ),
    ));
    if harness == crate::HarnessId::Codex {
        return text;
    }
    let mut result = String::new();
    let mut at = 0;
    for (range, invocation) in invocation_links(&text) {
        result.push_str(&text[at..range.start]);
        match &invocation {
            Invocation::Skill {
                command: Some(command),
                ..
            } if command.harness == harness
                && text[..range.start]
                    .trim_matches([' ', '\t', '\r', '\n'])
                    .is_empty() =>
            {
                result.push_str(&format!("/{}", command.name));
            }
            Invocation::Skill {
                path,
                command: Some(command),
                ..
            } if native_skill_identity(path) && command.harness == harness => {
                result.push_str(&format!("Use the skill /{}", command.name));
            }
            Invocation::Skill { .. } => {
                result.push_str("Use the skill ");
                result.push_str(&invocation.prompt_text());
            }
            _ => result.push_str(&invocation.prompt_text()),
        }
        at = range.end;
    }
    result.push_str(&text[at..]);
    result
}

pub fn invocation_prompt(text: &str) -> String {
    let text = &crate::annotation::annotation_prompt(
        &crate::attachment_mentions::attachment_mention_prompt(text),
    );
    let mut result = String::new();
    let mut at = 0;
    for (range, invocation) in invocation_links(text) {
        result.push_str(&text[at..range.start]);
        result.push_str(&invocation.prompt_text());
        at = range.end;
    }
    result.push_str(&text[at..]);
    result
}

pub fn leading_command(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim_start_matches([' ', '\t', '\r', '\n']);
    let indent = text[..text.len() - trimmed.len()]
        .rsplit(['\n', '\r'])
        .next()
        .unwrap_or_default();
    if indent.contains('\t') || indent.len() >= 4 {
        return None;
    }
    let rest = trimmed.strip_prefix('/')?;
    let mut parts = rest.splitn(2, char::is_whitespace);
    let name = parts.next().filter(|name| !name.is_empty())?;
    Some((name, parts.next().unwrap_or_default().trim()))
}
