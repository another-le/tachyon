//! `Ctrl+click` (`Cmd+click` on macOS) on a link opens it: web and mail links in the system's
//! handler, links to Markdown and text files in Tachyon. Anything else (other schemes, other local
//! files, which could be programs) is ignored.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Context, MouseButton, MouseDownEvent, Pixels, SharedString, Size, div,
    prelude::*, px,
};

use crate::editor::{Editor, OVERLAY_MARGIN, OpenPaths};
use crate::movement;

/// What following a link does.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LinkTarget {
    /// Opened by the system (browser, mail client).
    Url(String),
    /// A document opened in Tachyon.
    File(PathBuf),
    /// An in-document heading anchor (`#heading`).
    Anchor(String),
}

/// Schemes handed to the system.
const URL_SCHEMES: [&str; 3] = ["http", "https", "mailto"];

/// Extensions of files Tachyon opens itself.
const DOCUMENT_EXTENSIONS: [&str; 5] = ["md", "markdown", "mdown", "mkd", "txt"];

/// Resolves a link destination. Relative paths are relative to `document` (the file being
/// edited); a scratch buffer has no base, so they resolve to nothing.
pub(crate) fn resolve(dest: &str, document: Option<&Path>) -> Option<LinkTarget> {
    let dest = dest.trim();
    if dest.is_empty() {
        return None;
    }
    if let Some(fragment) = dest.strip_prefix('#') {
        let decoded = percent_decode(fragment);
        let anchor = decoded.trim();
        return (!anchor.is_empty()).then(|| LinkTarget::Anchor(anchor.to_owned()));
    }
    if let Some((scheme, rest)) = split_scheme(dest) {
        return if URL_SCHEMES.iter().any(|s| s.eq_ignore_ascii_case(scheme)) {
            Some(LinkTarget::Url(dest.to_owned()))
        } else if scheme.eq_ignore_ascii_case("file") {
            let path = rest.strip_prefix("//").unwrap_or(rest);
            // `file:///C:/x` has a slash before the drive letter.
            let path = match path.as_bytes() {
                [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => &path[1..],
                _ => path,
            };
            document_file(Path::new(&percent_decode(strip_suffix(path))))
        } else {
            None
        };
    }
    let path = PathBuf::from(percent_decode(strip_suffix(dest)));
    let path = if path.is_absolute() { path } else { document?.parent()?.join(path) };
    document_file(&path)
}

/// `scheme` and the rest of `dest`, if it starts with a URL scheme. A single letter is a Windows
/// drive (`C:\notes.md`), not a scheme.
fn split_scheme(dest: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = dest.split_once(':')?;
    let valid = scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then_some((scheme, rest))
}

/// `path` without a `#fragment` or `?query`.
fn strip_suffix(path: &str) -> &str {
    path.split(['#', '?']).next().unwrap_or(path)
}

/// Decodes `%XX` escapes (`my%20notes.md`); invalid escapes stay as written.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(hi), Some(lo)) = (hex(hi), hex(lo))
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Extensions of images shown in rendered blocks.
const IMAGE_EXTENSIONS: [&str; 11] =
    ["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "ico", "avif", "tif", "tiff"];

/// The local file an image destination names, resolved like a link to a document (relative to
/// `document`, absolute, or `file:`). Remote images (`http:` …) are not loaded: GPUI would need an
/// HTTP client.
pub(crate) fn image_path(dest: &str, document: Option<&Path>) -> Option<PathBuf> {
    let dest = dest.trim();
    let path = match split_scheme(dest) {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("file") => {
            let path = rest.strip_prefix("//").unwrap_or(rest);
            let path = match path.as_bytes() {
                [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => &path[1..],
                _ => path,
            };
            PathBuf::from(percent_decode(strip_suffix(path)))
        }
        Some(_) => return None,
        None => {
            let path = PathBuf::from(percent_decode(strip_suffix(dest)));
            if path.is_absolute() { path } else { document?.parent()?.join(path) }
        }
    };
    let extension = path.extension()?.to_str()?;
    IMAGE_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(extension)).then_some(path)
}

fn document_file(path: &Path) -> Option<LinkTarget> {
    let extension = path.extension()?.to_str()?;
    DOCUMENT_EXTENSIONS
        .iter()
        .any(|e| e.eq_ignore_ascii_case(extension))
        .then(|| LinkTarget::File(path.to_owned()))
}

impl Editor {
    /// Destination of the link at source `offset`: on its text, rendered or raw. Markdown blocks
    /// look it up in their parsed IR; plain-text blocks (and Markdown's own IR-less `Unparsed`
    /// placeholders) have none, so a bare URL there is found the same cheap way it is styled at
    /// render time (`render::render_plain_chunk`), scanning just that block's own text.
    pub(crate) fn link_at(&mut self, offset: usize) -> Option<String> {
        let index = self.doc.block_at(offset)?;
        let range = self.doc.block_range(index);
        self.doc.ensure_ir(index);
        let ir = &self.doc.blocks()[index].parsed().ir;
        if !ir.lines.is_empty() {
            let visible = ir.source_to_visible(offset.checked_sub(range.start)?);
            let dest = ir
                .links
                .iter()
                .find(|link| link.visible.contains(&visible))
                .map(|link| link.dest.clone())?;
            return Some(dest);
        }
        let local = offset.checked_sub(range.start)?;
        let text = self.doc.buffer().rope().byte_slice(range).to_string();
        let url = tachyon_md::bare_urls(&text).into_iter().find(|r| r.contains(&local))?;
        Some(text[url].to_owned())
    }

    /// Follows the link or footnote cross-reference at `offset`, if there is one.
    pub(crate) fn follow_link(&mut self, offset: usize, cx: &mut Context<Self>) -> bool {
        if self.follow_footnote(offset, cx) {
            return true;
        }
        let Some(dest) = self.link_at(offset) else { return false };
        match resolve(&dest, self.file()) {
            Some(LinkTarget::Url(url)) => cx.open_url(&url),
            Some(LinkTarget::File(path)) => {
                cx.defer(move |cx: &mut App| {
                    if let Some(open) = cx.try_global::<OpenPaths>().map(|o| o.0.clone()) {
                        open(vec![path], cx);
                    }
                });
            }
            Some(LinkTarget::Anchor(anchor)) => {
                self.jump_to_heading_anchor(&anchor, cx);
            }
            None => {}
        }
        // A link that resolves to nothing still is not a place to put the caret by Ctrl+click.
        true
    }

    /// Jumps to the heading matching an in-document `#anchor` link, unfolding any collapsed
    /// ancestors and recording the previous caret in jump history (`Alt+Left` returns).
    pub(crate) fn jump_to_heading_anchor(&mut self, anchor: &str, cx: &mut Context<Self>) -> bool {
        let raw = percent_decode(anchor);
        let needle = raw.trim().trim_start_matches('#').trim();
        if needle.is_empty() {
            return false;
        }
        let headings = self.collect_doc_headings();
        let needle_lower = needle.to_lowercase();
        let needle_slug = heading_slug(needle);
        let needle_hyphen = normalize_hyphen_query(&needle_lower);

        let target = headings
            .iter()
            .find(|h| h.title.to_lowercase() == needle_lower)
            .or_else(|| {
                (!needle_slug.is_empty())
                    .then(|| headings.iter().find(|h| h.slug == needle_slug))
                    .flatten()
            })
            .or_else(|| {
                headings
                    .iter()
                    .find(|h| normalize_hyphen_query(&h.title.to_lowercase()) == needle_hyphen)
            })
            .or_else(|| headings.iter().find(|h| h.title.to_lowercase().contains(&needle_lower)));

        let Some(target) = target else {
            self.set_notice(format!("未找到标题：#{needle}").into(), cx);
            return false;
        };
        let target_offset = target.offset;
        let origin = self.head();
        if origin != target_offset {
            self.record_jump_point(origin);
        }
        self.move_to(target_offset, false, cx);
        self.anchor_caret_at_viewport_y(None);
        true
    }

    /// Collects all headings in the current document with their rendered title, GitHub-style slug
    /// (with `-1`, `-2` deduplication), heading level, and target byte offset.
    fn collect_doc_headings(&self) -> Vec<DocHeading> {
        let mut out = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        let rope = self.doc.buffer().rope();
        for (index, block) in self.doc.blocks().iter().enumerate() {
            let tachyon_md::BlockKind::Heading(level) = block.parsed().kind else { continue };
            let range = self.doc.block_range(index);
            let ir = &block.parsed().ir;
            let (title, offset) = if !ir.text.is_empty() {
                let t = ir.text.lines().next().unwrap_or("").trim().to_owned();
                (t, range.start + ir.visible_to_source(0))
            } else {
                let raw_block = rope.byte_slice(range.clone()).to_string();
                let first = raw_block.lines().next().unwrap_or("");
                let trimmed = first.trim_start_matches(' ');
                let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
                let body = if (1..=6).contains(&hashes) {
                    trimmed[hashes..].trim().trim_end_matches('#').trim()
                } else {
                    trimmed.trim()
                };
                (body.to_owned(), range.start)
            };
            if title.is_empty() {
                continue;
            }
            let base = heading_slug(&title);
            let slug = if base.is_empty() {
                String::new()
            } else {
                let count = seen.entry(base.clone()).or_insert(0);
                let s = if *count == 0 { base } else { format!("{base}-{}", *count) };
                *count += 1;
                s
            };
            let dest = if slug.is_empty() { format!("<#{title}>") } else { format!("#{slug}") };
            out.push(DocHeading { level, title, slug, dest, offset });
        }
        out
    }

    /// Active `[label](#query)` heading-anchor slot at the caret, if any.
    pub(crate) fn active_heading_link_slot(&self) -> Option<HeadingLinkSlot> {
        if !self.editing
            || self.locked
            || !self.selection.is_empty()
            || self.doc.mode() != tachyon_doc::DocMode::Markdown
            || self.find.is_some()
            || self.picker.is_some()
            || self.settings_panel.is_some()
            || self.context_menu.is_some()
        {
            return None;
        }
        let head = self.head();
        let rope = self.doc.buffer().rope();
        let line_start = movement::home(rope, head);
        let line_end = movement::end(rope, head);
        let line = rope.byte_slice(line_start..line_end).to_string();
        let rel = head.saturating_sub(line_start).min(line.len());
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            // Skip image syntax `![alt](path)` so only links `[label](#...)` trigger here.
            if bytes[i] == b'!' && bytes.get(i + 1) == Some(&b'[') {
                i += 2;
                continue;
            }
            if bytes[i] != b'[' {
                i += 1;
                continue;
            }
            let open_br = i;
            let Some(close_br_rel) = line[open_br + 1..].find(']') else {
                i += 1;
                continue;
            };
            let close_br = open_br + 1 + close_br_rel;
            if bytes.get(close_br + 1) != Some(&b'(') {
                i = close_br + 1;
                continue;
            }
            let open_p = close_br + 1;
            let (paren_end, has_close_paren) = match line[open_p + 1..].find(')') {
                Some(close_p_rel) => (open_p + 1 + close_p_rel, true),
                None => (bytes.len(), false),
            };
            if rel > open_p && rel <= paren_end {
                let inner = &line[open_p + 1..paren_end];
                let query_raw = inner
                    .strip_prefix("<#")
                    .map(|s| s.strip_suffix('>').unwrap_or(s))
                    .or_else(|| inner.strip_prefix('#'))?;
                let bracket_inner = (line_start + open_br + 1)..(line_start + close_br);
                return Some(HeadingLinkSlot {
                    bracket_empty: line[open_br + 1..close_br].trim().is_empty(),
                    bracket_inner,
                    dest_range: (line_start + open_p + 1)..(line_start + paren_end),
                    has_close_paren,
                    query: query_raw.trim().to_owned(),
                });
            }
            i = paren_end + 1;
        }
        None
    }

    fn heading_link_candidates(&self, query: &str) -> Vec<DocHeading> {
        let all = self.collect_doc_headings();
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return all;
        }
        let q_slug = heading_slug(&q);
        all.into_iter()
            .filter(|h| {
                h.title.to_lowercase().contains(&q)
                    || (!q_slug.is_empty() && h.slug.contains(&q_slug))
                    || h.slug.contains(&q)
            })
            .collect()
    }

    /// Steps the highlighted candidate in the heading-link popup on `Up`/`Down`.
    pub(crate) fn heading_link_popup_step(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(slot) = self.active_heading_link_slot() else { return false };
        let items = self.heading_link_candidates(&slot.query);
        if items.is_empty() {
            return false;
        }
        let cur = self.heading_link_selected.min(items.len() - 1) as isize;
        self.heading_link_selected = (cur + delta).rem_euclid(items.len() as isize) as usize;
        cx.notify();
        true
    }

    /// Confirms the highlighted candidate in the heading-link popup on `Enter` / `Tab`.
    pub(crate) fn heading_link_popup_confirm(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(slot) = self.active_heading_link_slot() else { return false };
        let items = self.heading_link_candidates(&slot.query);
        if items.is_empty() {
            return false;
        }
        let idx = self.heading_link_selected.min(items.len() - 1);
        let item = &items[idx];
        self.apply_heading_link_candidate(&slot, &item.title, &item.dest, cx);
        true
    }

    fn apply_heading_link_candidate(
        &mut self,
        slot: &HeadingLinkSlot,
        title: &str,
        dest: &str,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_edit(cx) {
            return;
        }
        self.heading_link_selected = 0;
        let close = if slot.has_close_paren { "" } else { ")" };
        if slot.bracket_empty {
            let range = slot.bracket_inner.start..slot.dest_range.end;
            let replacement = format!("{title}]({dest}{close}");
            let caret = range.start + replacement.len() + usize::from(slot.has_close_paren);
            self.replace_selection_with(range, &replacement, cx);
            self.move_to(caret, false, cx);
        } else {
            let replacement = format!("{dest}{close}");
            let caret =
                slot.dest_range.start + replacement.len() + usize::from(slot.has_close_paren);
            self.replace_selection_with(slot.dest_range.clone(), &replacement, cx);
            self.move_to(caret, false, cx);
        }
    }

    /// Floating heading-anchor autocomplete popup shown while the caret is inside `[...](#...)`.
    pub(crate) fn heading_link_popup(
        &self,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let slot = self.active_heading_link_slot()?;
        let caret_pos = self.position_for_offset(self.head())?;
        let theme = &self.theme;
        let panel_w = (viewport.width - OVERLAY_MARGIN * 2.).min(px(420.));
        let btn_sz = px(12.);
        let accent = theme.accent;
        let on_accent = theme.text.on_accent;
        let hover_bg = theme.surface.code;
        let primary = theme.text.primary;
        let muted = theme.text.muted;
        let border = theme.border.control;
        let radius = theme.radius_small;

        let line_h =
            self.active_layout.as_ref().map_or(theme.text_size * 1.6, |(l, _)| l.line_height());
        let left = caret_pos
            .x
            .min((viewport.width - panel_w - OVERLAY_MARGIN).max(OVERLAY_MARGIN))
            .max(OVERLAY_MARGIN);
        let below = caret_pos.y + line_h + px(6.);
        let top = if below + px(240.) <= viewport.height {
            below
        } else {
            (caret_pos.y - px(240.)).max(px(40.))
        };

        let items = self.heading_link_candidates(&slot.query);
        let mut panel = div()
            .id("heading-link-popup")
            .occlude()
            .cursor_default()
            .absolute()
            .left(left)
            .top(top)
            .w(panel_w)
            .p_2()
            .rounded(theme.radius_medium)
            .bg(theme.surface.raised)
            .border_1()
            .border_color(border)
            .text_color(primary)
            .flex()
            .flex_col()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            })
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_size(px(11.5)).text_color(muted).child("跳转到本文档标题"))
                    .child(
                        div().text_size(px(11.)).text_color(muted).child("↑↓ 选择 · Enter 确认"),
                    ),
            );

        if items.is_empty() {
            panel = panel.child(
                div()
                    .pt_1()
                    .border_t_1()
                    .border_color(theme.border.subtle)
                    .text_size(btn_sz)
                    .text_color(muted)
                    .child("未找到匹配的标题"),
            );
        } else {
            let selected = self.heading_link_selected.min(items.len() - 1);
            let mut list_col = div()
                .id("heading-link-list")
                .max_h(px(210.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_0p5()
                .pt_1()
                .border_t_1()
                .border_color(theme.border.subtle);
            for (i, item) in items.into_iter().enumerate() {
                let ed = cx.entity();
                let slot_clone = slot.clone();
                let title = item.title;
                let dest = item.dest;
                let is_selected = i == selected;
                let badge = SharedString::from(format!("H{}", item.level));
                let indent = px(f32::from(item.level.saturating_sub(1)) * 10.);
                let badge_color = if is_selected { on_accent } else { muted };
                list_col = list_col.child(
                    div()
                        .id(("heading-link-item", i))
                        .w_full()
                        .pl(px(8.) + indent)
                        .pr_2()
                        .py_0p5()
                        .rounded(radius)
                        .text_size(btn_sz)
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .when(is_selected, |d| d.bg(accent).text_color(on_accent))
                        .when(!is_selected, |d| {
                            d.text_color(primary)
                                .hover(move |s| s.bg(hover_bg).text_color(primary))
                        })
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(badge_color)
                                .flex_shrink_0()
                                .child(badge),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let t = title.clone();
                            let d = dest.clone();
                            let s = slot_clone.clone();
                            ed.update(cx, |editor, cx| {
                                editor.apply_heading_link_candidate(&s, &t, &d, cx);
                            });
                        }),
                );
            }
            panel = panel.child(list_col);
        }

        Some(panel.into_any_element())
    }

    /// Ctrl+click on a footnote reference (`[^label]`) jumps to its `[^label]:` definition;
    /// Ctrl+click on a footnote definition's `[^label]:` prefix jumps back to its reference.
    fn follow_footnote(&mut self, offset: usize, cx: &mut Context<Self>) -> bool {
        if self.doc.mode() != tachyon_doc::DocMode::Markdown {
            return false;
        }
        let Some(index) = self.doc.block_at(offset) else { return false };
        let range = self.doc.block_range(index);
        let local = offset.saturating_sub(range.start);
        // Check rendered `Style::FOOTNOTE_REF` run first.
        let rendered_label = {
            let parsed = self.doc.blocks()[index].parsed();
            let ir = &parsed.ir;
            let visible = ir.source_to_visible(local);
            ir.runs
                .iter()
                .find(|r| {
                    r.style.contains(tachyon_md::Style::FOOTNOTE_REF)
                        && r.range.start <= visible
                        && visible <= r.range.end
                })
                .and_then(|r| ir.text.get(r.range.clone()))
                .and_then(|s| s.strip_prefix('[').and_then(|s| s.strip_suffix(']')))
                .map(str::to_owned)
        };
        if let Some(label) = rendered_label {
            let block_text = self.doc.buffer().rope().byte_slice(range.clone()).to_string();
            let def_needle = format!("[^{label}]:").to_ascii_lowercase();
            let clamped = local.min(block_text.len());
            let line_start = block_text[..clamped].rfind('\n').map_or(0, |i| i + 1);
            let line_end =
                block_text[clamped..].find('\n').map_or(block_text.len(), |i| clamped + i);
            if block_text[line_start..line_end].to_ascii_lowercase().contains(&def_needle) {
                return self.jump_to_footnote_ref(&label, cx);
            }
            return self.jump_to_footnote_def(&label, cx);
        }
        // Also support Ctrl+click in raw source mode on `[^label]` or `[^label]:`.
        let block_text = self.doc.buffer().rope().byte_slice(range.clone()).to_string();
        if let Some((label, is_def)) = footnote_token_at(&block_text, local) {
            return if is_def {
                self.jump_to_footnote_ref(&label, cx)
            } else {
                self.jump_to_footnote_def(&label, cx)
            };
        }
        false
    }

    /// Scrolls to and places the caret on the `[^label]:` footnote definition block (including
    /// footnote definitions nested inside blockquotes or lists).
    pub(crate) fn jump_to_footnote_def(&mut self, label: &str, cx: &mut Context<Self>) -> bool {
        if let Some(target_idx) = self.doc.blocks().iter().position(|b| {
            matches!(
                &b.parsed().kind,
                tachyon_md::BlockKind::Footnote(l) if l.eq_ignore_ascii_case(label)
            )
        }) {
            let target_offset = self.doc.block_range(target_idx).start;
            self.list
                .scroll_to(gpui::ListOffset { item_ix: target_idx, offset_in_item: gpui::px(0.) });
            self.move_to(target_offset, false, cx);
            return true;
        }
        let needle = format!("[^{label}]:").to_ascii_lowercase();
        let rope = self.doc.buffer().rope();
        for idx in 0..self.doc.blocks().len() {
            let range = self.doc.block_range(idx);
            let text = rope.byte_slice(range.clone()).to_string();
            if let Some(pos) = text.to_ascii_lowercase().find(&needle) {
                let target_offset = range.start + pos;
                self.list
                    .scroll_to(gpui::ListOffset { item_ix: idx, offset_in_item: gpui::px(0.) });
                self.move_to(target_offset, false, cx);
                return true;
            }
        }
        false
    }

    /// Scrolls back to the first `[^label]` reference in the document body.
    pub(crate) fn jump_to_footnote_ref(&mut self, label: &str, cx: &mut Context<Self>) -> bool {
        let needle = format!("[^{label}]");
        let needle_lower = needle.to_ascii_lowercase();
        let rope = self.doc.buffer().rope();
        let mut found: Option<(usize, usize)> = None;
        for (idx, block) in self.doc.blocks().iter().enumerate() {
            if matches!(block.parsed().kind, tachyon_md::BlockKind::Footnote(_)) {
                continue;
            }
            let range = self.doc.block_range(idx);
            let text = rope.byte_slice(range.clone()).to_string();
            let lower = text.to_ascii_lowercase();
            let mut search_from = 0;
            while let Some(pos) = lower[search_from..].find(&needle_lower) {
                let abs = search_from + pos;
                let after = abs + needle_lower.len();
                if text.as_bytes().get(after) != Some(&b':') {
                    found = Some((idx, range.start + abs));
                    break;
                }
                search_from = after;
            }
            if found.is_some() {
                break;
            }
        }
        let Some((target_idx, target_offset)) = found else { return false };
        self.list.scroll_to(gpui::ListOffset { item_ix: target_idx, offset_in_item: gpui::px(0.) });
        self.move_to(target_offset, false, cx);
        true
    }
}

