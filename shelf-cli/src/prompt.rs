// The Shelf prompt shown between command executions.

use crate::terminal::color;
use std::{
    collections::VecDeque,
    env,
    io::{self, Write},
    path::PathBuf,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

#[derive(Default)]
pub(crate) struct PromptInput {
    pub(crate) ready: VecDeque<u8>,
    start_matched: usize,
    paste: Option<Vec<u8>>,
    after_cr: bool,
}

impl PromptInput {
    pub(crate) fn awaiting_marker(&self) -> bool {
        self.start_matched > 0 || self.paste.is_some()
    }

    pub(crate) fn push(&mut self, byte: u8) {
        if let Some(paste) = &mut self.paste {
            paste.push(byte);
            if paste.ends_with(PASTE_END) {
                let mut paste = self.paste.take().unwrap();
                paste.truncate(paste.len() - PASTE_END.len());
                for byte in paste {
                    self.queue(byte);
                }
            }
            return;
        }

        if byte == PASTE_START[self.start_matched] {
            self.start_matched += 1;
            if self.start_matched == PASTE_START.len() {
                self.start_matched = 0;
                self.paste = Some(Vec::new());
            }
        } else {
            for &pending in &PASTE_START[..self.start_matched] {
                self.queue(pending);
            }
            self.start_matched = 0;
            if byte == PASTE_START[0] {
                self.start_matched = 1;
            } else {
                self.queue(byte);
            }
        }
    }

    fn queue(&mut self, byte: u8) {
        if !(self.after_cr && byte == b'\n') {
            self.ready.push_back(byte);
        }
        self.after_cr = byte == b'\r';
    }
}

pub(crate) fn prompt_prefix(name: &str, cwd: &std::path::Path) -> String {
    let user = env::var("USER").unwrap_or_else(|_| "user".into());
    let host =
        std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_else(|_| "localhost".into());
    let home = env::var_os("HOME").map(PathBuf::from);
    let path = home
        .and_then(|home| cwd.strip_prefix(home).ok())
        .map(|p| format!("~/{}", p.display()))
        .unwrap_or_else(|| cwd.display().to_string());

    // Environment/path strings are display data, not terminal escape sequences.
    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    format!(
        "{}@{}:{} [bash] [{}] $ ",
        clean(&user),
        clean(host.trim()),
        clean(&path),
        name
    )
}

pub(crate) fn draw_prompt(prefix: &str, line: &[u8]) -> io::Result<()> {
    let mut output = io::stdout().lock();
    write_prompt(&mut output, prefix, &String::from_utf8_lossy(line))?;
    output.flush()
}

fn write_prompt(output: &mut impl Write, prefix: &str, input: &str) -> io::Result<()> {
    if !prefix.is_empty() {
        write!(output, "{}{prefix}{}", color::ACCENT, color::DEFAULT)?;
    }
    output.write_all(input.as_bytes())
}

// A full last column wraps only when the terminal receives the next printable cell.
fn wrapped_row_starts(text: &str, columns: usize) -> Vec<usize> {
    let mut starts = vec![0];
    let mut column = 0;
    for (offset, grapheme) in text.grapheme_indices(true) {
        let width = grapheme.width().min(columns);
        if width > 0 && column + width > columns {
            starts.push(offset);
            column = 0;
        }
        column += width;
    }
    starts
}

pub(crate) fn backspace(
    output: &mut impl Write,
    prefix: &str,
    line: &mut Vec<u8>,
    size: portable_pty::PtySize,
) -> io::Result<()> {
    if line.is_empty() {
        return Ok(());
    }

    let columns = usize::from(size.cols.max(1));
    let height = usize::from(size.rows.max(1));
    let mut displayed = format!("{prefix}{}", String::from_utf8_lossy(line));
    let old_rows = wrapped_row_starts(&displayed, columns);
    let rows_up = old_rows.len().min(height) - 1;

    // Remove one displayed character, including combining marks. Input may end mid-UTF-8 sequence.
    let keep = match std::str::from_utf8(line) {
        Ok(text) => text.grapheme_indices(true).next_back().unwrap().0,
        Err(error) => error.valid_up_to(),
    };
    line.truncate(keep);
    displayed.truncate(prefix.len() + keep);

    // If the command filled the screen, redraw from its first still-visible row.
    let rows = wrapped_row_starts(&displayed, columns);
    let visible_start = rows[rows.len().saturating_sub(height)];

    write!(output, "\r")?;
    if rows_up > 0 {
        write!(output, "\x1b[{rows_up}A")?;
    }
    write!(output, "\x1b[J")?;
    let visible_prefix = &prefix[visible_start.min(prefix.len())..];
    let visible_input = &displayed[visible_start.max(prefix.len())..];
    write_prompt(output, visible_prefix, visible_input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use portable_pty::PtySize;

    fn check_deletions(prefix: &str, input: &str, history: &str) {
        let size = PtySize {
            cols: 10,
            rows: 6,
            ..PtySize::default()
        };
        let fresh_screen = |line: &[u8]| {
            let mut terminal = vt100::Parser::new(size.rows, size.cols, 0);
            terminal.process(history.as_bytes());
            terminal.process(color::ACCENT.as_bytes());
            terminal.process(prefix.as_bytes());
            terminal.process(color::DEFAULT.as_bytes());
            terminal.process(line);
            terminal
        };
        let mut line = input.as_bytes().to_vec();
        let mut terminal = fresh_screen(&line);
        for (keep, _) in input.grapheme_indices(true).rev() {
            let mut redraw = Vec::new();
            backspace(&mut redraw, prefix, &mut line, size).unwrap();
            terminal.process(&redraw);
            assert_eq!(line, &input.as_bytes()[..keep]);
            let expected = fresh_screen(&line);
            assert_eq!(terminal.screen().contents(), expected.screen().contents());
            assert_eq!(
                terminal.screen().contents_formatted(),
                expected.screen().contents_formatted()
            );
            assert_eq!(
                terminal.screen().cursor_position(),
                expected.screen().cursor_position()
            );
        }
        terminal.process(b"x");
        assert_eq!(
            terminal.screen().contents(),
            fresh_screen(b"x").screen().contents()
        );
    }

    #[test]
    fn backspace_redraws_across_wraps_and_keeps_previous_output() {
        check_deletions("long prompt $ ", "abcdefghijklmnopqrstuv", "history\r\n");
    }

    #[test]
    fn backspace_handles_wide_and_combining_characters_at_the_margin() {
        check_deletions("shelf $ ", "a界e\u{301}123456界x", "history\r\n");
    }

    #[test]
    fn backspace_restores_the_prompt_after_scrolling_offscreen() {
        check_deletions("$ ", &"1234567890".repeat(12), "");
    }
}
