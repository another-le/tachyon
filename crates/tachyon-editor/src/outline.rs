//! Left-hand outline sidebar (opened from the bottom-left `Outline` button or "Toggle outline"
//! in the command palette): lists the document's headings indented by level, supports
//! collapsing/expanding heading subtrees, dragging the right edge to resize width, and scrolling
//! via mouse wheel or a draggable scrollbar thumb.
//!
//! Nothing here runs while the sidebar is closed: `Editor::outline` is `None`, adding no work to
//! start-up or keystrokes. While open, the heading list is cached and rebuilt only after edits,
//! reparses, document replacements, or mode switches (`Editor::invalidate_outline`), and rendered
//! through a virtualized [`ListState`] so even a document with thousands of headings stays within
//! the per-frame budget.

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ListAlignment, ListOffset, ListState,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, SharedString, Window, canvas, div, list,
    point, prelude::*, px,
};
use tachyon_doc::BlockId;
use tachyon_md::BlockKind;

use crate::editor::{Editor, ToggleOutline};
use crate::scrollbar::{grab_offset, thumb_geom};

/// Default sidebar width in logical pixels at 100 % zoom.
pub(crate) const DEFAULT_OUTLINE_WIDTH: f32 = 240.;

/// Drag-resize range for the left outline sidebar in logical pixels at 100 % zoom.
const OUTLINE_WIDTH_MIN: f32 = 160.;
const OUTLINE_WIDTH_MAX: f32 = 480.;

/// Dragging the sidebar's right edge left past this logical width closes the sidebar.
const OUTLINE_CLOSE_THRESHOLD: f32 = 80.;

/// Maximum fraction of the window width the sidebar may take in a narrow window.
const OUTLINE_MAX_SHARE: f32 = 0.4;

/// Width of the right-edge resize grip strip, in logical pixels.
const RESIZE_HANDLE_WIDTH: f32 = 6.;

/// Width of the outline list's draggable scrollbar strip, in logical pixels.
const SCROLLBAR_EDGE: f32 = 10.;

/// Eyebrow label for the sidebar header, letter-spaced with thin spaces (U+2009) to match the
/// design system's uppercase eyebrow style.
const HEADER_LABEL: &str = "O\u{2009}U\u{2009}T\u{2009}L\u{2009}I\u{2009}N\u{2009}E";

/// One heading row in the outline sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutlineEntry {
    /// Stable block id so fold state survives edits elsewhere in the document.
    pub(crate) block_id: BlockId,
    /// Index into `Document::blocks()`.
    pub(crate) block_index: usize,
    /// Document byte offset of the heading block's start (`#` prefix included).
    pub(crate) block_start: usize,
    /// Document byte offset of the heading's first visible character (matching `Go to heading`).
    pub(crate) offset: usize,
    /// Heading level, 1..=6.
    pub(crate) level: u8,
    /// Whether the immediately following heading has a deeper level (so this row can fold).
    pub(crate) has_children: bool,
    /// First line of the heading's rendered text, trimmed.
    pub(crate) title: SharedString,
}

/// Per-window state for the left outline sidebar; `None` on [`Editor`] while closed.
pub(crate) struct OutlineState {
    pub(crate) entries: Vec<OutlineEntry>,
    /// Indices into `entries` that are currently visible (not hidden under a collapsed ancestor).
    pub(crate) visible: Vec<usize>,
    /// Heading blocks currently collapsed by the user.
    pub(crate) collapsed: HashSet<BlockId>,
    pub(crate) list: ListState,
    /// Set whenever the document's blocks change; cleared once `sync_outline` refreshes `entries`.
    pub(crate) dirty: bool,
    /// Whether the initial two-level fold pass has already run for the current document.
    initialized_fold: bool,
    /// Active visible row index as last synced, so the sidebar scrolls to keep it in view only
    /// when it actually changes rather than fighting manual sidebar scrolling.
    pub(crate) last_active: Option<usize>,
    /// Zoom factor as last measured, so `list` remeasures rows on zoom changes.
    last_zoom: f32,
    /// Whether the user is currently dragging the right border to resize the sidebar.
    pub(crate) resizing: bool,
    /// Pointer offset from the outline scrollbar thumb's top, captured on mouse-down.
    pub(crate) scrollbar_drag_offset: Pixels,
}

