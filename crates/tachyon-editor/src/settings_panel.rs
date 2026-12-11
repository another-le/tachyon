//! Visual Settings panel (`Ctrl+,`/`Cmd+,`, or the bottom-left `⚙ 设置` button): a 6-module
//! Chinese modal organizing all preferences, actions, and customizable keyboard shortcuts.
//! Nothing here runs until the panel opens, and its state is dropped when it closes.

use gpui::{
    AnyElement, Context, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    PromptLevel, ScrollHandle, ScrollWheelEvent, Size, Window, canvas, div, point, prelude::*, px,
    rgba,
};

use crate::editor::{
    CUSTOMIZABLE_SHORTCUTS, Editor, OpenPreferences, format_binding_display,
    keystroke_to_binding_str,
};
use crate::settings::{
    ContentWidth, ScrollbarMode, Settings, ThemeChoice, apply_setting, apply_setting_key,
    remove_setting_key, reset_settings, reset_shortcuts,
};

/// The 6 modules of the Settings panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    Appearance,
    Editor,
    Files,
    Notes,
    Shortcuts,
    System,
}

impl SettingsTab {
    const ALL: [SettingsTab; 6] = [
        SettingsTab::Appearance,
        SettingsTab::Editor,
        SettingsTab::Files,
        SettingsTab::Notes,
        SettingsTab::Shortcuts,
        SettingsTab::System,
    ];

    fn label(self) -> &'static str {
        match self {
            SettingsTab::Appearance => "外观与布局",
            SettingsTab::Editor => "编辑与 Markdown",
            SettingsTab::Files => "文件与会话",
            SettingsTab::Notes => "便签",
            SettingsTab::Shortcuts => "快捷键",
            SettingsTab::System => "系统与关于",
        }
    }
}

/// Inline text input state when editing a free-form setting value (`zoom`, `content_width`, etc.).
#[derive(Clone, Debug)]
pub(crate) struct ValueEditState {
    pub(crate) key: &'static str,
    pub(crate) value: String,
    pub(crate) error: Option<String>,
}

/// Live state of the open Settings panel; `None` on `Editor` while closed.
#[derive(Clone)]
pub(crate) struct SettingsPanelState {
    pub(crate) tab: SettingsTab,
    pub(crate) editing: Option<ValueEditState>,
    /// Action ID currently listening for a keystroke in the Shortcuts tab.
    pub(crate) recording_shortcut: Option<&'static str>,
    pub(crate) shortcut_error: Option<String>,
    /// Independent scroll state for the right-hand settings body and its draggable thumb.
    pub(crate) scroll: ScrollHandle,
    pub(crate) scrollbar_dragging: bool,
    pub(crate) scrollbar_drag_offset: Pixels,
}

impl SettingsPanelState {
    pub(crate) fn new() -> Self {
        Self {
            tab: SettingsTab::Appearance,
            editing: None,
            recording_shortcut: None,
            shortcut_error: None,
            scroll: ScrollHandle::new(),
            scrollbar_dragging: false,
            scrollbar_drag_offset: px(0.),
        }
    }
}

/// Quotes a typed setting value for `settings.toml` unless it is a number, bool, or already quoted.
fn as_file_value(typed: &str) -> String {
    let typed = typed.trim();
    let bare = typed.parse::<f32>().is_ok() || typed == "true" || typed == "false";
    if bare || (typed.len() >= 2 && typed.starts_with('"') && typed.ends_with('"')) {
        typed.to_owned()
    } else {
        format!("\"{typed}\"")
    }
}

impl Editor {
    /// `Ctrl+,`/`Cmd+,` or the bottom-left Settings button: opens (or closes) the Settings panel.
    pub(crate) fn open_preferences(
        &mut self,
        _: &OpenPreferences,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_panel.is_some() {
            self.settings_panel = None;
        } else {
            self.find = None;
            self.picker = None;
            self.settings_panel = Some(SettingsPanelState::new());
        }
        cx.notify();
    }

    /// Closes the Settings panel (if open).
    pub(crate) fn close_settings_panel(&mut self, cx: &mut Context<Self>) {
        if self.settings_panel.take().is_some() {
            cx.notify();
        }
    }

    fn settings_scrollbar_drag_started(&mut self, pointer_y: Pixels, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.settings_panel else { return };
        let bounds = panel.scroll.bounds();
        let viewport_h = bounds.size.height.as_f32();
        let max_y = panel.scroll.max_offset().y.as_f32();
        if max_y <= 1. || viewport_h <= 0. {
            return;
        }
        let scroll_y = (-panel.scroll.offset().y.as_f32()).max(0.);
        let Some((thumb_y, thumb_h)) =
            crate::scrollbar::thumb_geom(viewport_h, viewport_h + max_y, scroll_y)
        else {
            return;
        };
        let thumb_top = bounds.origin.y.as_f32() + thumb_y;
        panel.scrollbar_drag_offset =
            px(crate::scrollbar::grab_offset(pointer_y.as_f32(), thumb_top, thumb_h));
        panel.scrollbar_dragging = true;
        self.settings_scrollbar_drag_to(pointer_y, cx);
    }

    fn settings_scrollbar_drag_to(&mut self, pointer_y: Pixels, cx: &mut Context<Self>) {
        let Some(panel) = &self.settings_panel else { return };
        let bounds = panel.scroll.bounds();
        let viewport_h = bounds.size.height.as_f32();
        let max_y = panel.scroll.max_offset().y.as_f32();
        if max_y <= 1. || viewport_h <= 0. {
            return;
        }
        let scroll_y = (-panel.scroll.offset().y.as_f32()).max(0.);
        let Some((_, thumb_h)) =
            crate::scrollbar::thumb_geom(viewport_h, viewport_h + max_y, scroll_y)
        else {
            return;
        };
        let track = (viewport_h - thumb_h).max(1.);
        let rel = (pointer_y - bounds.origin.y - panel.scrollbar_drag_offset)
            .as_f32()
            .clamp(0., track);
        let new_scroll = (rel / track) * max_y;
        panel.scroll.set_offset(point(px(0.), px(-new_scroll)));
        cx.notify();
    }

