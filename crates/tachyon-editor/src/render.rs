//! Block rendering: the block holding the caret shows its raw Markdown; every
//! other block shows its rendered IR with syntax hidden.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, ElementInputHandler, Entity, FontWeight, HighlightStyle, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, Render, SharedString, Size,
    StyledImage as _, StyledText, TextLayout, UnderlineStyle, Window, WindowControlArea, canvas,
    div, fill, img, list, prelude::*, px, relative, size,
};
use tachyon_doc::raw_segment_lens;
use tachyon_md::{BlockKind, LineInfo, LineKind, Marker, ParsedBlock};

use crate::editor::{Editor, KEY_CONTEXT, TextTarget};
use crate::theme::Theme;

const INDENT: f32 = 22.;

/// A raw (active) block's source, or a rendered block's line list, is shown as one piece up to
/// this many bytes/lines. Above it, [`Editor::render_raw`] splits the source with
/// [`raw_segment_lens`] (smaller than [`DocMode::Plain`]'s own chunking: shaping the one segment
/// a keystroke touches must stay cheap regardless of how large the rest of the block is - see
/// [`raw_segment_lens`]'s own doc comment) and [`Editor::render_rendered`] windows `ir.lines`, so
/// a Markdown block that collapses into one enormous unit - a huge fenced code block, or a whole
/// paragraph with no blank lines - never hands GPUI megabytes of text or tens of thousands of
/// child elements to shape and lay out at once, active or not. Below this, both behave exactly
/// as before (one `StyledText`/one child per line): the split only changes anything for a block
/// this large.
pub(crate) const RAW_SPLIT_THRESHOLD: usize = tachyon_doc::PLAIN_CHUNK_BYTES * 2;

/// The largest plain-text document that gets syntax colour (a `.json` file, see
/// `Editor::plain_language`). Above it the text is drawn unstyled, as before, so a huge file
/// never pays for colour.
pub(crate) const COLOUR_LIMIT: usize = 5 * 1024 * 1024;

/// Same idea as [`RAW_SPLIT_THRESHOLD`] for [`Editor::render_rendered`]'s per-line loop: below
/// this many lines, every line still gets a real element, as before.
const LINE_SPLIT_THRESHOLD: usize = 2_000;

/// How many viewport-heights of a large block's own segments/lines get a real element built and
/// laid out, on each side of the one estimated nearest the viewport (see
/// [`Editor::render_window`]) - generous enough that ordinary scrolling never has to wait a
/// frame for a segment to appear, while still bounding a frame's work to a small, fixed multiple
/// of the viewport instead of the whole block, regardless of how tall one segment/line is (a
/// forced-cut segment of one huge unwrapped line can itself be many rows tall).
const RENDER_WINDOW_OVERDRAW_VIEWPORTS: f32 = 2.;

/// How many blocks on each side of the previous frame's drawn range ([`Editor::rendered`])
/// [`Document::evict`] leaves resident, in addition to the drawn range itself and the caret's
/// own block: generous enough that ordinary scrolling never evicts a block only to need it back
/// a frame or two later, while still bounding steady-state memory to a small, fixed multiple of
/// what is on screen instead of the whole document (report fix 6).
const EVICT_MARGIN_BLOCKS: usize = 200;

/// Minimum gap kept between the resolved text column and the window frame, in rems (so it
/// scales with zoom): real padding the owner wants felt at every width, wider than the one-rem
/// text inset (`px_4`) `render_block`'s own centered column always applies inside whatever this
/// leaves. Only ever narrows the column below its requested width - `680px`/`820px` in an
/// ordinary window are far under this and unaffected (`ContentWidth::resolve`).
const CONTENT_WIDTH_GAP_REMS: f32 = 3.;