impl OutlineState {
    pub(crate) fn new(zoom: f32) -> Self {
        OutlineState {
            entries: Vec::new(),
            visible: Vec::new(),
            collapsed: HashSet::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            dirty: true,
            initialized_fold: false,
            last_active: None,
            last_zoom: zoom,
            resizing: false,
            scrollbar_drag_offset: px(0.),
        }
    }

    fn rebuild_visible(&mut self) {
        self.visible.clear();
        let mut hidden_below_level: Option<u8> = None;
        for (i, entry) in self.entries.iter().enumerate() {
            if let Some(level) = hidden_below_level {
                if entry.level > level {
                    continue;
                }
                hidden_below_level = None;
            }
            self.visible.push(i);
            if entry.has_children && self.collapsed.contains(&entry.block_id) {
                hidden_below_level = Some(entry.level);
            }
        }
        self.list.reset(self.visible.len());
    }
}

fn outline_scrollbar_metrics(list: &ListState) -> Option<(f32, f32)> {
    let viewport = list.viewport_bounds().size.height.as_f32();
    let max = list.max_offset_for_scrollbar().y.as_f32();
    if max <= 0.5 {
        return None;
    }
    let scroll = (-list.scroll_px_offset_for_scrollbar().y.as_f32()).max(0.);
    thumb_geom(viewport, max + viewport, scroll)
}

impl Editor {
    /// Width the left outline sidebar occupies this frame (`0px` while closed or in a sticky note).
    pub(crate) fn outline_width(&self, viewport_width: Pixels) -> Pixels {
        if self.outline.is_none() || self.is_note() {
            return px(0.);
        }
        self.theme.scaled(px(self.outline_width_px)).min(viewport_width * OUTLINE_MAX_SHARE)
    }