/// One heading in the document, used for `#anchor` link autocomplete and jump resolution.
#[derive(Clone, Debug)]
struct DocHeading {
    level: u8,
    title: String,
    slug: String,
    dest: String,
    offset: usize,
}

/// Active `[label](#query)` slot around the caret while typing an internal heading link.
#[derive(Clone, Debug)]
pub(crate) struct HeadingLinkSlot {
    pub(crate) bracket_empty: bool,
    pub(crate) bracket_inner: Range<usize>,
    pub(crate) dest_range: Range<usize>,
    pub(crate) has_close_paren: bool,
    pub(crate) query: String,
}

/// GitHub/Typora-style heading slug: lowercase, whitespace collapsed to `-`, alphanumeric /
/// CJK ideographs / `-` / `_` preserved.
pub(crate) fn heading_slug(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut pending_dash = false;
    for ch in title.trim().chars() {
        if ch.is_whitespace() || ch == '-' {
            if !out.is_empty() {
                pending_dash = true;
            }
        } else if ch.is_alphanumeric() || ch == '_' {
            if pending_dash {
                out.push('-');
                pending_dash = false;
            }
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        }
    }
    out
}

fn normalize_hyphen_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_dash = false;
    for ch in s.trim().chars() {
        if ch.is_whitespace() || ch == '-' {
            if !out.is_empty() && !prev_dash {
                out.push('-');
                prev_dash = true;
            }
        } else {
            out.push(ch);
            prev_dash = false;
        }
    }
    out
}

