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
pub(crate) const TABLE_PICKER_TITLE: &str = "插入表格";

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
        .split([',', '\u{ff0c}', ' ', '\t', 'x', 'X', '*', '\u{00d7}'])
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() != 2 {
        return Err(format!("请输入 行数,列数，例如 3,4（1-{MAX_ROWS} 行，1-{MAX_COLS} 列）"));
    }
    let rows: usize = parts[0].parse().map_err(|_| format!("行数必须是 1 到 {MAX_ROWS} 的数字"))?;
    let cols: usize = parts[1].parse().map_err(|_| format!("列数必须是 1 到 {MAX_COLS} 的数字"))?;
    if !(1..=MAX_ROWS).contains(&rows) || !(1..=MAX_COLS).contains(&cols) {
        return Err(format!("范围：1-{MAX_ROWS} 行，1-{MAX_COLS} 列（例如 3,4）"));
    }
    Ok((rows, cols))
}

/// Column alignment for Markdown pipe-table separator cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum TableAlign {
    #[default]
    Left,
    Center,
    Right,
}

impl TableAlign {
    pub(crate) fn separator_cell(self) -> &'static str {
        match self {
            TableAlign::Left => ":---",
            TableAlign::Center => ":---:",
            TableAlign::Right => "---:",
        }
    }
}

/// Builds a Markdown pipe table with `rows` visible rows (1 header + `max(rows - 1, 1)` data rows)
/// and `cols` columns using the default `---` separator.
#[cfg(test)]
pub(crate) fn build_table(rows: usize, cols: usize) -> (String, usize) {
    build_table_with_sep(rows, cols, "---")
}

/// Builds a Markdown pipe table with `rows` visible rows, `cols` columns, and `align` applied to
/// every column's separator cell (`:---`, `:---:`, `---:`).
pub(crate) fn build_table_aligned(rows: usize, cols: usize, align: TableAlign) -> (String, usize) {
    build_table_with_sep(rows, cols, align.separator_cell())
}

fn build_table_with_sep(rows: usize, cols: usize, sep_cell: &str) -> (String, usize) {
    let data_rows = rows.saturating_sub(1).max(1);
    let empty_row = make_empty_row("", cols);
    let sep_row = make_separator_row_with("", cols, sep_cell);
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
    make_separator_row_with(indent, cols, "---")
}

