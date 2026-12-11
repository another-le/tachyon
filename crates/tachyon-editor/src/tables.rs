//! Markdown table helpers:
//! - "Insert table..." (command palette / right-click): opens a compact input overlay where you
//!   type `rows x cols` (e.g. `3x4`, `3 4`, or just press Enter for `3x3`) and inserts a Markdown
//!   table at the caret with the caret placed in the first header cell.
//! - Table Enter continuation: pressing Enter after a header row (`| A | B |`) automatically adds
//!   the separator row (`| --- | --- |`) and first empty data row; pressing Enter on a non-empty
//!   data row appends a new empty row; pressing Enter on an empty row deletes it and exits the
//!   table with a blank line below.
//! - Tab / Shift+Tab inside a table row jumps to the next / previous cell.

use gpui::Context;
use tachyon_doc::DocMode;
use tachyon_md::BlockKind;

use crate::editor::Editor;
use crate::movement;
use crate::picker::Picker;

/// Title of the "Insert table" input overlay.
pub(crate) const TABLE_PICKER_TITLE: &str = "Insert table";

const DEFAULT_ROWS: usize = 3;
const DEFAULT_COLS: usize = 3;
const MAX_ROWS: usize = 50;
const MAX_COLS: usize = 20;

/// Parses a `rows x cols` specification (`"3x4"`, `"3*4"`, `"3×4"`, `"3 4"`, `"3,4"`, or empty
/// for the default `3x3`). Returns `(rows, cols)` where `rows` is total visible rows (1 header +
/// at least 1 data row).
pub(crate) fn parse_dimensions(input: &str) -> Result<(usize, usize), String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok((DEFAULT_ROWS, DEFAULT_COLS));
    }
    let parts: Vec<&str> = trimmed
        .split(['x', 'X', '*', '\u{00d7}', ',', ' ', '\t'])
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() != 2 {
        return Err(format!("Enter rows x cols, e.g. 3x4 (1-{MAX_ROWS} rows, 1-{MAX_COLS} cols)"));
    }
    let rows: usize =
        parts[0].parse().map_err(|_| format!("Rows must be a number from 1 to {MAX_ROWS}"))?;
    let cols: usize =
        parts[1].parse().map_err(|_| format!("Columns must be a number from 1 to {MAX_COLS}"))?;
    if !(1..=MAX_ROWS).contains(&rows) || !(1..=MAX_COLS).contains(&cols) {
        return Err(format!("Use 1-{MAX_ROWS} rows and 1-{MAX_COLS} cols (e.g. 3x4)"));
    }
    Ok((rows, cols))
}

/// Builds a Markdown pipe table with `rows` visible rows (1 header + `max(rows - 1, 1)` data rows)
/// and `cols` columns. Returns `(markdown, caret_offset)` where `caret_offset` lands inside the
/// first header cell.
pub(crate) fn build_table(rows: usize, cols: usize) -> (String, usize) {
    let data_rows = rows.saturating_sub(1).max(1);
    let empty_row = make_empty_row("", cols);
    let sep_row = make_separator_row("", cols);
    let mut out = String::new();
    out.push_str(&empty_row);
    out.push('\n');
    out.push_str(&sep_row);
    for _ in 0..data_rows {
        out.push('\n');
        out.push_str(&empty_row);
    }
    // Inside the first cell: "| <caret> | ..."
    (out, 2)
}

fn make_empty_row(indent: &str, cols: usize) -> String {
    let mut row = String::with_capacity(indent.len() + cols * 4 + 1);
    row.push_str(indent);
    row.push('|');
    for _ in 0..cols {
        row.push_str("  |");
    }
    row
}

fn make_separator_row(indent: &str, cols: usize) -> String {
    let mut row = String::with_capacity(indent.len() + cols * 6 + 1);
    row.push_str(indent);
    row.push('|');
    for _ in 0..cols {
        row.push_str(" --- |");
    }
    row
}

/// A parsed pipe-table line (without its trailing `\n`).
#[derive(Debug, PartialEq, Eq)]
struct PipeRow<'a> {
    indent: &'a str,
    cols: usize,
    empty: bool,
    is_separator: bool,
}

