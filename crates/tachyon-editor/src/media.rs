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

const MAX_CANDIDATES: usize = 30;

/// Parsed `![...](path)` slot surrounding the caret.
#[derive(Clone, Debug)]
pub(crate) struct ImageSlot {
    /// Byte range inside `(` and `)` (or up to end-of-line if `)` is not typed yet).
    pub(crate) path_range: Range<usize>,
    /// Whether the closing `)` is already present in the document.
    pub(crate) has_close_paren: bool,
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
    close_paren: Option<usize>,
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
                let target = tpl.close_paren.map_or(tpl.paren_inner.end, |p| p + 1);
                self.move_to(target, false, cx);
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
        Some(ImageSlot {
            path_range: tpl.paren_inner,
            has_close_paren: tpl.close_paren.is_some(),
            typed,
            align,
        })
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
        Some(ImageSlot {
            path_range: tpl.paren_inner,
            has_close_paren: tpl.close_paren.is_some(),
            typed,
            align,
        })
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
            let (paren_end, close_paren) = match line[open_p + 1..].find(')') {
                Some(close_p_rel) => {
                    let close_p = open_p + 1 + close_p_rel;
                    (close_p, Some(line_start + close_p))
                }
                // Also match an unclosed `![alt](./pictures/` while the user is still typing it.
                None if is_image => (bytes.len(), None),
                None => {
                    i = open_p + 1;
                    continue;
                }
            };
            if rel >= i && rel <= paren_end {
                return Some(InlineTemplate {
                    is_image,
                    bracket_inner: (line_start + open_br + 1)..(line_start + close_br),
                    paren_inner: (line_start + open_p + 1)..(line_start + paren_end),
                    close_paren,
                });
            }
            i = paren_end + 1;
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

    /// Steps the highlighted candidate in the image path popup on `Up`/`Down`. Returns `true`
    /// when the popup consumed the keystroke.
    pub(crate) fn image_popup_step(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        if self.find.is_some() || self.picker.is_some() || self.settings_panel.is_some() {
            return false;
        }
        let Some(slot) = self.active_image_path_slot() else { return false };
        let ImageCandidates::Items(items) =
            list_image_candidates(&slot.typed, self.file.as_deref())
        else {
            return false;
        };
        if items.is_empty() {
            return false;
        }
        let cur = self.image_candidate_selected.min(items.len() - 1) as isize;
        self.image_candidate_selected = (cur + delta).rem_euclid(items.len() as isize) as usize;
        cx.notify();
        true
    }

    /// Confirms the highlighted candidate in the image path popup on `Enter`. Returns `true` when
    /// the popup consumed the keystroke.
    pub(crate) fn image_popup_confirm(&mut self, cx: &mut Context<Self>) -> bool {
        if self.find.is_some() || self.picker.is_some() || self.settings_panel.is_some() {
            return false;
        }
        let Some(slot) = self.active_image_path_slot() else { return false };
        let ImageCandidates::Items(items) =
            list_image_candidates(&slot.typed, self.file.as_deref())
        else {
            return false;
        };
        if items.is_empty() {
            return false;
        }
        let idx = self.image_candidate_selected.min(items.len() - 1);
        let item = &items[idx];
        self.apply_image_candidate(item.insert.clone(), item.is_dir, cx);
        true
    }