/// Extra scrollable breathing room below the last block, as a fraction of the viewport height,
/// so typing on the last line does not stay pinned to the bottom edge of the window.
const BOTTOM_OVERSCROLL_RATIO: f32 = 0.45;

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_title(window);
        if let Some(stats) = &mut self.frame_stats {
            stats.begin();
        }
        if let Some(log) = &mut self.frame_log {
            log.begin();
        }
        // Set again below if the document caret is actually painted this frame.
        self.caret_painted = false;
        let editor = cx.entity();
        let focus = self.focus.clone();
        // Keep UI chrome (`rem`-based toolbars, icons, settings panel, banners, dialogs) at a
        // steady 100 % scale while `self.theme.zoom` scales only the document content.
        window.set_rem_size(BASE_REM_SIZE);
        let viewport = window.viewport_size();
        let sidebar_width = self.outline_width(viewport.width);
        let editor_width = (viewport.width - sidebar_width).max(px(0.));
        // The column's width for this frame: the setting's own request, capped so a real gap
        // (`CONTENT_WIDTH_GAP_REMS` per side, scaled by zoom) always remains between the column
        // and the window frame, at every width and zoom, including 100 % (`ContentWidth::
        // resolve`'s own doc comment) - wider than `render_block`'s own one-rem text inset
        // (`px_4`), which stays unchanged and still applies inside whatever column this leaves.
        // Pure arithmetic against the viewport GPUI already reports, so a resize costs nothing
        // beyond the re-wrap its own changed available width already causes.
        self.theme.content_width = self.content_width.resolve(
            self.theme.zoom,
            editor_width,
            // A sticky note is small: a one-rem frame gap, not the full one.
            window.rem_size() * if self.is_note() { 1. } else { CONTENT_WIDTH_GAP_REMS },
        );
        // `ListState` caches each item's own measured size; nothing else tells it that a
        // block's wrapped height changed when only its *available width* did - a plain window
        // resize changing a percentage-based width, not just a settings save or zoom step (both
        // already remeasure explicitly). Comparing against last frame's resolved value catches
        // every cause in one place, including the very first frame (`None` always differs).
        let mut remeasured = false;
        if self.resolved_content_width != Some(self.theme.content_width) {
            self.resolved_content_width = Some(self.theme.content_width);
            self.list.remeasure();
            remeasured = true;
        }
        let bottom_overscroll = if self.is_note() {
            px(0.)
        } else {
            (viewport.height * BOTTOM_OVERSCROLL_RATIO).max(px(0.))
        };
        if (bottom_overscroll - self.resolved_bottom_overscroll).abs() > px(1.) {
            self.resolved_bottom_overscroll = bottom_overscroll;
            if !remeasured && let Some(last) = self.list.item_count().checked_sub(1) {
                self.list.splice(last..last + 1, 1);
            }
        }
        // Snapshotted here, before `list(...)` below borrows `self.list`'s `ListState` for its
        // own layout pass: `render_window` (called from inside that pass, through `render_block`)
        // must not call back into `ListState` itself (it already holds the same `RefCell`
        // mutably for the whole pass), so it reads this cache instead. One frame stale, exactly
        // like `active_layout`'s own reliance on the previous frame's paint - self-correcting,
        // since a wrong window this frame only redraws slightly more or less than ideal, and the
        // caret's own segment/line is always included regardless (`render_window`'s `keep`).
        // Drop `ir` for blocks well outside the previous frame's drawn range
        // (`self.rendered`, still holding last frame's value here): keeps memory proportional
        // to what is shown, not the whole document (`Document::evict`, report fix 6). One frame
        // stale like `window_item_bounds` below - self-correcting, since `render_block`'s
        // `ensure_ir` restores a block synchronously the moment it is actually drawn, even if
        // this window turns out to have been wrong (a jump, not a smooth scroll).
        let keep_start = self.rendered.start.saturating_sub(EVICT_MARGIN_BLOCKS);
        let keep_end =
            (self.rendered.end + EVICT_MARGIN_BLOCKS).min(self.doc.blocks().len()).max(keep_start);
        let mut keep = keep_start..keep_end;
        if let Some(active) = self.active_block() {
            keep = keep.start.min(active)..keep.end.max(active + 1);
        }
        self.doc.evict(keep);
        self.window_viewport = self.list.viewport_bounds();
        self.window_item_bounds = self
            .rendered
            .clone()
            .filter_map(|i| self.list.bounds_for_item(i).map(|b| (i, b)))
            .collect();
        // Translucency (issue #69): a sticky note renders at `sticky_unfocused_opacity` while
        // its window is not active, header included - focused, or an ordinary window, it is
        // always fully opaque.
        // Only where the OS cannot fade the whole window itself (`tachyon_platform::
        // supports_window_opacity`; see `Editor::apply_note_opacity` for where it can).
        let note_opacity = if self.is_note()
            && !window.is_window_active()
            && !tachyon_platform::supports_window_opacity()
        {
            cx.try_global::<crate::settings::Settings>()
                .map_or(1.0, |settings| settings.sticky_unfocused_opacity)
        } else {
            1.0
        };
        // A note's compact layout keeps a smaller frame gap (1 rem, matching `px_4`'s own
        // one-rem text inset) than an ordinary window's `py_6` (1.5 rem).
        let list_padding_y = window.rem_size() * if self.is_note() { 1. } else { 1.5 };
        let outline_sidebar = self.outline_sidebar(sidebar_width, cx);
        div()
            .id("editor")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(self.theme.surface.canvas)
            .text_color(self.theme.text.primary)
            .font_family(self.theme.text_font.clone())
            .text_size(BASE_REM_SIZE)
            .line_height(relative(1.6))
            .opacity(note_opacity)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::document_start))
            .on_action(cx.listener(Self::document_end))
            .on_drop(cx.listener(|editor, paths: &gpui::ExternalPaths, _, cx| {
                let mut images = Vec::new();
                let mut docs = Vec::new();
                for p in paths.paths() {
                    if editor.doc.mode() == tachyon_doc::DocMode::Markdown
                        && !editor.locked
                        && crate::media::is_image_path(p)
                    {
                        images.push(p.clone());
                    } else {
                        docs.push(p.clone());
                    }
                }
                if !images.is_empty() {
                    editor.insert_dropped_images(&images, cx);
                }
                if !docs.is_empty()
                    && let Some(open) =
                        cx.try_global::<crate::editor::OpenPaths>().map(|o| o.0.clone())
                {
                    open(docs, cx);
                }
            }))
            .on_action(cx.listener(Self::shift_newline))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::go_to_heading))
            .on_action(cx.listener(Self::open_recent))
            .on_action(cx.listener(Self::open_preferences))
            .on_action(cx.listener(Self::insert_table))
            .on_action(cx.listener(Self::export_action))
            .on_action(cx.listener(Self::replace_bar))
            .on_action(cx.listener(Self::replace_all))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::zoom_reset))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::select_page_up))
            .on_action(cx.listener(Self::select_page_down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::select_document_start))
            .on_action(cx.listener(Self::select_document_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::copy_as_html))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::paste_plain))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::close_window))
            .on_action(cx.listener(Self::toggle_note_pin))
            .on_action(cx.listener(Self::toggle_frame_stats))
            .on_action(cx.listener(Self::toggle_outline))
            .on_action(cx.listener(Self::toggle_text_mode))
            .on_action(cx.listener(Self::toggle_view_mode))
            .on_action(cx.listener(Self::toggle_bold))
            .on_action(cx.listener(Self::toggle_italic))
            .on_action(cx.listener(Self::toggle_inline_code))
            .on_action(cx.listener(Self::toggle_strike))
            .on_action(cx.listener(Self::toggle_highlight))
            .on_action(cx.listener(Self::insert_link_action))
            .on_action(cx.listener(Self::heading_1))
            .on_action(cx.listener(Self::heading_2))
            .on_action(cx.listener(Self::heading_3))
            .on_action(cx.listener(Self::heading_4))
            .on_action(cx.listener(Self::heading_5))
            .on_action(cx.listener(Self::heading_6))
            .on_action(cx.listener(Self::clear_headings))
            .on_action(cx.listener(Self::move_line_up))
            .on_action(cx.listener(Self::move_line_down))
            .on_action(cx.listener(Self::duplicate_line))
            .on_action(cx.listener(Self::clean_blank_lines))
            .on_action(cx.listener(Self::jump_back))
            .on_action(cx.listener(Self::jump_forward))
            .on_action(cx.listener(Self::toggle_typewriter_mode))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|editor, event: &MouseDownEvent, window, cx| {
                    if editor.stop_autoscroll(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if editor.context_menu.take().is_some() {
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    window.focus(&editor.focus, cx);
                    editor.mouse_down_in_margin(
                        event.position,
                        event.modifiers,
                        event.click_count,
                        window,
                        cx,
                    );
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|editor, event: &MouseDownEvent, _, cx| {
                    if editor.stop_autoscroll(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if editor.settings_panel.is_none()
                        && editor.picker.is_none()
                        && ((editor.editing && !editor.locked) || !editor.selection.is_empty())
                    {
                        cx.stop_propagation();
                        editor.context_menu = Some(event.position);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|editor, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    editor.toggle_autoscroll(event.position, window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|editor, _: &gpui::MouseUpEvent, _, cx| {
                    editor.autoscroll_middle_up(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(|editor, _, _, cx| {
                    editor.autoscroll_middle_up(cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|editor, event: &gpui::MouseUpEvent, window, cx| {
                    editor.mouse_released(event.position, cx);
                    editor.scrollbar_drag_ended(window, cx);
                    editor.outline_drag_ended(cx);
                    editor.content_resize_ended(cx);
                    editor.settings_scrollbar_drag_ended(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|editor, _, window, cx| {
                    editor.selecting = false;
                    editor.press_on_link = None;
                    editor.scrollbar_drag_ended(window, cx);
                    editor.outline_drag_ended(cx);
                    editor.content_resize_ended(cx);
                    editor.settings_scrollbar_drag_ended(cx);
                }),
            )
            .children(self.note_header(cx))
            .children(self.top_toolbar(cx))
            .children(self.mode_notice(cx))
            .children(self.last_file_banner(cx))
            .children(self.disk_change_banner(cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children(outline_sidebar)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .text_size(self.theme.text_size)
                            .child(
                                list(
                                    self.list.clone(),
                                    cx.processor(|editor, index, window, cx| {
                                        editor.render_block(index, window, cx)
                                    }),
                                )
                                .w_full()
                                .flex_1()
                                .py(list_padding_y),
                            )
                            .children(self.content_resize_handles(sidebar_width, editor_width, cx)),
                    ),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, editor.clone()),
                            cx,
                        );
                        // Ctrl+scroll wheel zooms the document in/out without scrolling.
                        let zoom_editor = editor.clone();
                        window.on_mouse_event(
                            move |event: &gpui::ScrollWheelEvent, phase, window, cx| {
                                if !phase.capture() || !event.modifiers.secondary() {
                                    return;
                                }
                                zoom_editor.update(cx, |editor, cx| {
                                    if editor.settings_panel.is_some() {
                                        return;
                                    }
                                    let dy =
                                        event.delta.pixel_delta(editor.theme.text_size).y.as_f32();
                                    if dy > 0. {
                                        editor.zoom_in(&crate::editor::ZoomIn, window, cx);
                                        cx.stop_propagation();
                                    } else if dy < 0. {
                                        editor.zoom_out(&crate::editor::ZoomOut, window, cx);
                                        cx.stop_propagation();
                                    }
                                });
                            },
                        );
                        // Painted after the list: the editor's frame ends here.
                        let recover_caret = editor.update(cx, |editor, _| {
                            editor.rendered = editor.rendering.take().unwrap_or(0..0);
                            if let Some(stats) = &mut editor.frame_stats {
                                stats.end();
                            }
                            let (drawn, blocks) =
                                (editor.rendered.len(), editor.doc.blocks().len());
                            if let Some(log) = &mut editor.frame_log {
                                log.end(drawn, blocks);
                            }
                            if editor.reveal
                                && !editor.editing
                                && let Some((target_idx, desired_y)) = editor.reveal_target_y
                                && editor.list.viewport_bounds().size.height > px(0.)
                                && let Some(b) = editor.list.bounds_for_item(target_idx)
                            {
                                editor.reveal_target_y = None;
                                editor.reveal = false;
                                let vp = editor.list.viewport_bounds();
                                let r = editor.doc.block_range(target_idx);
                                let frac = if r.is_empty() {
                                    0.
                                } else {
                                    ((editor.head().saturating_sub(r.start)) as f32
                                        / r.len() as f32)
                                        .clamp(0., 1.)
                                };
                                let anchor_y = b.top() + b.size.height * frac;
                                let line_h = editor.theme.text_size * 1.6;
                                let max_rel = (vp.size.height - line_h).max(px(0.));
                                let rel =
                                    desired_y.map_or(max_rel / 2., |y| y.clamp(px(0.), max_rel));
                                let target_top = vp.top() + rel;
                                let distance = anchor_y - target_top;
                                if distance.abs() > px(1.) {
                                    editor.list.scroll_by(distance);
                                    true
                                } else {
                                    false
                                }
                            } else if editor.reveal
                                && !editor.reveal_recovery_used
                                && editor.list.viewport_bounds().size.height > px(0.)
                                && let Some(active) = editor.active_block()
                            {
                                editor.reveal_recovery_used = true;
                                let top = editor.list.logical_scroll_top();
                                let moved = editor.scroll_to_reveal_block(active);
                                if !moved && active > top.item_ix {
                                    if active + 1 == blocks {
                                        editor.list.scroll_to_end();
                                    } else {
                                        editor.list.scroll_to(gpui::ListOffset {
                                            item_ix: active,
                                            offset_in_item: px(0.),
                                        });
                                    }
                                }
                                moved || active > top.item_ix
                            } else {
                                false
                            }
                        });
                        if recover_caret {
                            window.request_animation_frame();
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(self.frame_stats_overlay())
            .children(self.zoom_badge_overlay())
            .children(self.corner_toolbar(sidebar_width, cx))
            .children(self.doc_stats_badge())
            .children(self.scrollbar_layer(cx))
            .children(self.autoscroll_layer(cx))
            .children(self.find_bar(viewport, cx))
            .children(self.image_helper_bar(viewport, cx))
            .children(self.math_hint_popup(viewport, cx))
            .children(self.heading_link_popup(viewport, cx))
            .children(self.picker_bar(viewport, cx))
            .children(self.context_menu_layer(viewport, cx))
            .children(self.settings_panel_overlay(viewport, window, cx))
    }
}

impl Editor {
    /// Updates `content_width` symmetrically while dragging either edge of the centered Markdown
    /// content column.
    pub(crate) fn content_resize_to(
        &mut self,
        pointer_x: Pixels,
        editor_left: Pixels,
        editor_width: Pixels,
        cx: &mut Context<Self>,
    ) {
        let center_x = editor_left + editor_width / 2.;
        let half = (pointer_x - center_x).abs();
        let min = crate::settings::CONTENT_WIDTH_MIN_PX;
        let max = (editor_width.as_f32() / self.theme.zoom).max(min).round();
        let width = ((half * 2.).as_f32() / self.theme.zoom).clamp(min, max).round();
        let next = crate::settings::ContentWidth::Px(width);
        if next != self.content_width {
            self.content_width = next;
            cx.notify();
        }
    }

    /// Finishes dragging the Markdown content column edge and persists the new `content_width`.
    pub(crate) fn content_resize_ended(&mut self, cx: &mut Context<Self>) {
        if !self.content_resizing {
            return;
        }
        self.content_resizing = false;
        if let crate::settings::ContentWidth::Px(width) = self.content_width {
            crate::settings::apply_setting(
                cx,
                "content_width",
                format!("\"{width}px\""),
                move |settings| {
                    settings.content_width = crate::settings::ContentWidth::Px(width);
                },
            );
        }
        cx.notify();
    }

    /// Subtle drag-resize handles on the left and right edges of the centered Markdown content
    /// column: invisible until hovered or dragged, showing a vertical guide line while active.
    fn content_resize_handles(
        &self,
        editor_left: Pixels,
        editor_width: Pixels,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if self.is_note() {
            return Vec::new();
        }
        let col = self.theme.content_width;
        let margin = ((editor_width - col) / 2.).max(px(0.));
        let handle_w = px(12.);
        let left_x = (margin - handle_w / 2.).max(px(0.));
        let right_x = (margin + col - handle_w / 2.).min((editor_width - handle_w).max(px(0.)));
        let resizing = self.content_resizing;
        let show_guide = resizing || self.content_resize_hover;
        let guide_color = if resizing { self.theme.accent } else { self.theme.border.control };
        let drag_editor = cx.entity();

        let make_handle = |id: &'static str, x: Pixels, cx: &mut Context<Self>| {
            div()
                .id(id)
                .absolute()
                .top_0()
                .bottom_0()
                .left(x)
                .w(handle_w)
                .flex()
                .justify_center()
                .cursor_col_resize()
                .on_hover(cx.listener(|editor, hovered: &bool, _, cx| {
                    if editor.content_resize_hover != *hovered {
                        editor.content_resize_hover = *hovered;
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|editor, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        editor.content_resizing = true;
                        cx.notify();
                    }),
                )
                .when(show_guide, |d| d.child(div().w(px(2.)).h_full().bg(guide_color)))
                .into_any_element()
        };

        let left_handle = make_handle("content-resize-left", left_x, cx);
        let right_handle = make_handle("content-resize-right", right_x, cx);

        let tracker = canvas(
            |_, _, _| (),
            move |_, _, window, _cx| {
                let drag_editor = drag_editor.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if !phase.bubble() || event.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    drag_editor.update(cx, |editor, cx| {
                        if editor.content_resizing {
                            cx.stop_propagation();
                            editor.content_resize_to(
                                event.position.x,
                                editor_left,
                                editor_width,
                                cx,
                            );
                        }
                    });
                });
            },
        )
        .absolute()
        .size_full()
        .into_any_element();

        vec![left_handle, right_handle, tracker]
    }

    /// Transient zoom percentage pill (e.g. `125%`) shown briefly when zooming with Ctrl+wheel
    /// or zoom shortcuts.
    fn zoom_badge_overlay(&self) -> Option<AnyElement> {
        let (label, _) = self.zoom_badge.as_ref()?;
        let theme = &self.theme;
        let top = if self.is_note() { px(8.) } else { px(42.) };
        Some(
            div()
                .id("zoom-badge")
                .absolute()
                .top(top)
                .right_4()
                .px_2p5()
                .py_1()
                .rounded(theme.radius_small)
                .bg(theme.surface.raised)
                .border_1()
                .border_color(theme.border.control)
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text.primary)
                .child(label.clone())
                .into_any_element(),
        )
    }

    /// Bottom-right O(1) document statistics badge (character & line count, plus selection count
    /// when text is selected). Absent in sticky notes.
    fn doc_stats_badge(&self) -> Option<AnyElement> {
        if self.is_note() {
            return None;
        }
        let rope = self.doc.buffer().rope();
        let chars = rope.len_chars();
        let lines = rope.len_lines().max(1);
        let label = if !self.selection.is_empty() {
            let sel = rope.byte_slice(self.selection.clone()).len_chars();
            format!("选中 {sel} / {chars} 字 \u{00b7} {lines} 行")
        } else {
            format!("{chars} 字 \u{00b7} {lines} 行")
        };
        let theme = &self.theme;
        Some(
            div()
                .id("doc-stats-badge")
                .absolute()
                .bottom_3()
                .right_4()
                .px_2()
                .py_1()
                .rounded(theme.radius_small)
                .bg(theme.surface.raised)
                .border_1()
                .border_color(theme.border.subtle)
                .text_size(px(11.))
                .text_color(theme.text.muted)
                .child(label)
                .into_any_element(),
        )
    }

    /// The find bar: query input, `a/b` match counter, clickable prev/next/close buttons, and
    /// optional Replace controls. At most the window's width less the margins.
    fn find_bar(&self, viewport: Size<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let theme = &self.theme;
        let max_width = viewport.width - OVERLAY_MARGIN * 2.;
        let field_width = |width: f32| px(width).min(max_width - px(64.));
        let editor = cx.entity();
        let hover_bg = theme.surface.code;
        let primary = theme.text.primary;
        let muted = theme.text.muted;
        let border = theme.border.control;
        let radius = theme.radius_small;
        let btn_sz = px(12.);
        let top_offset = if self.is_note() { px(8.) } else { px(40.) };

        let bar_btn = |id: &'static str,
                       label: &'static str,
                       on_click: fn(&mut Editor, &mut Window, &mut Context<Editor>),
                       cx: &mut Context<Self>| {
            let ed = cx.entity();
            div()
                .id(id)
                .px_1p5()
                .py_0p5()
                .rounded(radius)
                .border_1()
                .border_color(border)
                .text_size(btn_sz)
                .text_color(muted)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg).text_color(primary))
                .child(label)
                .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    ed.update(cx, |editor, cx| on_click(editor, window, cx));
                })
        };

        let accent = theme.accent;
        let on_accent = theme.text.on_accent;
        let mode_btn = |id: &'static str,
                        label: &'static str,
                        active: bool,
                        on_click: fn(&mut Editor, &mut Context<Editor>),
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
                    ed.update(cx, on_click);
                })
        };

        let status = find.status();
        let status_text = if status.is_empty() { "0/0".to_owned() } else { status };
        let ed_focus_q = cx.entity();
        let ed_focus_r = cx.entity();

        Some(
            div()
                .absolute()
                .top(top_offset)
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .relative()
                        .cursor_default()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1p5()
                        .max_w(max_width)
                        .rounded(theme.radius_medium)
                        .bg(theme.surface.raised)
                        .border_1()
                        .border_color(theme.border.control)
                        .text_color(theme.text.primary)
                        .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(div().text_size(btn_sz).text_color(muted).child("查找"))
                        .child(
                            div()
                                .id("find-query-box")
                                .w(field_width(200.))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |_: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        ed_focus_q.update(cx, |e, cx| {
                                            if let Some(f) = &mut e.find {
                                                f.editing_replacement = false;
                                                cx.notify();
                                            }
                                        });
                                    },
                                )
                                .child(field_at(
                                    theme,
                                    &find.query,
                                    find.query_cursor,
                                    !find.editing_replacement,
                                )),
                        )
                        .child(mode_btn(
                            "find-case-btn",
                            "Aa",
                            find.case_sensitive,
                            Editor::toggle_find_case,
                            cx,
                        ))
                        .child(mode_btn(
                            "find-word-btn",
                            "整词",
                            find.whole_word,
                            Editor::toggle_find_whole_word,
                            cx,
                        ))
                        .child(mode_btn(
                            "find-regex-btn",
                            ".*",
                            find.regex,
                            Editor::toggle_find_regex,
                            cx,
                        ))
                        .child(
                            div()
                                .min_w(px(56.))
                                .text_center()
                                .text_size(btn_sz)
                                .text_color(muted)
                                .child(status_text),
                        )
                        .child(bar_btn(
                            "find-prev-btn",
                            "\u{2191}",
                            |e, w, cx| e.find_previous(&crate::editor::FindPrevious, w, cx),
                            cx,
                        ))
                        .child(bar_btn(
                            "find-next-btn",
                            "\u{2193}",
                            |e, w, cx| e.find_next(&crate::editor::FindNext, w, cx),
                            cx,
                        ))
                        .children(find.replacement.as_ref().map(|replacement| {
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().text_size(btn_sz).text_color(muted).child("替换"))
                                .child(
                                    div()
                                        .id("find-replace-box")
                                        .w(field_width(150.))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            move |_: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                ed_focus_r.update(cx, |e, cx| {
                                                    if let Some(f) = &mut e.find {
                                                        f.editing_replacement = true;
                                                        cx.notify();
                                                    }
                                                });
                                            },
                                        )
                                        .child(field_at(
                                            theme,
                                            replacement,
                                            find.replace_cursor,
                                            find.editing_replacement,
                                        )),
                                )
                                .child(bar_btn(
                                    "find-replace-one-btn",
                                    "替换",
                                    |e, w, cx| {
                                        if let Some(f) = &mut e.find {
                                            f.editing_replacement = true;
                                        }
                                        e.find_enter(w, cx);
                                    },
                                    cx,
                                ))
                                .child(bar_btn(
                                    "find-replace-all-btn",
                                    "全部",
                                    |e, w, cx| e.replace_all(&crate::editor::ReplaceAll, w, cx),
                                    cx,
                                ))
                        }))
                        .child(bar_btn(
                            "find-close-btn",
                            "\u{2715}",
                            |e, _, cx| {
                                e.find = None;
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(
                            // Measures the bar's rendered height, in window coordinates, without
                            // an extra layout pass: `reveal_caret_at` keeps revealed content below
                            // it while it is open. Prepaints before any block paints (see
                            // `find_bar_bottom`'s doc comment), so the value is current this frame.
                            canvas(
                                move |bounds, window, cx| {
                                    let bottom = bounds.bottom();
                                    let changed = editor.update(cx, |editor, _| {
                                        let changed = editor.find_bar_bottom != bottom;
                                        editor.find_bar_bottom = bottom;
                                        changed
                                    });
                                    if changed {
                                        // Block 0's reserved top space (see `render_block`) and
                                        // `reveal_caret_at`'s inset were sized from the previous
                                        // measurement; redraw once more so both reflect this
                                        // frame's, the way `render_raw` does when it scrolls.
                                        window.request_animation_frame();
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The open picker: its title and filter with a caret, then the matching rows, the chosen one
    /// highlighted. Clicking a row picks it.
    fn picker_bar(&self, viewport: Size<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.picker.as_ref()?;
        let theme = &self.theme;
        // The top edge sits a fifth of the way down (the optical center Spotlight-style launchers
        // use), not at the window's top: the eye finds it without traveling to the edge, and
        // anchoring the top rather than centering the whole box keeps it from jumping as typing
        // shrinks the list. Rows that fit under it: line height plus the 4 px row gap, with the
        // bottom margin, padding and header taken off. A short window falls back to the margin.
        let row_height = BASE_REM_SIZE * 1.6 + px(4.);
        let full_height = px(16.) + row_height * (crate::picker::VISIBLE_ROWS as f32 + 1.);
        let top = (viewport.height * 0.2)
            .min(viewport.height - OVERLAY_MARGIN - full_height)
            .max(OVERLAY_MARGIN);
        let room = viewport.height - top - OVERLAY_MARGIN - px(16.) - row_height;
        let fit = (room / row_height).floor().max(1.) as usize;
        let rows = picker.window(fit.min(crate::picker::VISIBLE_ROWS)).map(|row| {
            let item = &picker.items[picker.matches[row]];
            let selected = row == picker.selected;
            let detail_color = if selected { theme.text.on_accent } else { theme.text.muted };
            let detail = item.detail.clone();
            div()
                .id(row)
                .cursor_pointer()
                .flex()
                .gap_2()
                .px_2()
                .rounded(theme.radius_small)
                .pl(px(8. + 14. * f32::from(item.indent)))
                .overflow_hidden()
                .when(selected, |d| d.bg(theme.accent).text_color(theme.text.on_accent))
                .on_hover(cx.listener(move |editor, hovered: &bool, _, cx| {
                    if *hovered
                        && let Some(p) = &mut editor.picker
                        && p.selected != row
                    {
                        p.selected = row;
                        cx.notify();
                    }
                }))
                .child(div().flex_none().child(if item.marked {
                    format!("\u{2713} {}", item.label)
                } else {
                    item.label.clone()
                }))
                .children(detail.map(|detail| {
                    div()
                        .text_color(detail_color)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(detail)
                }))
                .child(div().flex_1())
                .children(
                    item.shortcut
                        .clone()
                        .map(|shortcut| div().flex_none().text_color(detail_color).child(shortcut)),
                )
                .on_click(cx.listener(move |editor, _, window, cx| {
                    editor.picker_pick(Some(row), window, cx)
                }))
        });
        let note = if picker.table_input {
            Some(match &picker.problem {
                Some(problem) => problem.clone(),
                None => "输入 行数,列数（如 3,4；直接回车默认 3,3），Esc 取消".to_owned(),
            })
        } else if picker.items.is_empty() {
            Some(picker.empty.to_owned())
        } else if picker.matches.is_empty() {
            Some("no matches".to_owned())
        } else {
            None
        };
        let align_row = picker.table_input.then(|| {
            use crate::tables::TableAlign;
            let current = picker.table_align;
            let hover_bg = theme.surface.code;
            let accent = theme.accent;
            let on_accent = theme.text.on_accent;
            let border = theme.border.control;
            let radius = theme.radius_small;
            let font_sz = px(12.);
            let options = [
                ("左对齐 :---", TableAlign::Left),
                ("居中 :---:", TableAlign::Center),
                ("右对齐 ---:", TableAlign::Right),
            ];
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .pt_1()
                .child(div().text_size(font_sz).text_color(theme.text.muted).child("对齐方式"));
            for (i, &(label, align)) in options.iter().enumerate() {
                let active = current == align;
                let ed = cx.entity();
                row = row.child(
                    div()
                        .id(("table-align", i))
                        .px_2()
                        .py_0p5()
                        .rounded(radius)
                        .border_1()
                        .cursor_pointer()
                        .text_size(font_sz)
                        .when(active, |d| d.bg(accent).border_color(accent).text_color(on_accent))
                        .when(!active, |d| {
                            d.border_color(border)
                                .text_color(theme.text.primary)
                                .hover(move |s| s.bg(hover_bg))
                        })
                        .child(label)
                        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            ed.update(cx, |editor, cx| {
                                if let Some(p) = &mut editor.picker {
                                    p.table_align = align;
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            row
        });
        let export_toc_row = picker.export_picker.then(|| {
            let on = picker.export_toc;
            let hover_bg = theme.surface.code;
            let accent = theme.accent;
            let on_accent = theme.text.on_accent;
            let border = theme.border.control;
            let radius = theme.radius_small;
            let font_sz = px(12.);
            let ed = cx.entity();
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .py_1()
                .px_1()
                .border_b_1()
                .border_color(theme.border.subtle)
                .child(
                    div()
                        .text_size(font_sz)
                        .text_color(theme.text.muted)
                        .child("导出目录（仅 PDF / HTML，图片不含目录）"),
                )
                .child(
                    div()
                        .id("export-toc-toggle")
                        .px_2p5()
                        .py_0p5()
                        .rounded(radius)
                        .border_1()
                        .cursor_pointer()
                        .text_size(font_sz)
                        .when(on, |d| d.bg(accent).border_color(accent).text_color(on_accent))
                        .when(!on, |d| {
                            d.border_color(border)
                                .text_color(theme.text.primary)
                                .hover(move |s| s.bg(hover_bg))
                        })
                        .child(if on { "包含目录" } else { "不含目录" })
                        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            ed.update(cx, |editor, cx| {
                                if let Some(p) = &mut editor.picker {
                                    p.export_toc = !p.export_toc;
                                    cx.notify();
                                }
                            });
                        }),
                )
        });
        let title = picker.title;
        let note_color =
            if picker.problem.is_some() { theme.text.primary } else { theme.text.muted };
        Some(
            div()
                .id("picker-dismiss")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|editor, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        editor.dismiss_picker(cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|editor, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        editor.dismiss_picker(cx);
                    }),
                )
                .child(
                    div().absolute().top(top).left_0().right_0().flex().justify_center().child(
                        div()
                            .cursor_default()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .px_3()
                            .py_2()
                            .w(self
                                .theme
                                .scaled(px(520.))
                                .min(viewport.width - OVERLAY_MARGIN * 2.))
                            .rounded(theme.radius_medium)
                            .bg(theme.surface.raised)
                            .border_1()
                            .border_color(theme.border.control)
                            .text_color(theme.text.primary)
                            // The panel is on top of the dismiss layer. A press here must not
                            // bubble to it, or choosing a row would close the picker first.
                            .on_mouse_down(MouseButton::Left, |_event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_mouse_down(MouseButton::Right, |_event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation()
                            })
                            .child(
                                div()
                                    .flex()
                                    .gap_3()
                                    .child(div().text_color(theme.text.muted).child(title))
                                    .child(div().flex_1().min_w_0().child(field_at(
                                        theme,
                                        &picker.query,
                                        picker.cursor,
                                        true,
                                    ))),
                            )
                            .children(align_row)
                            .children(export_toc_row)
                            .children(rows)
                            .children(note.map(|note| div().text_color(note_color).child(note))),
                    ),
                )
                .into_any_element(),
        )
    }

    /// Compact right-click context menu anchored at the pointer position (e.g. for quick table
    /// insertion at the caret). Absent while closed.
    fn context_menu_layer(
        &self,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pos = self.context_menu?;
        let theme = &self.theme;
        let can_insert = self.editing && !self.locked;
        let in_table = can_insert && self.caret_in_table();
        let in_image = can_insert && self.image_slot_at_caret().is_some();
        let has_selection = !self.selection.is_empty();
        if !can_insert && !has_selection {
            return None;
        }
        let menu_w = px(224.);
        let mut menu_h = px(16.) + px(28.); // padding + Select All
        if has_selection {
            menu_h += px(56.); // Copy + Copy as HTML
        }
        if has_selection && can_insert {
            menu_h += px(28.) + px(36.) + px(28.); // Cut + format pills + clear headings
        }
        if can_insert {
            menu_h += px(56.); // Paste + Paste Plain
            menu_h += px(9.) + px(140.) + px(36.); // divider + 5 inserts + 3 quick-insert pills
            menu_h += px(9.) + px(28.); // divider + clean blank lines
        }
        if in_image {
            menu_h += px(9.) + px(34.) + px(56.); // divider + align pills + reveal/copy path
        }
        if in_table {
            menu_h += px(9.) + px(34.) + px(168.); // divider + align pills + 6 row/col actions
        }
        let max_h = (viewport.height - px(16.)).max(px(120.));
        let clamped_h = menu_h.min(max_h);
        let left = pos.x.min((viewport.width - menu_w - px(8.)).max(px(8.))).max(px(8.));
        let top = pos.y.min((viewport.height - clamped_h - px(8.)).max(px(8.))).max(px(8.));
        let accent = theme.accent;
        let on_accent = theme.text.on_accent;
        let muted = theme.text.muted;
        let radius = theme.radius_small;
        let font_sz = px(12.5);
        let border_subtle = theme.border.subtle;

        type MenuAction = fn(&mut Editor, &mut Window, &mut Context<Editor>);
        type QuickAction = fn(&mut Editor, &mut Context<Editor>);
        let divider = || div().w_full().h(px(1.)).my_1().bg(border_subtle);

        let item = |id: &'static str,
                    label: &'static str,
                    hint: &'static str,
                    on_click: MenuAction,
                    cx: &mut Context<Self>| {
            let ed = cx.entity();
            div()
                .id(id)
                .w_full()
                .px_2p5()
                .py_1()
                .rounded(radius)
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .text_size(font_sz)
                .text_color(theme.text.primary)
                .hover(move |s| s.bg(accent).text_color(on_accent))
                .child(label)
                .when(!hint.is_empty(), |d| {
                    d.child(div().text_size(px(11.)).text_color(muted).child(hint))
                })
                .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    ed.update(cx, |editor, cx| {
                        editor.context_menu = None;
                        on_click(editor, window, cx);
                        cx.notify();
                    });
                })
        };

        let ed_dismiss_l = cx.entity();
        let ed_dismiss_r = cx.entity();
        Some(
            div()
                .id("context-menu-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    ed_dismiss_l.update(cx, |e, cx| {
                        e.context_menu = None;
                        cx.notify();
                    });
                })
                .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    ed_dismiss_r.update(cx, |e, cx| {
                        e.context_menu = Some(event.position);
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .id("context-menu")
                        .cursor_default()
                        .absolute()
                        .left(left)
                        .top(top)
                        .w(menu_w)
                        .max_h(max_h)
                        .overflow_y_scroll()
                        .p_1()
                        .rounded(theme.radius_medium)
                        .bg(theme.surface.raised)
                        .border_1()
                        .border_color(theme.border.control)
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                        })
                        .children((has_selection && can_insert).then(|| {
                            item(
                                "ctx-cut",
                                "剪切",
                                "Ctrl+X",
                                |e, w, cx| e.cut(&crate::editor::Cut, w, cx),
                                cx,
                            )
                        }))
                        .children(has_selection.then(|| {
                            item(
                                "ctx-copy",
                                "复制",
                                "Ctrl+C",
                                |e, w, cx| e.copy(&crate::editor::Copy, w, cx),
                                cx,
                            )
                        }))
                        .children(can_insert.then(|| {
                            item(
                                "ctx-paste",
                                "粘贴",
                                "Ctrl+V",
                                |e, w, cx| e.paste(&crate::editor::Paste, w, cx),
                                cx,
                            )
                        }))
                        .children(can_insert.then(|| {
                            item(
                                "ctx-paste-plain",
                                "粘贴为纯文本",
                                "Ctrl+Shift+V",
                                |e, w, cx| e.paste_plain(&crate::editor::PastePlain, w, cx),
                                cx,
                            )
                        }))
                        .child(item(
                            "ctx-select-all",
                            "全选",
                            "Ctrl+A",
                            |e, w, cx| e.select_all(&crate::editor::SelectAll, w, cx),
                            cx,
                        ))
                        .children(has_selection.then(|| {
                            item(
                                "ctx-copy-html",
                                "复制为 HTML",
                                "Ctrl+Shift+C",
                                |e, w, cx| e.copy_as_html(&crate::editor::CopyAsHtml, w, cx),
                                cx,
                            )
                        }))
                        .children((has_selection && can_insert).then(|| {
                            let hover_bg = theme.surface.code;
                            let border = theme.border.control;
                            let btns: [(&'static str, MenuAction); 5] = [
                                ("B", |e, w, cx| e.toggle_bold(&crate::editor::ToggleBold, w, cx)),
                                ("I", |e, w, cx| {
                                    e.toggle_italic(&crate::editor::ToggleItalic, w, cx)
                                }),
                                ("S", |e, w, cx| {
                                    e.toggle_strike(&crate::editor::ToggleStrike, w, cx)
                                }),
                                ("</>", |e, w, cx| {
                                    e.toggle_inline_code(&crate::editor::ToggleInlineCode, w, cx)
                                }),
                                ("==", |e, w, cx| {
                                    e.toggle_highlight(&crate::editor::ToggleHighlight, w, cx)
                                }),
                            ];
                            let mut row = div()
                                .w_full()
                                .px_1()
                                .py_1()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1();
                            for (i, &(label, action)) in btns.iter().enumerate() {
                                let ed = cx.entity();
                                row = row.child(
                                    div()
                                        .id(("ctx-fmt", i))
                                        .flex_1()
                                        .py_0p5()
                                        .rounded(radius)
                                        .border_1()
                                        .border_color(border)
                                        .text_center()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text.primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .child(label)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            move |_: &MouseDownEvent, window, cx| {
                                                cx.stop_propagation();
                                                ed.update(cx, |editor, cx| {
                                                    editor.context_menu = None;
                                                    action(editor, window, cx);
                                                    cx.notify();
                                                });
                                            },
                                        ),
                                );
                            }
                            row
                        }))
                        .children((has_selection && can_insert).then(|| {
                            item(
                                "ctx-clear-headings",
                                "取消选中标题",
                                "",
                                |e, w, cx| e.clear_headings(&crate::editor::ClearHeadings, w, cx),
                                cx,
                            )
                        }))
                        .children(can_insert.then(divider))
                        .children(can_insert.then(|| {
                            item(
                                "ctx-insert-table",
                                "插入表格...",
                                "",
                                |e, _, cx| e.open_table_picker(cx),
                                cx,
                            )
                        }))
                        .children(can_insert.then(|| {
                            item(
                                "ctx-insert-image",
                                "插入图片",
                                "",
                                |e, _, cx| e.insert_image_template(cx),
                                cx,
                            )
                        }))
                        .children(can_insert.then(|| {
                            item(
                                "ctx-insert-link",
                                "插入链接",
                                "Ctrl+K",
                                |e, _, cx| e.insert_link_template(cx),
                                cx,
                            )
                        }))
                        .children(can_insert.then(|| {
                            item(
                                "ctx-insert-math",
                                "插入行间公式",
                                "",
                                |e, _, cx| e.insert_display_math(cx),
                                cx,
                            )
                        }))
                        .children(can_insert.then(|| {
                            item(
                                "ctx-insert-code",
                                "插入代码块",
                                "",
                                |e, _, cx| e.insert_code_block(cx),
                                cx,
                            )
                        }))
                        .children(can_insert.then(|| {
                            let hover_bg = theme.surface.code;
                            let border = theme.border.control;
                            let quick: [(&'static str, QuickAction); 3] = [
                                ("目录", Editor::insert_toc),
                                ("分割线", Editor::insert_horizontal_rule),
                                ("引用块", Editor::insert_blockquote),
                            ];
                            let mut row = div()
                                .w_full()
                                .px_1()
                                .py_1()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1();
                            for (i, &(label, action)) in quick.iter().enumerate() {
                                let ed = cx.entity();
                                row = row.child(
                                    div()
                                        .id(("ctx-quick-ins", i))
                                        .flex_1()
                                        .py_0p5()
                                        .rounded(radius)
                                        .border_1()
                                        .border_color(border)
                                        .text_center()
                                        .text_size(px(11.))
                                        .text_color(theme.text.primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .child(label)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            move |_: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                ed.update(cx, |editor, cx| {
                                                    editor.context_menu = None;
                                                    action(editor, cx);
                                                    cx.notify();
                                                });
                                            },
                                        ),
                                );
                            }
                            row
                        }))
                        .children(in_image.then(divider))
                        .children(in_image.then(|| {
                            use crate::media::ImageAlign;
                            let hover_bg = theme.surface.code;
                            let border = theme.border.control;
                            let mut row = div()
                                .w_full()
                                .px_1()
                                .py_1()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_1();
                            for (i, &(label, align)) in [
                                ("靠左", ImageAlign::Left),
                                ("居中", ImageAlign::Center),
                                ("靠右", ImageAlign::Right),
                            ]
                            .iter()
                            .enumerate()
                            {
                                let ed = cx.entity();
                                row = row.child(
                                    div()
                                        .id(("ctx-img-align", i))
                                        .flex_1()
                                        .py_0p5()
                                        .rounded(radius)
                                        .border_1()
                                        .border_color(border)
                                        .text_center()
                                        .text_size(px(11.))
                                        .text_color(theme.text.primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .child(label)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            move |_: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                ed.update(cx, |editor, cx| {
                                                    editor.context_menu = None;
                                                    editor.set_image_alignment(align, cx);
                                                });
                                            },
                                        ),
                                );
                            }
                            row
                        }))
                        .children(in_image.then(|| {
                            item(
                                "ctx-img-reveal",
                                "打开图片所在文件夹",
                                "",
                                |e, _, cx| e.reveal_image_at_caret(cx),
                                cx,
                            )
                        }))
                        .children(in_image.then(|| {
                            item(
                                "ctx-img-copy-path",
                                "复制图片绝对路径",
                                "",
                                |e, _, cx| e.copy_image_path_at_caret(cx),
                                cx,
                            )
                        }))
                        .children(in_table.then(divider))
                        .children(in_table.then(|| {
                            use crate::tables::TableAlign;
                            let hover_bg = theme.surface.code;
                            let border = theme.border.control;
                            let mut row = div()
                                .w_full()
                                .px_1()
                                .py_1()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_1();
                            for (i, &(label, align)) in [
                                ("左对齐", TableAlign::Left),
                                ("居中", TableAlign::Center),
                                ("右对齐", TableAlign::Right),
                            ]
                            .iter()
                            .enumerate()
                            {
                                let ed = cx.entity();
                                row = row.child(
                                    div()
                                        .id(("ctx-align", i))
                                        .flex_1()
                                        .py_0p5()
                                        .rounded(radius)
                                        .border_1()
                                        .border_color(border)
                                        .text_center()
                                        .text_size(px(11.))
                                        .text_color(theme.text.primary)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .child(label)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            move |_: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                ed.update(cx, |editor, cx| {
                                                    editor.context_menu = None;
                                                    editor.set_table_column_align(align, cx);
                                                });
                                            },
                                        ),
                                );
                            }
                            row
                        }))
                        .children(in_table.then(|| {
                            div()
                                .flex()
                                .flex_col()
                                .child(item(
                                    "ctx-tbl-row-above",
                                    "在上方插入行",
                                    "",
                                    |e, _, cx| e.table_insert_row(true, cx),
                                    cx,
                                ))
                                .child(item(
                                    "ctx-tbl-row-below",
                                    "在下方插入行",
                                    "",
                                    |e, _, cx| e.table_insert_row(false, cx),
                                    cx,
                                ))
                                .child(item(
                                    "ctx-tbl-row-del",
                                    "删除当前行",
                                    "",
                                    |e, _, cx| e.table_delete_row(cx),
                                    cx,
                                ))
                                .child(item(
                                    "ctx-tbl-col-left",
                                    "在左侧插入列",
                                    "",
                                    |e, _, cx| e.table_insert_column(true, cx),
                                    cx,
                                ))
                                .child(item(
                                    "ctx-tbl-col-right",
                                    "在右侧插入列",
                                    "",
                                    |e, _, cx| e.table_insert_column(false, cx),
                                    cx,
                                ))
                                .child(item(
                                    "ctx-tbl-col-del",
                                    "删除当前列",
                                    "",
                                    |e, _, cx| e.table_delete_column(cx),
                                    cx,
                                ))
                        }))
                        .children(can_insert.then(divider))
                        .children(can_insert.then(|| {
                            item(
                                "ctx-clean-blanks",
                                "清理多余空行",
                                "",
                                |e, w, cx| {
                                    e.clean_blank_lines(&crate::editor::CleanBlankLines, w, cx)
                                },
                                cx,
                            )
                        })),
                )
                .into_any_element(),
        )
    }

    /// Highlighted code tokens of the block containing `range`, as absolute source ranges, while
    /// its parse is current (the source of fenced code is its visible text, so the IR's token runs
    /// map back exactly).
    fn code_tokens(&self, range: &Range<usize>) -> Vec<(Range<usize>, tachyon_md::Style)> {
        let Some(index) = self.doc.block_at(range.start) else { return Vec::new() };
        let block = self.doc.block_range(index);
        if self.doc.dirty_ranges().iter().any(|d| d.start < block.end && block.start < d.end) {
            return Vec::new();
        }
        let ir = &self.doc.blocks()[index].parsed().ir;
        ir.runs
            .iter()
            .filter(|run| run.style.is_code_token())
            .map(|run| {
                let start = block.start + ir.visible_to_source(run.range.start);
                let end = block.start + ir.visible_to_source(run.range.end);
                (start..end, run.style)
            })
            .collect()
    }

    /// Marks for `block` (absolute source range): find matches, then the selection. Matches are
    /// underlined, 1 px, and the current one 2 px with a stronger fill, so they differ by shape
    /// as well as color. The current match is also the selection; it keeps its find fill.
    pub(crate) fn marks(&self, block: &Range<usize>) -> Vec<Mark> {
        let editing = &self.theme.editing;
        let mut marks = Vec::new();
        let mut selection_is_match = false;
        if let Some(find) = &self.find {
            selection_is_match =
                find.current.and_then(|i| find.matches.get(i)) == Some(&self.selection);
            for (m, current) in find.matches_in(block) {
                let (fill, thickness) =
                    if current { (editing.find_current, 2.) } else { (editing.find_match, 1.) };
                let style = HighlightStyle {
                    background_color: Some(fill),
                    underline: Some(UnderlineStyle {
                        thickness: px(thickness),
                        color: Some(editing.find_underline),
                        wavy: false,
                    }),
                    ..Default::default()
                };
                marks.push((m, style));
            }
        }
        if !self.selection.is_empty() && !selection_is_match {
            let style =
                HighlightStyle { background_color: Some(editing.selection), ..Default::default() };
            marks.push((self.selection.clone(), style));
        } else if self.editing
            && self.selection.is_empty()
            && let Some((a, b)) = find_matching_bracket(self.doc.buffer().rope(), self.head())
        {
            let style = HighlightStyle {
                background_color: Some(editing.find_match),
                font_weight: Some(FontWeight::BOLD),
                underline: Some(UnderlineStyle {
                    thickness: px(2.),
                    color: Some(self.theme.accent),
                    wavy: false,
                }),
                ..Default::default()
            };
            if a >= block.start && a < block.end {
                marks.push((a..a + 1, style));
            }
            if b >= block.start && b < block.end {
                marks.push((b..b + 1, style));
            }
        }
        marks
    }

    fn frame_stats_overlay(&self) -> Option<AnyElement> {
        let stats = self.frame_stats.as_ref()?;
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.;
        let text = match stats.summary() {
            Some((p50, max, over, n)) => format!(
                "frame p50 {:.1} ms · max {:.1} ms · {over}/{n} over {:.1} ms",
                ms(p50),
                ms(max),
                ms(crate::frame_stats::FRAME_BUDGET)
            ),
            None => "frame stats: waiting for frames".to_owned(),
        };
        let over = stats.summary().is_some_and(|(_, _, over, _)| over > 0);
        Some(
            div()
                .absolute()
                .top_2()
                .right_2()
                .px_2()
                .rounded_md()
                .bg(self.theme.surface.raised)
                .border_1()
                .border_color(if over { gpui::red() } else { self.theme.border.subtle })
                .font_family(self.theme.code_font.clone())
                .text_size(px(12.))
                .text_color(self.theme.text.muted)
                .child(SharedString::from(text))
                .into_any_element(),
        )
    }

    /// A one-line notice at the top of the view (currently only the oversized-Markdown
    /// fallback: see `disk::oversized_markdown_notice`), a normal (not floating) row so it pushes
    /// the document down rather than covering its first line.
    fn mode_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notice = self.notice.clone().or_else(|| self.app_notice.clone())?;
        let theme = &self.theme;
        let hover_bg = theme.surface.code;
        let hover_fg = theme.text.primary;
        let ed = cx.entity();
        Some(
            div()
                .w_full()
                .flex_none()
                .px_4()
                .py_1()
                .text_size(px(12.))
                .bg(theme.surface.raised)
                .text_color(theme.text.muted)
                .border_b_1()
                .border_color(theme.border.subtle)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().flex_1().min_w_0().child(notice))
                .child(
                    div()
                        .id("notice-close-btn")
                        .flex_none()
                        .px_1p5()
                        .py_0p5()
                        .rounded(theme.radius_small)
                        .cursor_pointer()
                        .text_color(theme.text.muted)
                        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                        .child("\u{2715}")
                        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            ed.update(cx, |editor, cx| {
                                editor.notice = None;
                                editor.app_notice = None;
                                cx.notify();
                            });
                        }),
                )
                .into_any_element(),
        )
    }

    /// Transient 5-second startup banner asking whether to reopen the last opened document
    /// (displaying its file name directly so the user can tell at a glance).
    fn last_file_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let path = self.last_file_prompt.as_ref()?;
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
        let msg = format!("是否打开上一次的文档「{name}」？");
        let theme = &self.theme;
        let hover_bg = theme.surface.code;
        let hover_fg = theme.text.primary;
        let ed_open = cx.entity();
        let ed_close = cx.entity();
        Some(
            div()
                .id("last-file-banner")
                .w_full()
                .flex_none()
                .px_4()
                .py_1()
                .text_size(px(12.))
                .bg(theme.surface.raised)
                .text_color(theme.text.primary)
                .border_b_1()
                .border_color(theme.border.control)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                })
                .child(div().flex_1().min_w_0().child(msg))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .id("last-file-open-btn")
                                .px_2()
                                .py_0p5()
                                .rounded(theme.radius_small)
                                .bg(theme.accent)
                                .text_color(theme.text.on_accent)
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .child("打开")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |_: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        ed_open.update(cx, |editor, cx| {
                                            editor.accept_last_file_prompt(window, cx);
                                        });
                                    },
                                ),
                        )
                        .child(
                            div()
                                .id("last-file-close-btn")
                                .px_1p5()
                                .py_0p5()
                                .rounded(theme.radius_small)
                                .cursor_pointer()
                                .text_color(theme.text.muted)
                                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                                .child("\u{2715}")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |_: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        ed_close.update(cx, |editor, cx| {
                                            editor.last_file_prompt = None;
                                            editor._last_file_timer = None;
                                            cx.notify();
                                        });
                                    },
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Persistent top banner shown when the open file was modified by another program (in `Prompt`
    /// mode, or when the buffer has unsaved local edits). Never auto-dismisses; offers a clickable
    /// "重新加载" button and a right-aligned close (`✕`) button.
    fn disk_change_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let stamp = self.disk_banner?;
        let theme = &self.theme;
        let hover_bg = theme.surface.code;
        let hover_fg = theme.text.primary;
        let ed_reload = cx.entity();
        let ed_close = cx.entity();
        let msg = if self.is_modified() {
            "当前文件已被其他程序修改（本地有未保存更改）"
        } else {
            "当前文件已被其他程序修改"
        };
        Some(
            div()
                .id("disk-change-banner")
                .w_full()
                .flex_none()
                .px_4()
                .py_1()
                .text_size(px(12.))
                .bg(theme.surface.raised)
                .text_color(theme.text.primary)
                .border_b_1()
                .border_color(theme.border.control)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                })
                .child(div().flex_1().min_w_0().child(msg))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .id("disk-reload-btn")
                                .px_2()
                                .py_0p5()
                                .rounded(theme.radius_small)
                                .bg(theme.accent)
                                .text_color(theme.text.on_accent)
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .child("重新加载")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |_: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        ed_reload.update(cx, |editor, cx| {
                                            editor.reload_from_disk(window, cx);
                                        });
                                    },
                                ),
                        )
                        .child(
                            div()
                                .id("disk-banner-close-btn")
                                .px_1p5()
                                .py_0p5()
                                .rounded(theme.radius_small)
                                .cursor_pointer()
                                .text_color(theme.text.muted)
                                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                                .child("\u{2715}")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |_: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        ed_close.update(cx, |editor, cx| {
                                            editor.disk_banner = None;
                                            editor.disk_banner_dismissed = Some(stamp);
                                            cx.notify();
                                        });
                                    },
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The sticky note's compact header, replacing the native title bar
    /// (`crates/tachyon/src/app.rs`'s `note_window_options` sets `TitlebarOptions::
    /// appears_transparent`): a drag area showing the note's name (`Editor::title`), a pin
    /// toggle - only when `tachyon_platform::supports_always_on_top()` says the platform does
    /// anything with it - and a close button. `None` for an ordinary editor window. The drag
    /// area sets `WindowControlArea::Drag` (Windows/macOS's own hit-test convention for a
    /// custom title bar) and calls `Window::start_window_move` on a plain mouse-down, covering
    /// the platforms where the hit-test area alone does not initiate the move.
    fn note_header(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.is_note() {
            return None;
        }
        let theme = &self.theme;
        let editor = cx.entity();
        let pinned = self.note_pinned();
        let close_editor = editor.clone();
        let mut header = div()
            .id("note-header")
            .flex()
            .flex_none()
            .items_center()
            .h(px(28.))
            .px_2()
            .gap_2()
            .bg(theme.surface.raised)
            .border_b_1()
            .border_color(theme.border.subtle)
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
                // Where the OS drags the title area itself (Windows), the press must reach it:
                // consuming it here stops the drag. A double-click is still consumed, since
                // the OS would otherwise maximize the note.
                if tachyon_platform::os_drags_title_areas() && event.click_count < 2 {
                    return;
                }
                // Not on to the editor below: a drag must not also move the caret.
                cx.stop_propagation();
                window.start_window_move();
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(px(12.))
                    .text_color(theme.text.muted)
                    .child(SharedString::from(self.title())),
            );
        // Markdown / plain text: a text label rather than an icon (the editor chrome draws none),
        // and the label changes with the mode, so the state is never shown by color alone.
        let plain = self.doc.mode() == tachyon_doc::DocMode::Plain;
        let mode_editor = editor.clone();
        header = header.child(
            div()
                .id("note-mode")
                .debug_selector(|| "note-mode".to_owned())
                .flex_none()
                .h(px(20.))
                .px_1()
                .rounded(theme.radius_small)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(11.))
                .when(plain, |d| d.bg(theme.accent).text_color(theme.text.on_accent))
                .when(!plain, |d| d.text_color(theme.text.muted))
                .child(if plain { "TXT" } else { "MD" })
                .on_mouse_down(MouseButton::Left, move |_event: &MouseDownEvent, window, cx| {
                    // Not on to the header's drag or the editor's caret handling.
                    cx.stop_propagation();
                    mode_editor.update(cx, |editor, cx| {
                        editor.toggle_text_mode(&crate::editor::ToggleTextMode, window, cx);
                    });
                }),
        );
        // View mode: read-only, links open on a click. Labelled with the current state, like
        // `MD`/`TXT` beside it.
        let locked = self.locked;
        let view_editor = editor.clone();
        header = header.child(
            div()
                .id("note-view")
                .debug_selector(|| "note-view".to_owned())
                .flex_none()
                .h(px(20.))
                .px_1()
                .rounded(theme.radius_small)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(11.))
                .when(locked, |d| d.bg(theme.accent).text_color(theme.text.on_accent))
                .when(!locked, |d| d.text_color(theme.text.muted))
                .child(if locked { "VIEW" } else { "EDIT" })
                .on_mouse_down(MouseButton::Left, move |_event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    view_editor.update(cx, |editor, cx| {
                        editor.toggle_view_mode(&crate::editor::ToggleViewMode, window, cx);
                    });
                }),
        );
        if tachyon_platform::supports_always_on_top() {
            let pin_editor = editor.clone();
            header = header.child(
                div()
                    .id("note-pin")
                    .flex_none()
                    .size(px(20.))
                    .rounded(theme.radius_small)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(pinned, |d| d.bg(theme.accent).text_color(theme.text.on_accent))
                    .when(!pinned, |d| d.text_color(theme.text.muted))
                    .child(if pinned { "\u{25cf}" } else { "\u{25cb}" })
                    .on_mouse_down(
                        MouseButton::Left,
                        move |_event: &MouseDownEvent, window, cx| {
                            // Not on to the header's drag or the editor's caret handling.
                            cx.stop_propagation();
                            pin_editor.update(cx, |editor, cx| {
                                editor.toggle_note_pin(&crate::editor::ToggleNotePin, window, cx);
                            });
                        },
                    ),
            );
        }
        header = header.child(
            div()
                .id("note-close")
                .flex_none()
                .size(px(20.))
                .rounded(theme.radius_small)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(theme.text.muted)
                .window_control_area(WindowControlArea::Close)
                .child("\u{2715}")
                .on_mouse_down(MouseButton::Left, move |_event: &MouseDownEvent, window, cx| {
                    // Not on to the header's drag or the editor's caret handling.
                    cx.stop_propagation();
                    close_editor.update(cx, |editor, cx| {
                        editor.close_window(&crate::editor::CloseWindow, window, cx);
                    });
                }),
        );
        Some(header.into_any_element())
    }
}

