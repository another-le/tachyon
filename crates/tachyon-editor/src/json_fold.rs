//! Interactive folding for rendered ```json / ```jsonc fenced code blocks:
//! - Matches multi-line `{ ... }` objects and `[ ... ]` arrays while ignoring braces inside
//!   double-quoted JSON strings.
//! - Lets users fold/unfold individual JSON nodes (`▾` / `▸`) or collapse/expand all nodes at
//!   once, while still allowing one-click entry into raw source editing.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, HighlightStyle, MouseButton, MouseDownEvent, StyledText,
    Window, div, prelude::*, px,
};
use tachyon_doc::BlockId;
use tachyon_md::ParsedBlock;

use crate::editor::Editor;

/// Whether a fenced code block's language tag denotes JSON (`json`, `jsonc`, `json5`).
pub(crate) fn is_json_lang(lang: Option<&str>) -> bool {
    lang.is_some_and(|l| {
        let l = l.trim();
        l.eq_ignore_ascii_case("json")
            || l.eq_ignore_ascii_case("jsonc")
            || l.eq_ignore_ascii_case("json5")
    })
}

/// One foldable multi-line JSON object (`{..}`) or array (`[..]`) spanning `start_line..=end_line`
/// (0-based line indices into the code block's text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct JsonFoldRange {
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) open: char,
}

impl JsonFoldRange {
    fn close_char(self) -> Option<char> {
        match self.open {
            '{' => Some('}'),
            '[' => Some(']'),
            '(' => Some(')'),
            _ => None,
        }
    }
}

/// Scans `text` for VS Code-style foldable regions across any programming language:
/// 1. Multi-line `{ ... }`, `[ ... ]`, and `( ... )` blocks (ignoring strings and comments).
/// 2. Indentation-based blocks (e.g. Python `def`/`class`/`if`, YAML mappings) for lines that
///    open a deeper-indented block without an explicit bracket fold.
pub(crate) fn code_fold_ranges(text: &str, lang: Option<&str>) -> HashMap<usize, JsonFoldRange> {
    if is_json_lang(lang) {
        return json_fold_ranges(text);
    }
    let hash_comments = lang.is_some_and(|l| {
        matches!(
            l.trim().to_ascii_lowercase().as_str(),
            "py" | "python"
                | "sh"
                | "bash"
                | "zsh"
                | "shell"
                | "yaml"
                | "yml"
                | "toml"
                | "rb"
                | "ruby"
                | "ps1"
                | "powershell"
                | "pwsh"
                | "dockerfile"
                | "docker"
                | "ini"
                | "env"
        )
    });
    let mut ranges: HashMap<usize, JsonFoldRange> = HashMap::new();
    let mut stack: Vec<(usize, char)> = Vec::new();
    let bytes = text.as_bytes();
    let mut idx = 0usize;
    let mut line = 0usize;
    let mut quote: Option<u8> = None;
    let mut in_line_comment = false;
    let mut in_block_comment = false;

    while idx < bytes.len() {
        let b = bytes[idx];
        if b == b'\n' {
            line += 1;
            in_line_comment = false;
            if quote != Some(b'`') {
                quote = None;
            }
            idx += 1;
            continue;
        }
        if in_line_comment {
            idx += 1;
            continue;
        }
        if in_block_comment {
            if b == b'*' && bytes.get(idx + 1) == Some(&b'/') {
                in_block_comment = false;
                idx += 2;
            } else {
                idx += 1;
            }
            continue;
        }
        if let Some(q) = quote {
            if b == b'\\' && idx + 1 < bytes.len() {
                idx += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            idx += 1;
            continue;
        }
        if b == b'/' && bytes.get(idx + 1) == Some(&b'/') {
            in_line_comment = true;
            idx += 2;
            continue;
        }
        if b == b'/' && bytes.get(idx + 1) == Some(&b'*') {
            in_block_comment = true;
            idx += 2;
            continue;
        }
        if hash_comments && b == b'#' {
            in_line_comment = true;
            idx += 1;
            continue;
        }
        match b {
            b'"' | b'\'' | b'`' => quote = Some(b),
            b'{' | b'[' | b'(' => stack.push((line, b as char)),
            b'}' | b']' | b')' => {
                let want = match b {
                    b'}' => '{',
                    b']' => '[',
                    _ => '(',
                };
                if let Some(pos) = stack.iter().rposition(|&(_, c)| c == want) {
                    let (start_line, open) = stack.remove(pos);
                    if line > start_line {
                        ranges
                            .entry(start_line)
                            .and_modify(|existing| {
                                if line > existing.end_line {
                                    *existing = JsonFoldRange { start_line, end_line: line, open };
                                }
                            })
                            .or_insert(JsonFoldRange { start_line, end_line: line, open });
                    }
                }
            }
            _ => {}
        }
        idx += 1;
    }

    // Pass 2: indentation-based folding for lines without a bracket fold (Python, YAML, etc.).
    let lines: Vec<&str> = text.lines().collect();
    let indents: Vec<Option<usize>> = lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() {
                None
            } else {
                Some(
                    l.bytes()
                        .take_while(|&b| b == b' ' || b == b'\t')
                        .map(|b| if b == b'\t' { 4 } else { 1 })
                        .sum(),
                )
            }
        })
        .collect();
    for i in 0..lines.len() {
        if ranges.contains_key(&i) {
            continue;
        }
        let Some(base_indent) = indents[i] else { continue };
        let mut last_child = None;
        for (j, indent_opt) in indents.iter().enumerate().skip(i + 1) {
            let Some(ind) = *indent_opt else { continue };
            if ind > base_indent {
                last_child = Some(j);
            } else {
                break;
            }
        }
        if let Some(end_line) = last_child
            && end_line > i
        {
            ranges.insert(i, JsonFoldRange { start_line: i, end_line, open: ' ' });
        }
    }
    ranges
}

