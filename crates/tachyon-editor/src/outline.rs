//! Left-hand outline sidebar (`Ctrl+B` / `Cmd+B`, or "Toggle outline" in the command palette):
//! lists the document's headings indented by level, highlights the heading the caret is under,
//! and jumps to a heading on click.
//!
//! Nothing here runs while the sidebar is closed: `Editor::outline` is `None`, adding no work to
//! start-up or keystrokes. While open, the heading list is cached and rebuilt only after edits,
//! reparses, document replacements, or mode switches (`Editor::invalidate_outline`), and rendered
//! through a virtualized [`ListState`] so even a document with thousands of headings stays within
//! the per-frame budget.

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ListAlignment, ListOffset, ListState,
    MouseButton, MouseDownEvent, Pixels, SharedString, Window, div, list, prelude::*, px,
};
use tachyon_md::BlockKind;

use crate::editor::{Editor, ToggleOutline};

/// Maximum fraction of the window width the sidebar may take in a narrow window.
const OUTLINE_MAX_SHARE: f32 = 0.4;

/// Eyebrow label for the sidebar header, letter-spaced with thin spaces (U+2009) to match the
/// design system's uppercase eyebrow style.
const HEADER_LABEL: &str = "O\u{2009}U\u{2009}T\u{2009}L\u{2009}I\u{2009}N\u{2009}E";

/// One heading row in the outline sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutlineEntry {
    /// Index into `Document::blocks()`.
    pub(crate) block_index: usize,
    /// Document byte offset of the heading block's start (`#` prefix included).
    pub(crate) block_start: usize,
    /// Document byte offset of the heading's first visible character (matching `Go to heading`).
    pub(crate) offset: usize,
    /// Heading level, 1..=6.
    pub(crate) level: u8,
    /// First line of the heading's rendered text, trimmed.
    pub(crate) title: SharedString,
}

/// Per-window state for the left outline sidebar; `None` on [`Editor`] while closed.
pub(crate) struct OutlineState {
    pub(crate) entries: Vec<OutlineEntry>,
    pub(crate) list: ListState,
    /// Set whenever the document's blocks change; cleared once `sync_outline` refreshes `entries`.
    pub(crate) dirty: bool,
    /// Active heading index as last synced, so the sidebar scrolls to keep it in view only when
    /// it actually changes rather than fighting manual sidebar scrolling.
    last_active: Option<usize>,
    /// Zoom factor as last measured, so `list` remeasures rows on zoom changes.
    last_zoom: f32,
}

impl OutlineState {
    pub(crate) fn new(zoom: f32) -> Self {
        OutlineState {
            entries: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            dirty: true,
            last_active: None,
            last_zoom: zoom,
        }
    }
}

impl Editor {
    /// Width the left outline sidebar occupies this frame (`0px` while closed).
    pub(crate) fn outline_width(&self, viewport_width: Pixels) -> Pixels {
        if self.outline.is_none() {
            return px(0.);
        }
        self.theme.scaled(px(self.outline_width_px)).min(viewport_width * OUTLINE_MAX_SHARE)
    }

    /// `Ctrl+B` / `Cmd+B`: opens or closes the left outline sidebar.
    pub(crate) fn toggle_outline(
        &mut self,
        _: &ToggleOutline,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.outline.is_some() {
            self.outline = None;
        } else {
            self.outline = Some(OutlineState::new(self.theme.zoom));
            self.sync_outline();
        }
        cx.notify();
    }

    /// Marks the cached outline stale after blocks change. Cheap no-op while the sidebar is closed.
    pub(crate) fn invalidate_outline(&mut self) {
        if let Some(outline) = &mut self.outline {
            outline.dirty = true;
        }
    }

    /// Refreshes the cached heading list if stale, remeasures on zoom changes, and keeps the
    /// active heading visible in the sidebar when the caret moves into a new section.
    pub(crate) fn sync_outline(&mut self) {
        let Some(outline) = &self.outline else { return };
        let needs_rebuild = outline.dirty;
        let zoom_changed = (outline.last_zoom - self.theme.zoom).abs() > f32::EPSILON;

        if needs_rebuild {
            let heading_indices: Vec<(usize, u8)> = self
                .doc
                .blocks()
                .iter()
                .enumerate()
                .filter_map(|(index, block)| match block.parsed().kind {
                    BlockKind::Heading(level) => Some((index, level)),
                    _ => None,
                })
                .collect();
            let mut entries = Vec::with_capacity(heading_indices.len());
            for (index, level) in heading_indices {
                // Restore evicted heading IR so document-wide headings always show their title.
                self.doc.ensure_ir(index);
                let ir = &self.doc.blocks()[index].parsed().ir;
                let start = self.doc.block_range(index).start;
                let title = ir.text.lines().next().unwrap_or("").trim().to_owned();
                entries.push(OutlineEntry {
                    block_index: index,
                    block_start: start,
                    offset: start + ir.visible_to_source(0),
                    level,
                    title: SharedString::from(title),
                });
            }
            let count = entries.len();
            if let Some(outline) = &mut self.outline {
                outline.entries = entries;
                outline.list.reset(count);
                outline.dirty = false;
                outline.last_zoom = self.theme.zoom;
            }
        } else if zoom_changed && let Some(outline) = &mut self.outline {
            outline.list.remeasure();
            outline.last_zoom = self.theme.zoom;
        }

        let active = self.active_outline_index();
        if let Some(outline) = &mut self.outline
            && outline.last_active != active
        {
            outline.last_active = active;
            if let Some(idx) = active {
                outline.list.scroll_to_reveal_item(idx);
            }
        }
    }