impl Editor {
    fn render_block(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Restore `ir` first if `Document::evict` had dropped it (report fix 6): every block
        // this function goes on to read `parsed()`/`parsed_shared()` for must have real ir.
        self.doc.ensure_ir(index);
        let Some(block) = self.doc.blocks().get(index) else {
            return div().into_any_element();
        };
        self.rendering = Some(match self.rendering.take() {
            Some(r) => r.start.min(index)..r.end.max(index + 1),
            None => index..index + 1,
        });
        let is_last = index + 1 == self.doc.blocks().len();
        if self.doc.mode() == tachyon_doc::DocMode::Markdown
            && let Some((fm_end, fm_blocks, fm_fields)) = self.frontmatter_info()
            && index < fm_blocks
            && !(self.editing && self.head() < fm_end)
        {
            if index == 0 {
                let card = self.render_frontmatter_card(fm_fields, cx);
                let mut wrapper = div().w_full().flex().justify_center();
                if is_last && self.resolved_bottom_overscroll > px(0.) {
                    wrapper = wrapper.pb(self.resolved_bottom_overscroll);
                }
                return wrapper
                    .child(div().w_full().max_w(self.theme.content_width).px_4().child(card))
                    .into_any_element();
            }
            return if is_last && self.resolved_bottom_overscroll > px(0.) {
                div().pb(self.resolved_bottom_overscroll).into_any_element()
            } else {
                div().into_any_element()
            };
        }
        if self.doc.mode() == tachyon_doc::DocMode::Markdown
            && self.block_hidden_by_folded_heading(index)
        {
            return if is_last && self.resolved_bottom_overscroll > px(0.) {
                div().pb(self.resolved_bottom_overscroll).into_any_element()
            } else {
                div().into_any_element()
            };
        }
        let block_id = block.id();
        let range = self.doc.block_range(index);
        let content = if self.doc.mode() == tachyon_doc::DocMode::Plain {
            // No block-swap distinction in plain text: every chunk is always shown this way, the
            // same "raw" path Markdown uses for the block under the caret, just without its
            // editing-card styling (see `render_raw`'s own `DocMode::Plain` checks).
            self.render_raw(index, range, true, window, cx)
        } else {
            let parsed = block.parsed_shared();
            let active = self.active_block() == Some(index);
            let leaf = if active { self.active_leaf() } else { None };
            if block.is_stale() || (active && leaf.is_none()) {
                let code = matches!(parsed.kind, BlockKind::CodeBlock { .. } | BlockKind::Html);
                self.render_raw(index, range, code, window, cx)
            } else if parsed.kind == BlockKind::Paragraph
                && parsed.ir.text.trim().eq_ignore_ascii_case("[toc]")
            {
                self.render_toc_card(range.start, cx)
            } else if let BlockKind::CodeBlock { fenced: true, lang } = &parsed.kind
                && crate::mermaid::is_mermaid(lang.as_deref())
                && let Some(diagram) = self.mermaid_diagram(&parsed.ir.text, cx)
            {
                self.render_mermaid(index, range.start, parsed.clone(), diagram, window, cx)
            } else if let BlockKind::CodeBlock { fenced: true, lang } = &parsed.kind
                && parsed.ir.lines.len() <= LINE_SPLIT_THRESHOLD
            {
                self.render_json_block(
                    index,
                    block_id,
                    range.start,
                    parsed.clone(),
                    lang.as_deref(),
                    window,
                    cx,
                )
            } else if let BlockKind::Heading(level) = parsed.kind
                && self.heading_has_section_content(index, level)
            {
                let rendered = self.render_rendered(index, range.start, parsed, leaf, window, cx);
                let folded = self.folded_headings.contains(&block_id);
                let muted = self.theme.text.muted;
                let primary = self.theme.text.primary;
                let accent = self.theme.accent;
                let ed = cx.entity();
                div()
                    .relative()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap_1()
                    .child(
                        div()
                            .id(("md-fold", index))
                            .absolute()
                            .left(self.theme.scaled(px(-18.)))
                            .top_0()
                            .bottom_0()
                            .w(self.theme.scaled(px(16.)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(self.theme.scaled(px(13.)))
                            .text_color(if folded { accent } else { muted })
                            .hover(move |s| s.text_color(primary))
                            .child(if folded { "\u{25b8}" } else { "\u{25be}" })
                            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                ed.update(cx, |e, cx| e.toggle_heading_fold(block_id, cx));
                            }),
                    )
                    .child(div().flex_1().min_w_0().child(rendered))
                    .when(folded, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px_1p5()
                                .py_0p5()
                                .rounded(self.theme.radius_small)
                                .bg(self.theme.surface.code)
                                .text_size(self.theme.scaled(px(11.)))
                                .text_color(muted)
                                .child("..."),
                        )
                    })
                    .into_any_element()
            } else {
                self.render_rendered(index, range.start, parsed, leaf, window, cx)
            }
        };
        // The list cannot scroll above its first item, so `reveal_caret_at`'s inset (which
        // relies on scrolling) cannot keep a match in this block below the find bar on its own.
        // Growing this block's own top padding while the bar is open reserves that room instead:
        // it is part of the block's measured height, so scrolling past it (bar open or not)
        // behaves like any other content and leaves nothing to jump when viewed elsewhere.
        let mut wrapper = div().w_full().flex().justify_center();
        if index == 0 && self.find.is_some() {
            wrapper = wrapper.pt(self.find_bar_bottom + OVERLAY_MARGIN);
        }
        if is_last && self.resolved_bottom_overscroll > px(0.) {
            wrapper = wrapper.pb(self.resolved_bottom_overscroll);
        }
        wrapper
            .child(div().w_full().max_w(self.theme.content_width).px_4().child(content))
            .into_any_element()
    }

    /// Collapsible card shown at the top of a Markdown file for YAML frontmatter (`--- ... ---`).
    fn render_frontmatter_card(
        &self,
        fields: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let expanded = self.frontmatter_expanded;
        let count = fields.len();
        let arrow = if expanded { "\u{25be}" } else { "\u{25b8}" };
        let ed_toggle = cx.entity();
        let ed_edit = cx.entity();
        let mut card = div()
            .id("frontmatter-card")
            .w_full()
            .my_1()
            .px_3()
            .py_1p5()
            .rounded(theme.radius_small)
            .border_1()
            .border_color(theme.border.subtle)
            .bg(theme.surface.code)
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .text_size(theme.scaled(px(12.)))
                    .text_color(theme.text.muted)
                    .child(format!("{arrow} 文档属性 ({count})"))
                    .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        ed_toggle.update(cx, |e, cx| {
                            e.frontmatter_expanded = !e.frontmatter_expanded;
                            cx.notify();
                        });
                    })
                    .child(
                        div()
                            .id("frontmatter-edit")
                            .px_1p5()
                            .py_0p5()
                            .rounded(theme.radius_small)
                            .cursor_pointer()
                            .text_size(theme.scaled(px(11.)))
                            .child("编辑")
                            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                ed_edit.update(cx, |e, cx| e.move_to(0, false, cx));
                            }),
                    ),
            );
        if expanded && !fields.is_empty() {
            for (k, v) in fields {
                card = card.child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .text_size(theme.scaled(px(12.)))
                        .child(div().text_color(theme.text.muted).child(format!("{k}:")))
                        .child(div().text_color(theme.text.primary).child(v)),
                );
            }
        }
        card.into_any_element()
    }

    /// Clickable inline Table of Contents card rendered for standalone `[TOC]` paragraphs.
    fn render_toc_card(&self, offset: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = &self.theme;
        let headings: Vec<(u8, usize, String)> = self
            .doc
            .blocks()
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                let BlockKind::Heading(level) = b.parsed().kind else { return None };
                let title = b.parsed().ir.text.lines().next().unwrap_or("").trim().to_owned();
                if title.is_empty() {
                    return None;
                }
                Some((level, self.doc.block_range(i).start, title))
            })
            .collect();
        let min_level = headings.iter().map(|(l, _, _)| *l).min().unwrap_or(1);
        let ed_src = cx.entity();
        let mut card = div()
            .id(("toc-card", offset))
            .w_full()
            .my_1()
            .px_3()
            .py_2()
            .rounded(theme.radius_small)
            .border_1()
            .border_color(theme.border.subtle)
            .bg(theme.surface.code)
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(theme.scaled(px(12.)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text.muted)
                    .child("目录")
                    .child(
                        div()
                            .id(("toc-edit", offset))
                            .px_1p5()
                            .rounded(theme.radius_small)
                            .cursor_pointer()
                            .text_size(theme.scaled(px(11.)))
                            .font_weight(FontWeight::NORMAL)
                            .child("编辑")
                            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                ed_src.update(cx, |e, cx| e.move_to(offset, false, cx));
                            }),
                    ),
            );
        if headings.is_empty() {
            card = card.child(
                div().text_size(theme.scaled(px(12.))).text_color(theme.text.muted).child("无标题"),
            );
        } else {
            for (idx, (level, target_off, title)) in headings.into_iter().enumerate() {
                let indent = px((level.saturating_sub(min_level) as f32) * 14.);
                let ed = cx.entity();
                card = card.child(
                    div()
                        .id(("toc-item", (offset << 8) ^ idx))
                        .pl(indent)
                        .cursor_pointer()
                        .text_size(theme.scaled(px(13.)))
                        .text_color(theme.text.link)
                        .child(title)
                        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            ed.update(cx, |e, cx| {
                                e.move_to(target_off, false, cx);
                                e.anchor_caret_at_viewport_y(None);
                            });
                        }),
                );
            }
        }
        card.into_any_element()
    }

    /// A Mermaid block that is not being edited: its diagram once rendered, scaled down to fit
    /// the column; its code meanwhile; its code and the renderer's error if the source does not
    /// parse. A click edits the source, like an image.
    fn render_mermaid(
        &mut self,
        index: usize,
        block_start: usize,
        parsed: Arc<ParsedBlock>,
        diagram: crate::mermaid::Diagram,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::mermaid::Diagram;
        match diagram {
            Diagram::Ready(image, shown) => {
                let editor = cx.entity();
                let offset = block_start + parsed.ir.visible_to_source(0);
                div()
                    .id(("mermaid", index))
                    .my_2()
                    .flex()
                    .justify_center()
                    .cursor_text()
                    .child(
                        img(image)
                            .w(self.theme.scaled(shown.width))
                            .h(self.theme.scaled(shown.height))
                            .max_w_full()
                            .object_fit(ObjectFit::ScaleDown),
                    )
                    .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
                        editor.update(cx, |editor, cx| {
                            editor.mouse_down(
                                offset,
                                event.modifiers,
                                event.click_count,
                                window,
                                cx,
                            )
                        });
                        cx.stop_propagation();
                    })
                    .into_any_element()
            }
            Diagram::Pending => self.render_rendered(index, block_start, parsed, None, window, cx),
            Diagram::Failed(error) => {
                let code = self.render_rendered(index, block_start, parsed, None, window, cx);
                div()
                    .child(code)
                    .child(
                        div()
                            .mb_2()
                            .text_size(self.theme.code_size)
                            .text_color(self.theme.text.muted)
                            .child(format!("Mermaid: {error}")),
                    )
                    .into_any_element()
            }
        }
    }

    /// The active block's (or, in `DocMode::Plain`, any block's) source, caret and selection.
    /// Above [`RAW_SPLIT_THRESHOLD`], splits it into several stacked [`render_raw_segment`]
    /// pieces with [`raw_segment_lens`] instead of one - small enough that re-shaping the one
    /// segment a keystroke touches stays well under a frame regardless of the block's own size -
    /// the same reason `DocMode::Plain` itself never shows more than that much of one
    /// pathological line at once, just reached through the active-block view of a huge Markdown
    /// block. Hit testing, the caret and highlights all
    /// stay correct across the split: `TextTarget::Raw { base }` already carries whichever
    /// range's own start, unchanged by how many pieces one block is drawn in, and `marks`/
    /// `code_tokens` already clip to whatever range they are asked about.
    fn render_raw(
        &mut self,
        index: usize,
        range: Range<usize>,
        code: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if range.len() <= RAW_SPLIT_THRESHOLD {
            return self.render_raw_segment(range, code, true, window, cx);
        }
        let rope = self.doc.buffer().rope().clone();
        let version = self.doc.buffer().version();
        let lens = match &self.raw_chunk_cache {
            Some((cached_range, cached_version, cached_lens))
                if *cached_range == range && *cached_version == version =>
            {
                cached_lens.clone()
            }
            _ => {
                let lens = raw_segment_lens(&rope, range.clone());
                self.raw_chunk_cache = Some((range.clone(), version, lens.clone()));
                lens
            }
        };
        if lens.len() <= 1 {
            return self.render_raw_segment(range, code, true, window, cx);
        }
        let mut starts = Vec::with_capacity(lens.len() + 1);
        let mut at = range.start;
        starts.push(at);
        for &len in &lens {
            at += len;
            starts.push(at);
        }
        let row_height =
            if code { self.theme.code_size * 1.45 } else { self.theme.text_size * 1.6 };
        // A coarse estimate for windowing only, not real layout: bytes/60, a rough characters-
        // per-wrapped-row guess. Deliberately not `rope.byte_to_line` (a real per-segment line
        // count would be more accurate for a segment cut at real newlines): querying it for
        // every segment, every frame, costs more on a rope with many real lines - like this
        // file's own content - than the whole rest of building the window.
        let heights: Vec<Pixels> = starts
            .windows(2)
            .map(|w| row_height * ((w[1] - w[0]) as f32 / 60.).ceil().max(1.))
            .collect();
        let head = self.head();
        let keep = (head >= range.start && head <= range.end)
            .then(|| starts.partition_point(|&s| s <= head).saturating_sub(1).min(lens.len() - 1));
        let (win, keep_outside, before, after) = self.render_window(index, &heights, keep);
        let mut column = div().flex().flex_col().w_full();
        if before > px(0.) {
            column = column.child(div().h(before).w_full());
        }
        for i in win {
            let seg = starts[i]..starts[i + 1];
            let at_block_end = seg.end == range.end;
            column = column.child(self.render_raw_segment(seg, code, at_block_end, window, cx));
        }
        if let Some(k) = keep_outside {
            let seg = starts[k]..starts[k + 1];
            let at_block_end = seg.end == range.end;
            column = column.child(self.render_raw_segment(seg, code, at_block_end, window, cx));
        }
        if after > px(0.) {
            column = column.child(div().h(after).w_full());
        }
        column.into_any_element()
    }

    /// Which of `heights` (by index) are worth a real element this frame, plus the pixel height
    /// to reserve before/after that window: `list` virtualizes whole top-level blocks, so
    /// without this a single enormous block - one huge fenced code block's lines, or one
    /// pathologically long line's forced-cut segments - would otherwise be shaped and laid out
    /// in full every frame regardless of scroll position, the dominant cost the diagnosis
    /// measured. Estimates which one is nearest the viewport from this block's own bounds *last
    /// frame* (`ListState::bounds_for_item`/`viewport_bounds`) - the same one-frame-stale
    /// reliance `active_layout` already has, for the same reason: nothing else exposes a scroll
    /// position within one list item. `keep` (typically the caret's own segment/line), when
    /// given, always gets a real element too even if the estimate places it outside the window,
    /// so typing, clicking or a far jump always has something live to paint a caret into or
    /// scroll from; it may paint one frame out of place until the next frame's estimate catches
    /// up, exactly like `reveal_caret_at`'s own "scrolled: draw again" correction.
    fn render_window(
        &self,
        index: usize,
        heights: &[Pixels],
        keep: Option<usize>,
    ) -> (Range<usize>, Option<usize>, Pixels, Pixels) {
        let n = heights.len();
        if n == 0 {
            return (0..0, None, px(0.), px(0.));
        }
        let mut first_visible = 0;
        if let Some(bounds) = self.window_item_bounds.get(&index) {
            let visible_top = (self.window_viewport.top() - bounds.top()).max(px(0.));
            let mut consumed = px(0.);
            first_visible = n - 1;
            for (i, &h) in heights.iter().enumerate() {
                if consumed + h > visible_top {
                    first_visible = i;
                    break;
                }
                consumed += h;
            }
        }
        // Overdraw is a pixel budget, not a segment/line count: one segment/line can be a
        // fraction of a row (an ordinary heading) or, for a forced-cut segment of one huge
        // unwrapped line, tens of rows on its own, so a flat count either wastes a frame's worth
        // of shaping on tiny lines or (worse) stops short of a real viewport's worth of tall
        // ones. `RENDER_WINDOW_OVERDRAW_VIEWPORTS` viewport-heights each side, falling back to a
        // fixed minimum before the first real layout (`window_viewport` still zeroed).
        let overdraw =
            (self.window_viewport.size.height * RENDER_WINDOW_OVERDRAW_VIEWPORTS).max(px(600.));
        let mut start = first_visible;
        let mut back = px(0.);
        while start > 0 && back < overdraw {
            start -= 1;
            back += heights[start];
        }
        let mut end = (first_visible + 1).min(n);
        let mut forward = px(0.);
        while end < n && forward < overdraw {
            forward += heights[end];
            end += 1;
        }
        let keep_outside = keep.filter(|k| *k >= n || !(start..end).contains(k));
        let mut before = heights[..start].iter().copied().fold(px(0.), |a, b| a + b);
        let mut after = heights[end..].iter().copied().fold(px(0.), |a, b| a + b);
        if let Some(k) = keep_outside.filter(|&k| k < n) {
            if k < start {
                before -= heights[k];
            } else if k >= end {
                after -= heights[k];
            }
        }
        (start..end, keep_outside, before, after)
    }

    /// The language to colour a plain-text document in, from its file's extension: the JSON
    /// family only, and only up to [`COLOUR_LIMIT`] bytes - larger files stay unstyled so the
    /// large-file path is exactly what it was. `None` for everything else.
    pub(crate) fn plain_language(&self) -> Option<&'static str> {
        if self.doc.len() > COLOUR_LIMIT {
            return None;
        }
        let extension = self.file()?.extension()?.to_str()?;
        ["json", "jsonc", "json5"].into_iter().find(|lang| extension.eq_ignore_ascii_case(lang))
    }

    /// The language to colour the plain-text chunk starting at `start` in, or `None`.
    ///
    /// Only a chunk that begins at the start of a line is coloured. Plain chunks are normally cut
    /// at line ends, but a line longer than [`tachyon_doc::PLAIN_FORCED_CUT_BYTES`] (minified
    /// JSON, a huge string) is cut inside itself, and a chunk that begins in the middle of a line
    /// cannot know whether it begins inside a string: lexing it alone would give a string's
    /// contents keyword, number or comment colours and turn its closing quote into an opening
    /// one. Leaving such a chunk plain is bounded and never wrong; the first chunk of the line,
    /// which starts at the line start, is still coloured, up to its end.
    pub(crate) fn chunk_language(&self, start: usize) -> Option<&'static str> {
        let lang = self.plain_language()?;
        let rope = self.doc.buffer().rope();
        (crate::movement::home(rope, start) == start).then_some(lang)
    }

    /// One piece of the active block's (or, in `DocMode::Plain`, any block's) source: its own
    /// caret, highlights and mouse handling, exactly as [`Editor::render_raw`] drew the whole
    /// block before it could be split into several of these.
    fn render_raw_segment(
        &mut self,
        range: Range<usize>,
        code: bool,
        at_block_end: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let source = self.doc.buffer().rope().byte_slice(range.clone()).to_string();
        let plain = self.doc.mode() == tachyon_doc::DocMode::Plain;
        let base = range.start;
        let last_block = range.end == self.doc.len();
        let keep_end =
            self.selection.end.max(self.head()).max(self.marked.as_ref().map_or(0, |m| m.end));
        let text =
            trim_raw_segment_newlines(&source, base, last_block, !plain && at_block_end, keep_end)
                .to_owned();
        let len = text.len();

        let mut highlights = Vec::new();
        if code {
            for (token, style) in self.code_tokens(&range) {
                if let Some(local) = intersect(&token, &range, base, len) {
                    highlights = overlay(highlights, local, theme.highlight(style));
                }
            }
        }
        if plain && let Some(lang) = self.chunk_language(base) {
            // One lexing pass over this visible chunk only (a few KiB), never the document: the
            // same per-chunk, paint-time cost as the link scan below. A JSON string cannot span
            // lines, and `chunk_language` only lets a chunk that starts at a line start through,
            // so it lexes on its own; the one remaining imperfection is a `/* */` comment that
            // spans several chunks (JSONC), coloured wrongly past the first.
            for (token, style) in tachyon_md::highlight_code(lang, &text) {
                highlights = overlay(highlights, token, theme.highlight(style));
            }
        }
        if plain {
            // Cheap: a single scan, skipped entirely unless the text contains "http" (see
            // `bare_urls`), and only ever run over one visible chunk's text at paint time.
            for url in tachyon_md::bare_urls(&text) {
                highlights = overlay(highlights, url, theme.highlight(tachyon_md::Style::LINK));
            }
        }
        for (mark, style) in self.marks(&range) {
            if let Some(local) = intersect(&mark, &range, base, len) {
                highlights = overlay(highlights, local, style);
            }
        }
        if let Some(marked) = &self.marked
            && let Some(local) = intersect(marked, &range, base, len)
        {
            highlights = overlay(
                highlights,
                local,
                HighlightStyle {
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(theme.text.primary),
                        wavy: false,
                    }),
                    ..Default::default()
                },
            );
        }
        let head = self.head();
        let caret = (head >= base && head <= base + len).then(|| head - base);
        let caret_next_char = caret.and_then(|c| text.get(c..)?.chars().next());
        let math_preview_inner = (!plain && !code)
            .then(|| {
                Self::display_math_inner(&text)
                    .map(str::to_owned)
                    .or_else(|| caret.and_then(|c| Self::display_math_at_caret(&text, c)))
            })
            .flatten();
        let inline_math_preview = if !plain && !code && math_preview_inner.is_none() {
            caret.and_then(|c| Self::inline_math_at_caret(&text, c).map(str::to_owned))
        } else {
            None
        };
        let styled = StyledText::new(text).with_highlights(highlights);
        let layout = styled.layout().clone();
        let editor = cx.entity();
        // Only one caret is ever visible: while the bar holds typing (see `bar_open`) the field
        // it belongs to draws its own, and the document's stays hidden even if it is focused.
        let show_caret = self.focus.is_focused(window) && !self.bar_open() && self.editing;
        let cursor_color = theme.editing.caret;
        let paint_layout = layout.clone();

        let mut element = div().relative().cursor_text().child(styled).child(
            canvas(
                |_, _, _| {},
                move |_, _, window, cx| {
                    let caret_position = caret.and_then(|caret| {
                        crate::editor::visual_caret_position(&paint_layout, caret, caret_next_char)
                    });
                    let line_height = paint_layout.line_height();
                    let scrolled = editor.update(cx, |editor, _| {
                        // In `DocMode::Plain` every block renders raw (see `render_block`),
                        // so several of these canvases paint each frame; only the one that
                        // actually holds the caret may claim `active_layout` (`vertical`'s
                        // notion of "the laid-out block"), or a later-painted neighbor with
                        // no caret in it would silently steal it and misdirect Up/Down.
                        let mut need_frame = false;
                        if caret_position.is_some() {
                            let layout_changed =
                                editor.active_layout.as_ref().is_none_or(|(old, old_base)| {
                                    *old_base != base || old.len() != paint_layout.len()
                                });
                            if layout_changed
                                && (editor.active_image_path_slot().is_some()
                                    || editor.active_math_hints().is_some())
                            {
                                need_frame = true;
                            }
                            editor.active_layout = Some((paint_layout.clone(), base));
                        }
                        if show_caret && caret_position.is_some() {
                            editor.caret_painted = true;
                        }
                        if let Some(p) = caret_position {
                            let vp = editor.list.viewport_bounds();
                            if vp.size.height > px(0.) {
                                let rel = p.y - vp.top();
                                editor.last_caret_viewport_y =
                                    (rel >= px(0.) && rel < vp.size.height).then_some(rel);
                            }
                        }
                        need_frame
                            || caret_position
                                .is_some_and(|p| editor.reveal_caret_at(p.y, line_height))
                    });
                    if scrolled {
                        // The caret was out of view: draw again.
                        window.request_animation_frame();
                    }
                    if show_caret && let Some(position) = caret_position {
                        let caret = fill(
                            gpui::Bounds::new(position, size(px(2.), line_height)),
                            cursor_color,
                        );
                        window.paint_quad(caret);
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
        if let Some(inner) = math_preview_inner {
            let math_svg = self.math_svg(&inner, cx);
            let theme = &self.theme;
            let source_el = with_mouse(
                element.font_family(theme.code_font.clone()).text_size(theme.code_size),
                layout,
                TextTarget::Raw { base },
                cx,
            );
            return div()
                .my_1()
                .px(theme.scaled(RAW_INSET) - px(1.))
                .py_1()
                .rounded(theme.radius_small)
                .border_1()
                .border_color(theme.border.focus)
                .bg(theme.surface.raised)
                .flex()
                .flex_col()
                .child(source_el)
                .child(crate::math::render_live_math_preview(&inner, math_svg, theme, cx))
                .into_any_element();
        }
        if let Some(inner) = inline_math_preview {
            let math_svg = self.math_svg(&inner, cx);
            let theme = &self.theme;
            let source_el = with_mouse(element, layout, TextTarget::Raw { base }, cx);
            return div()
                .my_1()
                .px(theme.scaled(RAW_INSET) - px(1.))
                .py_1()
                .rounded(theme.radius_small)
                .border_1()
                .border_color(theme.border.focus)
                .bg(theme.surface.raised)
                .flex()
                .flex_col()
                .child(source_el)
                .child(crate::math::render_live_math_preview(&inner, math_svg, theme, cx))
                .into_any_element();
        }
        if !plain {
            // The raw editing card: only Markdown's block-swap shows this (the active block
            // looks editable, distinct from rendered ones). A plain chunk is always "raw", so it
            // never gets this treatment - it would otherwise draw a border around every ~16 KiB
            // chunk boundary of an ordinary text file.
            element = element
                .my_1()
                .px(theme.scaled(RAW_INSET) - px(1.))
                .rounded(theme.radius_small)
                .border_1()
                .border_color(theme.border.control)
                .bg(theme.surface.raised);
        }
        if code || plain {
            element = element.font_family(theme.code_font.clone()).text_size(theme.code_size);
        }
        with_mouse(element, layout, TextTarget::Raw { base }, cx).into_any_element()
    }

    /// Rendered lines with syntax hidden; the lines of `raw_leaf` (the leaf
    /// holding the caret, with its absolute source range) are shown raw.
    fn render_rendered(
        &mut self,
        index: usize,
        block_start: usize,
        parsed: Arc<ParsedBlock>,
        raw_leaf: Option<(usize, Range<usize>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ir = &parsed.ir;
        let block_len = parsed.len;
        // Marks (find matches, selection) mapped to visible offsets of this block.
        let block = block_start..block_start + block_len;
        let marks: Vec<Mark> = self
            .marks(&block)
            .into_iter()
            .filter_map(|(mark, style)| {
                let local = intersect(&mark, &block, block_start, block_len)?;
                let visible = ir.source_to_visible(local.start)..ir.source_to_visible(local.end);
                (!visible.is_empty()).then_some((visible, style))
            })
            .collect();

        if ir.lines.is_empty() {
            // Blank or empty block: still clickable, to put the caret in it.
            let target = TextTarget::Raw { base: block_start };
            let styled = StyledText::new(" ");
            let layout = styled.layout().clone();
            return with_mouse(
                div().h(self.theme.scaled(px(8.))).child(styled),
                layout,
                target,
                cx,
            )
            .into_any_element();
        }

        if raw_leaf.is_none()
            && matches!(parsed.kind, BlockKind::Paragraph)
            && ir.text.trim_start().starts_with("$$")
        {
            let raw = self.doc.buffer().rope().byte_slice(block_start..block_start + block_len);
            let raw_str = raw.to_string();
            if let Some(inner) = Self::display_math_inner(&raw_str) {
                let svg = self.math_svg(inner, cx);
                return crate::math::render_display_math(inner, svg, &self.theme, block_start, cx);
            }
        }

        // Above `LINE_SPLIT_THRESHOLD`, only a window of lines around the one estimated nearest
        // the viewport gets a real element (see `render_window`) - a non-active block (this
        // function only ever draws one) never holds the caret, so nothing here needs a `keep`
        // line the way `render_raw`'s active-block segments do. Skipped when a leaf is being
        // shown raw (`raw_leaf`, inside a list/quote/footnote): that combination - editing one
        // leaf of a container with many thousands of lines - is rare enough not to be worth the
        // extra bookkeeping of keeping the swapped leaf's lines live across a window.
        let windowed = raw_leaf.is_none() && ir.lines.len() > LINE_SPLIT_THRESHOLD;
        let (win, before, after) = if windowed {
            let heights: Vec<Pixels> = match &self.rendered_heights_cache {
                Some((cached_parsed, cached_heights)) if Arc::ptr_eq(cached_parsed, &parsed) => {
                    cached_heights.clone()
                }
                _ => {
                    let heights: Vec<Pixels> =
                        ir.lines.iter().map(|line| self.line_height_estimate(line.kind)).collect();
                    self.rendered_heights_cache = Some((Arc::clone(&parsed), heights.clone()));
                    heights
                }
            };
            let (win, _, before, after) = self.render_window(index, &heights, None);
            (win, before, after)
        } else {
            (0..ir.lines.len(), px(0.), px(0.))
        };

        let is_fenced_code = matches!(parsed.kind, BlockKind::CodeBlock { fenced: true, .. });
        let mut column = div().flex().flex_col().my_2();
        if let BlockKind::CodeBlock { fenced: true, lang } = &parsed.kind {
            let lang_label = lang.as_deref().filter(|s| !s.is_empty()).unwrap_or("code").to_owned();
            let code_copy = parsed.ir.text.clone();
            let hover_bg = self.theme.surface.code;
            let hover_fg = self.theme.text.primary;
            column = column
                .rounded(self.theme.radius_small)
                .border_1()
                .border_color(self.theme.border.subtle)
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .px_3()
                        .py_1()
                        .bg(self.theme.surface.raised)
                        .border_b_1()
                        .border_color(self.theme.border.subtle)
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .text_size(self.theme.scaled(px(11.)))
                        .text_color(self.theme.text.muted)
                        .child(lang_label)
                        .child(
                            div()
                                .id(("code-copy", index))
                                .px_1p5()
                                .py_0p5()
                                .rounded(self.theme.radius_small)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                                .child("复制")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |_: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            code_copy.clone(),
                                        ));
                                    },
                                ),
                        ),
                )
                .child(div().w_full().h(px(4.)).bg(self.theme.surface.code));
        }
        if before > px(0.) {
            column = column.child(div().h(before).w_full());
        }
        let mut raw_shown = false;
        let mut prev_line: Option<&LineInfo> = None;
        let list_outer = matches!(parsed.kind, BlockKind::List { .. });
        let indent_unit = self.theme.scaled(px(INDENT));
        let wrap_quote =
            |el: AnyElement, quote: u8, indent: u8, border: gpui::Hsla, pad: Pixels| {
                let mut wrapped = el;
                for _ in 0..quote {
                    wrapped = div()
                        .w_full()
                        .border_l_2()
                        .border_color(border)
                        .pl(pad)
                        .child(wrapped)
                        .into_any_element();
                }
                if list_outer && indent > 0 {
                    wrapped = div()
                        .w_full()
                        .pl(indent_unit * f32::from(indent))
                        .child(wrapped)
                        .into_any_element();
                }
                wrapped
            };
        let mut i = win.start;
        while i < win.end {
            let line = &ir.lines[i];
            if let Some(prev) = prev_line
                && needs_leaf_gap(ir, prev, line)
            {
                let shared_quote = prev.quote.min(line.quote);
                let shared_indent = prev.indent.min(line.indent);
                let mut gap = div().w_full().h(self.theme.scaled(px(10.)));
                for _ in 0..shared_quote {
                    gap = div()
                        .w_full()
                        .border_l_2()
                        .border_color(self.theme.border.subtle)
                        .pl(self.theme.scaled(px(12.)))
                        .child(gap);
                }
                if list_outer && shared_indent > 0 && shared_quote > 0 {
                    gap = div().w_full().pl(indent_unit * f32::from(shared_indent)).child(gap);
                }
                column = column.child(gap);
            }
            prev_line = Some(line);
            if let Some((leaf, range)) = &raw_leaf
                && line.leaf == *leaf
            {
                if !std::mem::replace(&mut raw_shown, true) {
                    let code = ir.lines.iter().any(|l| {
                        l.leaf == *leaf && matches!(l.kind, LineKind::Code | LineKind::Html)
                    });
                    column = column.child(self.render_raw(index, range.clone(), code, window, cx));
                }
                i += 1;
                continue;
            }
            let end = ir.lines.get(i + 1).map_or(ir.text.len(), |next| next.start - 1);
            if !matches!(parsed.kind, BlockKind::CodeBlock { .. })
                && matches!(line.kind, LineKind::Code)
            {
                let leaf = line.leaf;
                let quote = line.quote;
                let indent = line.indent;
                let lang_label = SharedString::from(
                    ir.code_lang(leaf).filter(|l| !l.is_empty()).unwrap_or("text").to_owned(),
                );
                let show_line_numbers =
                    cx.try_global::<crate::Settings>().is_none_or(|s| s.code_line_numbers);
                let mut code_copy = String::new();
                let mut code_lines_raw: Vec<Range<usize>> = Vec::new();
                while i < win.end
                    && ir.lines[i].leaf == leaf
                    && matches!(ir.lines[i].kind, LineKind::Code)
                {
                    let cl = &ir.lines[i];
                    let ce = ir.lines.get(i + 1).map_or(ir.text.len(), |next| next.start - 1);
                    if !code_copy.is_empty() {
                        code_copy.push('\n');
                    }
                    code_copy.push_str(&ir.text[cl.start..ce]);
                    code_lines_raw.push(cl.start..ce);
                    prev_line = Some(cl);
                    i += 1;
                }
                let line_count = code_lines_raw.len();
                let num_w = if line_count >= 1000 {
                    self.theme.scaled(px(40.))
                } else if line_count >= 100 {
                    self.theme.scaled(px(32.))
                } else if line_count >= 10 {
                    self.theme.scaled(px(26.))
                } else {
                    self.theme.scaled(px(22.))
                };
                let border_subtle = self.theme.border.subtle;
                let gutter_bg = self.theme.surface.raised.opacity(0.45);
                let muted = self.theme.text.muted;
                let code_font = self.theme.code_font.clone();
                let code_size = self.theme.code_size;
                let mut rows_els: Vec<AnyElement> = Vec::with_capacity(line_count);
                for (line_idx, range) in code_lines_raw.into_iter().enumerate() {
                    let rendered_el = self.rendered_text(range, &parsed, block_start, &marks, cx);
                    let mut row = div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_stretch()
                        .font_family(code_font.clone())
                        .text_size(code_size)
                        .line_height(relative(1.45));
                    if show_line_numbers {
                        row = row.child(
                            div()
                                .flex_none()
                                .bg(gutter_bg)
                                .border_r_1()
                                .border_color(border_subtle)
                                .pl_1p5()
                                .pr_2()
                                .w(num_w + px(14.))
                                .flex()
                                .justify_end()
                                .items_center()
                                .text_size(code_size * 0.88)
                                .text_color(muted)
                                .child(SharedString::from((line_idx + 1).to_string())),
                        );
                    }
                    row = row.child(div().flex_1().min_w_0().px_3().child(rendered_el));
                    rows_els.push(row.into_any_element());
                }
                let hover_bg = self.theme.surface.code;
                let hover_fg = self.theme.text.primary;
                let copy_id = (index << 16) | (leaf & 0xffff);
                let header = div()
                    .w_full()
                    .px_3()
                    .py_1()
                    .bg(self.theme.surface.raised)
                    .border_b_1()
                    .border_color(self.theme.border.subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(self.theme.scaled(px(11.)))
                    .text_color(self.theme.text.muted)
                    .child(lang_label)
                    .child(
                        div()
                            .id(("nested-code-copy", copy_id))
                            .px_1p5()
                            .py_0p5()
                            .rounded(self.theme.radius_small)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                            .child("复制")
                            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    code_copy.clone(),
                                ));
                            }),
                    );
                let nested_pad = || {
                    let mut r = div().w_full().h(px(4.)).flex().flex_row();
                    if show_line_numbers {
                        r = r.child(
                            div()
                                .flex_none()
                                .h_full()
                                .bg(gutter_bg)
                                .border_r_1()
                                .border_color(border_subtle)
                                .w(num_w + px(14.)),
                        );
                    }
                    r
                };
                let code_box = div()
                    .w_full()
                    .my_1()
                    .bg(self.theme.surface.code)
                    .border_1()
                    .border_color(self.theme.border.subtle)
                    .rounded(self.theme.radius_small)
                    .overflow_hidden()
                    .child(header)
                    .child(nested_pad())
                    .children(rows_els)
                    .child(nested_pad());
                let border = self.theme.border.subtle;
                let pad = self.theme.scaled(px(12.));
                column = column.child(wrap_quote(
                    code_box.into_any_element(),
                    quote,
                    indent,
                    border,
                    pad,
                ));
                continue;
            }
            let is_code_or_html = matches!(line.kind, LineKind::Code | LineKind::Html);
            if !is_code_or_html {
                let display_runs: Vec<(usize, usize)> = ir
                    .runs
                    .iter()
                    .filter(|run| run.style.contains(tachyon_md::Style::DISPLAY_MATH))
                    .filter_map(|run| {
                        let s = run.range.start.max(line.start);
                        let e = run.range.end.min(end);
                        (s < e).then_some((s, e))
                    })
                    .collect();
                if !display_runs.is_empty() {
                    let border = self.theme.border.subtle;
                    let pad = self.theme.scaled(px(12.));
                    let mut seg_start = line.start;
                    for (ms, me) in display_runs {
                        if seg_start < ms && !ir.text[seg_start..ms].trim().is_empty() {
                            column = column.child(self.render_line(
                                line,
                                seg_start..ms,
                                &parsed,
                                block_start,
                                &marks,
                                cx,
                            ));
                        }
                        let latex = ir.text[ms..me].trim();
                        if !latex.is_empty() {
                            let offset = block_start + ir.visible_to_source(ms);
                            let svg = self.math_svg(latex, cx);
                            let card = crate::math::render_display_math(
                                latex,
                                svg,
                                &self.theme,
                                offset,
                                cx,
                            );
                            column = column.child(wrap_quote(
                                card,
                                line.quote,
                                line.indent,
                                border,
                                pad,
                            ));
                        }
                        seg_start = me;
                    }
                    if seg_start < end && !ir.text[seg_start..end].trim().is_empty() {
                        column = column.child(self.render_line(
                            line,
                            seg_start..end,
                            &parsed,
                            block_start,
                            &marks,
                            cx,
                        ));
                    }
                    i += 1;
                    continue;
                }
                // Literal `$$...$$` left unparsed by `pulldown-cmark` (e.g. inside a blockquote
                // containing `$n$` inside `\text{...}`), never inside code or HTML blocks.
                let line_str = &ir.text[line.start..end];
                if line_str.trim() == "$$" {
                    let mut close_idx = None;
                    for j in (i + 1)..win.end {
                        let jl = &ir.lines[j];
                        if jl.quote != line.quote
                            || matches!(jl.kind, LineKind::Code | LineKind::Html)
                        {
                            break;
                        }
                        let je = ir.lines.get(j + 1).map_or(ir.text.len(), |next| next.start - 1);
                        if ir.text[jl.start..je].trim() == "$$" {
                            close_idx = Some(j);
                            break;
                        }
                    }
                    if let Some(j) = close_idx {
                        let mut latex = String::new();
                        for k in (i + 1)..j {
                            let kl = &ir.lines[k];
                            let ke =
                                ir.lines.get(k + 1).map_or(ir.text.len(), |next| next.start - 1);
                            if !latex.is_empty() {
                                latex.push('\n');
                            }
                            latex.push_str(&ir.text[kl.start..ke]);
                        }
                        let offset = block_start + ir.visible_to_source(line.start);
                        let svg = self.math_svg(&latex, cx);
                        let card =
                            crate::math::render_display_math(&latex, svg, &self.theme, offset, cx);
                        let border = self.theme.border.subtle;
                        let pad = self.theme.scaled(px(12.));
                        column =
                            column.child(wrap_quote(card, line.quote, line.indent, border, pad));
                        i = j + 1;
                        continue;
                    }
                }
                let in_inline_code = |pos: usize| {
                    ir.runs.iter().any(|run| {
                        run.style.contains(tachyon_md::Style::CODE)
                            && run.range.start <= pos
                            && pos < run.range.end
                    })
                };
                if let Some(p1) = line_str.find("$$")
                    && let Some(rel_p2) = line_str[p1 + 2..].rfind("$$")
                    && !in_inline_code(line.start + p1)
                    && !in_inline_code(line.start + p1 + 2 + rel_p2)
                {
                    let p2 = p1 + 2 + rel_p2;
                    let inner = line_str[p1 + 2..p2].trim();
                    if !inner.is_empty() {
                        let prefix_end = line.start + p1;
                        if !ir.text[line.start..prefix_end].trim().is_empty() {
                            column = column.child(self.render_line(
                                line,
                                line.start..prefix_end,
                                &parsed,
                                block_start,
                                &marks,
                                cx,
                            ));
                        }
                        let offset = block_start + ir.visible_to_source(prefix_end);
                        let svg = self.math_svg(inner, cx);
                        let card =
                            crate::math::render_display_math(inner, svg, &self.theme, offset, cx);
                        let border = self.theme.border.subtle;
                        let pad = self.theme.scaled(px(12.));
                        column =
                            column.child(wrap_quote(card, line.quote, line.indent, border, pad));
                        let suffix_start = line.start + p2 + 2;
                        if !ir.text[suffix_start..end].trim().is_empty() {
                            column = column.child(self.render_line(
                                line,
                                suffix_start..end,
                                &parsed,
                                block_start,
                                &marks,
                                cx,
                            ));
                        }
                        i += 1;
                        continue;
                    }
                }
            }
            let images = self.line_images_aligned(ir, &(line.start..end), block_start);
            // A line that is just an image shows the image instead of its alt text.
            let image_only = images.len() == 1 && images[0].3 == (line.start..end);
            if !image_only {
                column = column.child(self.render_line(
                    line,
                    line.start..end,
                    &parsed,
                    block_start,
                    &marks,
                    cx,
                ));
            }
            for (path, align, offset, _) in images {
                let img_el = self.render_image(path, align, offset, cx);
                let img_el = if line.quote > 0 || (list_outer && line.indent > 0) {
                    let border = self.theme.border.subtle;
                    let pad = self.theme.scaled(px(12.));
                    wrap_quote(img_el, line.quote, line.indent, border, pad)
                } else {
                    img_el
                };
                column = column.child(img_el);
            }
            i += 1;
        }
        if after > px(0.) {
            column = column.child(div().h(after).w_full());
        }
        if is_fenced_code {
            column = column.child(div().w_full().h(px(4.)).bg(self.theme.surface.code));
        }
        if let BlockKind::Heading(1 | 2) = parsed.kind {
            column = column.pb_1().border_b_1().border_color(self.theme.border.subtle);
        }
        if let BlockKind::Footnote(label) = &parsed.kind {
            let tag = SharedString::from(format!("[{label}]"));
            let label_owned = label.clone();
            let ed = cx.entity();
            let link_color = self.theme.text.link;
            return div()
                .flex()
                .items_start()
                .gap_2()
                .pt_1()
                .border_t_1()
                .border_color(self.theme.border.subtle)
                .text_size(self.theme.scaled(px(13.5)))
                .child(
                    div()
                        .id(("footnote-backref", index))
                        .flex_none()
                        .cursor_pointer()
                        .text_color(link_color)
                        .font_weight(FontWeight::MEDIUM)
                        .hover(move |s| s.underline())
                        .child(tag)
                        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
                            if event.modifiers.secondary() {
                                cx.stop_propagation();
                                let lbl = label_owned.clone();
                                ed.update(cx, |editor, cx| {
                                    editor.jump_to_footnote_ref(&lbl, cx);
                                });
                            }
                        }),
                )
                .child(column.flex_1().min_w_0())
                .into_any_element();
        }
        column.into_any_element()
    }

    /// A coarse per-`LineKind` row-height estimate, for [`Editor::render_window`]'s windowing
    /// only (never real layout): matches the `.line_height(relative(N))` each `render_line` arm
    /// actually uses closely enough that the window rarely needs its overdraw margin to cover
    /// the difference.
    fn line_height_estimate(&self, kind: LineKind) -> Pixels {
        let theme = &self.theme;
        match kind {
            LineKind::Heading(level) => theme.heading_sizes[(level.clamp(1, 6) - 1) as usize] * 1.3,
            LineKind::Code | LineKind::Html => theme.code_size * 1.45,
            _ => theme.text_size * 1.6,
        }
    }

    /// Local images in `line` (visible range) of a rendered block: their file, the source offset
    /// a click puts the caret at, and their visible range.
    #[cfg(test)]
    pub(crate) fn line_images(
        &self,
        ir: &tachyon_md::BlockIr,
        line: &Range<usize>,
        block_start: usize,
    ) -> Vec<(PathBuf, usize, Range<usize>)> {
        self.line_images_aligned(ir, line, block_start)
            .into_iter()
            .map(|(path, _, offset, range)| (path, offset, range))
            .collect()
    }

    fn line_images_aligned(
        &self,
        ir: &tachyon_md::BlockIr,
        line: &Range<usize>,
        block_start: usize,
    ) -> Vec<(PathBuf, crate::media::ImageAlign, usize, Range<usize>)> {
        ir.links
            .iter()
            .filter(|link| line.start <= link.visible.start && link.visible.end <= line.end)
            .filter(|link| {
                ir.runs.iter().any(|run| {
                    run.style.contains(tachyon_md::Style::IMAGE)
                        && ((run.range.start <= link.visible.start
                            && link.visible.start < run.range.end)
                            || (link.visible.is_empty() && run.range == link.visible))
                })
            })
            .filter_map(|link| {
                let path = crate::links::image_path(&link.dest, self.file.as_deref())?;
                let align = crate::media::ImageAlign::from_dest(&link.dest);
                let offset = block_start + ir.visible_to_source(link.visible.start);
                Some((path, align, offset, link.visible.clone()))
            })
            .collect()
    }

    /// An image, scaled down to fit the column; loaded and decoded off the UI thread by GPUI. A
    /// click edits its Markdown.
    fn render_image(
        &self,
        path: PathBuf,
        align: crate::media::ImageAlign,
        offset: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let editor = cx.entity();
        let missing = path.display().to_string();
        let muted = theme.text.muted;
        let row = div().w_full().py_1().flex();
        let row = match align {
            crate::media::ImageAlign::Left => row.justify_start(),
            crate::media::ImageAlign::Center => row.justify_center(),
            crate::media::ImageAlign::Right => row.justify_end(),
        };
        row.child(
            img(path)
                .max_w_full()
                .max_h(theme.scaled(px(480.)))
                .object_fit(ObjectFit::ScaleDown)
                .with_fallback(move || {
                    div()
                        .text_color(muted)
                        .child(format!("image not found: {missing}"))
                        .into_any_element()
                }),
        )
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.mouse_down(offset, event.modifiers, event.click_count, window, cx)
            });
            cx.stop_propagation();
        })
        .into_any_element()
    }

    fn render_line(
        &mut self,
        line: &LineInfo,
        visible: Range<usize>,
        parsed: &Arc<ParsedBlock>,
        block_start: usize,
        marks: &[Mark],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let border_subtle = self.theme.border.subtle;
        let surface_code = self.theme.surface.code;
        let content: AnyElement = match line.kind {
            LineKind::Rule => div().w_full().h(px(1.)).my_3().bg(border_subtle).into_any_element(),
            LineKind::TableRow { header } => {
                // Each cell draws only its right and bottom edges, and the row its left edge (the
                // header row, always first, also its top): neighboring cells used to draw two
                // lines side by side, a double-width grid next to 1 px card and field borders.
                let mut row = div().flex().w_full().border_l_1().border_color(border_subtle);
                if header {
                    row = row.border_t_1();
                }
                let mut cell_start = visible.start;
                let text = &parsed.ir.text[visible.clone()];
                let aligns = parsed.ir.table_alignments(line.leaf);
                for (col_idx, cell) in text.split('\t').enumerate() {
                    let range = cell_start..cell_start + cell.len();
                    let rendered_cell =
                        self.rendered_text(range.clone(), parsed, block_start, marks, cx);
                    let mut cell_el = div()
                        .flex_1()
                        .min_w_0()
                        .px_2()
                        .border_r_1()
                        .border_b_1()
                        .border_color(border_subtle)
                        .child(rendered_cell);
                    match aligns.get(col_idx).copied().unwrap_or(tachyon_md::Alignment::None) {
                        tachyon_md::Alignment::Center => {
                            cell_el = cell_el.flex().justify_center().text_center();
                        }
                        tachyon_md::Alignment::Right => {
                            cell_el = cell_el.flex().justify_end().text_right();
                        }
                        _ => {}
                    }
                    if header {
                        cell_el = cell_el.font_weight(FontWeight::BOLD).bg(surface_code);
                    }
                    row = row.child(cell_el);
                    cell_start = range.end + 1;
                }
                row.into_any_element()
            }
            kind => {
                let rendered_el = self.rendered_text(visible, parsed, block_start, marks, cx);
                let theme = &self.theme;
                let mut el = div().flex_1().min_w_0().child(rendered_el);
                match kind {
                    LineKind::Heading(level) => {
                        let size = theme.heading_sizes[(level.clamp(1, 6) - 1) as usize];
                        el = el
                            .text_size(size)
                            .font_weight(FontWeight::BOLD)
                            .line_height(relative(1.3));
                    }
                    LineKind::Code => {
                        el = el
                            .font_family(theme.code_font.clone())
                            .text_size(theme.code_size)
                            .line_height(relative(1.45))
                            .bg(theme.surface.code)
                            .px_3();
                    }
                    LineKind::Html => {
                        el = el
                            .font_family(theme.code_font.clone())
                            .text_size(theme.code_size)
                            .text_color(theme.text.muted);
                    }
                    _ => {}
                }
                el.into_any_element()
            }
        };

        let theme = &self.theme;
        let mut row = div().flex().w_full().min_w_0();
        let depth = line.indent.saturating_sub(u8::from(line.marker.is_some()));
        if depth > 0 {
            row = row.pl(theme.scaled(px(INDENT * f32::from(depth))));
        }
        if let Some(marker) = line.marker {
            // A task box toggles on click: the source offset is the item's leaf start (its line
            // start), from which the toggle finds the box.
            let leaf_start = parsed.ir.leaves.get(line.leaf).map(|leaf| block_start + leaf.start);
            row = row.child(self.marker(marker, line.indent, leaf_start, line.leaf, cx));
        }
        if line.quote > 0 && matches!(parsed.kind, BlockKind::List { .. }) {
            let mut quoted = div().w_full().text_color(theme.text.muted).child(content);
            for _ in 0..line.quote {
                quoted = div()
                    .w_full()
                    .border_l_2()
                    .border_color(theme.border.subtle)
                    .pl(theme.scaled(px(12.)))
                    .child(quoted);
            }
            return row.child(quoted.flex_1().min_w_0()).into_any_element();
        }
        row = row.child(content);
        if line.quote > 0 {
            let mut quoted = row.text_color(theme.text.muted);
            for _ in 0..line.quote {
                quoted = div()
                    .w_full()
                    .border_l_2()
                    .border_color(theme.border.subtle)
                    .pl(theme.scaled(px(12.)))
                    .child(quoted);
            }
            return quoted.into_any_element();
        }
        row.into_any_element()
    }

    fn marker(
        &self,
        marker: Marker,
        indent: u8,
        task_at: Option<usize>,
        leaf: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let el = div().w(theme.scaled(px(INDENT))).flex_none().text_color(theme.text.muted);
        match marker {
            Marker::Bullet => {
                let glyph = match indent {
                    0 | 1 => "\u{2022}",
                    2 => "\u{25e6}",
                    3 => "\u{25aa}",
                    _ => "\u{25ab}",
                };
                el.child(glyph).into_any_element()
            }
            Marker::Ordered(n) => el.child(SharedString::from(format!("{n}."))).into_any_element(),
            Marker::Task { checked } => {
                let editor = cx.entity();
                let boxed = div()
                    .id(("task", task_at.unwrap_or(leaf)))
                    .debug_selector(|| format!("task-box-{}", task_at.unwrap_or(leaf)))
                    .size(theme.scaled(px(13.)))
                    .rounded(theme.radius_small)
                    .border_1()
                    .border_color(theme.border.control)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(theme.scaled(px(11.)))
                    .line_height(theme.scaled(px(11.)))
                    .when(checked, |d| {
                        d.bg(theme.accent).text_color(theme.text.on_accent).child("✓")
                    });
                let boxed = match task_at {
                    Some(at) => boxed.cursor_pointer().on_mouse_down(
                        MouseButton::Left,
                        move |_: &MouseDownEvent, _, cx| {
                            // Toggling is not a caret move or a drag start: nothing below, the
                            // text or the margin, should see this press.
                            editor.update(cx, |editor, cx| editor.toggle_task_at(at, cx));
                            cx.stop_propagation();
                        },
                    ),
                    None => boxed,
                };
                el.flex().items_center().child(boxed).into_any_element()
            }
        }
    }

    /// Rendered text for `visible` (a range of the block's IR text) with
    /// inline styles, selection and click handling.
    fn rendered_text(
        &mut self,
        visible: Range<usize>,
        parsed: &Arc<ParsedBlock>,
        block_start: usize,
        marks: &[Mark],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ir = &parsed.ir;
        let text = &ir.text[visible.clone()];
        let has_inline_math = ir.runs.iter().any(|run| {
            run.style.contains(tachyon_md::Style::MATH)
                && !run.style.contains(tachyon_md::Style::DISPLAY_MATH)
                && !run.style.contains(tachyon_md::Style::CODE)
                && run.range.start < visible.end
                && run.range.end > visible.start
        });
        if has_inline_math && !text.is_empty() {
            let mut math_spans: Vec<(usize, usize)> = Vec::new();
            let mut cursor = visible.start;
            for run in &ir.runs {
                if !run.style.contains(tachyon_md::Style::MATH)
                    || run.style.contains(tachyon_md::Style::DISPLAY_MATH)
                    || run.style.contains(tachyon_md::Style::CODE)
                {
                    continue;
                }
                let s = run.range.start.max(visible.start);
                let e = run.range.end.min(visible.end);
                if s >= e || s < cursor {
                    continue;
                }
                math_spans.push((s, e));
                cursor = e;
            }
            let mut row = div().w_full().min_w_0().flex().flex_row().flex_wrap().items_center();
            let mut seg_start = visible.start;
            let build_text_segment =
                |editor_theme: &Theme, seg: Range<usize>, cx: &mut Context<Self>| -> AnyElement {
                    let seg_text = &ir.text[seg.clone()];
                    let mut seg_hl: Vec<(Range<usize>, HighlightStyle)> = ir
                        .runs
                        .iter()
                        .filter_map(|run| {
                            let s = run.range.start.max(seg.start);
                            let e = run.range.end.min(seg.end);
                            (s < e).then(|| {
                                (s - seg.start..e - seg.start, editor_theme.highlight(run.style))
                            })
                        })
                        .collect();
                    for (mark, style) in marks {
                        let s = mark.start.max(seg.start);
                        let e = mark.end.min(seg.end);
                        if s < e {
                            seg_hl = overlay(seg_hl, s - seg.start..e - seg.start, *style);
                        }
                    }
                    let styled = StyledText::new(seg_text.to_owned()).with_highlights(seg_hl);
                    let layout = styled.layout().clone();
                    let target = TextTarget::Rendered {
                        block_start,
                        visible_base: seg.start,
                        parsed: Arc::clone(parsed),
                    };
                    with_mouse(
                        div().min_w_0().max_w_full().cursor_text().child(styled),
                        layout,
                        target,
                        cx,
                    )
                    .into_any_element()
                };
            for (s, e) in math_spans {
                if seg_start < s {
                    for tok in inline_wrap_tokens(&ir.text[seg_start..s], seg_start) {
                        row = row.child(build_text_segment(&self.theme, tok, cx));
                    }
                }
                let latex = &ir.text[s..e];
                let svg = self.math_svg(latex, cx);
                let click_offset = block_start + ir.visible_to_source(s);
                row = row.child(crate::math::render_inline_math(
                    latex,
                    svg,
                    &self.theme,
                    click_offset,
                    cx,
                ));
                seg_start = e;
            }
            if seg_start < visible.end {
                for tok in inline_wrap_tokens(&ir.text[seg_start..visible.end], seg_start) {
                    row = row.child(build_text_segment(&self.theme, tok, cx));
                }
            }
            return row.into_any_element();
        }
        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = ir
            .runs
            .iter()
            .filter_map(|run| {
                let start = run.range.start.max(visible.start);
                let end = run.range.end.min(visible.end);
                (start < end).then(|| {
                    (start - visible.start..end - visible.start, self.theme.highlight(run.style))
                })
            })
            .collect();
        for (mark, style) in marks {
            let start = mark.start.max(visible.start);
            let end = mark.end.min(visible.end);
            if start < end {
                highlights =
                    overlay(highlights, start - visible.start..end - visible.start, *style);
            }
        }
        // An empty line still needs a line box to be visible and clickable.
        let shown = if text.is_empty() { " ".to_owned() } else { text.to_owned() };
        let styled = StyledText::new(shown).with_highlights(highlights);
        let layout = styled.layout().clone();
        let target = TextTarget::Rendered {
            block_start,
            visible_base: visible.start,
            parsed: Arc::clone(parsed),
        };
        with_mouse(div().cursor_text().child(styled), layout, target, cx).into_any_element()
    }
}