fn make_separator_row_with(indent: &str, cols: usize, sep_cell: &str) -> String {
    let mut row = String::with_capacity(indent.len() + cols * (sep_cell.len() + 3) + 1);
    row.push_str(indent);
    row.push('|');
    for _ in 0..cols {
        row.push(' ');
        row.push_str(sep_cell);
        row.push_str(" |");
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
        let (query, align) = match self.picker.as_ref() {
            Some(picker) if picker.table_input => (picker.query.clone(), picker.table_align),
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
        let (table, caret_in_table) = build_table_aligned(rows, cols, align);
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

    /// Whether the caret is currently positioned on a Markdown pipe-table row.
    pub(crate) fn caret_in_table(&self) -> bool {
        if self.doc.mode() != DocMode::Markdown {
            return false;
        }
        let rope = self.doc.buffer().rope();
        let head = self.head();
        let line_start = movement::home(rope, head);
        let line_end = movement::end(rope, head);
        let line = rope.byte_slice(line_start..line_end).to_string();
        parse_pipe_row(&line).is_some()
    }

    /// Sets the alignment (`:---`, `:---:`, `---:`) of the current column in the Markdown pipe
    /// table containing the caret by rewriting that column's cell in the separator row.
    pub(crate) fn set_table_column_align(&mut self, align: TableAlign, cx: &mut Context<Self>) {
        if self.doc.mode() != DocMode::Markdown || self.locked {
            return;
        }
        let rope = self.doc.buffer().rope();
        let head = self.head();
        let line_ix = rope.byte_to_line(head);
        let line_start = movement::home(rope, head);
        let line_end = movement::end(rope, head);
        let line = rope.byte_slice(line_start..line_end).to_string();
        let Some(row) = parse_pipe_row(&line) else { return };
        let rel = head.saturating_sub(line_start).min(line.len());
        let pipes_before = line[..rel].bytes().filter(|&b| b == b'|').count();
        let col = pipes_before.saturating_sub(1).min(row.cols.saturating_sub(1));

        // Find the table's separator row among contiguous pipe rows around `line_ix`.
        let total_lines = rope.len_lines();
        let mut sep_line = None;
        for dir in [0isize, -1, 1] {
            if dir == 0 {
                if row.is_separator {
                    sep_line = Some(line_ix);
                    break;
                }
                continue;
            }
            let mut cur = line_ix as isize + dir;
            while cur >= 0 && (cur as usize) < total_lines {
                let idx = cur as usize;
                let s = rope.line_to_byte(idx);
                let e = movement::end(rope, s);
                let text = rope.byte_slice(s..e).to_string();
                let Some(parsed) = parse_pipe_row(&text) else { break };
                if parsed.is_separator {
                    sep_line = Some(idx);
                    break;
                }
                cur += dir;
            }
            if sep_line.is_some() {
                break;
            }
        }
        let Some(sep_ix) = sep_line else { return };
        let sep_start = rope.line_to_byte(sep_ix);
        let sep_end = movement::end(rope, sep_start);
        let sep_text = rope.byte_slice(sep_start..sep_end).to_string();
        let pipes: Vec<usize> =
            sep_text.bytes().enumerate().filter_map(|(i, b)| (b == b'|').then_some(i)).collect();
        if col + 1 >= pipes.len() {
            return;
        }
        let cell_start = sep_start + pipes[col] + 1;
        let cell_end = sep_start + pipes[col + 1];
        let replacement = format!(" {} ", align.separator_cell());
        let saved_sel = self.selection.clone();
        self.replace_selection_with(cell_start..cell_end, &replacement, cx);
        let delta = replacement.len() as isize - (cell_end - cell_start) as isize;
        let adjust = |pos: usize| {
            if pos > cell_end { (pos as isize + delta).max(0) as usize } else { pos }
        };
        let target = adjust(saved_sel.start).min(self.doc.len());
        self.move_to(target, false, cx);
    }

    /// Returns `(first_line, last_line, sep_line, current_col, col_count)` for the contiguous
    /// Markdown pipe table surrounding the caret.
    fn table_context(&self) -> Option<(usize, usize, usize, usize, usize)> {
        if self.doc.mode() != DocMode::Markdown || self.locked {
            return None;
        }
        let rope = self.doc.buffer().rope();
        let head = self.head();
        let line_ix = rope.byte_to_line(head);
        let line_start = movement::home(rope, head);
        let line_end = movement::end(rope, head);
        let line = rope.byte_slice(line_start..line_end).to_string();
        let row = parse_pipe_row(&line)?;
        let rel = head.saturating_sub(line_start).min(line.len());
        let pipes_before = line[..rel].bytes().filter(|&b| b == b'|').count();
        let col = pipes_before.saturating_sub(1).min(row.cols.saturating_sub(1));

        let total = rope.len_lines();
        let mut first = line_ix;
        while first > 0 {
            let s = rope.line_to_byte(first - 1);
            let e = movement::end(rope, s);
            if parse_pipe_row(&rope.byte_slice(s..e).to_string()).is_none() {
                break;
            }
            first -= 1;
        }
        let mut last = line_ix;
        while last + 1 < total {
            let s = rope.line_to_byte(last + 1);
            let e = movement::end(rope, s);
            if parse_pipe_row(&rope.byte_slice(s..e).to_string()).is_none() {
                break;
            }
            last += 1;
        }
        let mut sep = None;
        for idx in first..=last {
            let s = rope.line_to_byte(idx);
            let e = movement::end(rope, s);
            if parse_pipe_row(&rope.byte_slice(s..e).to_string()).is_some_and(|r| r.is_separator) {
                sep = Some(idx);
                break;
            }
        }
        Some((first, last, sep?, col, row.cols))
    }

    /// Inserts an empty row above or below the caret's row (never above the header row).
    pub(crate) fn table_insert_row(&mut self, above: bool, cx: &mut Context<Self>) {
        let Some((_, _, sep_ix, _, cols)) = self.table_context() else { return };
        let rope = self.doc.buffer().rope();
        let line_ix = rope.byte_to_line(self.head());
        let line_start = rope.line_to_byte(line_ix);
        let line_end = movement::end(rope, line_start);
        let line = rope.byte_slice(line_start..line_end).to_string();
        let indent = parse_pipe_row(&line).map_or("", |r| r.indent).to_owned();
        let empty = make_empty_row(&indent, cols);
        if above && line_ix > sep_ix {
            let inserted = format!("{empty}\n");
            let caret = line_start + indent.len() + 2;
            self.replace_selection_with(line_start..line_start, &inserted, cx);
            self.move_to(caret, false, cx);
        } else {
            let insert_ix = if line_ix < sep_ix { sep_ix } else { line_ix };
            let at = movement::end(rope, rope.line_to_byte(insert_ix));
            let inserted = format!("\n{empty}");
            let caret = at + 1 + indent.len() + 2;
            self.replace_selection_with(at..at, &inserted, cx);
            self.move_to(caret, false, cx);
        }
    }

    /// Deletes the caret's data row (preserving header and separator rows).
    pub(crate) fn table_delete_row(&mut self, cx: &mut Context<Self>) {
        let Some((_, last, sep_ix, _, _)) = self.table_context() else { return };
        let rope = self.doc.buffer().rope();
        let line_ix = rope.byte_to_line(self.head());
        if line_ix <= sep_ix {
            return;
        }
        let start = rope.line_to_byte(line_ix);
        let end = movement::end(rope, start);
        let range = if end < self.doc.len() {
            start..end + 1
        } else if start > 0 {
            start - 1..end
        } else {
            start..end
        };
        let target = if line_ix == last { start.saturating_sub(1) } else { start };
        self.replace_selection_with(range, "", cx);
        self.move_to(target.min(self.doc.len()), false, cx);
    }

    /// Inserts an empty column before or after the caret's column across all rows of the table.
    pub(crate) fn table_insert_column(&mut self, before: bool, cx: &mut Context<Self>) {
        let Some((first, last, sep_ix, col, _)) = self.table_context() else { return };
        let rope = self.doc.buffer().rope();
        let insert_idx = if before { col } else { col + 1 };
        let start_byte = rope.line_to_byte(first);
        let end_byte = movement::end(rope, rope.line_to_byte(last));
        let mut rebuilt = Vec::with_capacity(last - first + 1);
        for idx in first..=last {
            let s = rope.line_to_byte(idx);
            let e = movement::end(rope, s);
            let line = rope.byte_slice(s..e).to_string();
            let indent_len = line.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
            let indent = &line[..indent_len];
            let body = line[indent_len..].trim_end();
            let mut cells: Vec<&str> = body.split('|').collect();
            if body.starts_with('|') && !cells.is_empty() {
                cells.remove(0);
            }
            if body.ends_with('|') && !cells.is_empty() {
                cells.pop();
            }
            let at = insert_idx.min(cells.len());
            let new_cell = if idx == sep_ix { " --- " } else { "  " };
            cells.insert(at, new_cell);
            rebuilt.push(format!("{indent}|{}|", cells.join("|")));
        }
        let replacement = rebuilt.join("\n");
        let saved = self.head();
        self.replace_selection_with(start_byte..end_byte, &replacement, cx);
        self.move_to(saved.min(self.doc.len()), false, cx);
    }

    /// Deletes the caret's column across all rows of the table (keeps at least 1 column).
    pub(crate) fn table_delete_column(&mut self, cx: &mut Context<Self>) {
        let Some((first, last, _, col, cols)) = self.table_context() else { return };
        if cols <= 1 {
            return;
        }
        let rope = self.doc.buffer().rope();
        let start_byte = rope.line_to_byte(first);
        let end_byte = movement::end(rope, rope.line_to_byte(last));
        let mut rebuilt = Vec::with_capacity(last - first + 1);
        for idx in first..=last {
            let s = rope.line_to_byte(idx);
            let e = movement::end(rope, s);
            let line = rope.byte_slice(s..e).to_string();
            let indent_len = line.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
            let indent = &line[..indent_len];
            let body = line[indent_len..].trim_end();
            let mut cells: Vec<&str> = body.split('|').collect();
            if body.starts_with('|') && !cells.is_empty() {
                cells.remove(0);
            }
            if body.ends_with('|') && !cells.is_empty() {
                cells.pop();
            }
            if col < cells.len() {
                cells.remove(col);
            }
            rebuilt.push(format!("{indent}|{}|", cells.join("|")));
        }
        let replacement = rebuilt.join("\n");
        let saved = self.head();
        self.replace_selection_with(start_byte..end_byte, &replacement, cx);
        self.move_to(saved.min(self.doc.len()), false, cx);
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
        assert_eq!(parse_dimensions("3，4"), Ok((3, 4)));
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
