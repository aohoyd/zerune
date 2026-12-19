use futures::StreamExt;
use futures::stream::{self, BoxStream};
use zerune_proto::AgentEvent;

use crate::HarnessError;

const OPEN_TAG: &str = "<SYSTEM_MESSAGE>";
const CLOSE_TAG: &str = "</SYSTEM_MESSAGE>";
const WAKEUP_MARKER: &str = "[Message]";

#[derive(Default)]
struct EchoStrip {
    pending: String,
    inside_block: bool,
}

impl EchoStrip {
    fn push(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        let mut visible = String::new();
        loop {
            if self.inside_block {
                match self.pending.find(CLOSE_TAG) {
                    Some(start) => {
                        self.pending.drain(..start + CLOSE_TAG.len());
                        self.inside_block = false;
                    }
                    None => {
                        let keep = partial_tag_suffix(&self.pending, CLOSE_TAG);
                        self.pending.drain(..self.pending.len() - keep);
                        return visible;
                    }
                }
                continue;
            }
            let Some(start) = self.pending.find(OPEN_TAG) else {
                let keep = partial_tag_suffix(&self.pending, OPEN_TAG);
                visible.extend(self.pending.drain(..self.pending.len() - keep));
                return visible;
            };
            visible.extend(self.pending.drain(..start));
            let body = self.pending[OPEN_TAG.len()..].trim_start();
            if body.starts_with(WAKEUP_MARKER) {
                self.inside_block = true;
                self.pending.drain(..OPEN_TAG.len());
            } else if WAKEUP_MARKER.starts_with(body) {
                return visible;
            } else {
                visible.extend(self.pending.drain(..OPEN_TAG.len()));
            }
        }
    }

    fn finish(&mut self) -> String {
        let inside_block = std::mem::take(&mut self.inside_block);
        let pending = std::mem::take(&mut self.pending);
        if inside_block { String::new() } else { pending }
    }
}

fn partial_tag_suffix(text: &str, tag: &str) -> usize {
    (1..tag.len())
        .rev()
        .find(|&len| text.ends_with(&tag[..len]))
        .unwrap_or(0)
}

#[derive(Default)]
pub(crate) struct SystemMessageEchoFilter {
    text: EchoStrip,
    reasoning: EchoStrip,
}

impl SystemMessageEchoFilter {
    pub(crate) fn apply(&mut self, event: AgentEvent) -> Vec<AgentEvent> {
        match event {
            AgentEvent::TextDelta { text } => text_delta(self.text.push(&text)),
            AgentEvent::ReasoningDelta { text } => reasoning_delta(self.reasoning.push(&text)),
            boundary @ (AgentEvent::SessionStarted { .. }
            | AgentEvent::AssistantMessageCompleted { .. }
            | AgentEvent::Steered { .. }
            | AgentEvent::UserMessage { .. }
            | AgentEvent::Done { .. }) => {
                let mut events = self.finish();
                events.push(boundary);
                events
            }
            event => vec![event],
        }
    }

    pub(crate) fn finish(&mut self) -> Vec<AgentEvent> {
        let mut events = reasoning_delta(self.reasoning.finish());
        events.extend(text_delta(self.text.finish()));
        events
    }
}

fn text_delta(text: String) -> Vec<AgentEvent> {
    if text.is_empty() {
        Vec::new()
    } else {
        vec![AgentEvent::TextDelta { text }]
    }
}

fn reasoning_delta(text: String) -> Vec<AgentEvent> {
    if text.is_empty() {
        Vec::new()
    } else {
        vec![AgentEvent::ReasoningDelta { text }]
    }
}

pub(crate) fn strip_system_message_echoes(
    events: BoxStream<'static, Result<AgentEvent, HarnessError>>,
) -> BoxStream<'static, Result<AgentEvent, HarnessError>> {
    let mut filter = SystemMessageEchoFilter::default();
    events
        .map(Some)
        .chain(stream::once(async { None }))
        .flat_map(move |item| {
            let filtered: Vec<Result<AgentEvent, HarnessError>> = match item {
                Some(Ok(event)) => filter.apply(event).into_iter().map(Ok).collect(),
                Some(Err(error)) => filter
                    .finish()
                    .into_iter()
                    .map(Ok)
                    .chain([Err(error)])
                    .collect(),
                None => filter.finish().into_iter().map(Ok).collect(),
            };
            stream::iter(filtered)
        })
        .boxed()
}
