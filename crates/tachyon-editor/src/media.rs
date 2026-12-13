//! Right-click insertion templates for images and links, `Tab`/`Shift+Tab` slot jumping inside
//! `[text](url)` / `![alt](path)`, native file picker + relative/absolute image path
//! autocomplete, and `#left`/`#center`/`#right` image alignment.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, IntoElement, MouseButton, MouseDownEvent, PathPromptOptions, Pixels,
    SharedString, Size, div, prelude::*, px,
};

use crate::editor::Editor;
use crate::movement;
use crate::render::OVERLAY_MARGIN;

/// Horizontal alignment for a rendered Markdown image, encoded as an optional `#left` / `#center`
/// / `#right` URL fragment on the image destination so pure Markdown syntax stays intact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ImageAlign {
    #[default]
    Left,
    Center,
    Right,
}

impl ImageAlign {
    pub(crate) fn from_dest(dest: &str) -> Self {
        let Some((_, frag)) = dest.trim().rsplit_once('#') else { return ImageAlign::Left };
        if frag.eq_ignore_ascii_case("center") {
            ImageAlign::Center
        } else if frag.eq_ignore_ascii_case("right") {
            ImageAlign::Right
        } else {
            ImageAlign::Left
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            ImageAlign::Left => "",
            ImageAlign::Center => "#center",
            ImageAlign::Right => "#right",
        }
    }
}