/// Parses a single Markdown pipe-table line. Requires leading optional whitespace + `|` and
/// trailing `|` + optional whitespace, with at least one cell between pipes.
fn parse_pipe_row(line: &str) -> Option<PipeRow<'_>> {
    let indent_len = line.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
    let indent = &line[..indent_len];
    let trimmed = line[indent_len..].trim_end_matches([' ', '\t']);
    let inner = trimmed.strip_prefix('|')?.strip_suffix('|')?;
    if inner.is_empty() {
        return None;
    }
    let cells: Vec<&str> = inner.split('|').collect();
    let cols = cells.len();
    let empty = cells.iter().all(|cell| cell.trim().is_empty());
    let is_separator = cells.iter().all(|cell| {
        let c = cell.trim();
        !c.is_empty() && c.bytes().all(|b| matches!(b, b'-' | b':')) && c.contains('-')
    });
    Some(PipeRow { indent, cols, empty, is_separator })
}

/// Byte offsets (relative to line start) of each cell's editable start position (`| <pos>`).
fn cell_positions(line: &str) -> Vec<usize> {
    let mut positions = Vec::new();
    let bytes = line.as_bytes();
    let pipes: Vec<usize> =
        bytes.iter().enumerate().filter_map(|(i, &b)| (b == b'|').then_some(i)).collect();
    for pair in pipes.windows(2) {
        let mut pos = pair[0] + 1;
        if pos < pair[1] && bytes[pos] == b' ' {
            pos += 1;
        }
        positions.push(pos);
    }
    positions
}

impl Editor {
    /// Action handler for `editor::InsertTable`.
    pub(crate) fn insert_table(
        &mut self,
        _: &crate::editor::InsertTable,
        _: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.open_table_picker(cx);
    }

    /// Opens the "Insert table" input overlay (reusing `Picker`'s centered field).
    pub(crate) fn open_table_picker(&mut self, cx: &mut Context<Self>) {
        let mut picker = Picker::new(TABLE_PICKER_TITLE, "", Vec::new(), 0);
        picker.table_input = true;
        self.open_picker(picker, cx);
    }

    /// Enter in the "Insert table" overlay: parses `rows x cols`, inserts the table at the caret,
    /// and places the caret in the first header cell. Invalid input keeps the overlay open with
    /// the error shown.
    pub(crate) fn commit_table_picker(&mut self, cx: &mut Context<Self>) {
        let query = match self.picker.as_ref() {
            Some(picker) if picker.table_input => picker.query.clone(),
            _ => return,
        };
        let (rows, cols) = match parse_dimensions(&query) {
            Ok(dims) => dims,
            Err(problem) => {
                if let Some(picker) = &mut self.picker {
                    picker.problem = Some(problem);
                    cx.notify();
                }
                return;
            }
        };
        self.picker = None;
        let (table, caret_in_table) = build_table(rows, cols);
        let range = self.selection.clone();
        let start = range.start;
        let rope = self.doc.buffer().rope();
        let line_start = movement::home(rope, start);
        let prefix = if start == 0 {
            ""
        } else if start == line_start && line_start >= 1 && rope.byte(line_start - 1) == b'\n' {
            let prev_empty = line_start >= 2 && rope.byte(line_start - 2) == b'\n';
            if prev_empty { "" } else { "\n" }
        } else {
            "\n\n"
        };
        let suffix =
            if range.end < self.doc.len() && rope.byte(range.end) == b'\n' { "\n" } else { "\n\n" };
        let inserted = format!("{prefix}{table}{suffix}");
        let caret = start + prefix.len() + caret_in_table;
        self.replace_selection_with(range, &inserted, cx);
        if !self.locked {
            self.move_to(caret, false, cx);
        }
    }