/// A find-bar or picker field: a bordered box (`border.focus` while it receives typing,
/// `border.control` otherwise) that fills its reserved width (the caller sizes that container;
/// `find_bar`'s wrappers use a capped width, the picker's uses `flex_1`), so it neither grows
/// with the query nor changes width when Tab moves focus between differently-sized fields. It
/// has a steady caret painted as a 2 px quad, full line height, after the text, never a glyph, so
/// ClearType's subpixel anti-aliasing on a caret character cannot tint it (a fringe seen on
/// Windows). The height is fixed to one text line so the border never changes it, and an empty
/// active field still reserves a line box for the caret.
/// Splits a prose segment adjacent to inline math into short inline-wrappable token ranges
/// (absolute byte ranges in `ir.text`) so `flex_row().flex_wrap()` flows text and inline math
/// SVGs on the same visual line without forcing a line break before/after `$...$`.
pub(crate) fn inline_wrap_tokens(text: &str, base: usize) -> Vec<Range<usize>> {
    if text.is_empty() {
        return Vec::new();
    }
    let is_opening = |c: char| {
        matches!(c, '(' | '[' | '{' | '（' | '【' | '《' | '「' | '『' | '“' | '‘')
    };
    let is_closing = |c: char| {
        matches!(
            c,
            ')' | ']'
                | '}'
                | ','
                | '.'
                | ';'
                | ':'
                | '!'
                | '?'
                | '）'
                | '】'
                | '》'
                | '」'
                | '』'
                | '”'
                | '’'
                | '，'
                | '。'
                | '、'
                | '；'
                | '：'
                | '！'
                | '？'
                | '—'
                | '…'
        )
    };
    let is_wide = |c: char| !c.is_ascii() && !is_opening(c) && !is_closing(c);
    let min_bytes = if text.len() > 2048 { 24 } else { 1 };

    let mut out = Vec::new();
    let mut iter = text.char_indices().peekable();
    while let Some(&(start, first)) = iter.peek() {
        let mut end = start;
        if first.is_whitespace() {
            while let Some(&(i, c)) = iter.peek() {
                if !c.is_whitespace() {
                    break;
                }
                end = i + c.len_utf8();
                iter.next();
            }
            out.push(base + start..base + end);
            continue;
        }
        while let Some(&(i, c)) = iter.peek() {
            if !is_opening(c) {
                break;
            }
            end = i + c.len_utf8();
            iter.next();
        }
        if let Some(&(i, c)) = iter.peek() {
            if is_wide(c) {
                end = i + c.len_utf8();
                iter.next();
                while end - start < min_bytes {
                    let Some(&(j, next_c)) = iter.peek() else { break };
                    if next_c.is_whitespace() || is_opening(next_c) {
                        break;
                    }
                    end = j + next_c.len_utf8();
                    iter.next();
                }
            } else if !c.is_whitespace() {
                while let Some(&(j, next_c)) = iter.peek() {
                    if next_c.is_whitespace() || is_wide(next_c) || is_opening(next_c) {
                        break;
                    }
                    end = j + next_c.len_utf8();
                    iter.next();
                }
            }
        }
        while let Some(&(i, c)) = iter.peek() {
            if !is_closing(c) {
                break;
            }
            end = i + c.len_utf8();
            iter.next();
        }
        while let Some(&(i, c)) = iter.peek() {
            if !c.is_whitespace() {
                break;
            }
            end = i + c.len_utf8();
            iter.next();
        }
        if end > start {
            out.push(base + start..base + end);
        } else if let Some((i, c)) = iter.next() {
            out.push(base + i..base + i + c.len_utf8());
        }
    }
    out
}