    pub(crate) fn settings_scrollbar_drag_ended(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = &mut self.settings_panel
            && panel.scrollbar_dragging
        {
            panel.scrollbar_dragging = false;
            cx.notify();
        }
    }

    /// Whether the Settings panel is currently listening for a new shortcut keystroke.
    pub(crate) fn is_recording_shortcut(&self) -> bool {
        self.settings_panel.as_ref().is_some_and(|p| p.recording_shortcut.is_some())
    }

    /// Captures one keystroke while recording a custom shortcut. `Escape` cancels recording;
    /// bare modifier presses are ignored; any valid keystroke binds immediately and persists.
    pub(crate) fn record_shortcut_keystroke(
        &mut self,
        keystroke: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) {
        let Some(action_id) = self.settings_panel.as_ref().and_then(|p| p.recording_shortcut)
        else {
            return;
        };
        if keystroke.key == "escape"
            && !keystroke.modifiers.control
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.shift
            && !keystroke.modifiers.platform
        {
            if let Some(panel) = &mut self.settings_panel {
                panel.recording_shortcut = None;
                panel.shortcut_error = None;
            }
            cx.notify();
            return;
        }
        let Some(binding) = keystroke_to_binding_str(keystroke) else {
            return;
        };
        let key = format!("shortcut.{action_id}");
        let file_val = format!("\"{binding}\"");
        let id_owned = action_id.to_owned();
        let binding_owned = binding.clone();
        apply_setting_key(cx, key, file_val, move |settings| {
            settings.shortcuts.insert(id_owned, binding_owned);
        });
        if let Some(panel) = &mut self.settings_panel {
            panel.recording_shortcut = None;
            panel.shortcut_error = None;
        }
        cx.notify();
    }

    /// Appends typed text when editing an inline value field inside the Settings panel.
    pub(crate) fn settings_panel_input(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(edit) = self.settings_panel.as_mut().and_then(|p| p.editing.as_mut()) {
            edit.value.push_str(text);
            edit.error = None;
            cx.notify();
        }
    }

    /// Deletes one character when editing an inline value field inside the Settings panel.
    pub(crate) fn settings_panel_backspace(&mut self, cx: &mut Context<Self>) {
        if let Some(edit) = self.settings_panel.as_mut().and_then(|p| p.editing.as_mut()) {
            edit.value.pop();
            edit.error = None;
            cx.notify();
        }
    }

    /// Commits the inline value field (`Enter` or clicking `确定`).
    pub(crate) fn commit_settings_panel_edit(&mut self, cx: &mut Context<Self>) {
        let Some((key, raw)) = self
            .settings_panel
            .as_ref()
            .and_then(|p| p.editing.as_ref())
            .map(|e| (e.key, e.value.clone()))
        else {
            return;
        };
        let file_val = as_file_value(&raw);
        let mut probe = cx.try_global::<Settings>().cloned().unwrap_or_default();
        match probe.set(key, &file_val) {
            Ok(()) => {
                let owned = file_val.clone();
                apply_setting(cx, key, file_val, move |settings| {
                    let _ = settings.set(key, &owned);
                });
                if let Some(panel) = &mut self.settings_panel {
                    panel.editing = None;
                }
                cx.notify();
            }
            Err(problem) => {
                if let Some(edit) = self.settings_panel.as_mut().and_then(|p| p.editing.as_mut()) {
                    edit.error = Some(problem);
                }
                cx.notify();
            }
        }
    }

    /// `Escape` while the Settings panel is open: cancels shortcut recording, cancels inline
    /// editing, or closes the panel.
    pub(crate) fn cancel_settings_panel(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(panel) = &mut self.settings_panel else { return false };
        if panel.recording_shortcut.take().is_some() {
            panel.shortcut_error = None;
            cx.notify();
            return true;
        }
        if panel.editing.take().is_some() {
            cx.notify();
            return true;
        }
        self.settings_panel = None;
        cx.notify();
        true
    }

    /// Dispatches a GPUI action by name from the Settings panel (closing the panel first if
    /// `close_panel` is true).
    fn run_panel_action(
        &mut self,
        action_name: &'static str,
        close_panel: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if close_panel {
            self.settings_panel = None;
        }
        if let Ok(action) = cx.build_action(action_name, None) {
            window.dispatch_action(action, cx);
        }
        cx.notify();
    }