    /// Enter inside a Markdown pipe table:
    /// - On an empty data row (`|  |  |`), deletes it and inserts a blank line to exit the table.
    /// - On a freshly typed header row (no separator below and no pipe row above), inserts the
    ///   separator row and first empty data row, placing the caret in the first data cell.
    /// - On any other table row, inserts a new empty row with the same column count and places the
    ///   caret in its first cell.
    pub(crate) fn table_newline(&mut self, cx: &mut Context<Self>) -> bool {
        if self.doc.mode() != DocMode::Markdown || !self.selection.is_empty() {
            return false;
        }
        let head = self.head();
        if self.doc.block_at(head).is_some_and(|i| {
            matches!(
                self.doc.blocks()[i].parsed().kind,
                BlockKind::CodeBlock { .. } | BlockKind::Html
            )
        }) {
            return false;
        }
        let rope = self.doc.buffer().rope();
        let line_ix = rope.byte_to_line(head);
        let line_start = rope.line_to_byte(line_ix);
        let line_end = movement::end(rope, head);
        let line = rope.byte_slice(line_start..line_end).to_string();
        let Some(row) = parse_pipe_row(&line) else { return false };

        // Empty data row -> double-Enter exit: remove the empty row and leave a blank line.
        if row.empty && !row.is_separator {
            self.replace(line_start..line_end, "\n", cx);
            return true;
        }

        let prev_is_pipe = line_ix > 0 && {
            let prev_start = rope.line_to_byte(line_ix - 1);
            let prev_end = movement::end(rope, prev_start);
            let prev_line = rope.byte_slice(prev_start..prev_end).to_string();
            parse_pipe_row(&prev_line).is_some()
        };
        let next_is_sep = line_ix + 1 < rope.len_lines() && {
            let next_start = rope.line_to_byte(line_ix + 1);
            let next_end = movement::end(rope, next_start);
            let next_line = rope.byte_slice(next_start..next_end).to_string();
            parse_pipe_row(&next_line).is_some_and(|r| r.is_separator)
        };

        let indent = row.indent.to_owned();
        let empty_row = make_empty_row(&indent, row.cols);
        let (inserted, caret_rel) = if !row.is_separator && !prev_is_pipe && !next_is_sep {
            // Fresh header row: add separator + first empty data row.
            let sep_row = make_separator_row(&indent, row.cols);
            let text = format!("\n{sep_row}\n{empty_row}");
            let caret_rel = 1 + sep_row.len() + 1 + indent.len() + 2;
            (text, caret_rel)
        } else {
            // Existing table row: append a new empty data row.
            let text = format!("\n{empty_row}");
            let caret_rel = 1 + indent.len() + 2;
            (text, caret_rel)
        };

        self.replace(line_end..line_end, &inserted, cx);
        if !self.locked {
            self.move_to(line_end + caret_rel, false, cx);
        }
        true
    }

    /// Tab / Shift+Tab inside a Markdown pipe table row: moves the caret to the next or previous
    /// cell on the same row.
    pub(crate) fn table_tab(&mut self, backward: bool, cx: &mut Context<Self>) -> bool {
        if self.doc.mode() != DocMode::Markdown || !self.selection.is_empty() {
            return false;
        }
        let head = self.head();
        let rope = self.doc.buffer().rope();
        let line_start = movement::home(rope, head);
        let line_end = movement::end(rope, head);
        let line = rope.byte_slice(line_start..line_end).to_string();
        let Some(row) = parse_pipe_row(&line) else { return false };
        if row.is_separator {
            return false;
        }
        let positions = cell_positions(&line);
        if positions.is_empty() {
            return false;
        }
        let rel = head - line_start;
        let target = if backward {
            positions.iter().rev().find(|&&p| p < rel).copied()
        } else {
            positions.iter().find(|&&p| p > rel).copied()
        };
        if let Some(pos) = target {
            self.move_to(line_start + pos, false, cx);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{build_table, parse_dimensions, parse_pipe_row};

    #[test]
    fn parse_dimensions_accepts_common_separators_and_defaults() {
        assert_eq!(parse_dimensions(""), Ok((3, 3)));
        assert_eq!(parse_dimensions("  "), Ok((3, 3)));
        assert_eq!(parse_dimensions("3x4"), Ok((3, 4)));
        assert_eq!(parse_dimensions("4X2"), Ok((4, 2)));
        assert_eq!(parse_dimensions("5 3"), Ok((5, 3)));
        assert_eq!(parse_dimensions("2, 6"), Ok((2, 6)));
        assert_eq!(parse_dimensions("3*4"), Ok((3, 4)));
        assert!(parse_dimensions("0x3").is_err());
        assert!(parse_dimensions("3x0").is_err());
        assert!(parse_dimensions("99x3").is_err());
        assert!(parse_dimensions("abc").is_err());
    }

    #[test]
    fn build_table_produces_header_separator_and_data_rows() {
        let (md, caret) = build_table(3, 2);
        assert_eq!(md, "|  |  |\n| --- | --- |\n|  |  |\n|  |  |");
        assert_eq!(caret, 2);
    }

    #[test]
    fn parse_pipe_row_classifies_header_separator_and_empty_rows() {
        let header = parse_pipe_row("| A | B |").unwrap();
        assert_eq!((header.cols, header.empty, header.is_separator), (2, false, false));

        let sep = parse_pipe_row("| --- | :---: |").unwrap();
        assert_eq!((sep.cols, sep.empty, sep.is_separator), (2, false, true));

        let empty = parse_pipe_row("|  |  |").unwrap();
        assert_eq!((empty.cols, empty.empty, empty.is_separator), (2, true, false));

        assert!(parse_pipe_row("plain text").is_none());
    }
}
