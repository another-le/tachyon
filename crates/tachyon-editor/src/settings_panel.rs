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
    CodeTheme, ExternalChangeMode, ScrollbarMode, Settings, ThemeChoice, apply_setting,
    apply_setting_key, remove_setting_key, reset_settings, reset_shortcuts,
};

/// The 5 modules of the Settings panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsTab {
    Appearance,
    Editor,
    Files,
    Shortcuts,
    System,
}

impl SettingsTab {
    const ALL: [SettingsTab; 5] = [
        SettingsTab::Appearance,
        SettingsTab::Editor,
        SettingsTab::Files,
        SettingsTab::Shortcuts,
        SettingsTab::System,
    ];

    fn label(self) -> &'static str {
        match self {
            SettingsTab::Appearance => "外观与布局",
            SettingsTab::Editor => "编辑与 Markdown",
            SettingsTab::Files => "文件与会话",
            SettingsTab::Shortcuts => "快捷键",
            SettingsTab::System => "系统",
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

/// Which font dropdown in the Appearance tab is currently expanded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FontDropdown {
    Body,
    Code,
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
    /// Which font-family dropdown selector in the Appearance tab is currently expanded.
    pub(crate) open_font_dropdown: Option<FontDropdown>,
    /// Scroll handle for the expanded font-family dropdown list.
    pub(crate) font_dropdown_scroll: ScrollHandle,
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
            open_font_dropdown: None,
            font_dropdown_scroll: ScrollHandle::new(),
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
        let rel =
            (pointer_y - bounds.origin.y - panel.scrollbar_drag_offset).as_f32().clamp(0., track);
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
        if panel.open_font_dropdown.take().is_some() {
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
        self.open_menu_open = false;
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
        let font_sz = px(12.);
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

        let open_menu_open = self.open_menu_open;
        let has_file = self.file().is_some();
        let ed_open_toggle = cx.entity();
        let ed_open_file = cx.entity();
        let ed_open_dir = cx.entity();
        let ed_toolbar_bg = cx.entity();
        let border_ctrl = theme.border.control;
        let bg_raised = theme.surface.raised;
        let radius_md = theme.radius_medium;

        let open_trigger = div()
            .id("tb-open")
            .px_2()
            .py_0p5()
            .rounded(radius)
            .cursor_pointer()
            .text_size(font_sz)
            .when(open_menu_open, |d| {
                d.bg(accent).text_color(on_accent).font_weight(FontWeight::SEMIBOLD)
            })
            .when(!open_menu_open, |d| {
                d.text_color(muted).hover(move |s| s.bg(hover_bg).text_color(primary))
            })
            .child(if open_menu_open { "打开 \u{25b4}" } else { "打开 \u{25be}" })
            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                ed_open_toggle.update(cx, |editor, cx| {
                    editor.open_menu_open = !editor.open_menu_open;
                    cx.notify();
                });
            });

