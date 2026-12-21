//! A logical line stream from PTY output, independent of wrapping, viewport and scrollback.
//! Only the current line can be edited. A fixed head and sliding tail bound even unbroken lines.

use std::collections::VecDeque;

const HALF: usize = 8_000;
const OMITTED: &str = "\n[… output omitted …]\n";

#[derive(Default)]
pub(super) struct Text {
    head: Vec<char>,
    tail: VecDeque<char>,
    end: usize,
    line: usize,
    cursor: usize,
    ambiguous_redraw: bool,
}

impl Text {
    pub(super) fn bytes(&self) -> usize {
        (self.head.capacity() + self.tail.capacity()) * size_of::<char>()
    }

    pub(super) fn blank(&self) -> bool {
        self.head
            .iter()
            .chain(&self.tail)
            .all(|c| c.is_whitespace())
    }

    pub(super) fn fits_command(&self, bytes: usize) -> bool {
        !self.ambiguous_redraw
            && !self
                .head
                .strip_suffix(&['\n'])
                .unwrap_or(&self.head)
                .contains(&'\n')
            && !self.blank()
            && self.end <= bytes
            && self.head.iter().map(|c| c.len_utf8()).sum::<usize>() <= bytes
    }

    pub(super) fn finish(self) -> Box<str> {
        let omitted = self.end > self.head.len() + self.tail.len();
        let mut out: String = self.head.into_iter().collect();
        if omitted {
            out.push_str(OMITTED);
        }
        out.extend(self.tail);
        if out.ends_with('\n') {
            out.pop();
        }
        out.into_boxed_str()
    }

    fn put(&mut self, c: char) {
        if self.cursor == self.end {
            if self.end < HALF {
                self.head.push(c);
            } else {
                if self.tail.len() == HALF {
                    self.tail.pop_front();
                }
                self.tail.push_back(c);
            }
            self.end = self.end.saturating_add(1);
        } else if let Some(slot) = self.head.get_mut(self.cursor) {
            *slot = c;
        } else if let Some(index) = self.cursor.checked_sub(self.end - self.tail.len()) {
            self.tail[index] = c;
        }
        self.cursor = self.cursor.saturating_add(1);
    }

    fn erase_to_end(&mut self) {
        self.tail
            .truncate(self.cursor.saturating_sub(self.end - self.tail.len()));
        self.head.truncate(self.cursor);
        self.end = self.cursor;
    }
}

impl vte::Perform for Text {
    fn print(&mut self, c: char) {
        if !c.is_control() {
            self.put(c);
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => {
                self.cursor = self.end;
                self.put('\n');
                self.line = self.end;
            }
            b'\r' => self.cursor = self.line,
            8 => self.cursor = self.cursor.saturating_sub(1).max(self.line),
            b'\t' => self.put('\t'),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &vte::Params, _: &[u8], ignore: bool, action: char) {
        if ignore {
            self.ambiguous_redraw = true;
            return;
        }
        let parameter = params
            .iter()
            .next()
            .and_then(|p| p.first())
            .copied()
            .unwrap_or(0);
        let count = usize::from(parameter.max(1));
        match action {
            'K' if parameter == 0 => self.erase_to_end(),
            'K' if parameter == 2 => {
                self.cursor = self.line;
                self.erase_to_end();
            }
            'D' => self.cursor = self.cursor.saturating_sub(count).max(self.line),
            'G' | 'C' => {
                let target = if action == 'G' {
                    self.line + count - 1
                } else {
                    self.cursor + count
                };
                self.cursor = self.end.min(target);
                // Bound expansion from hostile cursor motions.
                for _ in 0..target.saturating_sub(self.end).min(256) {
                    self.put(' ');
                }
            }
            'm' | 'h' | 'l' => {}
            // Readline can insert/delete cells or redraw previous rows. This
            // logical line buffer can't certify the resulting command.
            _ => self.ambiguous_redraw = true,
        }
    }
}