/// Scans `text` and returns a map from `start_line` to its outermost multi-line [`JsonFoldRange`]
/// starting on that line. Ignores brackets inside double-quoted strings.
pub(crate) fn json_fold_ranges(text: &str) -> HashMap<usize, JsonFoldRange> {
    let mut stack: Vec<(usize, char)> = Vec::new();
    let mut ranges: HashMap<usize, JsonFoldRange> = HashMap::new();
    let mut line = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    for ch in text.chars() {
        if ch == '\n' {
            line += 1;
            escaped = false;
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' | '[' => stack.push((line, ch)),
            '}' | ']' => {
                let want = if ch == '}' { '{' } else { '[' };
                if let Some(pos) = stack.iter().rposition(|&(_, c)| c == want) {
                    let (start_line, open) = stack.remove(pos);
                    if line > start_line {
                        // Keep the outermost range when multiple brackets open on the same line.
                        ranges
                            .entry(start_line)
                            .and_modify(|existing| {
                                if line > existing.end_line {
                                    *existing = JsonFoldRange { start_line, end_line: line, open };
                                }
                            })
                            .or_insert(JsonFoldRange { start_line, end_line: line, open });
                    }
                }
            }
            _ => {}
        }
    }
    ranges
}

impl Editor {
    /// Toggles folding of one JSON node (`start_line`) inside code block `block_id`.
    pub(crate) fn toggle_json_fold(
        &mut self,
        block_id: BlockId,
        start_line: usize,
        cx: &mut Context<Self>,
    ) {
        let entry = self.folded_json_lines.entry(block_id).or_default();
        if !entry.remove(&start_line) {
            entry.insert(start_line);
        }
        if entry.is_empty() {
            self.folded_json_lines.remove(&block_id);
        }
        self.list.remeasure();
        cx.notify();
    }

    /// Collapses or expands all foldable nodes inside JSON code block `block_id`.
    pub(crate) fn toggle_json_fold_all(
        &mut self,
        block_id: BlockId,
        foldable_lines: Vec<usize>,
        cx: &mut Context<Self>,
    ) {
        let any_folded = self.folded_json_lines.get(&block_id).is_some_and(|s| !s.is_empty());
        if any_folded {
            self.folded_json_lines.remove(&block_id);
        } else {
            let set: HashSet<usize> = foldable_lines.into_iter().collect();
            if !set.is_empty() {
                self.folded_json_lines.insert(block_id, set);
            }
        }
        self.list.remeasure();
        cx.notify();
    }

    /// Renders a non-active fenced code block with syntax highlighting, copy button, and VS Code-
    /// style interactive code folding (`{...}`, `[...]`, `(...)`, and indented blocks).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_json_block(
        &self,
        index: usize,
        block_id: BlockId,
        block_start: usize,
        parsed: Arc<ParsedBlock>,
        lang: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ir = &parsed.ir;
        let text = &ir.text;
        let lines: Vec<&str> = text.lines().collect();
        let ranges = code_fold_ranges(text, lang);
        let folded = self.folded_json_lines.get(&block_id);
        let any_folded = folded.is_some_and(|s| !s.is_empty());
        let has_foldable = !ranges.is_empty();
        let foldable_lines: Vec<usize> = ranges.keys().copied().collect();

        let theme = &self.theme;
        let hover_bg = theme.surface.raised;
        let muted = theme.text.muted;
        let primary = theme.text.primary;
        let accent = theme.accent;
        let radius = theme.radius_small;
        let edit_offset = block_start + ir.visible_to_source(0);
        let ed_edit = cx.entity();
        let ed_all = cx.entity();
        let ed_body = cx.entity();
        let lang_label = lang.filter(|s| !s.trim().is_empty()).unwrap_or("code").to_owned();
        let code_copy = text.clone();
        let _ = window;

        let mut header = div()
            .w_full()
            .px_3()
            .py_1()
            .bg(theme.surface.raised)
            .border_b_1()
            .border_color(theme.border.subtle)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_size(theme.scaled(px(11.)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(lang_label),
            );

        let mut right_btns = div().flex().flex_row().items_center().gap_1();
        if has_foldable {
            right_btns = right_btns.child(
                div()
                    .id(("json-fold-all", index))
                    .px_1p5()
                    .py_0p5()
                    .rounded(radius)
                    .cursor_pointer()
                    .text_size(theme.scaled(px(11.)))
                    .text_color(muted)
                    .hover(move |s| s.bg(hover_bg).text_color(primary))
                    .child(if any_folded { "全部展开" } else { "全部折叠" })
                    .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let lines = foldable_lines.clone();
                        ed_all.update(cx, |e, cx| e.toggle_json_fold_all(block_id, lines, cx));
                    }),
            );
        }
        right_btns = right_btns
            .child(
                div()
                    .id(("code-copy", index))
                    .px_1p5()
                    .py_0p5()
                    .rounded(radius)
                    .cursor_pointer()
                    .text_size(theme.scaled(px(11.)))
                    .text_color(muted)
                    .hover(move |s| s.bg(hover_bg).text_color(primary))
                    .child("复制")
                    .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(code_copy.clone()));
                    }),
            )
            .child(
                div()
                    .id(("json-edit", index))
                    .px_1p5()
                    .py_0p5()
                    .rounded(radius)
                    .cursor_pointer()
                    .text_size(theme.scaled(px(11.)))
                    .text_color(muted)
                    .hover(move |s| s.bg(hover_bg).text_color(primary))
                    .child("编辑")
                    .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        ed_edit.update(cx, |editor, cx| {
                            editor.mouse_down(
                                edit_offset,
                                event.modifiers,
                                event.click_count,
                                window,
                                cx,
                            );
                        });
                    }),
            );
        header = header.child(right_btns);

        let mut line_starts = Vec::with_capacity(lines.len());
        let mut cursor = 0usize;
        for l in &lines {
            line_starts.push(cursor);
            cursor += l.len();
            if text.as_bytes().get(cursor) == Some(&b'\r') {
                cursor += 1;
            }
            if text.as_bytes().get(cursor) == Some(&b'\n') {
                cursor += 1;
            }
        }

        let show_line_numbers =
            cx.try_global::<crate::Settings>().is_none_or(|s| s.code_line_numbers);
        let show_gutter = show_line_numbers || has_foldable;
        let num_w = if lines.len() >= 1000 {
            theme.scaled(px(40.))
        } else if lines.len() >= 100 {
            theme.scaled(px(32.))
        } else if lines.len() >= 10 {
            theme.scaled(px(26.))
        } else {
            theme.scaled(px(22.))
        };
        let border_subtle = theme.border.subtle;
        let gutter_bg = theme.surface.raised.opacity(0.45);
        let gutter_pad_row = || {
            let mut r = div().w_full().h(px(6.)).flex().flex_row();
            if show_gutter {
                let mut g = div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .h_full()
                    .bg(gutter_bg)
                    .border_r_1()
                    .border_color(border_subtle)
                    .pl_1p5()
                    .pr_1();
                if show_line_numbers {
                    g = g.child(div().w(num_w).pr_1());
                }
                if has_foldable {
                    g = g.child(div().w(px(16.)));
                }
                r = r.child(g);
            }
            r
        };

        let mut body = div()
            .w_full()
            .font_family(theme.code_font.clone())
            .text_size(theme.code_size)
            .flex()
            .flex_col()
            .child(gutter_pad_row())
            .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                ed_body.update(cx, |editor, cx| {
                    editor.mouse_down(edit_offset, event.modifiers, event.click_count, window, cx);
                });
            });

        let mut i = 0usize;
        while i < lines.len() {
            let range = ranges.get(&i).copied();
            let is_folded = range.is_some() && folded.is_some_and(|s| s.contains(&i));
            let ed_toggle = cx.entity();

            let gutter: Option<AnyElement> = if show_gutter {
                let mut g = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_none()
                    .bg(gutter_bg)
                    .border_r_1()
                    .border_color(border_subtle)
                    .pl_1p5()
                    .pr_1();
                if show_line_numbers {
                    g = g.child(
                        div()
                            .w(num_w)
                            .flex()
                            .justify_end()
                            .pr_1()
                            .text_size(theme.code_size * 0.88)
                            .text_color(muted)
                            .child(SharedString::from((i + 1).to_string())),
                    );
                }
                if has_foldable {
                    let arrow = if range.is_some() {
                        let row_id = (index << 16) ^ i;
                        div()
                            .id(("json-fold", row_id))
                            .w(px(16.))
                            .flex()
                            .justify_center()
                            .flex_none()
                            .cursor_pointer()
                            .text_color(if is_folded { accent } else { muted })
                            .hover(move |s| s.text_color(primary))
                            .child(if is_folded { "\u{25b8}" } else { "\u{25be}" })
                            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                ed_toggle.update(cx, |e, cx| e.toggle_json_fold(block_id, i, cx));
                            })
                            .into_any_element()
                    } else {
                        div().w(px(16.)).flex_none().into_any_element()
                    };
                    g = g.child(arrow);
                }
                Some(g.into_any_element())
            } else {
                None
            };

            let line_str = lines[i];
            let line_start = line_starts[i];
            let line_end = line_start + line_str.len();
            let highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = ir
                .runs
                .iter()
                .filter_map(|run| {
                    let s = run.range.start.max(line_start);
                    let e = run.range.end.min(line_end);
                    (s < e).then(|| (s - line_start..e - line_start, theme.highlight(run.style)))
                })
                .collect();
            let shown_line = if line_str.is_empty() {
                StyledText::new(" ")
            } else {
                StyledText::new(line_str.to_owned()).with_highlights(highlights)
            };

            let line_el = if let (true, Some(r)) = (is_folded, range) {
                let hidden = r.end_line - r.start_line;
                let suffix = match r.close_char() {
                    Some(close) => {
                        let trailing_comma =
                            lines.get(r.end_line).is_some_and(|l| l.trim_end().ends_with(','));
                        if trailing_comma {
                            format!(" ... {close},  ({hidden} 行)")
                        } else {
                            format!(" ... {close}  ({hidden} 行)")
                        }
                    }
                    None => format!(" ...  ({hidden} 行)"),
                };
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().whitespace_nowrap().child(shown_line))
                    .child(div().text_color(muted).whitespace_nowrap().child(suffix))
            } else {
                div().whitespace_nowrap().child(shown_line)
            };

            let line_edit_offset = block_start + ir.visible_to_source(line_start);
            let ed_line = cx.entity();
            let line_col = div()
                .flex_1()
                .min_w_0()
                .pl_3()
                .pr_3()
                .overflow_hidden()
                .child(line_el)
                .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    ed_line.update(cx, |editor, cx| {
                        editor.mouse_down(
                            line_edit_offset,
                            event.modifiers,
                            event.click_count,
                            window,
                            cx,
                        );
                    });
                });
            body = body.child(
                div().w_full().flex().flex_row().items_stretch().children(gutter).child(line_col),
            );

            if let (true, Some(r)) = (is_folded, range) {
                i = r.end_line + 1;
            } else {
                i += 1;
            }
        }
        body = body.child(gutter_pad_row());

        div()
            .w_full()
            .my_2()
            .rounded(theme.radius_small)
            .bg(theme.surface.code)
            .border_1()
            .border_color(theme.border.subtle)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_fold_ranges_matches_multiline_objects_and_arrays_ignoring_strings() {
        let src = "{\n  \"a\": \"{not a brace}\",\n  \"arr\": [\n    1,\n    2\n  ]\n}";
        let ranges = json_fold_ranges(src);
        assert_eq!(ranges.get(&0).map(|r| (r.end_line, r.open)), Some((6, '{')));
        assert_eq!(ranges.get(&2).map(|r| (r.end_line, r.open)), Some((5, '[')));
        assert!(!ranges.contains_key(&1));
    }

    #[test]
    fn is_json_lang_recognizes_json_variants() {
        assert!(is_json_lang(Some("json")));
        assert!(is_json_lang(Some("JSONC")));
        assert!(!is_json_lang(Some("rust")));
        assert!(!is_json_lang(None));
    }

    #[test]
    fn code_fold_ranges_supports_rust_braces_and_python_indentation() {
        let rust = "fn main() {\n    let v = vec![\n        1,\n        2,\n    ];\n}\n";
        let r = code_fold_ranges(rust, Some("rust"));
        assert_eq!(r.get(&0).map(|f| (f.end_line, f.open)), Some((5, '{')));
        assert_eq!(r.get(&1).map(|f| (f.end_line, f.open)), Some((4, '[')));

        let py = "def greet(name):\n    if name:\n        print(name)\n    return True\n";
        let p = code_fold_ranges(py, Some("python"));
        assert_eq!(p.get(&0).map(|f| f.end_line), Some(3));
        assert_eq!(p.get(&1).map(|f| f.end_line), Some(2));
    }
}