    /// Applies a chosen autocomplete candidate (`insert`) into the active `![...](...)` slot.
    pub(crate) fn apply_image_candidate(
        &mut self,
        insert: String,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) {
        self.image_candidate_selected = 0;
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
        let close = if !keep_inside && !current.has_close_paren { ")" } else { "" };
        let replacement = format!("{path_text}{suffix}{close}");
        let start = current.path_range.start;
        let caret = if keep_inside { start + path_text.len() } else { start + replacement.len() };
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
        let panel_w = (viewport.width - OVERLAY_MARGIN * 2.).min(px(420.));
        let btn_sz = px(12.);
        let accent = theme.accent;
        let on_accent = theme.text.on_accent;
        let hover_bg = theme.surface.code;
        let primary = theme.text.primary;
        let muted = theme.text.muted;
        let border = theme.border.control;
        let radius = theme.radius_small;

        // Anchor the autocomplete popup directly below the caret. Wait one frame if the active
        // block's layout has not painted yet so the popup never flashes or sticks at top-center.
        let caret_pos = self.position_for_offset(self.head())?;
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
            .id("image-helper-popup")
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
            .gap_1p5()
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
                            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                ed_pick.update(cx, |editor, cx| {
                                    editor.pick_image_file(cx);
                                });
                            }),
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
                let selected = self.image_candidate_selected.min(items.len() - 1);
                let mut list_col = div()
                    .id("img-cand-list")
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .pt_1()
                    .border_t_1()
                    .border_color(theme.border.subtle);
                for (i, item) in items.into_iter().enumerate() {
                    let ed = cx.entity();
                    let insert = item.insert;
                    let is_dir = item.is_dir;
                    let is_selected = i == selected;
                    let prefix = if is_dir { "\u{1f4c1} " } else { "\u{1f5bc} " };
                    list_col = list_col.child(
                        div()
                            .id(("img-cand", i))
                            .w_full()
                            .px_2()
                            .py_0p5()
                            .rounded(radius)
                            .text_size(btn_sz)
                            .cursor_pointer()
                            .when(is_selected, |d| d.bg(accent).text_color(on_accent))
                            .when(!is_selected, |d| {
                                d.text_color(primary)
                                    .hover(move |s| s.bg(hover_bg).text_color(primary))
                            })
                            .child(SharedString::from(format!("{prefix}{}", item.label)))
                            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let val = insert.clone();
                                ed.update(cx, |editor, cx| {
                                    editor.apply_image_candidate(val, is_dir, cx);
                                });
                            }),
                    );
                }
                panel = panel.child(list_col);
            }
            ImageCandidates::Items(_) => {}
        }

        Some(panel.into_any_element())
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

pub(crate) fn is_image_path(path: &Path) -> bool {
    is_candidate_image(path)
}

fn image_ext(format: gpui::ImageFormat) -> &'static str {
    match format {
        gpui::ImageFormat::Png => "png",
        gpui::ImageFormat::Jpeg => "jpg",
        gpui::ImageFormat::Webp => "webp",
        gpui::ImageFormat::Gif => "gif",
        gpui::ImageFormat::Svg => "svg",
        gpui::ImageFormat::Bmp => "bmp",
        gpui::ImageFormat::Tiff => "tiff",
        gpui::ImageFormat::Ico => "ico",
        gpui::ImageFormat::Pnm => "pnm",
    }
}

fn format_markdown_image_link(path: &Path, doc_file: Option<&Path>) -> String {
    let alt = path
        .file_stem()
        .or_else(|| path.file_name())
        .map(|s| s.to_string_lossy().replace(['[', ']'], ""))
        .unwrap_or_default();
    let display = if let Some(parent) = doc_file.and_then(Path::parent)
        && let Ok(rel) = path.strip_prefix(parent)
    {
        rel.to_string_lossy().replace('\\', "/")
    } else {
        path.to_string_lossy().replace('\\', "/")
    };
    if display.contains(' ') || display.contains('(') || display.contains(')') {
        format!("![{alt}](<{display}>)")
    } else {
        format!("![{alt}]({display})")
    }
}

/// Reads a preferred compressed image format (such as `PNG`, `WEBP`, `JPEG`, `GIF`, or `SVG`)
/// from the OS clipboard, before falling back to GPUI's `CF_DIB`-first `read_from_clipboard`.
pub struct ImageClipboardReader(pub fn() -> Option<(&'static str, Vec<u8>)>);

impl gpui::Global for ImageClipboardReader {}

fn save_clipboard_image_bytes(
    bytes: &[u8],
    ext: &str,
    doc_file: Option<&Path>,
    folder_name: &str,
) -> std::io::Result<PathBuf> {
    let sub = folder_name.trim().trim_matches(['/', '\\']);
    let dir = match doc_file.and_then(Path::parent) {
        Some(parent) if sub.is_empty() || sub == "." => parent.to_path_buf(),
        Some(parent) => parent.join(sub),
        None => std::env::temp_dir().join("tachyon-images"),
    };
    std::fs::create_dir_all(&dir)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut dest = dir.join(format!("image-{stamp}.{ext}"));
    let mut seq = 1u32;
    while dest.exists() {
        dest = dir.join(format!("image-{stamp}-{seq}.{ext}"));
        seq += 1;
    }
    std::fs::write(&dest, bytes)?;
    Ok(dest)
}

fn read_u16_le(data: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(off..off + 2)?.try_into().ok()?))
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(off..off + 4)?.try_into().ok()?))
}