        let open_dropdown = open_menu_open.then(|| {
            let menu = div()
                .id("tb-open-menu")
                .min_w(px(156.))
                .py_1()
                .px_1()
                .bg(bg_raised)
                .border_1()
                .border_color(border_ctrl)
                .rounded(radius_md)
                .shadow_md()
                .flex()
                .flex_col()
                .gap_0p5()
                .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .id("tb-open-file")
                        .w_full()
                        .px_2()
                        .py_1()
                        .rounded(radius)
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .text_size(font_sz)
                        .text_color(primary)
                        .hover(move |s| s.bg(hover_bg))
                        .child("打开文件")
                        .child(div().text_size(px(11.)).text_color(muted).child("Ctrl+O"))
                        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            ed_open_file.update(cx, |editor, cx| {
                                editor.run_panel_action("tachyon::Open", false, window, cx);
                            });
                        }),
                )
                .child(
                    div()
                        .id("tb-open-folder")
                        .w_full()
                        .px_2()
                        .py_1()
                        .rounded(radius)
                        .cursor_pointer()
                        .text_size(font_sz)
                        .text_color(if has_file { primary } else { muted })
                        .hover(move |s| s.bg(hover_bg))
                        .child("打开所在文件夹")
                        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            ed_open_dir.update(cx, |editor, cx| editor.reveal_current_file(cx));
                        }),
                );
            gpui::deferred(div().absolute().top_full().left_0().mt_1().child(menu))
                .with_priority(1)
                .into_any_element()
        });

        let open_group = div().relative().child(open_trigger).children(open_dropdown);

        let left = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_0p5()
            .child(btn("tb-new", "新建", false, "tachyon::NewWindow", cx))
            .child(open_group)
            .child(btn("tb-recent", "最近", false, "editor::OpenRecent", cx))
            .child(btn("tb-save", "保存", false, "editor::Save", cx))
            .child(btn("tb-save-as", "另存为", false, "editor::SaveAs", cx))
            .child(btn("tb-export", "导出", false, "editor::Export", cx))
            .child(sep())
            .child(btn("tb-find", "查找", self.find.is_some(), "editor::Find", cx))
            .child(btn("tb-replace", "替换", false, "editor::Replace", cx))
            .child(sep())
            .child(btn("tb-source", "源码", is_plain, "editor::ToggleTextMode", cx))
            .child(btn("tb-view", "预览", is_locked, "editor::ToggleViewMode", cx));

        let right = div().flex_none().flex().flex_row().items_center().gap_0p5().child(btn(
            "tb-settings",
            "\u{2699}",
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
                .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    ed_toolbar_bg.update(cx, |editor, cx| {
                        if editor.open_menu_open {
                            editor.open_menu_open = false;
                            cx.notify();
                        }
                    });
                })
                .child(left)
                .child(right)
                .into_any_element(),
        )
    }

    /// Bottom-left floating chrome: outline sidebar toggle (when closed) and the latest save-time
    /// badge. Absent in sticky notes.
    pub(crate) fn corner_toolbar(
        &self,
        sidebar_width: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.is_note() {
            return None;
        }
        let theme = &self.theme;
        let hover_bg = theme.surface.code;
        let hover_fg = theme.text.primary;
        let mut bar = div()
            .id("bottom-left-bar")
            .absolute()
            .bottom_3()
            .left(sidebar_width + px(12.))
            .flex()
            .flex_row()
            .items_center()
            .gap_2();
        if self.outline.is_none() {
            let editor_outline = cx.entity();
            bar = bar.child(
                div()
                    .id("outline-open-button")
                    .px_2()
                    .py_1()
                    .rounded(theme.radius_small)
                    .bg(theme.surface.raised)
                    .border_1()
                    .border_color(theme.border.control)
                    .text_size(px(12.))
                    .text_color(theme.text.muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                    .child("\u{2630}")
                    .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        editor_outline.update(cx, |editor, cx| {
                            editor.toggle_outline(&crate::editor::ToggleOutline, window, cx);
                        });
                    }),
            );
        }
        bar = bar.child(
            div()
                .id("last-saved-badge")
                .px_2()
                .py_1()
                .rounded(theme.radius_small)
                .bg(theme.surface.raised)
                .border_1()
                .border_color(theme.border.subtle)
                .text_size(px(11.))
                .text_color(theme.text.muted)
                .child(self.last_saved_badge_label()),
        );
        Some(bar.into_any_element())
    }

    /// Renders the centered Chinese 6-module Settings modal when open.
    pub(crate) fn settings_panel_overlay(
        &self,
        viewport: Size<Pixels>,
        window: &Window,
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
                        .text_size(px(13.))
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
                                    p.open_font_dropdown = None;
                                    p.scroll.set_offset(point(px(0.), px(0.)));
                                }
                                cx.notify();
                            });
                        }),
                )
            },
        );

        let body_content = match panel.tab {
            SettingsTab::Appearance => self.render_appearance_tab(&settings, panel, window, cx),
            SettingsTab::Editor => self.render_editor_tab(&settings, cx),
            SettingsTab::Files => self.render_files_tab(&settings, panel, cx),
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
                    .child(div().text_size(px(15.)).font_weight(FontWeight::BOLD).child("设置"))
                    .child(
                        div()
                            .text_size(px(12.))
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
                    .text_size(px(13.))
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
            .on_mouse_down(MouseButton::Left, {
                let ed_modal = editor.clone();
                move |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    ed_modal.update(cx, |editor, cx| {
                        if let Some(p) = &mut editor.settings_panel
                            && p.open_font_dropdown.take().is_some()
                        {
                            cx.notify();
                        }
                    });
                }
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
                                .child(div().w_full().min_w_0().p_4().pr_6().child(body_content)),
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
            .text_size(px(11.))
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
                    .child(div().text_size(px(13.)).child(title))
                    .child(div().text_size(px(11.)).text_color(self.theme.text.muted).child(desc)),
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
            .text_size(px(12.))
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
            .text_size(px(12.))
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
                    .text_size(px(12.))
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

    #[allow(clippy::too_many_arguments)]
    fn font_dropdown(
        &self,
        which: FontDropdown,
        setting_key: &'static str,
        current_value: &str,
        default_label: &'static str,
        installed: &'static [String],
        panel: &SettingsPanelState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_open = panel.open_font_dropdown == Some(which);
        let current_label = if current_value.trim().is_empty() {
            default_label.to_owned()
        } else {
            current_value.to_owned()
        };
        let theme = &self.theme;
        let hover_bg = theme.surface.code;
        let border = theme.border.control;
        let radius = theme.radius_small;
        let trigger_id = match which {
            FontDropdown::Body => "font-family-dropdown",
            FontDropdown::Code => "code-font-family-dropdown",
        };
        let list_id = match which {
            FontDropdown::Body => "font-dropdown-list",
            FontDropdown::Code => "code-font-dropdown-list",
        };
        let opt_prefix = match which {
            FontDropdown::Body => "font-opt",
            FontDropdown::Code => "code-font-opt",
        };
        let ed_toggle = cx.entity();
        let trigger = div()
            .id(trigger_id)
            .w(px(220.))
            .px_2p5()
            .py_1()
            .rounded(radius)
            .border_1()
            .border_color(if is_open { theme.accent } else { border })
            .bg(theme.surface.canvas)
            .text_size(px(12.))
            .text_color(theme.text.primary)
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .hover(move |s| s.bg(hover_bg))
            .child(
                div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(current_label),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.))
                    .text_color(theme.text.muted)
                    .child(if is_open { "▲" } else { "▼" }),
            )
            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                ed_toggle.update(cx, |editor, cx| {
                    if let Some(p) = &mut editor.settings_panel {
                        if p.open_font_dropdown == Some(which) {
                            p.open_font_dropdown = None;
                        } else {
                            p.open_font_dropdown = Some(which);
                            p.font_dropdown_scroll.set_offset(point(px(0.), px(0.)));
                        }
                    }
                    cx.notify();
                });
            })
            .into_any_element();

        let dropdown = is_open.then(|| {
            let mut list = div()
                .id(list_id)
                .w(px(220.))
                .max_h(px(220.))
                .overflow_y_scroll()
                .track_scroll(&panel.font_dropdown_scroll)
                .p_1()
                .rounded(radius)
                .bg(theme.surface.canvas)
                .border_1()
                .border_color(theme.accent)
                .shadow_md()
                .occlude()
                .flex()
                .flex_col()
                .gap_0p5()
                .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                })
                .on_scroll_wheel(|_: &ScrollWheelEvent, _, cx| {
                    cx.stop_propagation();
                });

            let is_default = current_value.trim().is_empty();
            let accent = theme.accent;
            let on_accent = theme.text.on_accent;
            let primary = theme.text.primary;
            let ed_default = cx.entity();
            list = list.child(
                div()
                    .id((opt_prefix, usize::MAX))
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(radius)
                    .cursor_pointer()
                    .text_size(px(12.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .when(is_default, |d| {
                        d.bg(accent).text_color(on_accent).font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!is_default, |d| d.text_color(primary).hover(move |s| s.bg(hover_bg)))
                    .child(default_label)
                    .when(is_default, |d| d.child("✓"))
                    .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        ed_default.update(cx, |editor, cx| {
                            apply_setting(cx, setting_key, "\"\"", move |s| {
                                let _ = s.set(setting_key, "\"\"");
                            });
                            if let Some(p) = &mut editor.settings_panel {
                                p.open_font_dropdown = None;
                            }
                            cx.notify();
                        });
                    }),
            );

            for (idx, name) in installed.iter().enumerate() {
                let selected = current_value.eq_ignore_ascii_case(name);
                let chosen = name.clone();
                let ed_pick = cx.entity();
                list = list.child(
                    div()
                        .id((opt_prefix, idx))
                        .w_full()
                        .px_2()
                        .py_1()
                        .rounded(radius)
                        .cursor_pointer()
                        .text_size(px(12.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .when(selected, |d| {
                            d.bg(accent).text_color(on_accent).font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!selected, |d| d.text_color(primary).hover(move |s| s.bg(hover_bg)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(name.clone()),
                        )
                        .when(selected, |d| d.child("✓"))
                        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let escaped = chosen.replace('\\', "\\\\").replace('"', "\\\"");
                            let file_val = format!("\"{escaped}\"");
                            ed_pick.update(cx, |editor, cx| {
                                let to_set = file_val.clone();
                                apply_setting(cx, setting_key, &file_val, move |s| {
                                    let _ = s.set(setting_key, &to_set);
                                });
                                if let Some(p) = &mut editor.settings_panel {
                                    p.open_font_dropdown = None;
                                }
                                cx.notify();
                            });
                        }),
                );
            }

            gpui::deferred(div().absolute().top_full().right_0().mt_1().child(list))
                .with_priority(1)
                .into_any_element()
        });

        let control = div().relative().child(trigger).children(dropdown);
        control.into_any_element()
    }

    fn render_appearance_tab(
        &self,
        settings: &Settings,
        panel: &SettingsPanelState,
        window: &Window,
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

        let font_ctrl = self.font_dropdown(
            FontDropdown::Body,
            "font_family",
            &settings.font_family,
            "跟随系统默认",
            crate::theme::selectable_font_names(window),
            panel,
            cx,
        );
        let code_font_ctrl = self.font_dropdown(
            FontDropdown::Code,
            "code_font_family",
            &settings.code_font_family,
            "跟随系统等宽",
            crate::theme::selectable_code_font_names(window),
            panel,
            cx,
        );

        let theme = &self.theme;
        let shown_body_font = if theme.text_font.as_ref() == ".SystemUIFont" {
            "系统默认"
        } else {
            theme.text_font.as_ref()
        };
        let font_preview_card = div()
            .id("font-preview-card")
            .w_full()
            .mt_1()
            .mb_2()
            .p_3()
            .rounded(theme.radius_small)
            .bg(theme.surface.canvas)
            .border_1()
            .border_color(theme.border.subtle)
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_size(px(11.)).text_color(theme.text.muted).child(format!(
                "实时预览 · 正文：{shown_body_font} / 代码：{}",
                theme.code_font
            )))
            .child(
                div()
                    .font_family(theme.text_font.clone())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.text.primary)
                            .child("一级标题效果 · Markdown Typography 12345"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme.text.primary)
                            .child(
                                "春风得意马蹄疾，一日看尽长安花。The quick brown fox jumps over the lazy dog.",
                            ),
                    ),
            )
            .child(
                div()
                    .px_2p5()
                    .py_1p5()
                    .rounded(theme.radius_small)
                    .bg(theme.surface.code)
                    .font_family(theme.code_font.clone())
                    .text_size(px(12.))
                    .text_color(theme.text.primary)
                    .child("fn main() { let arr = [0, 1, \"O0 l1I != -> =>\"]; }"),
            );

        let code_theme_ctrl = self.segmented(
            "code-theme-choice",
            &[
                ("默认", settings.code_theme == CodeTheme::Tachyon, "\"tachyon\""),
                ("GitHub", settings.code_theme == CodeTheme::GitHub, "\"github\""),
                ("One Dark", settings.code_theme == CodeTheme::OneDark, "\"onedark\""),
                ("Monokai", settings.code_theme == CodeTheme::Monokai, "\"monokai\""),
                ("Nord", settings.code_theme == CodeTheme::Nord, "\"nord\""),
            ],
            |_, val, cx| {
                apply_setting(cx, "code_theme", val, move |s| {
                    let _ = s.set("code_theme", val);
                });
            },
            cx,
        );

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
                "正文字体",
                "从系统已安装字体中下拉切换正文显示字体",
                font_ctrl,
            ))
            .child(self.setting_row(
                "代码字体",
                "从系统已安装字体中下拉切换代码块与行内代码字体",
                code_font_ctrl,
            ))
            .child(font_preview_card)
            .child(self.setting_row(
                "代码高亮配色",
                "切换代码块语法高亮主题（同时适配浅色与深色模式）",
                code_theme_ctrl,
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
        let start_rendered = settings.start_without_active_block;
        let mermaid = settings.mermaid;
        let auto_pair = settings.auto_pair_markdown;
        let code_line_numbers = settings.code_line_numbers;
        let typewriter_mode = settings.typewriter_mode;

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.section_title("Markdown 渲染与编辑"))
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
            .child(self.setting_row(
                "Markdown 符号自动匹配",
                "输入 *、~、=、`、$、括号等 Markdown 语法符号时自动补全成对符号，选中文字时自动包裹",
                self.toggle_pill(
                    "auto-pair-markdown-toggle",
                    auto_pair,
                    move |_, _, cx| {
                        let next = !auto_pair;
                        let val = if next { "true" } else { "false" };
                        apply_setting(cx, "auto_pair_markdown", val, move |s| {
                            s.auto_pair_markdown = next;
                        });
                    },
                    cx,
                ),
            ))
            .child(self.setting_row(
                "代码块显示行号",
                "在代码块左侧边栏显示行号与竖向分割线",
                self.toggle_pill(
                    "code-line-numbers-toggle",
                    code_line_numbers,
                    move |_, _, cx| {
                        let next = !code_line_numbers;
                        let val = if next { "true" } else { "false" };
                        apply_setting(cx, "code_line_numbers", val, move |s| {
                            s.code_line_numbers = next;
                        });
                    },
                    cx,
                ),
            ))
            .child(self.setting_row(
                "打字机模式",
                "打字时让当前编辑行自动保持在屏幕中上部，减少长文写作一直看底边",
                self.toggle_pill(
                    "typewriter-mode-toggle",
                    typewriter_mode,
                    move |_, _, cx| {
                        let next = !typewriter_mode;
                        let val = if next { "true" } else { "false" };
                        apply_setting(cx, "typewriter_mode", val, move |s| {
                            s.typewriter_mode = next;
                        });
                    },
                    cx,
                ),
            ))
            .into_any_element()
    }

    fn render_files_tab(
        &self,
        settings: &Settings,
        panel: &SettingsPanelState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hot_exit = settings.hot_exit;
        let restore_session = settings.restore_session;
        let ext_ctrl = self.segmented(
            "external-change-choice",
            &[
                (
                    "自动更新",
                    settings.external_change == ExternalChangeMode::AutoReload,
                    "\"auto\"",
                ),
                (
                    "顶部提示栏",
                    settings.external_change == ExternalChangeMode::Prompt,
                    "\"prompt\"",
                ),
            ],
            |_, val, cx| {
                apply_setting(cx, "external_change", val, move |s| {
                    let _ = s.set("external_change", val);
                });
            },
            cx,
        );

        let auto_save = settings.auto_save;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.section_title("会话与备份"))
            .child(self.setting_row(
                "自动保存",
                "停止输入片刻后自动保存已有路径的文档（未命名草稿不受影响）",
                self.toggle_pill(
                    "auto-save-toggle",
                    auto_save,
                    move |_, _, cx| {
                        let next = !auto_save;
                        let val = if next { "true" } else { "false" };
                        apply_setting(cx, "auto_save", val, move |s| s.auto_save = next);
                    },
                    cx,
                ),
            ))
            .child(self.setting_row(
                "自动保存延迟",
                "停止编辑后等待多少秒自动写入磁盘",
                self.segmented(
                    "auto-save-delay-choice",
                    &[
                        ("1 秒", settings.auto_save_delay_secs == 1, "1"),
                        ("3 秒", settings.auto_save_delay_secs == 3, "3"),
                        ("5 秒", settings.auto_save_delay_secs == 5, "5"),
                        ("10 秒", settings.auto_save_delay_secs == 10, "10"),
                        ("30 秒", settings.auto_save_delay_secs == 30, "30"),
                    ],
                    |_, val, cx| {
                        apply_setting(cx, "auto_save_delay_secs", val, move |s| {
                            let _ = s.set("auto_save_delay_secs", val);
                        });
                    },
                    cx,
                ),
            ))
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
                "直接打开软件时在顶部提示是否打开上一次的文档",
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
            .child(self.setting_row(
                "打开文档时直接定位到末尾",
                "打开文档后自动滚动到最后一行，关闭则默认展示文档开头",
                {
                    let open_at_end = settings.open_at_end;
                    self.toggle_pill(
                        "open-at-end-toggle",
                        open_at_end,
                        move |_, _, cx| {
                            let next = !open_at_end;
                            let val = if next { "true" } else { "false" };
                            apply_setting(cx, "open_at_end", val, move |s| {
                                s.open_at_end = next;
                            });
                        },
                        cx,
                    )
                },
            ))
            .child(self.setting_row(
                "外部修改文件时",
                "其他软件修改当前打开的文件时，自动重新加载或在顶部显示提示栏",
                ext_ctrl,
            ))
            .child(self.setting_row(
                "提示栏自动消失时间",
                "控制顶部「恢复上次文档」与「导出完成」提示栏自动消失的秒数",
                self.segmented(
                    "banner-timeout-choice",
                    &[
                        ("3 秒", settings.banner_timeout_secs == 3, "3"),
                        ("5 秒", settings.banner_timeout_secs == 5, "5"),
                        ("10 秒", settings.banner_timeout_secs == 10, "10"),
                        ("15 秒", settings.banner_timeout_secs == 15, "15"),
                        ("30 秒", settings.banner_timeout_secs == 30, "30"),
                    ],
                    |_, val, cx| {
                        apply_setting(cx, "banner_timeout_secs", val, move |s| {
                            let _ = s.set("banner_timeout_secs", val);
                        });
                    },
                    cx,
                ),
            ))
            .child(self.render_image_folder_setting(settings, panel, cx))
            .into_any_element()
    }

    fn render_image_folder_setting(
        &self,
        settings: &Settings,
        panel: &SettingsPanelState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cur = settings.image_folder.as_str();
        let editing_here = panel.editing.as_ref().filter(|e| e.key == "image_folder");
        let is_custom = editing_here.is_some() || !matches!(cur, "pictures" | "assets" | "." | "");
        let ed_custom = cx.entity();
        let cur_owned = cur.to_owned();
        let theme = &self.theme;
        let hover_bg = theme.surface.code;

        let controls = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(self.segmented(
                "image-folder-choice",
                &[
                    ("pictures", cur == "pictures" && editing_here.is_none(), "\"pictures\""),
                    ("assets", cur == "assets" && editing_here.is_none(), "\"assets\""),
                    ("当前目录", (cur == "." || cur.is_empty()) && editing_here.is_none(), "\".\""),
                ],
                |editor, val, cx| {
                    if let Some(p) = &mut editor.settings_panel {
                        p.editing = None;
                    }
                    apply_setting(cx, "image_folder", val, move |s| {
                        let _ = s.set("image_folder", val);
                    });
                },
                cx,
            ))
            .child(
                div()
                    .id("image-folder-custom-btn")
                    .px_2p5()
                    .py_1()
                    .rounded(theme.radius_small)
                    .border_1()
                    .cursor_pointer()
                    .text_size(px(12.))
                    .when(is_custom, |d| {
                        d.bg(theme.accent)
                            .border_color(theme.accent)
                            .text_color(theme.text.on_accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!is_custom, |d| {
                        d.bg(theme.surface.canvas)
                            .border_color(theme.border.control)
                            .text_color(theme.text.primary)
                            .hover(move |s| s.bg(hover_bg))
                    })
                    .child(if is_custom && editing_here.is_none() {
                        format!("自定义: {cur}")
                    } else {
                        "自定义".to_owned()
                    })
                    .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let val = cur_owned.clone();
                        ed_custom.update(cx, |editor, cx| {
                            if let Some(p) = &mut editor.settings_panel {
                                p.editing = Some(ValueEditState {
                                    key: "image_folder",
                                    value: val,
                                    error: None,
                                });
                            }
                            cx.notify();
                        });
                    }),
            );

        let edit_row = editing_here.map(|edit| {
            let ed_ok = cx.entity();
            let ed_cancel = cx.entity();
            div()
                .w_full()
                .pb_2()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .px_2()
                                .py_1()
                                .rounded(theme.radius_small)
                                .border_1()
                                .border_color(theme.accent)
                                .bg(theme.surface.canvas)
                                .text_size(px(12.))
                                .text_color(theme.text.primary)
                                .child(format!("{}|", edit.value)),
                        )
                        .child(
                            div()
                                .id("image-folder-edit-ok")
                                .px_2p5()
                                .py_1()
                                .rounded(theme.radius_small)
                                .bg(theme.accent)
                                .text_color(theme.text.on_accent)
                                .text_size(px(12.))
                                .cursor_pointer()
                                .child("确定")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |_: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        ed_ok.update(cx, |e, cx| e.commit_settings_panel_edit(cx));
                                    },
                                ),
                        )
                        .child(
                            div()
                                .id("image-folder-edit-cancel")
                                .px_2()
                                .py_1()
                                .rounded(theme.radius_small)
                                .border_1()
                                .border_color(theme.border.control)
                                .text_size(px(12.))
                                .text_color(theme.text.muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .child("取消")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |_: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        ed_cancel.update(cx, |e, cx| {
                                            if let Some(p) = &mut e.settings_panel {
                                                p.editing = None;
                                            }
                                            cx.notify();
                                        });
                                    },
                                ),
                        ),
                )
                .children(
                    edit.error
                        .clone()
                        .map(|err| div().text_size(px(11.)).text_color(theme.accent).child(err)),
                )
        });

        div()
            .flex()
            .flex_col()
            .child(self.setting_row(
                "粘贴截图保存目录",
                "相对于当前文档的文件夹名称（默认 pictures，设为 . 则直接存到同目录）",
                controls.into_any_element(),
            ))
            .children(edit_row)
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
                        .text_size(px(12.))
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
                    .text_size(px(12.))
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
                        .text_size(px(11.))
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
                        .text_size(px(11.))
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
                    .child(div().text_size(px(13.)).child(spec.label))
                    .child(controls),
            );
        }

        col.into_any_element()
    }

    fn render_system_tab(&self, _settings: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap_1();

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
            ));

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