    /// Prompts before restoring all settings (and shortcuts) to defaults.
    pub(crate) fn confirm_reset_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            "恢复全部默认设置？",
            Some("当前配置文件将自动备份为 settings.toml.bak。"),
            &["恢复默认", "取消"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let reset = answer.await.ok() == Some(0);
            let _ = this.update(cx, |_editor, cx| {
                if reset {
                    reset_settings(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Compact top toolbar for common file, search, and Markdown actions, plus the Settings button.
    /// Absent in sticky notes (which have their own compact header).
    pub(crate) fn top_toolbar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.is_note() {
            return None;
        }
        let theme = &self.theme;
        let hover_bg = theme.surface.code;
        let primary = theme.text.primary;
        let muted = theme.text.muted;
        let accent = theme.accent;
        let on_accent = theme.text.on_accent;
        let radius = theme.radius_small;
        let font_sz = theme.scaled(px(12.));
        let is_plain = self.doc.mode() == tachyon_doc::DocMode::Plain;
        let is_locked = self.locked;
        let settings_open = self.settings_panel.is_some();

        let btn = |id: &'static str,
                   label: &'static str,
                   active: bool,
                   action: &'static str,
                   cx: &mut Context<Self>| {
            let ed = cx.entity();
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded(radius)
                .cursor_pointer()
                .text_size(font_sz)
                .when(active, |d| {
                    d.bg(accent).text_color(on_accent).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |d| {
                    d.text_color(muted).hover(move |s| s.bg(hover_bg).text_color(primary))
                })
                .child(label)
                .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    ed.update(cx, |editor, cx| editor.run_panel_action(action, false, window, cx));
                })
        };

        let sep = || div().w(px(1.)).h(px(14.)).mx_1().bg(theme.border.subtle);

        let left = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_0p5()
            .overflow_hidden()
            .child(btn("tb-new", "新建", false, "tachyon::NewWindow", cx))
            .child(btn("tb-open", "打开", false, "tachyon::Open", cx))
            .child(btn("tb-recent", "最近", false, "editor::OpenRecent", cx))
            .child(btn("tb-save", "保存", false, "editor::Save", cx))
            .child(btn("tb-save-as", "另存为", false, "editor::SaveAs", cx))
            .child(sep())
            .child(btn("tb-find", "查找", self.find.is_some(), "editor::Find", cx))
            .child(btn("tb-replace", "替换", false, "editor::Replace", cx))
            .child(sep())
            .child(btn("tb-table", "表格", false, "editor::InsertTable", cx))
            .child(btn("tb-html", "复制HTML", false, "editor::CopyAsHtml", cx))
            .child(btn("tb-source", "源码", is_plain, "editor::ToggleTextMode", cx))
            .child(btn("tb-view", "预览", is_locked, "editor::ToggleViewMode", cx));

        let right = div().flex_none().child(btn(
            "tb-settings",
            "\u{2699} 设置",
            settings_open,
            "editor::OpenPreferences",
            cx,
        ));

        Some(
            div()
                .id("top-toolbar")
                .w_full()
                .flex_none()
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
                .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                })
                .child(left)
                .child(right)
                .into_any_element(),
        )
    }

    /// Bottom-left floating button to open the outline sidebar when closed. Absent in sticky notes.
    pub(crate) fn corner_toolbar(
        &self,
        sidebar_width: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.is_note() || self.outline.is_some() {
            return None;
        }
        let theme = &self.theme;
        let hover_bg = theme.surface.code;
        let hover_fg = theme.text.primary;
        let editor_outline = cx.entity();
        Some(
            div()
                .id("outline-open-button")
                .absolute()
                .bottom_3()
                .left(sidebar_width + px(12.))
                .px_2()
                .py_1()
                .rounded(theme.radius_small)
                .bg(theme.surface.raised)
                .border_1()
                .border_color(theme.border.control)
                .text_size(theme.scaled(px(12.)))
                .text_color(theme.text.muted)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .child("\u{2630} Outline")
                .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    editor_outline.update(cx, |editor, cx| {
                        editor.toggle_outline(&crate::editor::ToggleOutline, window, cx);
                    });
                })
                .into_any_element(),
        )
    }

    /// Renders the centered Chinese 6-module Settings modal when open.
    pub(crate) fn settings_panel_overlay(
        &self,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = self.settings_panel.as_ref()?;
        let settings = cx.try_global::<Settings>().cloned().unwrap_or_default();
        let theme = &self.theme;
        let editor = cx.entity();
        let editor_close_bg = editor.clone();
        let editor_close_btn = editor.clone();

        let modal_w = px(880.).min((viewport.width - px(24.)).max(px(360.)));
        let modal_h = px(620.).min((viewport.height - px(32.)).max(px(300.)));
        let hover_bg = theme.surface.code;
        let hover_fg = theme.text.primary;

        let nav = SettingsTab::ALL.iter().fold(
            div()
                .w(px(156.))
                .flex_none()
                .h_full()
                .bg(theme.surface.canvas)
                .border_r_1()
                .border_color(theme.border.subtle)
                .p_2()
                .flex()
                .flex_col()
                .gap_1(),
            |col, &tab| {
                let active = panel.tab == tab;
                let ed = editor.clone();
                col.child(
                    div()
                        .id(("settings-tab", tab as usize))
                        .px_3()
                        .py_2()
                        .rounded(theme.radius_small)
                        .cursor_pointer()
                        .text_size(theme.scaled(px(13.)))
                        .when(active, |d| {
                            d.bg(theme.accent)
                                .text_color(theme.text.on_accent)
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!active, |d| {
                            d.text_color(theme.text.primary).hover(move |s| s.bg(hover_bg))
                        })
                        .child(tab.label())
                        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            ed.update(cx, |editor, cx| {
                                if let Some(p) = &mut editor.settings_panel {
                                    p.tab = tab;
                                    p.editing = None;
                                    p.recording_shortcut = None;
                                    p.shortcut_error = None;
                                    p.scrollbar_dragging = false;
                                    p.scroll.set_offset(point(px(0.), px(0.)));
                                }
                                cx.notify();
                            });
                        }),
                )
            },
        );

        let body_content = match panel.tab {
            SettingsTab::Appearance => self.render_appearance_tab(&settings, panel, cx),
            SettingsTab::Editor => self.render_editor_tab(&settings, cx),
            SettingsTab::Files => self.render_files_tab(&settings, cx),
            SettingsTab::Notes => self.render_notes_tab(&settings, panel, cx),
            SettingsTab::Shortcuts => self.render_shortcuts_tab(&settings, panel, cx),
            SettingsTab::System => self.render_system_tab(&settings, cx),
        };

        let header = div()
            .w_full()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(theme.border.subtle)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap_2()
                    .child(
                        div()
                            .text_size(theme.scaled(px(15.)))
                            .font_weight(FontWeight::BOLD)
                            .child("设置"),
                    )
                    .child(
                        div()
                            .text_size(theme.scaled(px(12.)))
                            .text_color(theme.text.muted)
                            .child(panel.tab.label()),
                    ),
            )
            .child(
                div()
                    .id("settings-close-btn")
                    .px_2()
                    .py_1()
                    .rounded(theme.radius_small)
                    .cursor_pointer()
                    .text_size(theme.scaled(px(13.)))
                    .text_color(theme.text.muted)
                    .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                    .child("\u{2715}")
                    .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        editor_close_btn.update(cx, |editor, cx| editor.close_settings_panel(cx));
                    }),
            );

        let scroll_handle = panel.scroll.clone();
        let scroll_bounds = scroll_handle.bounds();
        let viewport_h = scroll_bounds.size.height.as_f32();
        let max_y = scroll_handle.max_offset().y.as_f32();
        let scroll_y = (-scroll_handle.offset().y.as_f32()).max(0.);
        let scrollbar_dragging = panel.scrollbar_dragging;
        let ed_sb = editor.clone();
        let ed_sb_move = editor.clone();
        let thumb_color = if scrollbar_dragging { theme.accent } else { theme.border.control };
        let thumb_hover = theme.text.muted;
        let scrollbar_layer = (max_y > 1. && viewport_h > 0.)
            .then(|| crate::scrollbar::thumb_geom(viewport_h, viewport_h + max_y, scroll_y))
            .flatten()
            .map(|(thumb_y, thumb_h)| {
                div()
                    .id("settings-scrollbar")
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .w(px(12.))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        ed_sb.update(cx, |editor, cx| {
                            editor.settings_scrollbar_drag_started(event.position.y, cx);
                        });
                    })
                    .child(
                        div()
                            .absolute()
                            .right(px(3.))
                            .top(px(thumb_y))
                            .w(px(6.))
                            .h(px(thumb_h))
                            .rounded(px(3.))
                            .bg(thumb_color)
                            .hover(move |s| s.bg(thumb_hover)),
                    )
            });

        let drag_tracker = canvas(
            |_, _, _| (),
            move |_, _, window, _cx| {
                let ed_sb_move = ed_sb_move.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if !phase.bubble() || event.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    ed_sb_move.update(cx, |editor, cx| {
                        if editor.settings_panel.as_ref().is_some_and(|p| p.scrollbar_dragging) {
                            cx.stop_propagation();
                            editor.settings_scrollbar_drag_to(event.position.y, cx);
                        }
                    });
                });
            },
        )
        .absolute()
        .size_full();

        let modal = div()
            .id("settings-modal")
            .w(modal_w)
            .h(modal_h)
            .bg(theme.surface.raised)
            .text_color(theme.text.primary)
            .font_family(theme.text_font.clone())
            .border_1()
            .border_color(theme.border.control)
            .rounded(theme.radius_medium)
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Right, |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            })
            .child(header)
            .child(
                div().flex_1().min_h_0().w_full().flex().flex_row().child(nav).child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id("settings-panel-body")
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .w_full()
                                .h_full()
                                .overflow_y_scroll()
                                .track_scroll(&scroll_handle)
                                .p_4()
                                .pr_5()
                                .child(div().w_full().min_w_0().child(body_content)),
                        )
                        .children(scrollbar_layer),
                ),
            );

        Some(
            div()
                .id("settings-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(rgba(0x00000048))
                .flex()
                .items_center()
                .justify_center()
                .on_scroll_wheel(|_: &ScrollWheelEvent, _, cx| {
                    cx.stop_propagation();
                })
                .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    editor_close_bg.update(cx, |editor, cx| editor.close_settings_panel(cx));
                })
                .child(drag_tracker)
                .child(modal)
                .into_any_element(),
        )
    }

    fn section_title(&self, title: &'static str) -> AnyElement {
        div()
            .pt_1()
            .text_size(self.theme.scaled(px(11.)))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(self.theme.text.muted)
            .child(title)
            .into_any_element()
    }

    fn setting_row(
        &self,
        title: &'static str,
        desc: &'static str,
        control: AnyElement,
    ) -> AnyElement {
        div()
            .w_full()
            .py_2()
            .border_b_1()
            .border_color(self.theme.border.subtle)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(div().text_size(self.theme.scaled(px(13.))).child(title))
                    .child(
                        div()
                            .text_size(self.theme.scaled(px(11.)))
                            .text_color(self.theme.text.muted)
                            .child(desc),
                    ),
            )
            .child(div().flex_none().child(control))
            .into_any_element()
    }

    fn toggle_pill(
        &self,
        id: &'static str,
        on: bool,
        on_toggle: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let ed = cx.entity();
        let hover_bg = theme.surface.code;
        div()
            .id(id)
            .px_3()
            .py_1()
            .rounded(theme.radius_small)
            .border_1()
            .cursor_pointer()
            .text_size(theme.scaled(px(12.)))
            .when(on, |d| {
                d.bg(theme.accent)
                    .border_color(theme.accent)
                    .text_color(theme.text.on_accent)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!on, |d| {
                d.bg(theme.surface.canvas)
                    .border_color(theme.border.control)
                    .text_color(theme.text.muted)
                    .hover(move |s| s.bg(hover_bg))
            })
            .child(if on { "已开启" } else { "已关闭" })
            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                ed.update(cx, |editor, cx| on_toggle(editor, window, cx));
            })
            .into_any_element()
    }

    fn action_btn(
        &self,
        id: &'static str,
        label: &'static str,
        on_click: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let ed = cx.entity();
        let hover_bg = theme.surface.code;
        div()
            .id(id)
            .px_3()
            .py_1()
            .rounded(theme.radius_small)
            .border_1()
            .border_color(theme.border.control)
            .bg(theme.surface.canvas)
            .text_size(theme.scaled(px(12.)))
            .text_color(theme.text.primary)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .child(label)
            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                ed.update(cx, |editor, cx| on_click(editor, window, cx));
            })
            .into_any_element()
    }

    fn segmented(
        &self,
        group_id: &'static str,
        options: &[(&'static str, bool, &'static str)],
        on_pick: impl Fn(&mut Editor, &'static str, &mut Context<Editor>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface.code;
        let mut row = div().flex().flex_row().items_center().gap_1();
        for (i, &(label, selected, value)) in options.iter().enumerate() {
            let ed = cx.entity();
            let cb = on_pick.clone();
            row = row.child(
                div()
                    .id((group_id, i))
                    .px_2p5()
                    .py_1()
                    .rounded(theme.radius_small)
                    .border_1()
                    .cursor_pointer()
                    .text_size(theme.scaled(px(12.)))
                    .when(selected, |d| {
                        d.bg(theme.accent)
                            .border_color(theme.accent)
                            .text_color(theme.text.on_accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |d| {
                        d.bg(theme.surface.canvas)
                            .border_color(theme.border.control)
                            .text_color(theme.text.primary)
                            .hover(move |s| s.bg(hover_bg))
                    })
                    .child(label)
                    .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        ed.update(cx, |editor, cx| cb(editor, value, cx));
                    }),
            );
        }
        row.into_any_element()
    }

    fn value_editor_control(
        &self,
        key: &'static str,
        current_display: String,
        panel: &SettingsPanelState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface.code;
        if let Some(edit) = panel.editing.as_ref().filter(|e| e.key == key) {
            let ed_ok = cx.entity();
            let ed_cancel = cx.entity();
            let mut col = div().flex().flex_col().items_end().gap_1();
            col = col.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .min_w(px(120.))
                            .px_2()
                            .py_1()
                            .rounded(theme.radius_small)
                            .border_1()
                            .border_color(theme.accent)
                            .bg(theme.surface.canvas)
                            .text_size(theme.scaled(px(12.)))
                            .child(format!("{}|", edit.value)),
                    )
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!("val-ok-{key}")))
                            .px_2()
                            .py_1()
                            .rounded(theme.radius_small)
                            .bg(theme.accent)
                            .text_color(theme.text.on_accent)
                            .text_size(theme.scaled(px(12.)))
                            .cursor_pointer()
                            .child("确定")
                            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                ed_ok.update(cx, |e, cx| e.commit_settings_panel_edit(cx));
                            }),
                    )
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!("val-cancel-{key}")))
                            .px_2()
                            .py_1()
                            .rounded(theme.radius_small)
                            .border_1()
                            .border_color(theme.border.control)
                            .text_size(theme.scaled(px(12.)))
                            .cursor_pointer()
                            .child("取消")
                            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                ed_cancel.update(cx, |e, cx| {
                                    if let Some(p) = &mut e.settings_panel {
                                        p.editing = None;
                                    }
                                    cx.notify();
                                });
                            }),
                    ),
            );
            if let Some(err) = &edit.error {
                col = col.child(
                    div()
                        .max_w(px(280.))
                        .text_size(theme.scaled(px(11.)))
                        .text_color(theme.accent)
                        .child(err.clone()),
                );
            }
            return col.into_any_element();
        }
        let ed = cx.entity();
        let initial = current_display.clone();
        let shown = if current_display.is_empty() {
            "(默认 / 未设置)".to_owned()
        } else {
            current_display
        };
        div()
            .id(gpui::SharedString::from(format!("val-edit-{key}")))
            .px_2p5()
            .py_1()
            .rounded(theme.radius_small)
            .border_1()
            .border_color(theme.border.control)
            .bg(theme.surface.canvas)
            .text_size(theme.scaled(px(12.)))
            .text_color(theme.text.primary)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .child(shown)
            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let value = initial.clone();
                ed.update(cx, |editor, cx| {
                    if let Some(p) = &mut editor.settings_panel {
                        p.recording_shortcut = None;
                        p.editing = Some(ValueEditState { key, value, error: None });
                    }
                    cx.notify();
                });
            })
            .into_any_element()
    }

    fn render_appearance_tab(
        &self,
        settings: &Settings,
        panel: &SettingsPanelState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme_ctrl = self.segmented(
            "theme-choice",
            &[
                ("跟随系统", settings.theme == ThemeChoice::System, "\"system\""),
                ("浅色", settings.theme == ThemeChoice::Light, "\"light\""),
                ("深色", settings.theme == ThemeChoice::Dark, "\"dark\""),
            ],
            |_, val, cx| {
                apply_setting(cx, "theme", val, move |s| {
                    let _ = s.set("theme", val);
                });
            },
            cx,
        );

        let width_display = match settings.content_width {
            ContentWidth::Px(v) => format!("{v}px"),
            ContentWidth::Percent(p) => format!("{p}%"),
        };
        let width_presets = self.segmented(
            "width-preset",
            &[
                ("680px", settings.content_width == ContentWidth::Px(680.), "\"680px\""),
                ("820px", settings.content_width == ContentWidth::Px(820.), "\"820px\""),
                ("1100px", settings.content_width == ContentWidth::Px(1100.), "\"1100px\""),
                ("100%", settings.content_width == ContentWidth::Percent(100.), "\"100%\""),
            ],
            |_, val, cx| {
                apply_setting(cx, "content_width", val, move |s| {
                    let _ = s.set("content_width", val);
                });
            },
            cx,
        );
        let width_ctrl = div()
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(width_presets)
            .child(self.value_editor_control("content_width", width_display, panel, cx))
            .into_any_element();

        let zoom_ctrl = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(self.action_btn(
                "zoom-out-btn",
                "缩小",
                |editor, window, cx| editor.run_panel_action("editor::ZoomOut", false, window, cx),
                cx,
            ))
            .child(self.action_btn(
                "zoom-reset-btn",
                "重置",
                |editor, window, cx| {
                    editor.run_panel_action("editor::ZoomReset", false, window, cx);
                },
                cx,
            ))
            .child(self.action_btn(
                "zoom-in-btn",
                "放大",
                |editor, window, cx| editor.run_panel_action("editor::ZoomIn", false, window, cx),
                cx,
            ))
            .child(self.value_editor_control("zoom", settings.zoom.to_string(), panel, cx))
            .into_any_element();

        let scrollbar_ctrl = self.segmented(
            "scrollbar-choice",
            &[
                ("自动显示", settings.scrollbar == ScrollbarMode::Auto, "\"auto\""),
                ("隐藏", settings.scrollbar == ScrollbarMode::Never, "\"never\""),
            ],
            |_, val, cx| {
                apply_setting(cx, "scrollbar", val, move |s| {
                    let _ = s.set("scrollbar", val);
                });
            },
            cx,
        );

        let frame_stats_ctrl = self.toggle_pill(
            "frame-stats-toggle",
            self.frame_stats.is_some(),
            |editor, window, cx| {
                editor.run_panel_action("editor::ToggleFrameStats", false, window, cx);
            },
            cx,
        );

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.setting_row("界面主题", "选择跟随系统或固定浅色 / 深色主题", theme_ctrl))
            .child(self.setting_row(
                "缩放比例",
                "调整当前窗口缩放，或点击右侧数值修改新窗口默认缩放 (0.5 ~ 3.0)",
                zoom_ctrl,
            ))
            .child(self.setting_row(
                "正文列宽",
                "选择预设列宽或自定义像素/百分比（也可在正文左右边缘直接拖拽）",
                width_ctrl,
            ))
            .child(self.setting_row("滚动条", "控制右侧浮层滚动条是否显示", scrollbar_ctrl))
            .child(self.setting_row(
                "帧时间性能浮层",
                "在右上角显示实时渲染帧耗时统计",
                frame_stats_ctrl,
            ))
            .into_any_element()
    }

    fn render_editor_tab(&self, settings: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let is_plain = self.doc.mode() == tachyon_doc::DocMode::Plain;
        let start_rendered = settings.start_without_active_block;
        let mermaid = settings.mermaid;

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.section_title("编辑行为"))
            .child(self.setting_row(
                "纯文本 / 源码模式",
                "切换当前文档的 Markdown 渲染与纯文本源码编辑（默认快捷键 Alt+/）",
                self.toggle_pill(
                    "toggle-text-mode-btn",
                    is_plain,
                    |editor, window, cx| {
                        editor.run_panel_action("editor::ToggleTextMode", false, window, cx);
                    },
                    cx,
                ),
            ))
            .child(self.setting_row(
                "只读预览模式",
                "锁定当前文档为只读视图，点击链接直接跳转",
                self.toggle_pill(
                    "toggle-view-mode-btn",
                    self.locked,
                    |editor, window, cx| {
                        editor.run_panel_action("editor::ToggleViewMode", false, window, cx);
                    },
                    cx,
                ),
            ))
            .child(self.setting_row(
                "打开时默认全部渲染",
                "打开文件后不自动将光标所在块切为源码，点击文字后再编辑",
                self.toggle_pill(
                    "start-rendered-toggle",
                    start_rendered,
                    move |_, _, cx| {
                        let next = !start_rendered;
                        let val = if next { "true" } else { "false" };
                        apply_setting(cx, "start_without_active_block", val, move |s| {
                            s.start_without_active_block = next;
                        });
                    },
                    cx,
                ),
            ))
            .child(self.setting_row(
                "Mermaid 图表渲染",
                "将 ```mermaid 代码块自动渲染为流程图/时序图",
                self.toggle_pill(
                    "mermaid-toggle",
                    mermaid,
                    move |_, _, cx| {
                        let next = !mermaid;
                        let val = if next { "true" } else { "false" };
                        apply_setting(cx, "mermaid", val, move |s| {
                            s.mermaid = next;
                        });
                    },
                    cx,
                ),
            ))
            .child(self.section_title("Markdown 工具"))
            .child(self.setting_row(
                "插入表格",
                "输入行数和列数快速生成 Markdown 表格",
                self.action_btn(
                    "insert-table-btn",
                    "插入表格...",
                    |editor, _, cx| {
                        editor.settings_panel = None;
                        editor.open_table_picker(cx);
                    },
                    cx,
                ),
            ))
            .child(self.setting_row(
                "复制为 HTML",
                "将当前选中内容或整篇文档以富文本 HTML 复制到剪贴板",
                self.action_btn(
                    "copy-html-btn",
                    "复制为 HTML",
                    |editor, window, cx| {
                        editor.run_panel_action("editor::CopyAsHtml", true, window, cx);
                    },
                    cx,
                ),
            ))
            .child(self.setting_row(
                "左侧目录大纲",
                "展开或折叠文档标题目录侧边栏",
                self.toggle_pill(
                    "outline-toggle-btn",
                    self.outline.is_some(),
                    |editor, window, cx| {
                        editor.run_panel_action("editor::ToggleOutline", false, window, cx);
                    },
                    cx,
                ),
            ))
            .child(self.setting_row(
                "跳转到标题",
                "快速搜索并跳转到文档中的任意标题",
                self.action_btn(
                    "goto-heading-btn",
                    "选择标题...",
                    |editor, window, cx| {
                        editor.run_panel_action("editor::GoToHeading", true, window, cx);
                    },
                    cx,
                ),
            ))
            .into_any_element()
    }

    fn render_files_tab(&self, settings: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let hot_exit = settings.hot_exit;
        let restore_session = settings.restore_session;

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.section_title("会话与备份"))
            .child(self.setting_row(
                "热退出 (Hot Exit)",
                "退出时自动保留未保存文档，下次启动时恢复",
                self.toggle_pill(
                    "hot-exit-toggle",
                    hot_exit,
                    move |_, _, cx| {
                        let next = !hot_exit;
                        let val = if next { "true" } else { "false" };
                        apply_setting(cx, "hot_exit", val, move |s| s.hot_exit = next);
                    },
                    cx,
                ),
            ))
            .child(self.setting_row(
                "启动时恢复上次会话",
                "直接打开软件时自动恢复上一次打开的文件与窗口状态",
                self.toggle_pill(
                    "restore-session-toggle",
                    restore_session,
                    move |_, _, cx| {
                        let next = !restore_session;
                        let val = if next { "true" } else { "false" };
                        apply_setting(cx, "restore_session", val, move |s| {
                            s.restore_session = next;
                        });
                    },
                    cx,
                ),
            ))
            .into_any_element()
    }

    fn render_notes_tab(
        &self,
        settings: &Settings,
        panel: &SettingsPanelState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on_top = settings.sticky_on_top;
        let mode_ctrl = self.segmented(
            "sticky-mode-choice",
            &[
                ("Markdown", !settings.sticky_plain, "\"markdown\""),
                ("纯文本", settings.sticky_plain, "\"plain\""),
            ],
            |_, val, cx| {
                apply_setting(cx, "sticky_default_mode", val, move |s| {
                    let _ = s.set("sticky_default_mode", val);
                });
            },
            cx,
        );

        let note_actions = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_2()
            .child(self.action_btn(
                "note-new-btn",
                "新建便签",
                |e, w, cx| e.run_panel_action("tachyon::NewNote", true, w, cx),
                cx,
            ))
            .child(self.action_btn(
                "note-reopen-btn",
                "重新打开历史便签...",
                |e, _, cx| {
                    e.settings_panel = None;
                    e.open_note_picker(cx);
                },
                cx,
            ))
            .child(self.action_btn(
                "note-folder-btn",
                "打开便签文件夹",
                |e, _, cx| {
                    e.open_notes_folder(cx);
                },
                cx,
            ));

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.section_title("便签配置"))
            .child(self.setting_row(
                "全局新建便签快捷键",
                "Windows 全局热键（例如 win+shift+n，留空关闭）",
                self.value_editor_control(
                    "sticky_hotkey",
                    settings.sticky_hotkey.clone(),
                    panel,
                    cx,
                ),
            ))
            .child(self.setting_row(
                "新建便签默认置顶",
                "新创建的便签窗口是否始终位于其他窗口之上",
                self.toggle_pill(
                    "sticky-top-toggle",
                    on_top,
                    move |_, _, cx| {
                        let next = !on_top;
                        let val = if next { "true" } else { "false" };
                        apply_setting(cx, "sticky_on_top", val, move |s| s.sticky_on_top = next);
                    },
                    cx,
                ),
            ))
            .child(self.setting_row(
                "失焦透明度",
                "便签失去焦点时的不透明度 (0.3 ~ 1.0，1.0 为不透明)",
                self.value_editor_control(
                    "sticky_unfocused_opacity",
                    settings.sticky_unfocused_opacity.to_string(),
                    panel,
                    cx,
                ),
            ))
            .child(self.setting_row("新建便签默认模式", "选择新便签初始使用的文本模式", mode_ctrl))
            .child(self.setting_row(
                "便签保存目录",
                "留空则使用默认路径 <Documents>/tachyon/notes",
                self.value_editor_control(
                    "sticky_folder",
                    settings.sticky_folder.clone(),
                    panel,
                    cx,
                ),
            ))
            .child(self.section_title("便签操作"))
            .child(div().pt_1().child(note_actions))
            .into_any_element()
    }

    fn render_shortcuts_tab(
        &self,
        settings: &Settings,
        panel: &SettingsPanelState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let hover_bg = theme.surface.code;
        let mut col = div().flex().flex_col().gap_1();

        col = col.child(
            div()
                .pb_2()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(theme.scaled(px(12.)))
                        .text_color(theme.text.muted)
                        .child("点击右侧快捷键后直接按下新组合键即可修改（按 Esc 取消）"),
                )
                .child(self.action_btn(
                    "reset-all-shortcuts",
                    "全部恢复默认",
                    |editor, _, cx| {
                        reset_shortcuts(cx);
                        if let Some(p) = &mut editor.settings_panel {
                            p.recording_shortcut = None;
                            p.shortcut_error = None;
                        }
                        cx.notify();
                    },
                    cx,
                )),
        );

        let mut last_group = "";
        for (i, spec) in CUSTOMIZABLE_SHORTCUTS.iter().enumerate() {
            if spec.group != last_group {
                last_group = spec.group;
                col = col.child(self.section_title(spec.group));
            }
            let effective = settings.effective_shortcut(spec.id).unwrap_or(spec.default);
            let is_custom = settings.shortcuts.contains_key(spec.id);
            let recording = panel.recording_shortcut == Some(spec.id);
            let display = if recording {
                "请按下快捷键...".to_owned()
            } else {
                format_binding_display(effective)
            };

            let ed_rec = cx.entity();
            let action_id = spec.id;
            let mut controls = div().flex().flex_row().items_center().gap_1().child(
                div()
                    .id(("sc-bind", i))
                    .min_w(px(110.))
                    .px_2p5()
                    .py_1()
                    .rounded(theme.radius_small)
                    .border_1()
                    .cursor_pointer()
                    .text_center()
                    .text_size(theme.scaled(px(12.)))
                    .when(recording, |d| {
                        d.bg(theme.accent)
                            .border_color(theme.accent)
                            .text_color(theme.text.on_accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!recording, |d| {
                        d.bg(theme.surface.canvas)
                            .border_color(theme.border.control)
                            .text_color(if effective.is_empty() {
                                theme.text.muted
                            } else {
                                theme.text.primary
                            })
                            .hover(move |s| s.bg(hover_bg))
                    })
                    .child(display)
                    .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        ed_rec.update(cx, |editor, cx| {
                            if let Some(p) = &mut editor.settings_panel {
                                p.editing = None;
                                p.shortcut_error = None;
                                p.recording_shortcut = if p.recording_shortcut == Some(action_id) {
                                    None
                                } else {
                                    Some(action_id)
                                };
                            }
                            cx.notify();
                        });
                    }),
            );

            if !effective.is_empty() && !recording {
                let ed_clear = cx.entity();
                controls = controls.child(
                    div()
                        .id(("sc-clear", i))
                        .px_2()
                        .py_1()
                        .rounded(theme.radius_small)
                        .border_1()
                        .border_color(theme.border.subtle)
                        .text_size(theme.scaled(px(11.)))
                        .text_color(theme.text.muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .child("清空")
                        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            ed_clear.update(cx, |_, cx| {
                                let key = format!("shortcut.{action_id}");
                                let id_owned = action_id.to_owned();
                                apply_setting_key(cx, key, "\"\"".to_owned(), move |s| {
                                    s.shortcuts.insert(id_owned, String::new());
                                });
                            });
                        }),
                );
            }

            if is_custom && !recording {
                let ed_reset = cx.entity();
                controls = controls.child(
                    div()
                        .id(("sc-reset", i))
                        .px_2()
                        .py_1()
                        .rounded(theme.radius_small)
                        .border_1()
                        .border_color(theme.border.subtle)
                        .text_size(theme.scaled(px(11.)))
                        .text_color(theme.text.muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .child("默认")
                        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            ed_reset.update(cx, |_, cx| {
                                let key = format!("shortcut.{action_id}");
                                remove_setting_key(cx, key, move |s| {
                                    s.shortcuts.remove(action_id);
                                });
                            });
                        }),
                );
            }

            col = col.child(
                div()
                    .w_full()
                    .py_1p5()
                    .border_b_1()
                    .border_color(theme.border.subtle)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_size(theme.scaled(px(13.))).child(spec.label))
                    .child(controls),
            );
        }

        col.into_any_element()
    }

    fn render_system_tab(&self, settings: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let whats_new = settings.whats_new;
        let mut col = div().flex().flex_col().gap_1().child(self.setting_row(
            "更新后自动显示更新日志",
            "版本更新后首次启动时自动展示 What's new",
            self.toggle_pill(
                "whats-new-toggle",
                whats_new,
                move |_, _, cx| {
                    let next = !whats_new;
                    let val = if next { "true" } else { "false" };
                    apply_setting(cx, "whats_new", val, move |s| s.whats_new = next);
                },
                cx,
            ),
        ));

        if cfg!(windows) {
            col = col.child(self.setting_row(
                "Windows 默认应用设置",
                "打开系统默认应用页面以将 Tachyon 设为 .md 默认编辑器",
                self.action_btn(
                    "default-apps-btn",
                    "打开默认应用",
                    |_, _, cx| cx.open_url("ms-settings:defaultapps"),
                    cx,
                ),
            ));
        }

        col = col
            .child(self.setting_row(
                "原始配置文件",
                "在编辑器中直接打开并编辑 settings.toml",
                self.action_btn(
                    "open-settings-file-btn",
                    "打开 settings.toml",
                    |e, w, cx| e.run_panel_action("tachyon::OpenSettings", true, w, cx),
                    cx,
                ),
            ))
            .child(self.setting_row(
                "恢复全部默认设置",
                "重置所有配置与自定义快捷键（原文件备份为 settings.toml.bak）",
                self.action_btn(
                    "reset-all-settings-btn",
                    "恢复默认...",
                    |e, w, cx| e.confirm_reset_settings(w, cx),
                    cx,
                ),
            ))
            .child(self.section_title("关于"))
            .child(
                div()
                    .pt_1()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(self.action_btn(
                        "whats-new-open-btn",
                        "查看更新日志",
                        |e, w, cx| e.run_panel_action("tachyon::WhatsNew", true, w, cx),
                        cx,
                    ))
                    .child(self.action_btn(
                        "about-open-btn",
                        "关于 Tachyon",
                        |e, w, cx| e.run_panel_action("about::About", true, w, cx),
                        cx,
                    )),
            );

        col.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{KEYS, Kind, description};

    #[test]
    fn every_setting_has_a_row_and_a_description() {
        let defaults = Settings::default();
        for &(key, _, kind) in KEYS {
            let value = defaults.value(key).unwrap_or_else(|| panic!("{key} has no value"));
            assert!(!description(key).is_empty(), "{key} has no comment in DEFAULT_SETTINGS");
            if let Kind::Choice(values) = kind {
                assert!(values.contains(&value.as_str()), "{key}'s default {value} is a choice");
            }
            let mut round = Settings { mermaid: !defaults.mermaid, ..Settings::default() };
            round.set(key, &value).unwrap_or_else(|e| panic!("{key} = {value}: {e}"));
            assert_eq!(round.value(key), Some(value));
        }
        let in_file: Vec<&str> = crate::DEFAULT_SETTINGS
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_once('=').map(|(k, _)| k.trim()))
            .collect();
        let listed: Vec<&str> = KEYS.iter().map(|&(key, _, _)| key).collect();
        assert_eq!(in_file, listed);
    }

    #[test]
    fn typed_values_are_quoted_unless_they_are_numbers_flags_or_quoted() {
        assert_eq!(as_file_value("1.25"), "1.25");
        assert_eq!(as_file_value(" true "), "true");
        assert_eq!(as_file_value("80%"), "\"80%\"");
        assert_eq!(as_file_value("win+shift+n"), "\"win+shift+n\"");
        assert_eq!(as_file_value("\"820px\""), "\"820px\"");
        assert_eq!(as_file_value(""), "\"\"");
    }

    #[test]
    fn shortcut_parsing_and_formatting_round_trips() {
        let ks = gpui::Keystroke::parse("alt-/").unwrap();
        assert_eq!(keystroke_to_binding_str(&ks).as_deref(), Some("alt-/"));
        let expected = if cfg!(target_os = "macos") { "Option+/" } else { "Alt+/" };
        assert_eq!(format_binding_display("alt-/"), expected);
        assert_eq!(format_binding_display(""), "未绑定");
    }
}