fn read_i32_le(data: &[u8], off: usize) -> Option<i32> {
    Some(i32::from_le_bytes(data.get(off..off + 4)?.try_into().ok()?))
}

fn extract_masked_channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max = mask >> shift;
    if max == 0 {
        return 0;
    }
    let raw = (pixel & mask) >> shift;
    ((u64::from(raw) * 255 + u64::from(max) / 2) / u64::from(max)) as u8
}

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for part in parts {
        for &byte in *part {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

fn write_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let crc = crc32(&[tag, data]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Lossless pure-Rust converter from standard uncompressed 24-bit/32-bit BMP (`BI_RGB` /
/// `BI_BITFIELDS`) to PNG using zlib stored blocks, avoiding extra crates or `Cargo.lock` churn.
fn bmp_to_png(bmp: &[u8]) -> Option<Vec<u8>> {
    if bmp.len() < 54 || &bmp[..2] != b"BM" {
        return None;
    }
    let pixel_offset = read_u32_le(bmp, 10)? as usize;
    let dib_size = read_u32_le(bmp, 14)? as usize;
    if dib_size < 40 || pixel_offset >= bmp.len() {
        return None;
    }
    let width_signed = read_i32_le(bmp, 18)?;
    let height_signed = read_i32_le(bmp, 22)?;
    if width_signed <= 0 || height_signed == 0 {
        return None;
    }
    let width = width_signed as usize;
    let top_down = height_signed < 0;
    let height = height_signed.unsigned_abs() as usize;
    if width > 16_384 || height > 16_384 || width.checked_mul(height)? > 64_000_000 {
        return None;
    }
    let planes = read_u16_le(bmp, 26)?;
    let bpp = read_u16_le(bmp, 28)?;
    let compression = read_u32_le(bmp, 30)?;
    if planes != 1 {
        return None;
    }
    let (r_mask, g_mask, b_mask, a_mask) = if compression == 3 && bpp == 32 && bmp.len() >= 66 {
        let rm = read_u32_le(bmp, 54)?;
        let gm = read_u32_le(bmp, 58)?;
        let bm = read_u32_le(bmp, 62)?;
        let am = if dib_size >= 56 && bmp.len() >= 70 { read_u32_le(bmp, 66)? } else { 0 };
        (rm, gm, bm, am)
    } else if compression == 0 && bpp == 32 {
        let am = if dib_size >= 56 && bmp.len() >= 70 { read_u32_le(bmp, 66)? } else { 0 };
        (0x00ff_0000, 0x0000_ff00, 0x0000_00ff, am)
    } else if compression == 0 && bpp == 24 {
        (0, 0, 0, 0)
    } else {
        return None;
    };

    let bytes_per_px = (bpp / 8) as usize;
    let row_data = width.checked_mul(bytes_per_px)?;
    let row_stride = row_data.checked_add(3)? & !3;

    // Many Windows `CF_DIB` 32-bit bitmaps leave the alpha byte 0 on every pixel; only emit RGBA
    // when an alpha mask is declared and at least one pixel actually has non-zero alpha.
    let mut use_alpha = false;
    if bpp == 32 && a_mask != 0 {
        'scan: for y in 0..height {
            let row_start = pixel_offset.checked_add(y.checked_mul(row_stride)?)?;
            let row = bmp.get(row_start..row_start.checked_add(row_data)?)?;
            for &px_bytes in row.as_chunks::<4>().0 {
                let p = u32::from_le_bytes(px_bytes);
                if extract_masked_channel(p, a_mask) != 0 {
                    use_alpha = true;
                    break 'scan;
                }
            }
        }
    }

    let out_bpp = if use_alpha { 4 } else { 3 };
    let color_type = if use_alpha { 6u8 } else { 2u8 };
    let raw_row_len = 1usize.checked_add(width.checked_mul(out_bpp)?)?;
    let mut raw = Vec::with_capacity(raw_row_len.checked_mul(height)?);
    for y in 0..height {
        let src_y = if top_down { y } else { height - 1 - y };
        let row_start = pixel_offset.checked_add(src_y.checked_mul(row_stride)?)?;
        let row = bmp.get(row_start..row_start.checked_add(row_data)?)?;
        raw.push(0); // PNG filter type: None
        if bpp == 24 {
            for px_bytes in row.as_chunks::<3>().0 {
                raw.extend_from_slice(&[px_bytes[2], px_bytes[1], px_bytes[0]]);
            }
        } else {
            for &px_bytes in row.as_chunks::<4>().0 {
                let p = u32::from_le_bytes(px_bytes);
                raw.push(extract_masked_channel(p, r_mask));
                raw.push(extract_masked_channel(p, g_mask));
                raw.push(extract_masked_channel(p, b_mask));
                if use_alpha {
                    raw.push(extract_masked_channel(p, a_mask));
                }
            }
        }
    }

    // Wrap raw scanlines in a valid zlib stream using uncompressed DEFLATE stored blocks.
    let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65_535 + 1) * 5 + 6);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let chunks: Vec<&[u8]> =
        if raw.is_empty() { vec![&[][..]] } else { raw.chunks(65_535).collect() };
    for (i, chunk) in chunks.iter().enumerate() {
        let last = u8::from(i + 1 == chunks.len());
        let len = chunk.len() as u16;
        zlib.push(last);
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&(width as u32).to_be_bytes());
    ihdr[4..8].copy_from_slice(&(height as u32).to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = color_type;
    let mut out = Vec::with_capacity(zlib.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    write_png_chunk(&mut out, b"IHDR", &ihdr);
    write_png_chunk(&mut out, b"IDAT", &zlib);
    write_png_chunk(&mut out, b"IEND", &[]);
    Some(out)
}

impl Editor {
    fn insert_saved_image(&mut self, dest: &Path, cx: &mut Context<Self>) {
        let doc_file = self.file.clone();
        if let Some(slot) = self.image_slot_at_caret() {
            let formatted = format_picked_image_path(dest, doc_file.as_deref());
            self.apply_image_path_in_slot(&slot, &formatted, false, cx);
            return;
        }
        let md = format_markdown_image_link(dest, doc_file.as_deref());
        self.replace_selection_with(self.selection.clone(), &md, cx);
    }

    /// Checks the system clipboard for an image (screenshot or copied image file) and inserts a
    /// Markdown image link at the caret. Returns `true` when an image was handled.
    pub(crate) fn paste_clipboard_image(&mut self, cx: &mut Context<Self>) -> bool {
        if self.bar_open() || self.locked || self.doc.mode() != tachyon_doc::DocMode::Markdown {
            return false;
        }
        let doc_file = self.file.clone();
        let image_folder = cx
            .try_global::<crate::Settings>()
            .map(|s| s.image_folder.clone())
            .unwrap_or_else(|| "pictures".to_owned());
        if let Some(read_image) = cx.try_global::<ImageClipboardReader>().map(|r| r.0)
            && let Some((ext, bytes)) = read_image()
        {
            match save_clipboard_image_bytes(&bytes, ext, doc_file.as_deref(), &image_folder) {
                Ok(dest) => {
                    self.insert_saved_image(&dest, cx);
                    return true;
                }
                Err(err) => {
                    self.set_notice(format!("粘贴图片失败: {err}").into(), cx);
                    return true;
                }
            }
        }
        let Some(item) = cx.read_from_clipboard() else { return false };
        for entry in item.entries() {
            match entry {
                gpui::ClipboardEntry::Image(img) => {
                    let converted = (img.format() == gpui::ImageFormat::Bmp)
                        .then(|| bmp_to_png(img.bytes()))
                        .flatten();
                    let (ext, bytes): (&str, &[u8]) = match converted.as_deref() {
                        Some(png) => ("png", png),
                        None => (image_ext(img.format()), img.bytes()),
                    };
                    match save_clipboard_image_bytes(bytes, ext, doc_file.as_deref(), &image_folder)
                    {
                        Ok(dest) => {
                            self.insert_saved_image(&dest, cx);
                            return true;
                        }
                        Err(err) => {
                            self.set_notice(format!("粘贴图片失败: {err}").into(), cx);
                            return true;
                        }
                    }
                }
                gpui::ClipboardEntry::ExternalPaths(ep) => {
                    let imgs: Vec<PathBuf> =
                        ep.paths().iter().filter(|p| is_image_path(p)).cloned().collect();
                    if !imgs.is_empty() {
                        self.insert_dropped_images(&imgs, cx);
                        return true;
                    }
                }
                gpui::ClipboardEntry::String(_) => {}
            }
        }
        false
    }

    /// Reveals the image file referenced by the `![...](...)` slot at the caret in the OS file
    /// manager (or its parent folder if the file does not exist yet).
    pub(crate) fn reveal_image_at_caret(&mut self, cx: &mut Context<Self>) {
        let Some(slot) = self.image_slot_at_caret() else { return };
        let Some(path) = crate::links::image_path(&slot.typed, self.file.as_deref()) else {
            self.set_notice("无法解析该图片路径".into(), cx);
            return;
        };
        if path.exists() {
            cx.reveal_path(&path);
        } else if let Some(parent) = path.parent().filter(|p| p.exists()) {
            cx.reveal_path(parent);
        } else {
            self.set_notice(format!("找不到图片文件: {}", path.display()).into(), cx);
        }
    }

    /// Copies the resolved absolute path of the image at the caret to the system clipboard.
    pub(crate) fn copy_image_path_at_caret(&mut self, cx: &mut Context<Self>) {
        let Some(slot) = self.image_slot_at_caret() else { return };
        let text = crate::links::image_path(&slot.typed, self.file.as_deref())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| slot.typed.clone());
        if text.is_empty() {
            self.set_notice("图片路径为空".into(), cx);
            return;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.set_notice("已复制图片路径".into(), cx);
    }

    /// Inserts Markdown image links for dropped local image files at the caret.
    pub(crate) fn insert_dropped_images(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if paths.is_empty() || self.refuse_edit(cx) {
            return;
        }
        if paths.len() == 1
            && let Some(slot) = self.image_slot_at_caret()
        {
            let formatted = format_picked_image_path(&paths[0], self.file.as_deref());
            self.apply_image_path_in_slot(&slot, &formatted, false, cx);
            return;
        }
        let doc_file = self.file.as_deref();
        let snippet = paths
            .iter()
            .map(|p| format_markdown_image_link(p, doc_file))
            .collect::<Vec<_>>()
            .join("\n\n");
        self.replace_selection_with(self.selection.clone(), &snippet, cx);
    }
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
    dirs.sort_by_key(|a| a.label.to_lowercase());
    files.sort_by_key(|a| a.label.to_lowercase());
    let mut items = Vec::with_capacity(MAX_CANDIDATES);
    for item in dirs.into_iter().chain(files).take(MAX_CANDIDATES) {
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

    #[test]
    fn converts_uncompressed_bmp_to_valid_png_and_saves_in_pictures() {
        // Minimal 2x2 24-bit BI_RGB BMP (stride = 8 bytes per row, 16 bytes pixel data).
        let mut bmp = Vec::with_capacity(54 + 16);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&(70u32).to_le_bytes());
        bmp.extend_from_slice(&[0u8; 4]);
        bmp.extend_from_slice(&(54u32).to_le_bytes());
        bmp.extend_from_slice(&(40u32).to_le_bytes());
        bmp.extend_from_slice(&(2i32).to_le_bytes());
        bmp.extend_from_slice(&(2i32).to_le_bytes());
        bmp.extend_from_slice(&(1u16).to_le_bytes());
        bmp.extend_from_slice(&(24u16).to_le_bytes());
        bmp.extend_from_slice(&[0u8; 24]);
        bmp.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]);
        bmp.extend_from_slice(&[255, 0, 0, 255, 255, 255, 0, 0]);

        let png = bmp_to_png(&bmp).expect("valid png");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes([png[16], png[17], png[18], png[19]]), 2);
        assert_eq!(u32::from_be_bytes([png[20], png[21], png[22], png[23]]), 2);
        assert_eq!(png[25], 2); // RGB
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");

        let dir = std::env::temp_dir().join(format!("tachyon-media-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let doc = dir.join("note.md");
        let saved = save_clipboard_image_bytes(&png, "png", Some(&doc), "pictures").expect("saved");
        assert!(saved.starts_with(dir.join("pictures")), "expected pictures/: {saved:?}");
        assert_eq!(saved.extension().and_then(|e| e.to_str()), Some("png"));
        let md = format_markdown_image_link(&saved, Some(&doc));
        let stem = saved.file_stem().and_then(|s| s.to_str()).expect("stem");
        assert_eq!(md, format!("![{stem}](pictures/{stem}.png)"));
        let saved_here = save_clipboard_image_bytes(&png, "png", Some(&doc), ".").expect("here");
        assert_eq!(saved_here.parent(), Some(dir.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