fn field_at(theme: &Theme, text: &str, cursor: usize, active: bool) -> AnyElement {
    let border = if active { theme.border.focus } else { theme.border.control };
    let el = div()
        .w_full()
        .h(theme.text_size * 1.6)
        .flex()
        .items_center()
        .px_1()
        .overflow_hidden()
        .rounded(theme.radius_small)
        .border_1()
        .border_color(border);
    if !active {
        return el.child(text.to_owned()).into_any_element();
    }
    let shown = if text.is_empty() { " ".to_owned() } else { text.to_owned() };
    let styled = StyledText::new(shown);
    let layout = styled.layout().clone();
    let caret_index = cursor.min(text.len());
    let cursor_color = theme.editing.caret;
    el.relative()
        .child(styled)
        .child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    if let Some(position) = layout.position_for_index(caret_index) {
                        let caret = fill(
                            gpui::Bounds::new(position, size(px(2.), layout.line_height())),
                            cursor_color,
                        );
                        window.paint_quad(caret);
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .into_any_element()
}

/// Horizontal padding of the active block's card: raw text sits this much to
/// the right of the same text rendered.
pub(crate) const RAW_INSET: Pixels = px(8.);

/// Finds the matching bracket `(`, `)`, `[`, `]`, `{`, `}` for the character at or immediately
/// before `head` in `rope` (bounded to 64 KiB so it never stalls a frame on huge files).
pub(crate) fn find_matching_bracket(rope: &ropey::Rope, head: usize) -> Option<(usize, usize)> {
    const MAX_SCAN: usize = 64 * 1024;
    let len = rope.len_bytes();
    let probe = |off: usize| -> Option<(usize, u8)> {
        if off >= len {
            return None;
        }
        let b = rope.byte(off);
        matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}').then_some((off, b))
    };
    let (start, ch) = probe(head).or_else(|| head.checked_sub(1).and_then(probe))?;
    let (partner, forward) = match ch {
        b'(' => (b')', true),
        b'[' => (b']', true),
        b'{' => (b'}', true),
        b')' => (b'(', false),
        b']' => (b'[', false),
        b'}' => (b'{', false),
        _ => return None,
    };
    let mut depth = 0usize;
    if forward {
        let end = (start + MAX_SCAN).min(len);
        for off in start..end {
            let b = rope.byte(off);
            if b == ch {
                depth += 1;
            } else if b == partner {
                depth -= 1;
                if depth == 0 {
                    return Some((start, off));
                }
            }
        }
    } else {
        let min = start.saturating_sub(MAX_SCAN);
        for off in (min..=start).rev() {
            let b = rope.byte(off);
            if b == ch {
                depth += 1;
            } else if b == partner {
                depth -= 1;
                if depth == 0 {
                    return Some((start, off));
                }
            }
        }
    }
    None
}

