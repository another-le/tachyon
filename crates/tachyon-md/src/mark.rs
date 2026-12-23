//! `==highlighted text==` inline mark extension: strips the `==` delimiters from rendered
//! [`BlockIr::text`] and applies [`Style::HIGHLIGHT`] to the enclosed text while keeping
//! `lines`, `runs`, `links`, and `map` (visible <-> source offset mapping) exact.

use std::ops::Range;

use crate::ir::{BlockIr, LineKind, SourceSpan, Style, StyleRun};

/// Styles whose text is never scanned for `==highlight==`.
const LITERAL: [Style; 4] = [Style::CODE, Style::MATH, Style::HTML, Style::IMAGE];

/// Applies `==highlight==` spans to `ir` in place. Cheap no-op when `ir.text` has no `"=="`.
pub(crate) fn apply_highlights(ir: &mut BlockIr) {
    if !ir.text.contains("==") {
        return;
    }
    let pairs = find_highlight_pairs(ir);
    if pairs.is_empty() {
        return;
    }
    strip_delimiter_pairs(ir, &pairs, 2, Style::HIGHLIGHT);
}

/// Applies CJK-friendly `**strong**` and `*emphasis*` for pairs left literal by CommonMark
/// flanking rules when adjacent to CJK punctuation (e.g. `站在**三个进程（工人）**的视角` or
/// `一个**“自动挡”工具**`). Preserves exact `BlockIr::map` offsets and skips literal spans.
pub(crate) fn apply_cjk_emphasis(ir: &mut BlockIr) {
    if !ir.text.contains('*') {
        return;
    }
    let strong_pairs = find_cjk_emphasis_pairs(ir, true);
    if !strong_pairs.is_empty() {
        strip_delimiter_pairs(ir, &strong_pairs, 2, Style::STRONG);
    }
    let em_pairs = find_cjk_emphasis_pairs(ir, false);
    if !em_pairs.is_empty() {
        strip_delimiter_pairs(ir, &em_pairs, 1, Style::EMPHASIS);
    }
}

fn strip_delimiter_pairs(
    ir: &mut BlockIr,
    pairs: &[(usize, usize)],
    delim_len: usize,
    style: Style,
) {
    // Collect the sorted, non-overlapping delimiter byte ranges to remove.
    let mut removed: Vec<Range<usize>> = Vec::with_capacity(pairs.len() * 2);
    for &(open, close) in pairs {
        removed.push(open..open + delim_len);
        removed.push(close..close + delim_len);
    }

    // 1. Rebuild visible text without the delimiters.
    let mut new_text = String::with_capacity(ir.text.len() - removed.len() * delim_len);
    let mut cursor = 0;
    for r in &removed {
        new_text.push_str(&ir.text[cursor..r.start]);
        cursor = r.end;
    }
    new_text.push_str(&ir.text[cursor..]);
    ir.text = new_text;

    // 2. Shift line start offsets.
    for line in &mut ir.lines {
        line.start = shift_offset(line.start, &removed);
    }

    // 3. Remap existing style runs around removed delimiter ranges.
    let old_runs = std::mem::take(&mut ir.runs);
    let mut new_runs = Vec::with_capacity(old_runs.len() + pairs.len() * 2);
    for run in old_runs {
        let start = shift_offset(run.range.start, &removed);
        let end = shift_offset(run.range.end, &removed);
        if start < end {
            new_runs.push(StyleRun { range: start..end, style: run.style });
        }
    }
    ir.runs = new_runs;

    // 4. Add `style` over each remapped inner range.
    for &(open, close) in pairs {
        let start = shift_offset(open + delim_len, &removed);
        let end = shift_offset(close, &removed);
        if start < end {
            add_style(&mut ir.runs, &(start..end), style);
        }
    }

    // 5. Remap link visible ranges.
    for link in &mut ir.links {
        link.visible =
            shift_offset(link.visible.start, &removed)..shift_offset(link.visible.end, &removed);
    }

    // 6. Remap and split SourceSpans so visible <-> source mapping stays exact.
    let old_map = std::mem::take(&mut ir.map);
    let mut new_map = Vec::with_capacity(old_map.len() + removed.len());
    for span in old_map {
        split_span_around_removed(span, &removed, &mut new_map);
    }
    ir.map = new_map;
}