/// Common image extensions surfaced by path autocomplete.
const CANDIDATE_IMAGE_EXTENSIONS: [&str; 11] =
    ["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "ico", "avif", "tif", "tiff"];

const MAX_CANDIDATES: usize = 12;

/// Parsed `![...](path)` slot surrounding the caret.
#[derive(Clone, Debug)]
pub(crate) struct ImageSlot {
    /// Byte range inside `(` and `)` in the document.
    pub(crate) path_range: Range<usize>,
    /// Raw path text without `#left`/`#center`/`#right`.
    pub(crate) typed: String,
    pub(crate) align: ImageAlign,
}

enum ImageCandidates {
    Items(Vec<CandidateItem>),
    UnsavedNoRelative,
}

struct CandidateItem {
    /// Display label (e.g. `📁 assets/` or `photo.png`).
    label: String,
    /// Full replacement path (e.g. `assets/` or `assets/photo.png`).
    insert: String,
    is_dir: bool,
}

/// Byte ranges of `[text](dest)` or `![alt](dest)` containing `caret` on the current line.
struct InlineTemplate {
    is_image: bool,
    bracket_inner: Range<usize>,
    paren_inner: Range<usize>,
    close_paren: usize,
}

impl Editor {
    /// Inserts `![selected]()` (caret in `()`) or `![]()` (caret in `[]`).
    pub(crate) fn insert_image_template(&mut self, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        let selected = self.selected_text();
        let start = self.selection.start;
        let range = self.selection.clone();
        if !selected.is_empty() && !selected.contains('\n') {
            let snippet = format!("![{selected}]()");
            let caret = start + snippet.len() - 1;
            self.replace_selection_with(range, &snippet, cx);
            self.move_to(caret, false, cx);
        } else {
            self.replace_selection_with(range, "![]()", cx);
            self.move_to(start + 2, false, cx);
        }
    }

    /// Inserts `[selected]()` (caret in `()`) or `[]()` (caret in `[]`).
    pub(crate) fn insert_link_template(&mut self, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        let selected = self.selected_text();
        let start = self.selection.start;
        let range = self.selection.clone();
        if !selected.is_empty() && !selected.contains('\n') {
            let snippet = format!("[{selected}]()");
            let caret = start + snippet.len() - 1;
            self.replace_selection_with(range, &snippet, cx);
            self.move_to(caret, false, cx);
        } else {
            self.replace_selection_with(range, "[]()", cx);
            self.move_to(start + 1, false, cx);
        }
    }

    /// `Tab` / `Shift+Tab` inside `[text](url)` or `![alt](path)` jumps between `[...]` and `(...)`
    /// (and exits past `)` on Tab from inside `(...)`). Returns `true` if handled.
    pub(crate) fn inline_template_tab(&mut self, reverse: bool, cx: &mut Context<Self>) -> bool {
        if !self.editing || self.locked || !self.selection.is_empty() {
            return false;
        }
        let head = self.head();
        let Some(tpl) = self.template_at(head) else { return false };
        if !reverse {
            if head >= tpl.bracket_inner.start && head <= tpl.bracket_inner.end {
                self.move_to(tpl.paren_inner.start, false, cx);
                return true;
            }
            if head >= tpl.paren_inner.start && head <= tpl.paren_inner.end {
                self.move_to(tpl.close_paren + 1, false, cx);
                return true;
            }
        } else if head >= tpl.paren_inner.start && head <= tpl.paren_inner.end {
            self.move_to(tpl.bracket_inner.end, false, cx);
            return true;
        }
        false
    }

    /// Returns the active image `(...)` slot if the caret is currently inside an image path.
    pub(crate) fn active_image_path_slot(&self) -> Option<ImageSlot> {
        if !self.editing || self.locked {
            return None;
        }
        let head = self.head();
        let tpl = self.template_at(head)?;
        if !tpl.is_image || head < tpl.paren_inner.start || head > tpl.paren_inner.end {
            return None;
        }
        let raw = self.doc.buffer().rope().byte_slice(tpl.paren_inner.clone()).to_string();
        let align = ImageAlign::from_dest(&raw);
        let typed = strip_align_fragment(&raw).to_owned();
        Some(ImageSlot { path_range: tpl.paren_inner, typed, align })
    }

    /// Returns the active image slot when the caret is anywhere inside `![...](...)` (for context
    /// menu alignment pills).
    pub(crate) fn image_slot_at_caret(&self) -> Option<ImageSlot> {
        if !self.editing || self.locked {
            return None;
        }
        let head = self.head();
        let tpl = self.template_at(head)?;
        if !tpl.is_image {
            return None;
        }
        let raw = self.doc.buffer().rope().byte_slice(tpl.paren_inner.clone()).to_string();
        let align = ImageAlign::from_dest(&raw);
        let typed = strip_align_fragment(&raw).to_owned();
        Some(ImageSlot { path_range: tpl.paren_inner, typed, align })
    }

    fn template_at(&self, offset: usize) -> Option<InlineTemplate> {
        let rope = self.doc.buffer().rope();
        let line_start = movement::home(rope, offset);
        let line_end = movement::end(rope, offset);
        let line = rope.byte_slice(line_start..line_end).to_string();
        let rel = offset.saturating_sub(line_start);
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let is_image = bytes[i] == b'!' && bytes.get(i + 1) == Some(&b'[');
            let open_br = if is_image {
                i + 1
            } else if bytes[i] == b'[' {
                i
            } else {
                i += 1;
                continue;
            };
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
            let Some(close_p_rel) = line[open_p + 1..].find(')') else {
                i = open_p + 1;
                continue;
            };
            let close_p = open_p + 1 + close_p_rel;
            if rel >= i && rel <= close_p {
                return Some(InlineTemplate {
                    is_image,
                    bracket_inner: (line_start + open_br + 1)..(line_start + close_br),
                    paren_inner: (line_start + open_p + 1)..(line_start + close_p),
                    close_paren: line_start + close_p,
                });
            }
            i = close_p + 1;
        }
        None
    }

    /// Opens the OS file dialog to pick an image file and writes its path into the active
    /// `![...](...)` slot (relative when inside the saved document's folder, absolute otherwise).
    pub(crate) fn pick_image_file(&mut self, cx: &mut Context<Self>) {
        let Some(slot) = self.image_slot_at_caret() else { return };
        let doc_file = self.file.clone();
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && let Some(picked) = paths.into_iter().next()
            {
                let formatted = format_picked_image_path(&picked, doc_file.as_deref());
                let _ = this.update(cx, |editor, cx| {
                    editor.apply_image_path_in_slot(&slot, &formatted, false, cx);
                });
            }
        })
        .detach();
    }

    /// Applies a chosen autocomplete candidate (`insert`) into the active `![...](...)` slot.
    pub(crate) fn apply_image_candidate(
        &mut self,
        insert: String,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(slot) = self.image_slot_at_caret() else { return };
        self.apply_image_path_in_slot(&slot, &insert, is_dir, cx);
    }

    fn apply_image_path_in_slot(
        &mut self,
        slot: &ImageSlot,
        path_text: &str,
        keep_inside: bool,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_edit(cx) {
            return;
        }
        // Re-read current slot range in case the buffer shifted while the dialog was open.
        let current = self.image_slot_at_caret().unwrap_or_else(|| slot.clone());
        let suffix = current.align.suffix();
        let replacement = format!("{path_text}{suffix}");
        let start = current.path_range.start;
        let caret = if keep_inside {
            start + path_text.len()
        } else {
            start + replacement.len()
        };
        self.replace_selection_with(current.path_range, &replacement, cx);
        self.move_to(caret, false, cx);
    }

    /// Sets the `#left` / `#center` / `#right` alignment suffix of the image at the caret.
    pub(crate) fn set_image_alignment(&mut self, align: ImageAlign, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        let Some(slot) = self.image_slot_at_caret() else { return };
        let replacement = format!("{}{}", slot.typed, align.suffix());
        let caret = slot.path_range.start + slot.typed.len();
        self.replace_selection_with(slot.path_range, &replacement, cx);
        self.move_to(caret, false, cx);
    }

    /// Floating helper bar shown while the caret is inside `![...](...)`'s path slot: offers a
    /// native file picker button, alignment pills (`靠左`/`居中`/`靠右`), and live image path
    /// autocomplete candidates.
    pub(crate) fn image_helper_bar(
        &self,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.find.is_some() || self.picker.is_some() || self.settings_panel.is_some() {
            return None;
        }
        let slot = self.active_image_path_slot()?;
        let theme = &self.theme;
        let max_width = (viewport.width - OVERLAY_MARGIN * 2.).min(theme.scaled(px(560.)));
        let top_offset = if self.is_note() { px(8.) } else { px(40.) };
        let btn_sz = theme.scaled(px(12.));
        let accent = theme.accent;
        let on_accent = theme.text.on_accent;
        let hover_bg = theme.surface.code;
        let primary = theme.text.primary;
        let muted = theme.text.muted;
        let border = theme.border.control;
        let radius = theme.radius_small;

        let ed_pick = cx.entity();
        let align_pill = |id: &'static str,
                          label: &'static str,
                          target: ImageAlign,
                          active: bool,
                          cx: &mut Context<Self>| {
            let ed = cx.entity();
            div()
                .id(id)
                .px_1p5()
                .py_0p5()
                .rounded(radius)
                .border_1()
                .text_size(btn_sz)
                .cursor_pointer()
                .when(active, |d| d.bg(accent).border_color(accent).text_color(on_accent))
                .when(!active, |d| {
                    d.border_color(border)
                        .text_color(muted)
                        .hover(move |s| s.bg(hover_bg).text_color(primary))
                })
                .child(label)
                .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    ed.update(cx, |editor, cx| editor.set_image_alignment(target, cx));
                })
        };

        let candidates = list_image_candidates(&slot.typed, self.file.as_deref());
        let mut panel = div()
            .relative()
            .cursor_default()
            .w(max_width)
            .px_3()
            .py_1p5()
            .rounded(theme.radius_medium)
            .bg(theme.surface.raised)
            .border_1()
            .border_color(border)
            .text_color(primary)
            .flex()
            .flex_col()
            .gap_1p5()
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().text_size(btn_sz).text_color(muted).child("图片路径"))
                            .child(
                                div()
                                    .id("image-pick-file-btn")
                                    .px_2()
                                    .py_0p5()
                                    .rounded(radius)
                                    .border_1()
                                    .border_color(accent)
                                    .bg(accent)
                                    .text_color(on_accent)
                                    .text_size(btn_sz)
                                    .cursor_pointer()
                                    .child("选择图片...")
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        move |_: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            ed_pick.update(cx, |editor, cx| {
                                                editor.pick_image_file(cx);
                                            });
                                        },
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(div().text_size(btn_sz).text_color(muted).child("对齐"))
                            .child(align_pill(
                                "img-align-left",
                                "靠左",
                                ImageAlign::Left,
                                slot.align == ImageAlign::Left,
                                cx,
                            ))
                            .child(align_pill(
                                "img-align-center",
                                "居中",
                                ImageAlign::Center,
                                slot.align == ImageAlign::Center,
                                cx,
                            ))
                            .child(align_pill(
                                "img-align-right",
                                "靠右",
                                ImageAlign::Right,
                                slot.align == ImageAlign::Right,
                                cx,
                            )),
                    ),
            );

        match candidates {
            ImageCandidates::UnsavedNoRelative => {
                panel = panel.child(
                    div()
                        .text_size(btn_sz)
                        .text_color(muted)
                        .child("未保存文档不支持相对路径，可输入绝对路径或点击「选择图片...」"),
                );
            }
            ImageCandidates::Items(items) if !items.is_empty() => {
                let mut list_row = div().flex().flex_wrap().gap_1();
                for (i, item) in items.into_iter().enumerate() {
                    let ed = cx.entity();
                    let insert = item.insert;
                    let is_dir = item.is_dir;
                    list_row = list_row.child(
                        div()
                            .id(("img-cand", i))
                            .px_1p5()
                            .py_0p5()
                            .rounded(radius)
                            .border_1()
                            .border_color(border)
                            .text_size(btn_sz)
                            .text_color(primary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(accent).border_color(accent).text_color(on_accent))
                            .child(SharedString::from(item.label))
                            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let val = insert.clone();
                                ed.update(cx, |editor, cx| {
                                    editor.apply_image_candidate(val, is_dir, cx);
                                });
                            }),
                    );
                }
                panel = panel.child(list_row);
            }
            ImageCandidates::Items(_) => {}
        }

        Some(
            div()
                .absolute()
                .top(top_offset)
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(panel)
                .into_any_element(),
        )
    }
}