/// A highlight over an absolute source range (find match, selection).
pub(crate) type Mark = (Range<usize>, HighlightStyle);

/// Space kept between an overlay (find bar, picker, prompt) and each window edge.
pub(crate) const OVERLAY_MARGIN: Pixels = px(8.);

/// GPUI's default rem size, the 100 % zoom reference.
const BASE_REM_SIZE: Pixels = px(16.);

/// Attaches click and drag-select handlers mapping pointer positions in
/// `layout` to document offsets through `target`.
fn with_mouse(
    el: gpui::Div,
    layout: TextLayout,
    target: TextTarget,
    cx: &mut Context<Editor>,
) -> gpui::Div {
    let editor: Entity<Editor> = cx.entity();
    let (down_layout, down_target, down_editor) = (layout.clone(), target.clone(), editor.clone());
    el.on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
        let (Ok(index) | Err(index)) = down_layout.index_for_position(event.position);
        let index = index.min(down_layout.len());
        let offset = down_target.offset(index);
        down_editor.update(cx, |editor, cx| {
            editor.press_position = Some(event.position);
            editor.mouse_down(offset, event.modifiers, event.click_count, window, cx)
        });
        cx.stop_propagation();
    })
    .on_mouse_move(move |event: &MouseMoveEvent, _window, cx| {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let (Ok(index) | Err(index)) = layout.index_for_position(event.position);
        let offset = target.offset(index.min(layout.len()));
        editor.update(cx, |editor, cx| editor.mouse_drag(offset, cx));
    })
}