    /// Index into `outline.entries` of the heading the caret is currently under (the last heading
    /// whose block starts at or before `self.selection.start`), so placing the caret anywhere on a
    /// heading line — including its leading `#` — highlights that heading.
    pub(crate) fn active_outline_index(&self) -> Option<usize> {
        let outline = self.outline.as_ref()?;
        let caret = self.selection.start;
        outline.entries.iter().rposition(|entry| entry.block_start <= caret)
    }

    /// Jumps the editor to `outline.entries[index]`, scrolling the heading block to the top of the
    /// viewport (works in both edit mode and view mode).
    pub(crate) fn jump_to_outline(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((block_index, offset)) = self
            .outline
            .as_ref()
            .and_then(|o| o.entries.get(index))
            .map(|e| (e.block_index, e.offset))
        else {
            return;
        };
        window.focus(&self.focus, cx);
        self.move_to(offset, false, cx);
        if block_index < self.doc.blocks().len() {
            self.list.scroll_to(ListOffset { item_ix: block_index, offset_in_item: px(0.) });
        }
    }

    /// The left outline sidebar element, or `None` while closed.
    pub(crate) fn outline_sidebar(
        &mut self,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.outline.as_ref()?;
        self.sync_outline();
        let (outline_list, is_empty) = {
            let outline = self.outline.as_ref()?;
            (outline.list.clone(), outline.entries.is_empty())
        };
        let theme = &self.theme;
        let close_editor = cx.entity();
        let hover_bg = theme.surface.code;
        let hover_fg = theme.text.primary;

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .flex_none()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border.subtle)
            .child(
                div()
                    .text_size(theme.scaled(px(11.)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text.muted)
                    .child(HEADER_LABEL),
            )
            .child(
                div()
                    .id("outline-close")
                    .flex_none()
                    .size(theme.scaled(px(20.)))
                    .rounded(theme.radius_small)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(theme.scaled(px(12.)))
                    .text_color(theme.text.muted)
                    .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                    .child("\u{2715}")
                    .on_mouse_down(
                        MouseButton::Left,
                        move |_event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            close_editor.update(cx, |editor, cx| {
                                editor.toggle_outline(&ToggleOutline, window, cx);
                            });
                        },
                    ),
            );

        let body: AnyElement = if is_empty {
            div()
                .flex_1()
                .px_3()
                .py_3()
                .text_size(theme.scaled(px(13.)))
                .text_color(theme.text.muted)
                .child("No headings")
                .into_any_element()
        } else {
            list(
                outline_list,
                cx.processor(|editor, index, _window, cx| editor.render_outline_item(index, cx)),
            )
            .w_full()
            .flex_1()
            .py_1()
            .into_any_element()
        };

        Some(
            div()
                .id("outline-sidebar")
                .w(width)
                .flex_none()
                .h_full()
                .flex()
                .flex_col()
                .bg(theme.surface.raised)
                .border_r_1()
                .border_color(theme.border.subtle)
                // Keep clicks inside the sidebar from triggering editor margin-click or
                // right-click command palette on the parent `#editor` container.
                .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                })
                .on_mouse_down(MouseButton::Right, |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                })
                .child(header)
                .child(body)
                .into_any_element(),
        )
    }

    fn render_outline_item(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(outline) = self.outline.as_ref() else {
            return div().into_any_element();
        };
        let Some(entry) = outline.entries.get(index) else {
            return div().into_any_element();
        };
        let theme = &self.theme;
        let active = self.active_outline_index() == Some(index);
        let indent = entry.level.saturating_sub(1);
        let left_pad = theme.scaled(px(10. + 12. * f32::from(indent)));
        let hover_bg = theme.surface.code;
        let label = if entry.title.is_empty() {
            SharedString::from("(untitled)")
        } else {
            entry.title.clone()
        };

        div()
            .px_1()
            .py(px(1.))
            .child(
                div()
                    .id(("outline-row", index))
                    .w_full()
                    .pl(left_pad)
                    .pr_2()
                    .py_1()
                    .rounded(theme.radius_small)
                    .cursor_pointer()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(theme.scaled(px(13.)))
                    .when(entry.level == 1, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .when(active, |d| d.bg(theme.accent).text_color(theme.text.on_accent))
                    .when(!active, |d| {
                        d.text_color(theme.text.primary).hover(move |s| s.bg(hover_bg))
                    })
                    .child(label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |editor, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            editor.jump_to_outline(index, window, cx);
                        }),
                    ),
            )
            .into_any_element()
    }

    /// Whether the left outline sidebar is currently open.
    pub fn outline_open(&self) -> bool {
        self.outline.is_some()
    }

    /// Current outline headings as `(level, title)` pairs, if the sidebar is open.
    #[cfg(test)]
    pub(crate) fn outline_headings(&self) -> Vec<(u8, String)> {
        self.outline
            .as_ref()
            .map(|o| o.entries.iter().map(|e| (e.level, e.title.to_string())).collect())
            .unwrap_or_default()
    }
}