/// If `local` lies on a `[^label]` (or `[^label]:` definition) token in `text`, returns
/// `(label, is_definition)`.
fn footnote_token_at(text: &str, local: usize) -> Option<(String, bool)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i] == b'[' && bytes[i + 1] == b'^' {
            let label_start = i + 2;
            if let Some(rel_end) = text[label_start..].find(']') {
                let close = label_start + rel_end;
                let label = &text[label_start..close];
                let is_def = bytes.get(close + 1) == Some(&b':');
                let token_end = close + 1 + usize::from(is_def);
                if !label.is_empty()
                    && !label.contains([' ', '\t', '\n', '['])
                    && local >= i
                    && local <= token_end
                {
                    return Some((label.to_owned(), is_def));
                }
                i = token_end;
                continue;
            }
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Option<LinkTarget> {
        Some(LinkTarget::Url(s.to_owned()))
    }

    fn file(s: &str) -> Option<LinkTarget> {
        Some(LinkTarget::File(PathBuf::from(s)))
    }

    #[test]
    fn web_and_mail_links_go_to_the_system() {
        assert_eq!(resolve("https://example.com/a?b#c", None), url("https://example.com/a?b#c"));
        assert_eq!(resolve(" HTTP://x.dev ", None), url("HTTP://x.dev"));
        assert_eq!(resolve("mailto:me@x.dev", None), url("mailto:me@x.dev"));
    }

    #[test]
    fn other_schemes_and_empty_anchors_do_nothing() {
        for dest in ["javascript:alert(1)", "ftp://x", "ms-settings:", "#", "", "  "] {
            assert_eq!(resolve(dest, None), None, "{dest:?}");
        }
        assert_eq!(resolve("#heading", None), Some(LinkTarget::Anchor("heading".to_owned())));
        assert_eq!(
            resolve("#9.4.5%20%E8%AE%A1%E6%95%B0%E5%99%A8", None),
            Some(LinkTarget::Anchor("9.4.5 计数器".to_owned()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn relative_documents_resolve_against_the_file() {
        let doc = Some(Path::new("/notes/today.md"));
        assert_eq!(resolve("ideas.md", doc), file("/notes/ideas.md"));
        assert_eq!(
            resolve("../old/My%20List.markdown#top", doc),
            file("/notes/../old/My List.markdown")
        );
        assert_eq!(resolve("/abs/readme.TXT", None), file("/abs/readme.TXT"));
        assert_eq!(resolve("file:///abs/x.md", None), file("/abs/x.md"));
        assert_eq!(resolve("ideas.md", None), None, "a scratch buffer has no base");
    }

    #[cfg(unix)]
    #[test]
    fn images_resolve_to_local_files_only() {
        let doc = Some(Path::new("/notes/today.md"));
        assert_eq!(image_path("img/a%20b.png", doc), Some(PathBuf::from("/notes/img/a b.png")));
        assert_eq!(image_path("file:///pics/x.JPG", None), Some(PathBuf::from("/pics/x.JPG")));
        for dest in ["https://x.dev/a.png", "data:image/png;base64,AAAA", "notes.md", "a.png"] {
            let document = if dest == "a.png" { None } else { doc };
            assert_eq!(image_path(dest, document), None, "{dest:?}");
        }
    }

    #[test]
    fn local_files_that_are_not_documents_are_ignored() {
        let doc = Some(Path::new("/notes/today.md"));
        for dest in
            ["setup.exe", "run.sh", "image.png", "folder/", "file:///C:/Windows/notepad.exe"]
        {
            assert_eq!(resolve(dest, doc), None, "{dest:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_are_not_schemes() {
        assert_eq!(resolve(r"C:\notes\a.md", None), file(r"C:\notes\a.md"));
        assert_eq!(resolve("file:///C:/notes/a.md", None), file("C:/notes/a.md"));
    }
}
