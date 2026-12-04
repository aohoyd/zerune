//! Project a document parse onto the physical lines used for annotations.
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

#[derive(Default)]
pub(super) struct Line {
    pub kind: Kind,
    pub list_depth: usize,
    pub marker: Option<String>,
    pub text: String,
    pub runs: Vec<Run>,
}

#[derive(Default, PartialEq, Eq)]
pub(super) enum Kind {
    #[default]
    Prose,
    Heading(usize),
    Code,
    Fence,
    HeadingUnderline,
    Source,
}

pub(super) struct Run {
    pub range: Range<usize>,
    pub style: Inline,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Inline {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}

impl Line {
    fn push(&mut self, text: &str, style: Inline) {
        let start = self.text.len();
        self.text.push_str(text);
        if style == Inline::default() || text.is_empty() {
            return;
        }
        let end = self.text.len();
        if let Some(last) = self.runs.last_mut()
            && last.style == style
            && last.range.end == start
        {
            last.range.end = end;
        } else {
            self.runs.push(Run {
                range: start..end,
                style,
            });
        }
    }
}

pub(super) fn parse(src: &str) -> Vec<Line> {
    let source: Vec<_> = src.lines().collect();
    let mut rows: Vec<Line> = source.iter().map(|_| Line::default()).collect();
    if rows.is_empty() {
        return rows;
    }
    let starts: Vec<_> = src
        .split_inclusive('\n')
        .scan(0, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some(start)
        })
        .collect();
    let line_at = |byte: usize| {
        starts
            .partition_point(|&start| start <= byte)
            .saturating_sub(1)
    };
    let mut lists = Vec::new();
    let mut styles = vec![Inline::default()];
    // Rune's Rendered::source_ranges maps visible search text, omitting delimiters.
    // The parser's block events include those rows and ordered list starts.
    let opts = Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;
    let mut events = Parser::new_ext(src, opts).into_offset_iter();
    while let Some((event, range)) = events.next() {
        let first = line_at(range.start);
        let last = line_at(range.end.saturating_sub(1));
        let style = *styles.last().unwrap();
        match event {
            Event::Start(Tag::List(start)) => lists.push(start),
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                let marker = match lists.last_mut() {
                    Some(Some(n)) => {
                        let marker = format!("{n}.");
                        *n += 1;
                        marker
                    }
                    _ => "•".to_owned(),
                };
                for row in &mut rows[first..=last] {
                    if row.marker.is_none() {
                        row.list_depth = lists.len();
                    }
                }
                if let Some(outer) = &mut rows[first].marker {
                    outer.push(' ');
                    outer.push_str(&marker);
                } else {
                    rows[first].marker = Some(marker);
                }
            }
            Event::Start(Tag::Heading { level, .. }) => {
                for row in &mut rows[first..=last] {
                    row.kind = Kind::Heading(level as usize);
                }
                if first < last {
                    rows[last].kind = Kind::HeadingUnderline;
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                for row in &mut rows[first..=last] {
                    row.kind = Kind::Code;
                }
                if let CodeBlockKind::Fenced(_) = kind {
                    rows[first].kind = Kind::Fence;
                    let opening = &src[range.clone()];
                    let fence = opening.as_bytes()[0];
                    let length = opening.bytes().take_while(|&b| b == fence).count();
                    let closing = source[last].trim();
                    if first != last
                        && closing.len() >= length
                        && closing.bytes().all(|b| b == fence)
                    {
                        rows[last].kind = Kind::Fence;
                    }
                }
            }
            Event::Start(Tag::Emphasis) => styles.push(Inline {
                italic: true,
                ..style
            }),
            Event::Start(Tag::Strong) => styles.push(Inline {
                bold: true,
                ..style
            }),
            Event::End(TagEnd::Emphasis | TagEnd::Strong) => {
                styles.pop();
            }
            Event::Start(
                tag @ (Tag::BlockQuote(_)
                | Tag::Table(_)
                | Tag::HtmlBlock
                | Tag::Image { .. }
                | Tag::Link { .. }),
            ) => {
                if matches!(tag, Tag::Image { .. } | Tag::Link { .. }) {
                    // Show the destination inline while preserving surrounding formatting.
                    for (row, part) in rows[first..=last].iter_mut().zip(src[range].lines()) {
                        row.push(part, style);
                    }
                } else {
                    for row in &mut rows[first..=last] {
                        row.kind = Kind::Source;
                    }
                }
                let mut depth = 1;
                for (event, _) in events.by_ref() {
                    match event {
                        Event::Start(_) => depth += 1,
                        Event::End(_) => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 {
                        break;
                    }
                }
            }
            Event::Code(text) if first == last => {
                rows[first].push(
                    &text,
                    Inline {
                        code: true,
                        ..style
                    },
                );
            }
            Event::Code(_) => {
                // Keep physical line boundaries even when CommonMark collapses a newline inside a span.
                for (row, part) in rows[first..=last].iter_mut().zip(src[range].lines()) {
                    row.push(
                        part,
                        Inline {
                            code: true,
                            ..style
                        },
                    );
                }
            }
            Event::Text(text) | Event::InlineHtml(text) => {
                if matches!(rows[first].kind, Kind::Code | Kind::Fence | Kind::Source) {
                    continue;
                }
                for (row, part) in rows[first..=last].iter_mut().zip(text.split('\n')) {
                    row.push(part.trim_end_matches('\r'), style);
                }
            }
            Event::TaskListMarker(checked) => {
                rows[first].push(if checked { "☑ " } else { "☐ " }, style);
            }
            _ => {}
        }
    }
    rows
}
