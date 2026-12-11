//! Interactive folding for rendered ```json / ```jsonc fenced code blocks:
//! - Matches multi-line `{ ... }` objects and `[ ... ]` arrays while ignoring braces inside
//!   double-quoted JSON strings.
//! - Lets users fold/unfold individual JSON nodes (`▾` / `▸`) or collapse/expand all nodes at
//!   once, while still allowing one-click entry into raw source editing.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, MouseButton, MouseDownEvent, Window, div, prelude::*, px,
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
    fn close_char(self) -> char {
        if self.open == '{' { '}' } else { ']' }
    }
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

    /// Renders a non-active ```json fenced code block with interactive `{...}`/`[...]` folding.
    pub(crate) fn render_json_block(
        &self,
        index: usize,
        block_id: BlockId,
        block_start: usize,
        parsed: Arc<ParsedBlock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = &parsed.ir.text;
        let lines: Vec<&str> = text.lines().collect();
        let ranges = json_fold_ranges(text);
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
        let edit_offset = block_start + parsed.ir.visible_to_source(0);
        let ed_edit = cx.entity();
        let ed_all = cx.entity();
        let ed_body = cx.entity();
        let _ = window;

        let mut header = div()
            .w_full()
            .px_3()
            .py_1()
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
                    .child("JSON"),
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
        right_btns = right_btns.child(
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

        let mut body = div()
            .w_full()
            .px_2()
            .py_2()
            .font_family(theme.code_font.clone())
            .text_size(theme.code_size)
            .flex()
            .flex_col()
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

            let gutter = if range.is_some() {
                let row_id = (index << 16) ^ i;
                div()
                    .id(("json-fold", row_id))
                    .w(px(18.))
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
                div().w(px(18.)).flex_none().into_any_element()
            };

            let line_el = if let (true, Some(r)) = (is_folded, range) {
                let hidden = r.end_line - r.start_line;
                let close = r.close_char();
                let trailing_comma = lines
                    .get(r.end_line)
                    .is_some_and(|l| l.trim_end().ends_with(','));
                let suffix = if trailing_comma {
                    format!(" ... {close},  ({hidden} 行)")
                } else {
                    format!(" ... {close}  ({hidden} 行)")
                };
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().whitespace_nowrap().child(lines[i].to_owned()))
                    .child(div().text_color(muted).whitespace_nowrap().child(suffix))
            } else {
                div().whitespace_nowrap().child(lines[i].to_owned())
            };

            body = body.child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_start()
                    .child(gutter)
                    .child(div().flex_1().min_w_0().overflow_hidden().child(line_el)),
            );

            if let (true, Some(r)) = (is_folded, range) {
                i = r.end_line + 1;
            } else {
                i += 1;
            }
        }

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
}