/// `range ∩ block`, relative to `base`, clamped to `len`.
fn intersect(
    range: &Range<usize>,
    block: &Range<usize>,
    base: usize,
    len: usize,
) -> Option<Range<usize>> {
    let start = range.start.max(block.start);
    let end = range.end.min(block.end);
    (start < end).then(|| (start - base).min(len)..(end - base).min(len)).filter(|r| !r.is_empty())
}

/// Adds `style` over `range` on top of existing non-overlapping highlights.
fn overlay(
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    range: Range<usize>,
    style: HighlightStyle,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out = Vec::with_capacity(highlights.len() + 2);
    let mut cursor = range.start;
    for (r, h) in highlights {
        if r.end <= range.start || r.start >= range.end {
            out.push((r, h));
            continue;
        }
        if r.start < range.start {
            out.push((r.start..range.start, h));
        }
        if cursor < r.start.max(range.start) {
            out.push((cursor..r.start.max(range.start), style));
        }
        let inner = r.start.max(range.start)..r.end.min(range.end);
        out.push((inner.clone(), h.highlight(style)));
        cursor = inner.end;
        if r.end > range.end {
            out.push((range.end..r.end, h));
        }
    }
    if cursor < range.end {
        out.push((cursor..range.end, style));
    }
    out.sort_by_key(|(r, _)| r.start);
    out
}