fn is_cjk_punct(ch: char) -> bool {
    matches!(
        ch,
        '\u{2014}' | '\u{2018}'..='\u{201f}' | '\u{2026}'
        | '\u{3000}'..='\u{303f}'
        | '\u{ff00}'..='\u{ffef}'
    )
}

fn is_cjk_or_punct(ch: char) -> bool {
    is_cjk_punct(ch)
        || matches!(
            ch,
            '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}'
        )
}

fn cjk_boundary_ok(text: &str, open: usize, close: usize, delim_len: usize) -> bool {
    let inner_start = open + delim_len;
    if inner_start >= close {
        return false;
    }
    let Some(first_inner) = text[inner_start..close].chars().next() else { return false };
    let Some(last_inner) = text[inner_start..close].chars().next_back() else { return false };
    if first_inner.is_whitespace() || last_inner.is_whitespace() {
        return false;
    }
    let prev_open = text[..open].chars().next_back();
    let next_close = text[close + delim_len..].chars().next();
    let has_cjk_punct = prev_open.is_some_and(is_cjk_punct)
        || is_cjk_punct(first_inner)
        || is_cjk_punct(last_inner)
        || next_close.is_some_and(is_cjk_punct);
    if !has_cjk_punct {
        return false;
    }
    let open_ok = prev_open.is_some_and(is_cjk_or_punct) || is_cjk_punct(first_inner);
    let close_ok = next_close.is_some_and(is_cjk_or_punct) || is_cjk_punct(last_inner);
    open_ok && close_ok
}

fn find_cjk_emphasis_pairs(ir: &BlockIr, strong: bool) -> Vec<(usize, usize)> {
    let text = &ir.text;
    let bytes = text.as_bytes();
    let len = bytes.len();
    let d = if strong { 2 } else { 1 };
    let mut pairs = Vec::new();
    let mut i = 0;

    let is_delim = |pos: usize| -> bool {
        if pos + d > len {
            return false;
        }
        if strong {
            bytes[pos] == b'*'
                && bytes[pos + 1] == b'*'
                && (pos == 0 || bytes[pos - 1] != b'*')
                && (pos + 2 >= len || bytes[pos + 2] != b'*')
        } else {
            bytes[pos] == b'*'
                && (pos == 0 || bytes[pos - 1] != b'*')
                && (pos + 1 >= len || bytes[pos + 1] != b'*')
        }
    };

    while i + d < len {
        if is_delim(i) && !is_literal_offset(ir, i) {
            let inner_start = i + d;
            let mut j = inner_start;
            let mut found = None;
            while j + d <= len {
                if bytes[j] == b'\n' {
                    break;
                }
                if is_delim(j) && !is_literal_offset(ir, j) {
                    if cjk_boundary_ok(text, i, j, d) {
                        found = Some(j);
                    }
                    break;
                }
                j += 1;
            }
            if let Some(close) = found {
                pairs.push((i, close));
                i = close + d;
                continue;
            }
            i += d;
        } else {
            i += 1;
        }
    }
    pairs
}