    /// Opens or closes the left outline sidebar, remembering both per-window fold state and
    /// cross-session open state in `settings.toml`.
    pub(crate) fn toggle_outline(
        &mut self,
        _: &ToggleOutline,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev) = self.outline.take() {
            self.outline_collapsed = Some(prev.collapsed);
            crate::settings::apply_setting(cx, "outline_open", "false", |s| {
                s.outline_open = false;
            });
        } else {
            let mut state = OutlineState::new(self.theme.zoom);
            if let Some(saved) = self.outline_collapsed.clone() {
                state.collapsed = saved;
                state.initialized_fold = true;
            }
            self.outline = Some(state);
            self.sync_outline();
            crate::settings::apply_setting(cx, "outline_open", "true", |s| {
                s.outline_open = true;
            });
        }
        cx.notify();
    }

    /// Marks the cached outline stale after blocks change. Cheap no-op while the sidebar is closed.
    pub(crate) fn invalidate_outline(&mut self) {
        if let Some(outline) = &mut self.outline {
            outline.dirty = true;
        }
    }

    /// Resets per-window fold memory when a new document is loaded so the new document starts
    /// with its default two-level expansion.
    pub(crate) fn reset_outline_fold(&mut self) {
        self.outline_collapsed = None;
        if let Some(outline) = &mut self.outline {
            outline.collapsed.clear();
            outline.initialized_fold = false;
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
            let heading_indices: Vec<(usize, BlockId, u8)> = self
                .doc
                .blocks()
                .iter()
                .enumerate()
                .filter_map(|(index, block)| match block.parsed().kind {
                    BlockKind::Heading(level) => Some((index, block.id(), level)),
                    _ => None,
                })
                .collect();
            let mut entries = Vec::with_capacity(heading_indices.len());
            for (pos, &(index, block_id, level)) in heading_indices.iter().enumerate() {
                // Restore evicted heading IR so document-wide headings always show their title.
                self.doc.ensure_ir(index);
                let ir = &self.doc.blocks()[index].parsed().ir;
                let start = self.doc.block_range(index).start;
                let title = ir.text.lines().next().unwrap_or("").trim().to_owned();
                let has_children =
                    heading_indices.get(pos + 1).is_some_and(|&(_, _, next)| next > level);
                entries.push(OutlineEntry {
                    block_id,
                    block_index: index,
                    block_start: start,
                    offset: start + ir.visible_to_source(0),
                    level,
                    has_children,
                    title: SharedString::from(title),
                });
            }
            if let Some(outline) = &mut self.outline {
                outline.entries = entries;
                let live_parents: HashSet<BlockId> =
                    outline.entries.iter().filter(|e| e.has_children).map(|e| e.block_id).collect();
                if !outline.initialized_fold {
                    // Wait until the document actually has headings (e.g. skip the temporary
                    // "Loading ..." placeholder before an async file read finishes).
                    if !outline.entries.is_empty() {
                        // Default view shows down to two relative heading levels (min_level and
                        // min_level + 1 visible; parents at min_level + 1 and deeper collapsed).
                        let min_level = outline.entries.iter().map(|e| e.level).min().unwrap_or(1);
                        outline.collapsed = outline
                            .entries
                            .iter()
                            .filter(|e| e.has_children && e.level > min_level)
                            .map(|e| e.block_id)
                            .collect();
                        outline.initialized_fold = true;
                    }
                } else {
                    // Prune collapsed ids that no longer correspond to a parent heading.
                    outline.collapsed.retain(|id| live_parents.contains(id));
                }
                outline.rebuild_visible();
                outline.dirty = false;
                outline.last_zoom = self.theme.zoom;
            }
        } else if zoom_changed && let Some(outline) = &mut self.outline {
            outline.list.remeasure();
            outline.last_zoom = self.theme.zoom;
        }

        let active = self.active_visible_outline_row();
        if let Some(outline) = &mut self.outline
            && outline.last_active != active
        {
            outline.last_active = active;
            if let Some(row) = active {
                outline.list.scroll_to_reveal_item(row);
            }
        }
    }

    /// Index into `outline.entries` of the active heading: tracks the viewport's top visible block
    /// while scrolling (`outline_follow_scroll`), or the caret's section otherwise.
    pub(crate) fn active_outline_index(&self) -> Option<usize> {
        let outline = self.outline.as_ref()?;
        if self.outline_follow_scroll {
            let top_block = self.list.logical_scroll_top().item_ix;
            return outline.entries.iter().rposition(|entry| entry.block_index <= top_block);
        }
        let caret = self.selection.start;
        outline.entries.iter().rposition(|entry| entry.block_start <= caret)
    }

    /// Index into `outline.visible` corresponding to the active heading (or its nearest visible
    /// ancestor if the active heading is inside a collapsed section).
    fn active_visible_outline_row(&self) -> Option<usize> {
        let outline = self.outline.as_ref()?;
        let active_entry = self.active_outline_index()?;
        outline.visible.iter().rposition(|&entry_idx| entry_idx <= active_entry)
    }

    /// Toggles the collapsed state of `outline.entries[entry_index]`.
    pub(crate) fn toggle_outline_fold(&mut self, entry_index: usize, cx: &mut Context<Self>) {
        let Some(outline) = &mut self.outline else { return };
        let Some(entry) = outline.entries.get(entry_index) else { return };
        if !entry.has_children {
            return;
        }
        let id = entry.block_id;
        if !outline.collapsed.remove(&id) {
            outline.collapsed.insert(id);
        }
        outline.rebuild_visible();
        cx.notify();
    }

    /// Expands all headings if any parent heading is collapsed; otherwise collapses all parent
    /// headings.
    pub(crate) fn toggle_outline_fold_all(&mut self, cx: &mut Context<Self>) {
        let Some(outline) = &mut self.outline else { return };
        let any_collapsed = outline
            .entries
            .iter()
            .any(|e| e.has_children && outline.collapsed.contains(&e.block_id));
        if any_collapsed {
            outline.collapsed.clear();
        } else {
            outline.collapsed =
                outline.entries.iter().filter(|e| e.has_children).map(|e| e.block_id).collect();
        }
        outline.rebuild_visible();
        cx.notify();
    }

    /// Jumps the editor to `outline.entries[entry_index]`, scrolling the heading block to the top
    /// of the viewport (works in both edit mode and view mode).
    pub(crate) fn jump_to_outline(
        &mut self,
        entry_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((block_index, offset)) = self
            .outline
            .as_ref()
            .and_then(|o| o.entries.get(entry_index))
            .map(|e| (e.block_index, e.offset))
        else {
            return;
        };
        window.focus(&self.focus, cx);
        self.move_to(offset, false, cx);
        if block_index < self.doc.blocks().len() {
            self.outline_skip_scroll_sync = true;
            self.list.scroll_to(ListOffset { item_ix: block_index, offset_in_item: px(0.) });
        }
    }

    /// Updates `outline_width_px` while the user drags the right border of the sidebar.
    /// Dragging left past [`OUTLINE_CLOSE_THRESHOLD`] closes the sidebar while preserving its
    /// previous width for the next time it opens.
    pub(crate) fn outline_resize_to(&mut self, pointer_x: Pixels, cx: &mut Context<Self>) {
        let raw_width = pointer_x.as_f32() / self.theme.zoom;
        if raw_width < OUTLINE_CLOSE_THRESHOLD {
            if let Some(prev) = self.outline.take() {
                self.outline_collapsed = Some(prev.collapsed);
            }
            crate::settings::apply_setting(cx, "outline_open", "false", |s| {
                s.outline_open = false;
            });
            cx.notify();
            return;
        }
        let width = raw_width.clamp(OUTLINE_WIDTH_MIN, OUTLINE_WIDTH_MAX).round();
        if (width - self.outline_width_px).abs() > f32::EPSILON {
            self.outline_width_px = width;
            cx.notify();
        }
    }

    /// Starts dragging the outline list's vertical scrollbar thumb (or jumps on a track click).
    fn outline_scrollbar_drag_started(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(outline) = &mut self.outline else { return };
        let viewport = outline.list.viewport_bounds();
        let Some((thumb_y, thumb_h)) = outline_scrollbar_metrics(&outline.list) else { return };
        let thumb_top = (viewport.origin.y + px(thumb_y)).as_f32();
        outline.scrollbar_drag_offset = px(grab_offset(y.as_f32(), thumb_top, thumb_h));
        if !outline.list.is_scrollbar_dragging() {
            outline.list.scrollbar_drag_started();
        }
        self.outline_scrollbar_drag_to(y, cx);
    }

    /// Moves the outline list's scroll offset while its scrollbar thumb is dragged.
    fn outline_scrollbar_drag_to(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(outline) = &mut self.outline else { return };
        let viewport = outline.list.viewport_bounds();
        let max = outline.list.max_offset_for_scrollbar().y;
        let Some((_, thumb_h)) = outline_scrollbar_metrics(&outline.list) else { return };
        let track = (viewport.size.height - px(thumb_h)).max(px(1.));
        let rel = (y - viewport.origin.y - outline.scrollbar_drag_offset).clamp(px(0.), track);
        let offset = -max * (rel / track);
        outline.list.set_offset_from_scrollbar(point(px(0.), offset));
        cx.notify();
    }

    /// Finishes any active outline sidebar resize or outline scrollbar drag on mouse-up.
    pub(crate) fn outline_drag_ended(&mut self, cx: &mut Context<Self>) {
        let mut persist_width = None;
        if let Some(outline) = &mut self.outline {
            let mut changed = false;
            if outline.resizing {
                outline.resizing = false;
                persist_width = Some(self.outline_width_px);
                changed = true;
            }
            if outline.list.is_scrollbar_dragging() {
                outline.list.scrollbar_drag_ended();
                changed = true;
            }
            if changed {
                cx.notify();
            }
        }
        if let Some(width) = persist_width {
            crate::settings::apply_setting(cx, "outline_width", width.to_string(), move |s| {
                s.outline_width = width;
            });
        }
    }

    /// The left outline sidebar element, or `None` while closed.
    pub(crate) fn outline_sidebar(
        &mut self,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.is_note() {
            return None;
        }
        self.outline.as_ref()?;
        self.sync_outline();
        let (outline_list, is_empty, resizing, has_any_parent, any_collapsed) = {
            let outline = self.outline.as_ref()?;
            let has_any_parent = outline.entries.iter().any(|e| e.has_children);
            let any_collapsed = outline
                .entries
                .iter()
                .any(|e| e.has_children && outline.collapsed.contains(&e.block_id));
            (
                outline.list.clone(),
                outline.entries.is_empty(),
                outline.resizing,
                has_any_parent,
                any_collapsed,
            )
        };
        let theme = &self.theme;
        let close_editor = cx.entity();
        let fold_all_editor = cx.entity();
        let resize_editor = cx.entity();
        let drag_editor = cx.entity();
        let hover_bg = theme.surface.code;
        let hover_fg = theme.text.primary;
        let accent = theme.accent;

        let fold_all_button = has_any_parent.then(|| {
            div()
                .id("outline-fold-all")
                .flex_none()
                .h(theme.scaled(px(20.)))
                .px_1()
                .rounded(theme.radius_small)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(theme.scaled(px(11.)))
                .text_color(theme.text.muted)
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .child(if any_collapsed { "Expand" } else { "Collapse" })
                .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    fold_all_editor.update(cx, |editor, cx| editor.toggle_outline_fold_all(cx));
                })
        });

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
                div().flex().items_center().gap_1().children(fold_all_button).child(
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
                ),
            );

        let scrollbar_layer = self.outline_scrollbar_layer(cx);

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
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    list(
                        outline_list,
                        cx.processor(|editor, row, _window, cx| {
                            editor.render_outline_item(row, cx)
                        }),
                    )
                    .w_full()
                    .flex_1()
                    .py_1(),
                )
                .children(scrollbar_layer)
                .into_any_element()
        };

        let resize_handle = div()
            .id("outline-resize-handle")
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(px(RESIZE_HANDLE_WIDTH))
            .cursor_col_resize()
            .when(resizing, |d| d.border_r_2().border_color(accent))
            .hover(move |s| s.border_r_2().border_color(accent))
            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                resize_editor.update(cx, |editor, cx| {
                    if let Some(outline) = &mut editor.outline {
                        outline.resizing = true;
                        cx.notify();
                    }
                });
            });

        // Window-level pointer tracker while either resizing the sidebar width or dragging the
        // outline list's scrollbar thumb, so the drag continues smoothly even when the pointer
        // moves outside the narrow handle/strip.
        let drag_tracker = canvas(
            |_, _, _| (),
            move |_, _, window, _cx| {
                let drag_editor = drag_editor.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if !phase.bubble() || event.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    drag_editor.update(cx, |editor, cx| {
                        let (is_resizing, is_scrolling) =
                            editor.outline.as_ref().map_or((false, false), |o| {
                                (o.resizing, o.list.is_scrollbar_dragging())
                            });
                        if is_resizing {
                            cx.stop_propagation();
                            editor.outline_resize_to(event.position.x, cx);
                        } else if is_scrolling {
                            cx.stop_propagation();
                            editor.outline_scrollbar_drag_to(event.position.y, cx);
                        }
                    });
                });
            },
        )
        .absolute()
        .size_full();

        Some(
            div()
                .id("outline-sidebar")
                .relative()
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
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(|editor, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        editor.toggle_outline_autoscroll(event.position, window, cx);
                    }),
                )
                .child(header)
                .child(body)
                .child(resize_handle)
                .child(drag_tracker)
                .into_any_element(),
        )
    }

    /// Draggable vertical scrollbar for the outline list, shown whenever the heading list
    /// overflows the sidebar height.
    fn outline_scrollbar_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let outline = self.outline.as_ref()?;
        let (thumb_y, thumb_h) = outline_scrollbar_metrics(&outline.list)?;
        let theme = &self.theme;
        let thumb_color =
            if outline.list.is_scrollbar_dragging() { theme.accent } else { theme.text.muted };
        Some(
            div()
                .id("outline-scrollbar")
                .absolute()
                .top_0()
                .right(px(RESIZE_HANDLE_WIDTH))
                .bottom_0()
                .w(px(SCROLLBAR_EDGE))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|editor, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        editor.outline_scrollbar_drag_started(event.position.y, cx);
                    }),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(thumb_y))
                        .right(px(2.))
                        .w(px(5.))
                        .h(px(thumb_h))
                        .rounded(theme.radius_small)
                        .bg(thumb_color),
                )
                .into_any_element(),
        )
    }

    fn render_outline_item(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(outline) = self.outline.as_ref() else {
            return div().into_any_element();
        };
        let Some(&entry_index) = outline.visible.get(row) else {
            return div().into_any_element();
        };
        let Some(entry) = outline.entries.get(entry_index) else {
            return div().into_any_element();
        };
        let theme = &self.theme;
        let active = self.active_visible_outline_row() == Some(row);
        let collapsed = outline.collapsed.contains(&entry.block_id);
        let indent = entry.level.saturating_sub(1);
        let left_pad = theme.scaled(px(4. + 12. * f32::from(indent)));
        let hover_bg = theme.surface.code;
        let label = if entry.title.is_empty() {
            SharedString::from("(untitled)")
        } else {
            entry.title.clone()
        };

        let chevron: AnyElement = if entry.has_children {
            let chevron_color = if active { theme.text.on_accent } else { theme.text.muted };
            div()
                .id(("outline-fold", entry_index))
                .flex_none()
                .w(theme.scaled(px(16.)))
                .h(theme.scaled(px(18.)))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme.radius_small)
                .cursor_pointer()
                .text_size(theme.scaled(px(11.)))
                .text_color(chevron_color)
                .child(if collapsed { "\u{25b8}" } else { "\u{25be}" })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |editor, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        editor.toggle_outline_fold(entry_index, cx);
                    }),
                )
                .into_any_element()
        } else {
            div().flex_none().w(theme.scaled(px(16.))).into_any_element()
        };

        div()
            .px_1()
            .py(px(1.))
            .child(
                div()
                    .id(("outline-row", entry_index))
                    .w_full()
                    .flex()
                    .items_center()
                    .pl(left_pad)
                    .pr_3()
                    .py_1()
                    .rounded(theme.radius_small)
                    .cursor_pointer()
                    .overflow_hidden()
                    .text_size(theme.scaled(px(13.)))
                    .when(entry.level == 1, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .when(active, |d| d.bg(theme.accent).text_color(theme.text.on_accent))
                    .when(!active, |d| {
                        d.text_color(theme.text.primary).hover(move |s| s.bg(hover_bg))
                    })
                    .child(chevron)
                    .child(
                        div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(label),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |editor, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            editor.jump_to_outline(entry_index, window, cx);
                        }),
                    ),
            )
            .into_any_element()
    }

    /// Whether the left outline sidebar is currently open.
    pub fn outline_open(&self) -> bool {
        self.outline.is_some()
    }

    /// Current visible outline headings as `(level, title)` pairs, if the sidebar is open.
    #[cfg(test)]
    pub(crate) fn outline_headings(&self) -> Vec<(u8, String)> {
        self.outline
            .as_ref()
            .map(|o| {
                o.visible
                    .iter()
                    .map(|&i| {
                        let e = &o.entries[i];
                        (e.level, e.title.to_string())
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}