/// Trims trailing newlines from a raw segment before painting:
/// - On the final block (`last_block`), all trailing `\n`s are kept so the active editing box
///   contains every character in the tail of the document (making accumulated blank lines visible).
/// - On non-final segments (`!last_block`), the single block-terminating `\n` is always stripped so
///   drawing it does not add a phantom empty line.
/// - When `trim_block_separator` is true (the end of an active non-final Markdown block), any
///   additional trailing `\n`s strictly past `keep_end` (the caret / selection / IME end) are also
///   stripped so clicking a middle block does not show an extra blank line below its content, while
///   pressing Enter or moving onto a blank line still keeps the line the caret sits on.
fn trim_raw_segment_newlines(
    source: &str,
    base: usize,
    last_block: bool,
    trim_block_separator: bool,
    keep_end: usize,
) -> &str {
    let max_end =
        if !last_block && source.ends_with('\n') { source.len() - 1 } else { source.len() };
    if !trim_block_separator || last_block {
        return &source[..max_end];
    }
    let min_keep = keep_end.saturating_sub(base).min(max_end);
    let mut end = max_end;
    while end > min_keep && source.as_bytes()[end - 1] == b'\n' {
        end -= 1;
    }
    &source[..end]
}

/// Whether a vertical paragraph gap should separate two consecutive rendered lines inside a
/// container block (blockquote, list, footnote): true between distinct leaves separated by a blank
/// line (distinguishing paragraph breaks from hard line breaks), while keeping tight list items
/// compact.
fn needs_leaf_gap(ir: &tachyon_md::BlockIr, prev: &LineInfo, line: &LineInfo) -> bool {
    if prev.leaf == line.leaf {
        return false;
    }
    let has_blank_between = ir
        .leaves
        .get(prev.leaf)
        .zip(ir.leaves.get(line.leaf))
        .is_some_and(|(a, b)| a.end < b.start);
    if has_blank_between {
        return true;
    }
    line.marker.is_none() && (prev.kind != line.kind || line.quote != prev.quote)
}

#[cfg(test)]
mod tests {
    use super::{needs_leaf_gap, trim_raw_segment_newlines};

    #[test]
    fn leaf_gap_distinguishes_paragraph_breaks_from_hard_breaks_in_containers() {
        let parse = |src: &str| {
            let defs = tachyon_md::DefTable::default();
            tachyon_md::parse(src, &defs, tachyon_md::SoftBreaks::Space)
        };
        // Blockquote paragraph break (`> p1\n>\n> p2`): gets a paragraph gap.
        let quote_para = parse("> p1\n>\n> p2\n");
        let ir = &quote_para[0].ir;
        assert_eq!(ir.lines.len(), 2);
        assert!(needs_leaf_gap(ir, &ir.lines[0], &ir.lines[1]));

        // Blockquote hard break (`> l1  \n> l2`): stays tight within the same leaf.
        let quote_br = parse("> l1  \n> l2\n");
        let ir = &quote_br[0].ir;
        assert_eq!(ir.lines.len(), 2);
        assert!(!needs_leaf_gap(ir, &ir.lines[0], &ir.lines[1]));

        // Tight list (`- a\n- b`): stays compact; loose list (`- a\n\n- b`): gets a gap.
        let tight = parse("- a\n- b\n");
        assert!(!needs_leaf_gap(&tight[0].ir, &tight[0].ir.lines[0], &tight[0].ir.lines[1]));
        let loose = parse("- a\n\n- b\n");
        assert!(needs_leaf_gap(&loose[0].ir, &loose[0].ir.lines[0], &loose[0].ir.lines[1]));
    }

    #[test]
    fn raw_markdown_block_hides_trailing_separator_lines_unless_caret_is_on_them() {
        // Non-final block with a blank-line separator (`# Title\n\n`).
        assert_eq!(trim_raw_segment_newlines("# Title\n\n", 0, false, true, 3), "# Title");
        assert_eq!(trim_raw_segment_newlines("# Title\n\n", 0, false, true, 7), "# Title");
        // Caret moved onto the blank line (offset 8): keep that line so the caret renders.
        assert_eq!(trim_raw_segment_newlines("# Title\n\n", 0, false, true, 8), "# Title\n");

        // Final block keeps all trailing newlines so the active editing box shows every character
        // including accumulated blank lines at EOF, even while the caret is earlier in the block.
        assert_eq!(trim_raw_segment_newlines("Body\n", 9, true, true, 11), "Body\n");
        assert_eq!(trim_raw_segment_newlines("Body\n\n\n", 9, true, true, 11), "Body\n\n\n");
        assert_eq!(trim_raw_segment_newlines("Body\n", 9, true, true, 14), "Body\n");

        // Plain mode or interior split segment: preserve blank lines, only drop non-final `\n`.
        assert_eq!(trim_raw_segment_newlines("a\n\n", 0, false, false, 0), "a\n");
        assert_eq!(trim_raw_segment_newlines("a\n", 0, true, false, 0), "a\n");
    }
}