fn strip_align_fragment(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some((base, frag)) = trimmed.rsplit_once('#')
        && (frag.eq_ignore_ascii_case("left")
            || frag.eq_ignore_ascii_case("center")
            || frag.eq_ignore_ascii_case("right"))
    {
        return base;
    }
    raw
}

fn format_picked_image_path(picked: &Path, doc_file: Option<&Path>) -> String {
    if let Some(doc_dir) = doc_file.and_then(Path::parent)
        && let Ok(rel) = picked.strip_prefix(doc_dir)
    {
        return rel.to_string_lossy().replace('\\', "/");
    }
    picked.to_string_lossy().replace('\\', "/")
}

fn is_candidate_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| CANDIDATE_IMAGE_EXTENSIONS.iter().any(|c| ext.eq_ignore_ascii_case(c)))
}

fn list_image_candidates(typed: &str, doc_file: Option<&Path>) -> ImageCandidates {
    let raw = typed.trim();
    let is_abs = Path::new(raw).is_absolute()
        || raw.as_bytes().get(1) == Some(&b':')
        || raw.starts_with('/');
    let (dir_prefix, name_prefix) = match raw.rfind(['/', '\\']) {
        Some(idx) => (&raw[..=idx], &raw[idx + 1..]),
        None => ("", raw),
    };

    let scan_dir: PathBuf = if is_abs {
        if dir_prefix.is_empty() {
            return ImageCandidates::Items(Vec::new());
        }
        PathBuf::from(dir_prefix)
    } else {
        let Some(base) = doc_file.and_then(Path::parent) else {
            return ImageCandidates::UnsavedNoRelative;
        };
        if dir_prefix.is_empty() { base.to_path_buf() } else { base.join(dir_prefix) }
    };

    let Ok(entries) = std::fs::read_dir(&scan_dir) else {
        return ImageCandidates::Items(Vec::new());
    };
    let prefix_lower = name_prefix.to_lowercase();
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !name_prefix.starts_with('.') {
            continue;
        }
        if !prefix_lower.is_empty() && !name.to_lowercase().starts_with(&prefix_lower) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            dirs.push(CandidateItem {
                label: format!("{name}/"),
                insert: format!("{dir_prefix}{name}/"),
                is_dir: true,
            });
        } else if is_candidate_image(&path) {
            files.push(CandidateItem {
                label: name.clone(),
                insert: format!("{dir_prefix}{name}"),
                is_dir: false,
            });
        }
    }
    dirs.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    files.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    let mut items = Vec::with_capacity(MAX_CANDIDATES);
    for item in files.into_iter().chain(dirs.into_iter()).take(MAX_CANDIDATES) {
        items.push(item);
    }
    ImageCandidates::Items(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_image_alignment_fragments() {
        assert_eq!(ImageAlign::from_dest("a.png"), ImageAlign::Left);
        assert_eq!(ImageAlign::from_dest("a.png#center"), ImageAlign::Center);
        assert_eq!(ImageAlign::from_dest("a.png#right"), ImageAlign::Right);
        assert_eq!(strip_align_fragment("a.png#center"), "a.png");
    }
}