/// Finds non-overlapping `(open_start, close_start)` byte offsets of valid `==...==` spans.
fn find_highlight_pairs(ir: &BlockIr) -> Vec<(usize, usize)> {
    let bytes = ir.text.as_bytes();
    let len = bytes.len();
    let mut pairs = Vec::new();
    let mut i = 0;

    while i + 4 < len {
        if bytes[i] == b'=' && bytes[i + 1] == b'=' {
            // Skip `===...` runs.
            if (i > 0 && bytes[i - 1] == b'=') || (i + 2 < len && bytes[i + 2] == b'=') {
                while i < len && bytes[i] == b'=' {
                    i += 1;
                }
                continue;
            }
            if is_literal_offset(ir, i) {
                i += 2;
                continue;
            }
            // Scan forward on the same visible line for a matching closing `==`.
            let inner_start = i + 2;
            let mut j = inner_start;
            let mut found_close = None;
            while j + 1 < len {
                if bytes[j] == b'\n' {
                    break;
                }
                if bytes[j] == b'=' && bytes[j + 1] == b'=' {
                    let preceded_eq = j > inner_start && bytes[j - 1] == b'=';
                    let followed_eq = j + 2 < len && bytes[j + 2] == b'=';
                    if !preceded_eq && !followed_eq && !is_literal_offset(ir, j) {
                        if j > inner_start {
                            found_close = Some(j);
                        }
                        break;
                    }
                    while j < len && bytes[j] == b'=' {
                        j += 1;
                    }
                    continue;
                }
                j += 1;
            }
            if let Some(close) = found_close {
                pairs.push((i, close));
                i = close + 2;
                continue;
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    pairs
}

fn is_literal_offset(ir: &BlockIr, offset: usize) -> bool {
    let line_idx = ir.lines.partition_point(|line| line.start <= offset).checked_sub(1);
    if let Some(idx) = line_idx
        && matches!(ir.lines[idx].kind, LineKind::Code | LineKind::Html)
    {
        return true;
    }
    ir.runs.iter().any(|run| {
        run.range.start <= offset
            && offset < run.range.end
            && LITERAL.iter().any(|&s| run.style.contains(s))
    })
}

/// Maps an old visible byte offset to its new offset after removing `removed` ranges.
fn shift_offset(offset: usize, removed: &[Range<usize>]) -> usize {
    let mut delta = 0;
    for r in removed {
        if r.end <= offset {
            delta += r.end - r.start;
        } else if r.start < offset {
            delta += offset - r.start;
            break;
        } else {
            break;
        }
    }
    offset - delta
}

/// Splits `span` around any removed delimiter ranges that intersect its visible range, keeping
/// verbatim byte-to-byte correspondence intact.
fn split_span_around_removed(
    span: SourceSpan,
    removed: &[Range<usize>],
    out: &mut Vec<SourceSpan>,
) {
    let mut cur_vis = span.visible.start;
    let vis_end = span.visible.end;
    let src_start = span.source.start;
    let src_end = span.source.end;
    let base_vis = span.visible.start;

    for r in removed {
        if r.end <= cur_vis {
            continue;
        }
        if r.start >= vis_end {
            break;
        }
        if r.start > cur_vis {
            let new_vis = shift_offset(cur_vis, removed)..shift_offset(r.start, removed);
            let new_src = if span.verbatim {
                (src_start + (cur_vis - base_vis))..(src_start + (r.start - base_vis))
            } else {
                src_start..src_end
            };
            if new_vis.start < new_vis.end {
                out.push(SourceSpan { visible: new_vis, source: new_src, verbatim: span.verbatim });
            }
        }
        cur_vis = r.end.min(vis_end);
    }

    if cur_vis < vis_end {
        let new_vis = shift_offset(cur_vis, removed)..shift_offset(vis_end, removed);
        let new_src = if span.verbatim {
            (src_start + (cur_vis - base_vis))..(src_start + (vis_end - base_vis))
        } else {
            src_start..src_end
        };
        if new_vis.start < new_vis.end {
            out.push(SourceSpan { visible: new_vis, source: new_src, verbatim: span.verbatim });
        }
    }
}

/// Adds `style` to every run over `range`, splitting runs at its ends and filling gaps.
fn add_style(runs: &mut Vec<StyleRun>, range: &Range<usize>, style: Style) {
    let mut out = Vec::with_capacity(runs.len() + 3);
    let mut cursor = range.start;
    for run in runs.drain(..) {
        if run.range.end <= range.start {
            out.push(run);
            continue;
        }
        if run.range.start >= range.end {
            if cursor < range.end {
                out.push(StyleRun { range: cursor..range.end, style });
                cursor = range.end;
            }
            out.push(run);
            continue;
        }
        if run.range.start < range.start {
            out.push(StyleRun { range: run.range.start..range.start, style: run.style });
        }
        let inner = run.range.start.max(range.start)..run.range.end.min(range.end);
        if cursor < inner.start {
            out.push(StyleRun { range: cursor..inner.start, style });
        }
        cursor = inner.end;
        out.push(StyleRun { range: inner, style: run.style | style });
        if run.range.end > range.end {
            out.push(StyleRun { range: range.end..run.range.end, style: run.style });
        }
    }
    if cursor < range.end {
        out.push(StyleRun { range: cursor..range.end, style });
    }
    *runs = out;
}

/// Replaces `==text==` with `<mark>text</mark>` in generated HTML, skipping HTML tags and
/// `<code>`/`<pre>` elements.
pub(crate) fn html_highlights(html: &str) -> String {
    if !html.contains("==") {
        return html.to_owned();
    }
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + 16);
    let mut i = 0;
    let mut literal_depth = 0usize;

    while i < len {
        if bytes[i] == b'<' {
            let start = i;
            while i < len && bytes[i] != b'>' {
                i += 1;
            }
            if i < len {
                i += 1;
            }
            let tag = &html[start..i];
            let lower = tag.to_ascii_lowercase();
            if lower.starts_with("<code") || lower.starts_with("<pre") {
                literal_depth += 1;
            } else if lower.starts_with("</code") || lower.starts_with("</pre") {
                literal_depth = literal_depth.saturating_sub(1);
            }
            out.push_str(tag);
            continue;
        }
        if literal_depth == 0
            && i + 4 < len
            && bytes[i] == b'='
            && bytes[i + 1] == b'='
            && (i == 0 || bytes[i - 1] != b'=')
            && bytes[i + 2] != b'='
        {
            let inner_start = i + 2;
            let mut j = inner_start;
            let mut found = None;
            while j + 1 < len {
                if bytes[j] == b'\n' || bytes[j] == b'<' {
                    break;
                }
                if bytes[j] == b'='
                    && bytes[j + 1] == b'='
                    && !(j > inner_start && bytes[j - 1] == b'=')
                    && !(j + 2 < len && bytes[j + 2] == b'=')
                {
                    if j > inner_start {
                        found = Some(j);
                    }
                    break;
                }
                j += 1;
            }
            if let Some(close) = found {
                out.push_str("<mark>");
                out.push_str(&html[inner_start..close]);
                out.push_str("</mark>");
                i = close + 2;
                continue;
            }
        }
        let Some(ch) = html[i..].chars().next() else { break };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Converts CJK-punctuation-adjacent `**text**` / `*text*` left literal by CommonMark into
/// `<strong>` / `<em>` tags in generated HTML, skipping tags and `<code>`/`<pre>` elements.
pub(crate) fn html_cjk_emphasis(html: &str) -> String {
    if !html.contains('*') {
        return html.to_owned();
    }
    let strong = replace_html_cjk_delim(html, true);
    replace_html_cjk_delim(&strong, false)
}

fn replace_html_cjk_delim(html: &str, strong: bool) -> String {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let d = if strong { 2 } else { 1 };
    let open_tag = if strong { "<strong>" } else { "<em>" };
    let close_tag = if strong { "</strong>" } else { "</em>" };
    let is_delim = |pos: usize| -> bool {
        if pos + d > len {
            return false;
        }
        if strong {
            bytes[pos] == b'*'
                && bytes[pos + 1] == b'*'
                && (pos == 0 || bytes[pos - 1] != b'*')
                && (pos + 2 >= len || bytes[pos + 2] != b'*')
        } else {
            bytes[pos] == b'*'
                && (pos == 0 || bytes[pos - 1] != b'*')
                && (pos + 1 >= len || bytes[pos + 1] != b'*')
        }
    };
    let mut out = String::with_capacity(len + 16);
    let mut i = 0;
    let mut literal_depth = 0usize;

    while i < len {
        if bytes[i] == b'<' {
            let start = i;
            while i < len && bytes[i] != b'>' {
                i += 1;
            }
            if i < len {
                i += 1;
            }
            let tag = &html[start..i];
            let lower = tag.to_ascii_lowercase();
            if lower.starts_with("<code") || lower.starts_with("<pre") {
                literal_depth += 1;
            } else if lower.starts_with("</code") || lower.starts_with("</pre") {
                literal_depth = literal_depth.saturating_sub(1);
            }
            out.push_str(tag);
            continue;
        }
        if literal_depth == 0 && is_delim(i) {
            let inner_start = i + d;
            let mut j = inner_start;
            let mut found = None;
            while j + d <= len {
                if bytes[j] == b'\n' || bytes[j] == b'<' {
                    break;
                }
                if is_delim(j) {
                    if cjk_boundary_ok(html, i, j, d) {
                        found = Some(j);
                    }
                    break;
                }
                j += 1;
            }
            if let Some(close) = found {
                out.push_str(open_tag);
                out.push_str(&html[inner_start..close]);
                out.push_str(close_tag);
                i = close + d;
                continue;
            }
        }
        let Some(ch) = html[i..].chars().next() else { break };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::{DefTable, SoftBreaks, Style, parse, to_html};

    #[test]
    fn renders_highlight_without_delimiters_and_preserves_source_map() {
        let src = "hello ==world==!";
        let blocks = parse(src, &DefTable::default(), SoftBreaks::Space);
        let ir = &blocks[0].ir;
        assert_eq!(ir.text, "hello world!");
        let marked: Vec<&str> = ir
            .runs
            .iter()
            .filter(|r| r.style.contains(Style::HIGHLIGHT))
            .map(|r| &ir.text[r.range.clone()])
            .collect();
        assert_eq!(marked, vec!["world"]);
        // Visible offset 6 ('w') maps back to source offset 8 ('w' inside `==world==`), and
        // visible offset 11 ('!') maps to source offset 15 (past the closing `==`).
        assert_eq!(ir.visible_to_source(6), 8);
        assert_eq!(ir.visible_to_source(11), 15);
    }

    #[test]
    fn skips_inline_code_and_triple_equals() {
        let src = "`==code==` and ===nope===";
        let blocks = parse(src, &DefTable::default(), SoftBreaks::Space);
        let ir = &blocks[0].ir;
        assert_eq!(ir.text, "==code== and ===nope===");
        assert!(!ir.runs.iter().any(|r| r.style.contains(Style::HIGHLIGHT)));
    }

    #[test]
    fn html_converts_highlight_to_mark_outside_code() {
        let html = to_html("a ==b== `==c==`");
        assert!(html.contains("<mark>b</mark>"));
        assert!(html.contains("<code>==c==</code>"));
    }

    #[test]
    fn renders_cjk_punctuation_adjacent_emphasis() {
        let src = "站在**三个进程（工人）**的视角，一个**“自动挡”工具**和*（斜体）*字";
        let blocks = parse(src, &DefTable::default(), SoftBreaks::Space);
        let ir = &blocks[0].ir;
        assert!(!ir.text.contains('*'), "stars should be stripped: {}", ir.text);
        let bold: Vec<&str> = ir
            .runs
            .iter()
            .filter(|r| r.style.contains(Style::STRONG))
            .map(|r| &ir.text[r.range.clone()])
            .collect();
        let italic: Vec<&str> = ir
            .runs
            .iter()
            .filter(|r| r.style.contains(Style::EMPHASIS))
            .map(|r| &ir.text[r.range.clone()])
            .collect();
        assert_eq!(bold, vec!["三个进程（工人）", "“自动挡”工具"]);
        assert_eq!(italic, vec!["（斜体）"]);
        let html = to_html(src);
        assert!(html.contains("<strong>三个进程（工人）</strong>"));
        assert!(html.contains("<strong>“自动挡”工具</strong>"));
        assert!(html.contains("<em>（斜体）</em>"));
    }
}
