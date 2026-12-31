use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable, Font,
    FontStyle, FontWeight, KeyBinding, ListAlignment, ListOffset, ListState, Pixels, Point,
    PromptLevel, SharedString, Task, TextLayout, TextRun, UTF16Selection, Window, actions, point,
    px,
};
use tachyon_doc::{BlockId, DocMode, Document, PreparedInsert, Splice};
use tachyon_md::{BlockKind, ParsedBlock};

use crate::movement;
use crate::theme::{AppearanceHint, Theme, is_dark};

actions!(
    editor,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        Home,
        End,
        DocumentStart,
        DocumentEnd,
        PageUp,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        PageDown,
        ShiftNewline,
        Find,
        GoToHeading,
        OpenRecent,
        OpenPreferences,
        InsertTable,
        Export,
        Replace,
        ReplaceAll,
        FindNext,
        FindPrevious,
        Cancel,
        SelectPageUp,
        SelectPageDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectHome,
        SelectEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        SelectAll,
        Newline,
        Tab,
        Outdent,
        CopyAsHtml,
        Copy,
        Cut,
        Paste,
        PastePlain,
        Undo,
        Redo,
        Save,
        SaveAs,
        ToggleFrameStats,
        ToggleOutline,
        ToggleTextMode,
        ToggleViewMode,
        CloseWindow,
        ToggleNotePin,
        ToggleBold,
        ToggleItalic,
        ToggleInlineCode,
        ToggleStrike,
        ToggleHighlight,
        InsertLink,
        Heading1,
        Heading2,
        Heading3,
        Heading4,
        Heading5,
        Heading6,
        ClearHeadings,
        MoveLineUp,
        MoveLineDown,
        DuplicateLine,
        JumpBack,
        JumpForward,
        ToggleTypewriterMode,
        CleanBlankLines,
    ]
);

/// Key context the bindings below apply in.
pub const KEY_CONTEXT: &str = "Editor";

/// One customizable keyboard shortcut shown in the Settings panel's Shortcuts tab.
#[derive(Clone, Copy, Debug)]
pub struct ShortcutSpec {
    /// GPUI action name (e.g. `"editor::Save"`, `"tachyon::Open"`).
    pub id: &'static str,
    /// Chinese display label in the Settings panel.
    pub label: &'static str,
    /// Category heading in the Shortcuts tab.
    pub group: &'static str,
    /// Default GPUI keystroke syntax (`""` if unbound by default).
    pub default: &'static str,
}

impl ShortcutSpec {
    const fn new(
        id: &'static str,
        label: &'static str,
        group: &'static str,
        default: &'static str,
    ) -> Self {
        Self { id, label, group, default }
    }
}

/// Every user-customizable action and its default binding.
pub const CUSTOMIZABLE_SHORTCUTS: &[ShortcutSpec] = &[
    ShortcutSpec::new("tachyon::NewWindow", "新建窗口", "文件", "secondary-n"),
    ShortcutSpec::new("tachyon::Open", "打开文件", "文件", "secondary-o"),
    ShortcutSpec::new("editor::OpenRecent", "打开最近文件", "文件", "secondary-r"),
    ShortcutSpec::new("editor::Save", "保存", "文件", "secondary-s"),
    ShortcutSpec::new("editor::SaveAs", "另存为", "文件", "secondary-shift-s"),
    ShortcutSpec::new("editor::Export", "导出文档", "文件", ""),
    ShortcutSpec::new("editor::CloseWindow", "关闭窗口", "文件", "secondary-w"),
    ShortcutSpec::new("tachyon::Quit", "退出", "文件", "secondary-q"),
    ShortcutSpec::new("editor::Undo", "撤销", "编辑与查找", "secondary-z"),
    ShortcutSpec::new("editor::Redo", "重做", "编辑与查找", "secondary-shift-z"),
    ShortcutSpec::new("editor::Find", "查找", "编辑与查找", "secondary-f"),
    ShortcutSpec::new("editor::Replace", "替换", "编辑与查找", "ctrl-h"),
    ShortcutSpec::new("editor::FindNext", "查找下一个", "编辑与查找", "f3"),
    ShortcutSpec::new("editor::FindPrevious", "查找上一个", "编辑与查找", "shift-f3"),
    ShortcutSpec::new("editor::InsertTable", "插入表格", "编辑与查找", ""),
    ShortcutSpec::new("editor::CopyAsHtml", "复制为 HTML", "编辑与查找", "secondary-shift-c"),
    ShortcutSpec::new("editor::SelectAll", "全选", "编辑与查找", "secondary-a"),
    ShortcutSpec::new("editor::DocumentStart", "跳到文档开头", "编辑与查找", "ctrl-home"),
    ShortcutSpec::new("editor::DocumentEnd", "跳到文档末尾", "编辑与查找", "ctrl-end"),
    ShortcutSpec::new("editor::ToggleTextMode", "切换源码 / Markdown 模式", "视图与导航", "alt-/"),
    ShortcutSpec::new("editor::ToggleViewMode", "切换只读预览模式", "视图与导航", "ctrl-e"),
    ShortcutSpec::new("editor::ToggleOutline", "开关左侧目录", "视图与导航", ""),
    ShortcutSpec::new("editor::GoToHeading", "跳转到标题", "视图与导航", "secondary-shift-o"),
    ShortcutSpec::new("editor::ZoomIn", "放大", "视图与导航", "secondary-="),
    ShortcutSpec::new("editor::ZoomOut", "缩小", "视图与导航", "secondary--"),
    ShortcutSpec::new("editor::ZoomReset", "重置缩放", "视图与导航", "secondary-0"),
    ShortcutSpec::new("editor::ToggleFrameStats", "帧时间性能浮层", "视图与导航", "ctrl-alt-f"),
    ShortcutSpec::new("editor::OpenPreferences", "打开设置面板", "视图与导航", "secondary-,"),
    ShortcutSpec::new("editor::ToggleBold", "加粗", "排版", "secondary-b"),
    ShortcutSpec::new("editor::ToggleItalic", "斜体", "排版", "secondary-i"),
    ShortcutSpec::new("editor::ToggleInlineCode", "行内代码", "排版", "secondary-shift-k"),
    ShortcutSpec::new("editor::ToggleStrike", "删除线", "排版", "secondary-shift-x"),
    ShortcutSpec::new("editor::ToggleHighlight", "高亮", "排版", "secondary-shift-h"),
    ShortcutSpec::new("editor::InsertLink", "插入链接", "排版", "secondary-k"),
    ShortcutSpec::new("editor::Heading1", "一级标题", "排版", "secondary-1"),
    ShortcutSpec::new("editor::Heading2", "二级标题", "排版", "secondary-2"),
    ShortcutSpec::new("editor::Heading3", "三级标题", "排版", "secondary-3"),
    ShortcutSpec::new("editor::Heading4", "四级标题", "排版", "secondary-4"),
    ShortcutSpec::new("editor::Heading5", "五级标题", "排版", "secondary-5"),
    ShortcutSpec::new("editor::Heading6", "六级标题", "排版", "secondary-6"),
    ShortcutSpec::new("editor::ClearHeadings", "取消选中标题", "排版", ""),
    ShortcutSpec::new("editor::MoveLineUp", "上移当前行", "编辑与查找", "alt-up"),
    ShortcutSpec::new("editor::MoveLineDown", "下移当前行", "编辑与查找", "alt-down"),
    ShortcutSpec::new("editor::DuplicateLine", "复制当前行", "编辑与查找", "secondary-shift-d"),
    ShortcutSpec::new("editor::CleanBlankLines", "清理多余空行", "编辑与查找", ""),
    ShortcutSpec::new("editor::JumpBack", "返回上次光标位置", "视图与导航", "alt-left"),
    ShortcutSpec::new("editor::JumpForward", "前进到下一光标位置", "视图与导航", "alt-right"),
    ShortcutSpec::new("editor::ToggleTypewriterMode", "打字机模式", "视图与导航", ""),
];

/// Converts a recorded GPUI `Keystroke` into a `Keystroke::parse`-compatible binding string.
/// Returns `None` for bare modifier presses that cannot be bound on their own.
pub(crate) fn keystroke_to_binding_str(keystroke: &gpui::Keystroke) -> Option<String> {
    let key = keystroke.key.to_lowercase();
    if key.is_empty()
        || matches!(
            key.as_str(),
            "control"
                | "shift"
                | "alt"
                | "platform"
                | "meta"
                | "super"
                | "command"
                | "win"
                | "fn"
                | "function"
                | "capslock"
        )
    {
        return None;
    }
    let m = keystroke.modifiers;
    let mut parts: Vec<&str> = Vec::new();
    if m.control {
        parts.push("ctrl");
    }
    if m.alt {
        parts.push("alt");
    }
    if m.shift {
        parts.push("shift");
    }
    if m.platform {
        parts.push(if cfg!(target_os = "macos") { "cmd" } else { "win" });
    }
    if m.function {
        parts.push("fn");
    }
    parts.push(&key);
    let binding = parts.join("-");
    gpui::Keystroke::parse(&binding).ok()?;
    Some(binding)
}

/// Formats a GPUI keystroke string (`"secondary-shift-s"`, `"alt-/"`) for human display
/// (`"Ctrl+Shift+S"`, `"Alt+/"`, or `"未绑定"` when empty).
pub(crate) fn format_binding_display(binding: &str) -> String {
    if binding.is_empty() {
        return "未绑定".to_owned();
    }
    let Ok(ks) = gpui::Keystroke::parse(binding) else {
        return binding.to_owned();
    };
    let m = ks.modifiers;
    let mac = cfg!(target_os = "macos");
    let mut parts: Vec<String> = Vec::new();
    if m.platform && mac {
        parts.push("Cmd".to_owned());
    }
    if m.control {
        parts.push("Ctrl".to_owned());
    }
    if m.alt {
        parts.push(if mac { "Option" } else { "Alt" }.to_owned());
    }
    if m.shift {
        parts.push("Shift".to_owned());
    }
    if m.platform && !mac {
        parts.push("Win".to_owned());
    }
    if m.function {
        parts.push("Fn".to_owned());
    }
    let key = match ks.key.as_str() {
        "pageup" => "PageUp".to_owned(),
        "pagedown" => "PageDown".to_owned(),
        "escape" => "Esc".to_owned(),
        "space" => "Space".to_owned(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        }
    };
    parts.push(key);
    parts.join("+")
}

/// Default key bindings. `secondary` is Cmd on macOS and Ctrl elsewhere.
pub fn key_bindings() -> Vec<KeyBinding> {
    key_bindings_for(&crate::settings::Settings::default())
}

/// Editor key bindings with any user overrides from `settings.shortcuts` applied.
pub fn key_bindings_for(settings: &crate::settings::Settings) -> Vec<KeyBinding> {
    let c = Some(KEY_CONTEXT);
    let mut bindings = vec![
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("shift-backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, c),
        KeyBinding::new("alt-backspace", DeleteWordLeft, c),
        KeyBinding::new("ctrl-delete", DeleteWordRight, c),
        KeyBinding::new("alt-delete", DeleteWordRight, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("ctrl-left", WordLeft, c),
        KeyBinding::new("alt-left", WordLeft, c),
        KeyBinding::new("ctrl-right", WordRight, c),
        KeyBinding::new("alt-right", WordRight, c),
        KeyBinding::new("home", Home, c),
        KeyBinding::new("cmd-left", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new("cmd-right", End, c),
        KeyBinding::new("secondary-enter", ReplaceAll, c),
        KeyBinding::new("escape", Cancel, c),
        KeyBinding::new("pageup", PageUp, c),
        KeyBinding::new("pagedown", PageDown, c),
        KeyBinding::new("shift-pageup", SelectPageUp, c),
        KeyBinding::new("shift-pagedown", SelectPageDown, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, c),
        KeyBinding::new("alt-shift-left", SelectWordLeft, c),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, c),
        KeyBinding::new("alt-shift-right", SelectWordRight, c),
        KeyBinding::new("shift-home", SelectHome, c),
        KeyBinding::new("shift-end", SelectEnd, c),
        KeyBinding::new("ctrl-shift-home", SelectDocumentStart, c),
        KeyBinding::new("cmd-shift-up", SelectDocumentStart, c),
        KeyBinding::new("ctrl-shift-end", SelectDocumentEnd, c),
        KeyBinding::new("cmd-shift-down", SelectDocumentEnd, c),
        KeyBinding::new("enter", Newline, c),
        KeyBinding::new("shift-enter", ShiftNewline, c),
        KeyBinding::new("tab", Tab, c),
        KeyBinding::new("shift-tab", Outdent, c),
        KeyBinding::new("secondary-c", Copy, c),
        KeyBinding::new("ctrl-insert", Copy, c),
        KeyBinding::new("secondary-x", Cut, c),
        KeyBinding::new("shift-delete", Cut, c),
        KeyBinding::new("secondary-v", Paste, c),
        KeyBinding::new("secondary-shift-v", PastePlain, c),
        KeyBinding::new("shift-insert", Paste, c),
    ];

    let mut bind = |id: &str, defaults: &[&str], make: fn(&str, Option<&str>) -> KeyBinding| {
        if let Some(custom) = settings.shortcuts.get(id) {
            if !custom.is_empty() && gpui::Keystroke::parse(custom).is_ok() {
                bindings.push(make(custom, c));
            }
        } else {
            for &key in defaults {
                if !key.is_empty() {
                    bindings.push(make(key, c));
                }
            }
        }
    };

    bind("editor::DocumentStart", &["ctrl-home", "cmd-up"], |k, c| {
        KeyBinding::new(k, DocumentStart, c)
    });
    bind("editor::DocumentEnd", &["ctrl-end", "cmd-down"], |k, c| {
        KeyBinding::new(k, DocumentEnd, c)
    });
    bind("editor::Find", &["secondary-f"], |k, c| KeyBinding::new(k, Find, c));
    bind("editor::GoToHeading", &["secondary-shift-o"], |k, c| KeyBinding::new(k, GoToHeading, c));
    bind("editor::OpenRecent", &["secondary-r", "secondary-p"], |k, c| {
        KeyBinding::new(k, OpenRecent, c)
    });
    bind("editor::OpenPreferences", &["secondary-,"], |k, c| {
        KeyBinding::new(k, OpenPreferences, c)
    });
    bind("editor::InsertTable", &[], |k, c| KeyBinding::new(k, InsertTable, c));
    bind("editor::Export", &[], |k, c| KeyBinding::new(k, Export, c));
    bind("editor::ToggleOutline", &[], |k, c| KeyBinding::new(k, ToggleOutline, c));
    bind("editor::Replace", &["ctrl-h", "cmd-alt-f"], |k, c| KeyBinding::new(k, Replace, c));
    bind("editor::FindNext", &["f3", "secondary-g"], |k, c| KeyBinding::new(k, FindNext, c));
    bind("editor::FindPrevious", &["shift-f3", "secondary-shift-g"], |k, c| {
        KeyBinding::new(k, FindPrevious, c)
    });
    bind("editor::ZoomIn", &["secondary-=", "secondary-+", "secondary-shift-="], |k, c| {
        KeyBinding::new(k, ZoomIn, c)
    });
    bind("editor::ZoomOut", &["secondary--"], |k, c| KeyBinding::new(k, ZoomOut, c));
    bind("editor::ZoomReset", &["secondary-0"], |k, c| KeyBinding::new(k, ZoomReset, c));
    bind("editor::SelectAll", &["secondary-a"], |k, c| KeyBinding::new(k, SelectAll, c));
    bind("editor::CopyAsHtml", &["secondary-shift-c"], |k, c| KeyBinding::new(k, CopyAsHtml, c));
    bind("editor::Undo", &["secondary-z"], |k, c| KeyBinding::new(k, Undo, c));
    bind("editor::Redo", &["secondary-shift-z", "ctrl-y"], |k, c| KeyBinding::new(k, Redo, c));
    bind("editor::Save", &["secondary-s"], |k, c| KeyBinding::new(k, Save, c));
    bind("editor::SaveAs", &["secondary-shift-s"], |k, c| KeyBinding::new(k, SaveAs, c));
    bind("editor::ToggleFrameStats", &["ctrl-alt-f"], |k, c| {
        KeyBinding::new(k, ToggleFrameStats, c)
    });
    bind("editor::ToggleTextMode", &["alt-/"], |k, c| KeyBinding::new(k, ToggleTextMode, c));
    bind("editor::ToggleViewMode", &["ctrl-e"], |k, c| KeyBinding::new(k, ToggleViewMode, c));
    bind("editor::CloseWindow", &["secondary-w"], |k, c| KeyBinding::new(k, CloseWindow, c));
    bind("editor::ToggleNotePin", &["ctrl-shift-t"], |k, c| KeyBinding::new(k, ToggleNotePin, c));
    bind("editor::ToggleBold", &["secondary-b"], |k, c| KeyBinding::new(k, ToggleBold, c));
    bind("editor::ToggleItalic", &["secondary-i"], |k, c| KeyBinding::new(k, ToggleItalic, c));
    bind("editor::ToggleInlineCode", &["secondary-shift-k"], |k, c| {
        KeyBinding::new(k, ToggleInlineCode, c)
    });
    bind("editor::ToggleStrike", &["secondary-shift-x"], |k, c| {
        KeyBinding::new(k, ToggleStrike, c)
    });
    bind("editor::ToggleHighlight", &["secondary-shift-h"], |k, c| {
        KeyBinding::new(k, ToggleHighlight, c)
    });
    bind("editor::InsertLink", &["secondary-k"], |k, c| KeyBinding::new(k, InsertLink, c));
    bind("editor::Heading1", &["secondary-1"], |k, c| KeyBinding::new(k, Heading1, c));
    bind("editor::Heading2", &["secondary-2"], |k, c| KeyBinding::new(k, Heading2, c));
    bind("editor::Heading3", &["secondary-3"], |k, c| KeyBinding::new(k, Heading3, c));
    bind("editor::Heading4", &["secondary-4"], |k, c| KeyBinding::new(k, Heading4, c));
    bind("editor::Heading5", &["secondary-5"], |k, c| KeyBinding::new(k, Heading5, c));
    bind("editor::Heading6", &["secondary-6"], |k, c| KeyBinding::new(k, Heading6, c));
    bind("editor::ClearHeadings", &[], |k, c| KeyBinding::new(k, ClearHeadings, c));
    bind("editor::MoveLineUp", &["alt-up"], |k, c| KeyBinding::new(k, MoveLineUp, c));
    bind("editor::MoveLineDown", &["alt-down"], |k, c| KeyBinding::new(k, MoveLineDown, c));
    bind("editor::DuplicateLine", &["secondary-shift-d"], |k, c| {
        KeyBinding::new(k, DuplicateLine, c)
    });
    bind("editor::CleanBlankLines", &[], |k, c| KeyBinding::new(k, CleanBlankLines, c));
    bind("editor::JumpBack", &["alt-left"], |k, c| KeyBinding::new(k, JumpBack, c));
    bind("editor::JumpForward", &["alt-right"], |k, c| KeyBinding::new(k, JumpForward, c));
    bind("editor::ToggleTypewriterMode", &[], |k, c| KeyBinding::new(k, ToggleTypewriterMode, c));

    bindings
}

/// How far the pointer may move between press and release and still count as a click.
const CLICK_SLOP: Pixels = px(4.);

/// What a refused edit says while in view mode.
const VIEW_MODE_NOTICE: &str = "View mode \u{2014} Ctrl+E to edit";

/// Typing pauses longer than this start a new undo group.
const UNDO_GROUP_PAUSE: Duration = Duration::from_millis(1000);

/// Maps an index into a laid-out piece of text to a document offset.
#[derive(Clone)]
pub(crate) enum TextTarget {
    /// Raw block source: `base + index`.
    Raw { base: usize },
    /// Rendered text: the index is a visible offset from `visible_base` in
    /// the block's IR, mapped back to source through its source map.
    Rendered { block_start: usize, visible_base: usize, parsed: Arc<ParsedBlock> },
}

impl TextTarget {
    pub(crate) fn offset(&self, index: usize) -> usize {
        match self {
            TextTarget::Raw { base } => base + index,
            TextTarget::Rendered { block_start, visible_base, parsed } => {
                block_start + parsed.ir.visible_to_source(visible_base + index)
            }
        }
    }
}

pub struct Editor {
    pub(crate) doc: Document,
    pub(crate) selection: Range<usize>,
    pub(crate) reversed: bool,
    pub(crate) marked: Option<Range<usize>>,
    goal_x: Option<Pixels>,
    pub(crate) list: ListState,
    pub(crate) focus: FocusHandle,
    pub(crate) theme: Theme,
    /// The text column's width setting (`Settings::content_width`); resolved into
    /// `theme.content_width` fresh every frame from the current window size and zoom
    /// (`Editor::render`), so a resize alone re-wraps blocks without a settings round-trip.
    pub(crate) content_width: crate::settings::ContentWidth,
    /// `theme.content_width` as resolved last frame: `Editor::render` remeasures the list
    /// (`ListState::remeasure`) whenever the resolved value actually changes, whatever the
    /// cause - a window resize changing a percentage width just as much as a settings save or
    /// zoom changing a pixel one - since `ListState` caches each item's own measured size and
    /// nothing else would tell it that this block's available width, and so its wrapped height,
    /// changed underneath it.
    pub(crate) resolved_content_width: Option<Pixels>,
    /// Last viewport-derived bottom overscroll padding applied to the final block so the user can
    /// scroll the last line comfortably above the bottom edge of the window.
    pub(crate) resolved_bottom_overscroll: Pixels,
    /// The theme follows an [`AppearanceHint`] that GPUI's window appearance has not caught up
    /// with yet; until it does, the window's (default) appearance is ignored.
    appearance_unconfirmed: bool,
    /// Block (and leaf within it) shown raw, as last laid out.
    active: Option<(BlockId, Option<usize>)>,
    /// Whether the caret's block renders raw. Left by `Editor::cancel` without losing the
    /// caret: `Editor::active_block`/`Editor::update_active` then report no active block, so
    /// every block renders and the caret is not painted. The next click, keystroke, caret
    /// movement or edit turns it back on (`Editor::move_to`, `Editor::after_edit`),
    /// re-entering at the caret's kept offset.
    pub(crate) editing: bool,
    /// View mode: the text is read-only. No block turns raw and no caret is drawn (`editing`
    /// stays off), a click or drag selects rendered text for copying, a plain click follows a
    /// link, and typing, pasting and undo are refused with a notice (`Editor::refuse_edit`).
    /// Task boxes still toggle (`Editor::toggle_task_at`). `Ctrl+E` flips it; a sticky note
    /// remembers it across restarts.
    pub(crate) locked: bool,
    /// Layout of the active block's raw text as last painted, with the
    /// document offset of its first byte.
    pub(crate) active_layout: Option<(TextLayout, usize)>,
    parse_task: Option<Task<()>>,
    /// A large paste being prepared off the UI thread; applied when ready, or right away
    /// before input that cannot simply queue after it (see `flush_pending_paste`). Plain typed
    /// text queues on it instead, to land right after it (see `replace_text_in_range`).
    pending_paste: Option<PendingPaste>,
    /// The find bar, when open.
    pub(crate) find: Option<crate::find::FindState>,
    /// The open picker (Go to heading, Open recent, Insert table).
    pub(crate) picker: Option<crate::picker::Picker>,
    /// The Settings panel modal (`settings_panel.rs`), `None` while closed.
    pub(crate) settings_panel: Option<crate::settings_panel::SettingsPanelState>,
    /// Whether the top-toolbar "打开" dropdown submenu is open.
    pub(crate) open_menu_open: bool,
    /// `BlockId` of `list.logical_scroll_top().item_ix` snapshotted right before an edit/reparse
    /// so `apply_splices` can track the exact block across look-behind `N -> M` splices (e.g.
    /// `old = 58..60, new_len = 3`) instead of yanking back to `old.start`.
    scroll_top_block_id: Option<BlockId>,
    /// One-shot guard for the post-paint off-screen caret recovery in `render.rs`.
    pub(crate) reveal_recovery_used: bool,
    /// When `Some((block_index, desired_viewport_y))`, the next reveal places the caret line
    /// (or estimated position within `block_index` in read-only view mode) at
    /// `desired_viewport_y` from the viewport top, or vertically centered when `None`.
    pub(crate) reveal_target_y: Option<(usize, Option<Pixels>)>,
    /// Last observed caret Y offset from the top of the list viewport while editing.
    pub(crate) last_caret_viewport_y: Option<Pixels>,
    /// Keep the active line near the upper-middle of the viewport while editing (synced from
    /// `Settings::typewriter_mode`).
    pub(crate) typewriter_mode: bool,
    /// Caret offset jump history for `Alt+Left` / `Alt+Right` navigation.
    pub(crate) jump_back: Vec<usize>,
    pub(crate) jump_forward: Vec<usize>,
    navigating_jump: bool,
    /// Left-hand outline sidebar (`outline.rs`), `None` while closed.
    pub(crate) outline: Option<crate::outline::OutlineState>,
    /// Preserved heading fold state when closing and reopening the outline sidebar in this window.
    pub(crate) outline_collapsed: Option<std::collections::HashSet<BlockId>>,
    /// When `true`, the outline sidebar tracks the viewport's top visible block (after scrolling)
    /// rather than the caret position, until the user moves the caret or clicks an outline row.
    pub(crate) outline_follow_scroll: bool,
    /// Suppresses one programmatic `scrollbar_scrolled` callback triggered by `jump_to_outline`.
    pub(crate) outline_skip_scroll_sync: bool,
    /// Highlighted row index in the caret-anchored image path autocomplete dropdown (`media.rs`).
    pub(crate) image_candidate_selected: usize,
    /// Highlighted row index in the caret-anchored LaTeX math hint popup (`math.rs`).
    pub(crate) math_hint_selected: usize,
    /// Highlighted row index in the caret-anchored `#heading` link autocomplete popup (`links.rs`).
    pub(crate) heading_link_selected: usize,
    /// Width of the left outline sidebar in logical pixels at 100 % zoom (drag-resized in place).
    pub(crate) outline_width_px: f32,
    /// Whether the user is currently dragging the left or right edge of the Markdown content
    /// column to resize `content_width`.
    pub(crate) content_resizing: bool,
    /// Whether the pointer is hovering over a content-column resize handle.
    pub(crate) content_resize_hover: bool,
    last_edit: Option<Instant>,
    /// The cursor moved without typing since the last edit.
    moved_since_edit: bool,
    pub(crate) selecting: bool,
    /// View mode: the offset of a link the mouse button is held down on, followed when it is
    /// released without having become a drag (`Editor::mouse_released`).
    pub(crate) press_on_link: Option<(usize, Point<Pixels>)>,
    /// Where the press that is being handed to `mouse_down` happened, set by the text's own
    /// handler just before (`render::with_mouse`); `mouse_down` takes it.
    pub(crate) press_position: Option<Point<Pixels>>,
    /// The caret should be scrolled into view at the next paint.
    pub(crate) reveal: bool,
    /// Block indices the list drew in the last completed frame, and the
    /// ones it is rendering in the current one.
    pub(crate) rendered: Range<usize>,
    pub(crate) rendering: Option<Range<usize>>,
    /// This frame's viewport bounds and each of `rendered`'s blocks' own on-screen bounds,
    /// snapshotted from `self.list` (see `Render::render`) before the list element's own layout
    /// pass borrows its `ListState` for the frame: `render_window` reads these instead of
    /// calling `ListState::viewport_bounds`/`bounds_for_item` directly, which would re-enter
    /// that same borrow from inside the list's own `render_item` callback and panic.
    pub(crate) window_viewport: Bounds<Pixels>,
    pub(crate) window_item_bounds: std::collections::HashMap<usize, Bounds<Pixels>>,
    /// Cache of [`tachyon_doc::plain_chunk_lens`]'s split of the last oversized raw block
    /// [`crate::render::Editor::render_raw`] handled: recomputing it (a byte/line scan of the
    /// whole block) on every repaint that touches this block - a font-swap
    /// `ListState::remeasure`, the caret blinking, or any other frame with no edit in between -
    /// cost as much as the whole block regardless of how few of its chunks a window actually
    /// draws (the cause of a measured ~79 ms frame on a 15 MiB block with no blank lines).
    /// Keyed by the range and the buffer's version (an edit always changes the version); one
    /// slot, since only one block ever needs this at a time (`DocMode::Plain`'s own blocks are
    /// already small enough never to reach `RAW_SPLIT_THRESHOLD`).
    pub(crate) raw_chunk_cache: Option<(Range<usize>, u64, Vec<usize>)>,
    /// Cache of the per-line height estimate `render_rendered` builds for a windowed
    /// (`ir.lines.len() > LINE_SPLIT_THRESHOLD`) non-active block, for the same reason as
    /// `raw_chunk_cache`. Keyed by the block's own `Arc<ParsedBlock>` (kept alive here so a
    /// pointer comparison can never alias a dropped-and-reallocated one), unchanged across
    /// frames unless the block is actually reparsed.
    pub(crate) rendered_heights_cache: Option<(Arc<ParsedBlock>, Vec<Pixels>)>,
    /// Mermaid diagrams rendered for this window (`mermaid.rs`), by source and theme.
    pub(crate) diagrams: crate::mermaid::Diagrams,
    /// Per-window rendered LaTeX SVG formula cache (`math.rs`).
    pub(crate) math_diagrams: crate::math::MathDiagrams,
    /// `Settings::mermaid` as last applied to this window (`apply_settings`).
    pub(crate) mermaid_shown: bool,
    /// Whether the collapsible YAML frontmatter metadata card at the top of the file is expanded.
    pub(crate) frontmatter_expanded: bool,
    /// Window-coordinate y of the bottom edge of the open find bar overlay, refreshed every
    /// frame it renders (see `render::find_bar`); `reveal_caret_at` keeps revealed content below
    /// it so the bar (which floats over the document without reflowing it) never hides the
    /// target. Stale while the bar is closed, but then unused.
    pub(crate) find_bar_bottom: Pixels,
    /// Whether the document caret's quad was painted during the last completed frame. False
    /// while the find bar or a picker holds typing, so only the field's own caret is visible.
    pub(crate) caret_painted: bool,
    pub(crate) file: Option<PathBuf>,
    /// The buffer's undo/redo history position ([`tachyon_text::Buffer::history_position`]) at
    /// the last save or load: `is_modified` compares against this, so undo/redo back to exactly
    /// this point clears the dirty marker, not only "no edit happened since" - an O(1) integer
    /// compare, never a whole-buffer scan, even on a huge document.
    pub(crate) saved_history_position: u64,
    /// The file's modification time and size as last read or written (see `disk`).
    pub(crate) disk_stamp: Option<crate::disk::DiskStamp>,
    /// Cached local-time string of the latest save/load timestamp (e.g. `15:02:18`, `12-22 17:49`)
    /// shown in the bottom-left corner badge; recomputed only on load/reload/save, never per frame.
    pub(crate) last_saved_time: Option<SharedString>,
    /// The file changed on disk while the document had unsaved changes: Save asks first.
    pub(crate) disk_changed: bool,
    /// Persistent top banner when an external change is detected in `Prompt` mode (or while
    /// modified); holds the observed `DiskStamp` until reloaded or manually dismissed.
    pub(crate) disk_banner: Option<crate::disk::DiskStamp>,
    /// Last externally-changed `DiskStamp` manually dismissed by clicking `✕`, so the background
    /// watcher does not re-open the banner for the same modification.
    pub(crate) disk_banner_dismissed: Option<crate::disk::DiskStamp>,
    /// Periodic background disk-stamp watcher started after the first frame.
    pub(crate) _disk_watch: Option<Task<()>>,
    /// Transient startup prompt offering to reopen the last opened file (auto-dismisses in 5 s).
    pub(crate) last_file_prompt: Option<PathBuf>,
    /// 5-second auto-dismiss timer for `last_file_prompt`.
    pub(crate) _last_file_timer: Option<Task<()>>,
    /// This document's backup file, once it has had unsaved changes (see `backup`).
    pub(crate) backup_slot: Option<PathBuf>,
    /// Buffer version last written to the backup.
    pub(crate) backed_up_version: Option<u64>,
    /// The pending backup write.
    pub(crate) backup_task: Option<Task<()>>,
    /// The pending debounced auto-save write for regular files (`Settings::auto_save`).
    pub(crate) auto_save_task: Option<Task<()>>,
    /// Window title last set, to avoid resetting it every frame.
    shown_title: Option<String>,
    /// Frame-time overlay, when shown.
    pub(crate) frame_stats: Option<crate::frame_stats::FrameStats>,
    /// Per-frame timing log, when `TACHYON_FRAME_LOG` names a file.
    pub(crate) frame_log: Option<crate::frame_log::FrameLog>,
    /// Some of the file's bytes were not valid UTF-8 and were replaced with U+FFFD when it was
    /// read: saving would change its bytes, so `save`/`save_as` warn first.
    pub(crate) lossy: bool,
    /// A one-line notice shown at the top of the view (currently only the oversized-Markdown
    /// fallback; see `disk::oversized_markdown_notice`).
    pub(crate) notice: Option<SharedString>,
    /// A one-line notice from the application rather than about this document (a sticky-note
    /// hotkey that another app already holds). Shown when `notice` is empty, and kept when the
    /// document is replaced, unlike `notice`: it is often set while a file is still loading.
    pub(crate) app_notice: Option<SharedString>,
    /// The window's placement (normal rectangle, maximized) as last seen while it was on screen,
    /// kept current by bounds and visibility observers (`with_document`). The session file saves
    /// this rather than the window's state at save time, so a window that is minimized when the
    /// session is saved comes back as it was before it was minimized. `None` until the window is
    /// first seen on screen.
    pub(crate) last_placement: Option<(Bounds<Pixels>, bool)>,
    /// Fixed window title, if set: for a special document whose title should not follow the
    /// usual file-name / scratch-buffer rule (the What's new window; see `tachyon::whats_new`).
    /// Set once, right after the editor is created (`set_title_override`); nothing clears it.
    title_override: Option<String>,
    /// Sticky-note state (`notes.rs`): `Some` only for a sticky note window
    /// (`Editor::make_note`), `None` for an ordinary editor window.
    pub(crate) note: Option<crate::notes::NoteState>,
    /// Overlay scrollbar (`scrollbar.rs`). The thumb is painted only while `scrollbar_visible`
    /// or `scrollbar_edge` is set. `scrollbar_generation` drops a hide timer that a later scroll
    /// has already replaced.
    pub(crate) scrollbar_visible: bool,
    pub(crate) scrollbar_edge: bool,
    pub(crate) scrollbar_generation: u64,
    pub(crate) scrollbar_hide: Option<Task<()>>,
    /// Active middle-mouse-button auto-scroll state (`scrollbar.rs`), `None` while inactive.
    pub(crate) autoscroll: Option<crate::scrollbar::AutoScroll>,
    /// Open right-click context menu anchor (`None` while closed).
    pub(crate) context_menu: Option<Point<Pixels>>,
    /// Brief zoom percentage badge (e.g. `"125%"`) shown for 1.5 s after zooming.
    pub(crate) zoom_badge: Option<(String, Task<()>)>,
    /// Markdown heading blocks whose section content is currently folded in the document body.
    pub(crate) folded_headings: std::collections::HashSet<BlockId>,
    /// Per-JSON-code-block set of folded 0-based opening line numbers (`json_fold.rs`).
    pub(crate) folded_json_lines:
        std::collections::HashMap<BlockId, std::collections::HashSet<usize>>,
    /// Pointer offset from the thumb's top, captured on mouse-down (`scrollbar_drag_started`)
    /// and held for the rest of the drag so the thumb does not jump to re-center under the
    /// pointer when it was grabbed off-center.
    pub(crate) scrollbar_drag_offset: Pixels,
}

/// Zoom levels `Ctrl+=` and `Ctrl+-` step through, as in browsers.
const ZOOM_STEPS: [f32; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2., 2.5, 3.];

/// Parsed YAML frontmatter span `(byte_end, end_block_exclusive, fields)`.
pub(crate) type FrontmatterInfo = (usize, usize, Vec<(String, String)>);

impl Editor {
    pub fn new(text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_document(Document::new(text), window, cx)
    }

    /// Takes a document parsed elsewhere (e.g. on a background thread).
    pub fn with_document(doc: Document, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let editor = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            editor.update(cx, |editor, cx| editor.should_close(window, cx)).unwrap_or(true)
        });
        cx.on_next_frame(window, |editor, window, cx| {
            editor.resolve_code_font(window, cx);
            editor.start_disk_watch(window, cx);
        });
        cx.observe_window_appearance(window, |editor, window, cx| {
            editor.follow_appearance(window, cx);
        })
        .detach();
        cx.observe_window_activation(window, |editor, window, cx| {
            if window.is_window_active() {
                editor.check_disk(window, cx);
            }
            editor.apply_note_opacity(window, cx);
            editor.apply_note_pin(window);
        })
        .detach();
        cx.observe_window_bounds(window, |editor, window, _| editor.note_placement(window))
            .detach();
        cx.observe_window_visibility(window, |editor, _, window, _| editor.note_placement(window))
            .detach();
        let list = ListState::new(doc.blocks().len(), ListAlignment::Top, px(1000.));
        let scroll_editor = cx.entity().downgrade();
        list.set_scroll_handler(move |_, window, cx| {
            if let Some(editor) = scroll_editor.upgrade() {
                editor.update(cx, |editor, cx| editor.scrollbar_scrolled(window, cx));
            }
        });
        let reported = is_dark(window.appearance());
        let hint = cx.try_global::<AppearanceHint>().map(|hint| hint.dark);
        let settings = cx.try_global::<crate::Settings>().cloned().unwrap_or_default();
        let mut editor = Editor {
            doc,
            selection: 0..0,
            reversed: false,
            marked: None,
            goal_x: None,
            list,
            focus,
            theme: Theme::for_dark(settings.dark(hint.unwrap_or(reported)))
                .with_font_family(&settings.font_family, window)
                .with_code_font_family(&settings.code_font_family)
                .with_code_theme(settings.code_theme)
                .zoomed(settings.zoom),
            content_width: settings.content_width,
            resolved_content_width: None,
            resolved_bottom_overscroll: px(0.),
            appearance_unconfirmed: settings.theme == crate::ThemeChoice::System
                && hint.is_some_and(|dark| dark != reported),
            active: None,
            editing: true,
            locked: false,
            active_layout: None,
            parse_task: None,
            pending_paste: None,
            find: None,
            picker: None,
            settings_panel: None,
            open_menu_open: false,
            scroll_top_block_id: None,
            reveal_recovery_used: false,
            reveal_target_y: None,
            last_caret_viewport_y: None,
            typewriter_mode: settings.typewriter_mode,
            jump_back: Vec::new(),
            jump_forward: Vec::new(),
            navigating_jump: false,
            outline: if settings.outline_open {
                Some(crate::outline::OutlineState::new(settings.zoom))
            } else {
                None
            },
            outline_collapsed: None,
            outline_follow_scroll: false,
            outline_skip_scroll_sync: false,
            image_candidate_selected: 0,
            math_hint_selected: 0,
            heading_link_selected: 0,
            outline_width_px: settings.outline_width,
            content_resizing: false,
            content_resize_hover: false,
            last_edit: None,
            moved_since_edit: false,
            selecting: false,
            press_on_link: None,
            press_position: None,
            reveal: false,
            rendered: 0..0,
            rendering: None,
            window_viewport: Bounds::default(),
            window_item_bounds: std::collections::HashMap::new(),
            raw_chunk_cache: None,
            rendered_heights_cache: None,
            diagrams: Default::default(),
            math_diagrams: Default::default(),
            mermaid_shown: settings.mermaid,
            frontmatter_expanded: false,
            find_bar_bottom: px(0.),
            caret_painted: false,
            file: None,
            saved_history_position: 0,
            disk_stamp: None,
            last_saved_time: None,
            disk_changed: false,
            disk_banner: None,
            disk_banner_dismissed: None,
            _disk_watch: None,
            last_file_prompt: None,
            _last_file_timer: None,
            backup_slot: None,
            backed_up_version: None,
            backup_task: None,
            auto_save_task: None,
            shown_title: None,
            frame_stats: None,
            frame_log: crate::frame_log::FrameLog::from_env(),
            lossy: false,
            notice: None,
            app_notice: None,
            last_placement: None,
            title_override: None,
            note: None,
            scrollbar_visible: false,
            scrollbar_edge: false,
            scrollbar_generation: 0,
            scrollbar_hide: None,
            autoscroll: None,
            context_menu: None,
            zoom_badge: None,
            folded_headings: std::collections::HashSet::new(),
            folded_json_lines: std::collections::HashMap::new(),
            scrollbar_drag_offset: px(0.),
        };
        editor.doc.take_splices();
        editor.update_active();
        editor.reparse(0, cx);
        editor
    }

    /// How this window renders a single newline in a paragraph: as typed in a sticky note (a
    /// scratchpad where each line is deliberate), as a space everywhere else, so hard-wrapped
    /// Markdown files reflow to the window as the spec says.
    pub(crate) fn soft_breaks(&self) -> tachyon_md::SoftBreaks {
        if self.is_note() { tachyon_md::SoftBreaks::Line } else { tachyon_md::SoftBreaks::Space }
    }

    /// Replaces the whole document (file load finished, new paste).
    pub fn set_document(&mut self, doc: Document, cx: &mut Context<Self>) {
        self.saved_history_position = doc.buffer().history_position();
        // A sticky note shows its lines as typed; everything else follows CommonMark. Decided
        // here, where every document that reaches a window passes, so no load path forgets it.
        self.doc = doc.with_soft_breaks(self.soft_breaks());
        self.doc.take_splices();
        self.lossy = false;
        self.notice = None;
        self.selection = 0..0;
        self.reversed = false;
        self.marked = None;
        self.active = None;
        self.active_layout = None;
        self.editing = !self.locked;
        self.parse_task = None;
        self.list.reset(self.doc.blocks().len());
        self.outline_follow_scroll = false;
        self.outline_skip_scroll_sync = false;
        self.reset_outline_fold();
        self.update_active();
        self.reparse(0, cx);
        cx.notify();
    }

    /// After opening a document file: when `Settings::open_at_end` is enabled (the default),
    /// places the caret at the end of the document and scrolls so the end fills the viewport.
    pub fn position_after_open(&mut self, cx: &mut Context<Self>) {
        let open_at_end = cx.try_global::<crate::Settings>().is_none_or(|s| s.open_at_end);
        if !open_at_end || self.doc.is_empty() {
            return;
        }
        let end = self.doc.len();
        self.selection = end..end;
        self.reversed = false;
        self.marked = None;
        self.goal_x = None;
        self.jump_back.clear();
        self.jump_forward.clear();
        self.update_active();
        if let Some(last) = self.doc.blocks().len().checked_sub(1) {
            self.list.scroll_to(ListOffset { item_ix: last, offset_in_item: px(0.) });
            self.reveal = true;
            self.reveal_recovery_used = false;
            self.reveal_target_y = Some((last, Some(px(10_000.))));
        }
        cx.notify();
    }

    /// After a file open, a session restore, or a whole-document paste: leave no block raw when
    /// `start_without_active_block` is on. The caret stays where it is; the next click or
    /// keystroke edits. Not used for a reload from disk or a paste into a document being typed.
    pub fn rest_after_load(&mut self, cx: &mut Context<Self>) {
        let rest = cx.try_global::<crate::Settings>().is_some_and(|s| s.start_without_active_block);
        if !rest {
            return;
        }
        self.editing = false;
        self.update_active();
        cx.notify();
    }

    pub fn document(&self) -> &Document {
        &self.doc
    }

    /// Detects a leading YAML frontmatter block (`---\n...\n---`) at offset 0 purely in the view
    /// layer (no `tachyon-md` parser changes). Returns `(byte_end, end_block_exclusive, fields)`.
    pub(crate) fn frontmatter_info(&self) -> Option<FrontmatterInfo> {
        if self.doc.mode() != DocMode::Markdown {
            return None;
        }
        let rope = self.doc.buffer().rope();
        let len = rope.len_bytes();
        if len < 4
            || rope.byte(0) != b'-'
            || rope.byte(1) != b'-'
            || rope.byte(2) != b'-'
            || (rope.byte(3) != b'\n' && rope.byte(3) != b'\r')
        {
            return None;
        }
        let mut scan_end = len.min(4096);
        while scan_end > 0 && scan_end < len && (rope.byte(scan_end) & 0xC0) == 0x80 {
            scan_end -= 1;
        }
        let head = rope.byte_slice(0..scan_end).to_string();
        let rest = if let Some(r) = head.strip_prefix("---\r\n") {
            r
        } else {
            head.strip_prefix("---\n")?
        };
        let prefix_len = head.len() - rest.len();
        let mut offset = 0usize;
        let mut fields = Vec::new();
        let mut closed_at = None;
        for line in rest.split_inclusive('\n') {
            let trimmed = line.trim_end_matches(['\r', '\n']);
            offset += line.len();
            if trimmed == "---" || trimmed == "..." {
                closed_at = Some(prefix_len + offset);
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                let key = k.trim();
                let val = v.trim();
                if !key.is_empty() && !key.starts_with('#') {
                    fields.push((key.to_owned(), val.to_owned()));
                }
            }
        }
        let byte_end = closed_at?;
        let end_block = self
            .doc
            .blocks()
            .iter()
            .enumerate()
            .take_while(|(i, _)| self.doc.block_range(*i).start < byte_end)
            .last()
            .map_or(1, |(i, _)| i + 1);
        Some((byte_end, end_block, fields))
    }

    /// Associates the editor with a file: saves go there and the current
    /// text counts as saved.
    pub fn set_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        crate::picker::RecentFiles::note(&path, cx);
        self.disk_stamp = crate::disk::DiskStamp::of(&path);
        self.update_last_saved_from_stamp(self.disk_stamp, false);
        self.disk_changed = false;
        self.disk_banner = None;
        self.disk_banner_dismissed = None;
        self.last_file_prompt = None;
        self._last_file_timer = None;
        self.auto_save_task = None;
        self.file = Some(path);
        self.saved_history_position = self.doc.buffer().history_position();
        cx.notify();
    }

    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// Shows a transient top banner asking whether to reopen `path` (the last opened document).
    /// Auto-dismisses after the configured `banner_timeout_secs` (default 10 s).
    pub fn offer_last_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let timeout = banner_timeout(cx);
        self.last_file_prompt = Some(path);
        self._last_file_timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(timeout).await;
            let _ = this.update(cx, |editor, cx| {
                if editor.last_file_prompt.take().is_some() {
                    editor._last_file_timer = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// Whether this editor window is an unmodified, empty, unnamed document (not a sticky note)
    /// that can be reused in-place when opening a file.
    pub fn is_empty_blank(&self) -> bool {
        self.file.is_none() && !self.is_modified() && self.doc.is_empty() && !self.is_note()
    }

    /// Loads `path` off the UI thread and replaces this window's buffer in-place.
    pub fn open_file_in_place(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last_file_prompt = None;
        self._last_file_timer = None;
        let breaks = self.soft_breaks();
        cx.spawn_in(window, async move |this, cx| {
            let read_path = path.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move { crate::disk::load_document(&read_path, breaks) })
                .await;
            let _ = this.update_in(cx, |editor, window, cx| {
                if let Ok(crate::disk::LoadOutcome::Loaded(loaded)) = outcome {
                    editor.set_loaded(*loaded, cx);
                    editor.set_file(path, cx);
                    editor.position_after_open(cx);
                    editor.rest_after_load(cx);
                    editor.sync_title(window);
                }
            });
        })
        .detach();
    }

    /// Accepts the startup last-file banner: if this window is still an unmodified blank buffer,
    /// loads the file directly in-place; otherwise opens it via `OpenPaths` (focusing any
    /// existing window that already has it open).
    pub(crate) fn accept_last_file_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.last_file_prompt.take() else { return };
        self._last_file_timer = None;
        cx.notify();
        if self.is_empty_blank() {
            self.open_file_in_place(path, window, cx);
            return;
        }
        if let Some(open) = cx.try_global::<OpenPaths>().map(|o| o.0.clone()) {
            open(vec![path], cx);
        }
    }

    /// Updates the cached bottom-left save-time label from a file's `DiskStamp`, optionally
    /// falling back to `SystemTime::now()` after a write if the filesystem exposes no mtime.
    pub(crate) fn update_last_saved_from_stamp(
        &mut self,
        stamp: Option<crate::disk::DiskStamp>,
        fallback_now: bool,
    ) {
        let time = stamp
            .and_then(|s| s.modified)
            .or_else(|| fallback_now.then(std::time::SystemTime::now));
        self.last_saved_time =
            time.map(|t| SharedString::from(format_saved_time(t, chrono::Local::now())));
    }

    /// Label shown in the bottom-left last-saved badge.
    pub(crate) fn last_saved_badge_label(&self) -> String {
        match (self.last_saved_time.as_deref(), self.is_modified()) {
            (Some(t), false) => format!("已保存 {t}"),
            (Some(t), true) => format!("上次保存 {t} \u{00b7} 未保存"),
            (None, _) => "未保存".to_owned(),
        }
    }

    /// Edited since the last save or load.
    pub fn is_modified(&self) -> bool {
        self.doc.buffer().history_position() != self.saved_history_position
    }

    /// Window title: `title_override` if one was set and the document has no file yet, else the
    /// file name (or "Tachyon" for a scratch buffer), with a leading `*` while there are unsaved
    /// changes (`*notes.md - Tachyon`, the Windows convention; issue #112). Save As on an
    /// overridden document (the What's new window) gives it a file, so this reverts to the
    /// ordinary rule from then on rather than keeping a stale fixed title.
    pub fn title(&self) -> String {
        if self.is_note() {
            return self
                .file
                .as_ref()
                .and_then(|p| p.file_stem())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Sticky note".to_owned());
        }
        if self.file.is_none()
            && let Some(title) = &self.title_override
        {
            return title.clone();
        }
        let name = self
            .file
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| format!("{} - Tachyon", n.to_string_lossy()))
            .unwrap_or_else(|| "Tachyon".to_owned());
        if self.is_modified() { format!("*{name}") } else { name }
    }

    /// Overrides the ordinary file-name/scratch-buffer window title with a fixed one: for a
    /// special document that should keep its own name rather than being mistaken for an
    /// untitled scratch buffer (the What's new window). Meant to be called once, right after
    /// the editor is created, before its first frame.
    pub fn set_title_override(&mut self, title: impl Into<String>) {
        self.title_override = Some(title.into());
    }

    pub(crate) fn sync_title(&mut self, window: &mut Window) {
        let title = self.title();
        if self.shown_title.as_ref() != Some(&title) {
            window.set_window_title(&title);
            window.set_window_edited(self.is_modified());
            self.shown_title = Some(title);
        }
    }

    /// Unsaved changes: ask first. Returns whether the window may close now.
    fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.flush_pending_paste(cx);
        // A sticky note saves itself and never asks, however it is closed: its own close button,
        // Alt+F4, the taskbar or the Windows close area.
        if self.is_note() {
            // A note whose text could not be saved is not closed: it has no other copy.
            return self.flush_note(cx);
        }
        if !self.is_modified() {
            self.discard_backup();
            return true;
        }
        // Quit with hot exit: the backup keeps the text for the next start.
        if cx.has_global::<crate::HotExit>() && self.backup_now(cx) {
            return true;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "Save changes before closing?",
            Some("Unsaved changes will be lost."),
            &["Save", "Don't Save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let choice = answer.await.ok();
            let _ = this.update_in(cx, |editor, window, cx| match choice {
                Some(0) => editor.save_then(window, cx, |window, _| window.remove_window()),
                Some(1) => {
                    editor.discard_backup();
                    window.remove_window();
                }
                _ => {}
            });
        })
        .detach();
        false
    }

    pub fn text(&self) -> String {
        self.doc.buffer().text()
    }

    pub fn selection(&self) -> Range<usize> {
        self.selection.clone()
    }

    /// The caret: the moving end of the selection.
    pub fn head(&self) -> usize {
        if self.reversed { self.selection.start } else { self.selection.end }
    }

    pub(crate) fn tail(&self) -> usize {
        if self.reversed { self.selection.end } else { self.selection.start }
    }

    /// Index of the block holding the caret; it is shown raw, entirely or
    /// (in lists, quotes and footnotes) just the leaf under the caret. `None` while not
    /// editing (`Editor::cancel` left edit mode): every block then renders, though the caret
    /// keeps its offset.
    pub fn active_block(&self) -> Option<usize> {
        if !self.editing {
            return None;
        }
        self.doc.block_at(self.head())
    }

    /// The leaf of a container block (list, quote, footnote) holding the
    /// caret: its index and absolute source range. `None` means the whole
    /// active block is shown raw.
    pub fn active_leaf(&self) -> Option<(usize, Range<usize>)> {
        let index = self.active_block()?;
        let block = &self.doc.blocks()[index];
        let parsed = block.parsed();
        if block.is_stale()
            || !matches!(
                parsed.kind,
                BlockKind::List { .. } | BlockKind::BlockQuote(_) | BlockKind::Footnote(_)
            )
        {
            return None;
        }
        let start = self.doc.block_range(index).start;
        let caret = self.head() - start;
        let leaves = &parsed.ir.leaves;
        if let Some(leaf) = leaves
            .iter()
            .position(|leaf| leaf.contains(&caret) || (caret == leaf.end && leaf.end == parsed.len))
        {
            let range = &leaves[leaf];
            return Some((leaf, start + range.start..start + range.end));
        }
        // Caret on a blank gap between leaves or trailing blank line inside a container:
        // keep leaf granularity instead of expanding the entire list/quote/footnote raw.
        for (i, pair) in leaves.windows(2).enumerate() {
            if caret >= pair[0].end && caret < pair[1].start {
                return Some((i, start + pair[0].start..start + pair[1].start));
            }
        }
        if let Some(last) = leaves.last()
            && caret >= last.end
        {
            return Some((leaves.len() - 1, start + last.start..start + parsed.len));
        }
        None
    }

    /// Picks the first installed monospace family once the window exists,
    /// off the startup path, and loads the fonts the editor draws with.
    /// Switches between the dark and light theme when the system appearance changes.
    pub(crate) fn follow_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let theme = cx.try_global::<crate::Settings>().map(|s| s.theme);
        if theme.is_some_and(|theme| theme != crate::ThemeChoice::System) {
            return;
        }
        let reported = is_dark(window.appearance());
        if self.appearance_unconfirmed {
            if reported != self.theme.dark {
                return;
            }
            // GPUI knows the system appearance now; later windows can trust it.
            self.appearance_unconfirmed = false;
            if cx.has_global::<AppearanceHint>() {
                cx.remove_global::<AppearanceHint>();
            }
        }
        if reported == self.theme.dark {
            return;
        }
        self.theme = self.theme.restyled(reported);
        // The native title bar is DWM's, not GPUI's: it keeps the mode set when the window
        // opened until told otherwise. The tray icon's context menu is process-wide, not
        // per-window, but it only ever shows one theme at a time, so the last window to follow
        // the system appearance still leaves it in the right state.
        tachyon_platform::set_title_bar_dark(window, reported);
        tachyon_platform::set_popup_menu_dark(reported);
        cx.notify();
    }

    /// Applies changed settings: the theme, the rotating tip and the text column width now
    /// (zoom applies to new windows).
    pub(crate) fn apply_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_note_opacity(window, cx);
        let settings = cx.try_global::<crate::Settings>().cloned().unwrap_or_default();
        let dark = settings.dark(is_dark(window.appearance()));
        self.appearance_unconfirmed = false;
        if dark != self.theme.dark {
            self.theme = self.theme.restyled(dark);
            // Diagrams are cached per theme and may differ in height between them.
            self.list.remeasure();
            cx.notify();
        }
        if settings.code_theme != self.theme.code_theme {
            self.theme = self.theme.clone().with_code_theme(settings.code_theme);
            cx.notify();
        }
        let target_font = if settings.font_family.trim().is_empty() {
            crate::theme::default_text_font(window)
        } else {
            SharedString::from(settings.font_family.trim().to_owned())
        };
        if target_font != self.theme.text_font {
            self.theme.text_font = target_font;
            self.list.remeasure();
            cx.notify();
        }
        let target_code_font = if settings.code_font_family.trim().is_empty() {
            crate::theme::default_code_font(window)
        } else {
            SharedString::from(settings.code_font_family.trim().to_owned())
        };
        if target_code_font != self.theme.code_font {
            self.theme.code_font = target_code_font;
            self.list.remeasure();
            cx.notify();
        }
        if settings.content_width != self.content_width {
            self.content_width = settings.content_width;
            // `Editor::render` remeasures the list itself once the resolved width actually
            // changes (it also covers a plain window resize, which never reaches here); just
            // notifying is enough to get that next render.
            cx.notify();
        }
        if settings.mermaid != self.mermaid_shown {
            // On: blocks render their diagrams again; off: they go back to code. Either way
            // their heights change.
            self.mermaid_shown = settings.mermaid;
            self.clear_diagrams();
            self.list.remeasure();
            cx.notify();
        }
        if settings.typewriter_mode != self.typewriter_mode {
            self.typewriter_mode = settings.typewriter_mode;
            if self.typewriter_mode {
                self.reveal_cursor();
            }
            cx.notify();
        }
        if settings.auto_save {
            self.schedule_auto_save(cx);
        } else {
            self.auto_save_task = None;
        }
    }

    fn resolve_code_font(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let custom = cx
            .try_global::<crate::Settings>()
            .map(|s| s.code_font_family.trim().to_owned())
            .filter(|s| !s.is_empty());
        if let Some(family) = custom {
            warm_fonts(window, &self.theme, None);
            if self.theme.code_font.as_ref() != family.as_str() {
                self.theme.code_font = family.into();
                self.list.remeasure();
                cx.notify();
            }
            return;
        }
        warm_fonts(window, &self.theme, installed_code_font(window));
        if let Some(family) = installed_code_font(window)
            && self.theme.code_font != family
        {
            self.theme.code_font = family.into();
            self.list.remeasure();
            cx.notify();
        }
    }

    // ---- cursor ---------------------------------------------------------

    pub(crate) fn record_jump_point(&mut self, offset: usize) {
        let clamped = floor_char_boundary_rope(self.doc.buffer().rope(), offset);
        if self.jump_back.last().copied() != Some(clamped) {
            self.jump_back.push(clamped);
            if self.jump_back.len() > 64 {
                self.jump_back.remove(0);
            }
        }
        self.jump_forward.clear();
    }

    pub(crate) fn move_to(&mut self, offset: usize, select: bool, cx: &mut Context<Self>) {
        self.flush_pending_paste(cx);
        self.editing = !self.locked;
        let offset = floor_char_boundary_rope(self.doc.buffer().rope(), offset);
        if !self.navigating_jump && !select {
            let prev = floor_char_boundary_rope(self.doc.buffer().rope(), self.head());
            if prev != offset {
                let rope = self.doc.buffer().rope();
                let line_diff = rope.byte_to_line(prev).abs_diff(rope.byte_to_line(offset));
                if line_diff >= 4 || prev.abs_diff(offset) >= 120 {
                    self.record_jump_point(prev);
                }
            }
        }
        if select {
            let tail = self.tail();
            self.reversed = offset < tail;
            self.selection = offset.min(tail)..offset.max(tail);
        } else {
            self.selection = offset..offset;
            self.reversed = false;
        }
        self.marked = None;
        self.moved_since_edit = true;
        self.outline_follow_scroll = false;
        self.image_candidate_selected = 0;
        self.math_hint_selected = 0;
        self.heading_link_selected = 0;
        self.unfold_ancestors_of(offset);
        self.update_active();
        self.reveal_cursor();
        cx.notify();
    }

    fn move_by(
        &mut self,
        select: bool,
        cx: &mut Context<Self>,
        f: fn(&ropey::Rope, usize) -> usize,
    ) {
        self.flush_pending_paste(cx);
        self.goal_x = None;
        let head = self.head();
        let target = if !select && !self.selection.is_empty() {
            // Collapse a selection toward the direction of motion.
            let moved = f(self.doc.buffer().rope(), head);
            if moved < head { self.selection.start } else { self.selection.end }
        } else {
            f(self.doc.buffer().rope(), head)
        };
        self.move_to(target, select, cx);
    }

    fn vertical(&mut self, lines: isize, select: bool, cx: &mut Context<Self>) {
        self.flush_pending_paste(cx);
        let head = self.head();
        if let Some((layout, base)) = self.active_layout.clone()
            && head >= base
            && head - base <= layout.len()
            && let Some(position) = visual_caret_position(
                &layout,
                head - base,
                next_char_at(self.doc.buffer().rope(), head),
            )
        {
            let line_height = layout.line_height();
            let x = self.goal_x.unwrap_or(position.x);
            let target = point(x, position.y + line_height * (lines as f32) + line_height / 2.);
            self.goal_x = Some(x);
            let bounds = layout.bounds();
            if target.y >= bounds.top() && target.y < bounds.bottom() {
                let (Ok(index) | Err(index)) = layout.index_for_position(target);
                return self.move_to(base + index, select, cx);
            }
            if let Some(target) = self.cross_forced_cut(base, layout.len(), head, lines) {
                return self.move_to(target, select, cx);
            }
        }
        // Leaving the laid-out block: continue by source lines.
        let target = movement::vertical(self.doc.buffer().rope(), head, lines);
        self.move_to(target, select, cx);
    }

    /// `vertical`'s fallback (leaving the active block's laid-out bounds) normally continues by
    /// real source lines (`movement::vertical`, via `rope.byte_to_line`/`line_to_byte`): correct
    /// because a block boundary is ordinarily a real line boundary too. Not so for a plain-text
    /// block split by [`tachyon_doc::PLAIN_FORCED_CUT_BYTES`] - a display-only cut in the middle
    /// of one source line with no `\n` at the boundary. There, `rope.byte_to_line` sees the whole
    /// multi-chunk line as line 0 throughout, so `movement::vertical` would jump straight to the
    /// *next real line*, skipping every remaining chunk of the current one - the reported 20 MB
    /// single-line pathology, applied to Up/Down instead of open time.
    ///
    /// Detects that case (the block being left ends, or begins, without a `\n`) and crosses into
    /// the neighboring chunk instead, at the same byte offset from its start (clamped to its
    /// length) - exact for a uniform forced cut (the common case: one very long line of similar
    /// content), and always a valid, in-bounds offset otherwise. `None` if this is an ordinary
    /// line boundary (or plain mode is not active, or there is no neighboring block), so the
    /// caller falls back to `movement::vertical` as before.
    fn cross_forced_cut(
        &self,
        base: usize,
        block_len: usize,
        head: usize,
        lines: isize,
    ) -> Option<usize> {
        if self.doc.mode() != DocMode::Plain {
            return None;
        }
        let within = head - base;
        let rope = self.doc.buffer().rope();
        if lines > 0 {
            let end = base + block_len;
            if end >= self.doc.len() || rope.byte(end - 1) == b'\n' {
                return None;
            }
            let next = self.doc.block_range(self.doc.block_at(end)?);
            Some((next.start + within).min(next.end))
        } else {
            if base == 0 || rope.byte(base - 1) == b'\n' {
                return None;
            }
            let prev = self.doc.block_range(self.doc.block_at(base - 1)?);
            Some(prev.start + within.min(prev.end - prev.start))
        }
    }

    /// Scrolls by one viewport height and moves the caret by as many source lines as fit in it.
    fn page(&mut self, direction: isize, select: bool, cx: &mut Context<Self>) {
        self.flush_pending_paste(cx);
        let height = self.list.viewport_bounds().size.height;
        let line_height = self
            .active_layout
            .as_ref()
            .map_or(self.theme.text_size * 1.6, |(layout, _)| layout.line_height());
        let lines = ((height / line_height) as isize - 1).max(1);
        self.list.scroll_by(height * direction as f32);
        let target = movement::vertical(self.doc.buffer().rope(), self.head(), lines * direction);
        self.move_to(target, select, cx);
    }

    pub(crate) fn update_active(&mut self) {
        let index = self.active_block();
        let id =
            index.map(|i| (self.doc.blocks()[i].id(), self.active_leaf().map(|(leaf, _)| leaf)));
        if id == self.active {
            return;
        }
        // Both the block leaving and the block entering raw mode change height.
        if let Some((old, _)) = self.active
            && let Some(old_index) = self.doc.blocks().iter().position(|b| b.id() == old)
        {
            self.list.remeasure_items(old_index..old_index + 1);
        }
        if let Some(index) = index {
            self.list.remeasure_items(index..index + 1);
        }
        self.active = id;
        self.active_layout = None;
    }

    /// Reveals block `index` in `self.list` without triggering GPUI's `scroll_to_reveal_item`
    /// bug where `start_ix >= scroll_top.item_ix` overwrites `offset_in_item` with a smaller
    /// value (scrolling upward) when trailing items are unmeasured (height 0), or resets
    /// `offset_in_item` to `0` when `index == scroll_top.item_ix`.
    /// Returns whether the scroll position actually moved.
    pub(crate) fn scroll_to_reveal_block(&mut self, index: usize) -> bool {
        let prev = self.list.logical_scroll_top();
        if index < prev.item_ix {
            self.list.scroll_to(ListOffset { item_ix: index, offset_in_item: px(0.) });
            return true;
        }
        if index == prev.item_ix {
            return false;
        }
        self.list.scroll_to_reveal_item(index);
        let next = self.list.logical_scroll_top();
        if next.item_ix < prev.item_ix
            || (next.item_ix == prev.item_ix && next.offset_in_item < prev.offset_in_item)
        {
            self.list.scroll_to(prev);
            return false;
        }
        next.item_ix != prev.item_ix || next.offset_in_item != prev.offset_in_item
    }

    /// Keeps the caret in view. If its block is off screen (or not measured
    /// yet) the list scrolls to the block; the caret's line is then brought
    /// into view when the block paints (`reveal_caret_at`). Scrolling by
    /// block alone would jump to the top of a tall block on every keystroke.
    fn reveal_cursor(&mut self) {
        self.reveal = true;
        self.reveal_recovery_used = false;
        let Some(index) = self.active_block() else { return };
        if self.rendered.contains(&index) {
            return;
        }
        if index > self.rendered.end {
            // Blocks the list has not measured count as zero height, so
            // revealing one further down than the next would compute a
            // position above the current one and not scroll (a long paste,
            // Ctrl+End). Put the block at the top instead.
            self.scroll_to_caret();
        } else {
            self.scroll_to_reveal_block(index);
        }
    }

    /// Called while painting the caret (window coordinates). Scrolls so the caret's line is
    /// visible with a line of margin if a reveal is pending. While the find bar is open it floats
    /// over the top of the document without reflowing it, so its bottom edge (`find_bar_bottom`)
    /// is treated as the effective top of the viewport, keeping the revealed line below it;
    /// pickers close on Enter and need no such inset. Returns whether it scrolled.
    pub(crate) fn reveal_caret_at(&mut self, top: Pixels, line_height: Pixels) -> bool {
        if !std::mem::take(&mut self.reveal) {
            return false;
        }
        let viewport = self.list.viewport_bounds();
        if let Some((_, desired_y)) = self.reveal_target_y.take() {
            let max_rel = (viewport.size.height - line_height).max(px(0.));
            let rel = desired_y.map_or(max_rel / 2., |y| y.clamp(px(0.), max_rel));
            let target_top = viewport.top() + rel;
            let distance = top - target_top;
            if distance.abs() > px(1.) {
                self.list.scroll_by(distance);
                return true;
            }
            return false;
        }
        if self.typewriter_mode && viewport.size.height > px(0.) {
            let target_top = viewport.top() + (viewport.size.height - line_height) * 0.42;
            let distance = top - target_top;
            if distance.abs() > px(1.) {
                self.list.scroll_by(distance);
                return true;
            }
            return false;
        }
        let margin = line_height.min(viewport.size.height / 4.);
        let top_bound = if self.find.is_some() {
            viewport.top().max(self.find_bar_bottom + crate::render::OVERLAY_MARGIN)
        } else {
            viewport.top()
        };
        let above = top - margin - top_bound;
        let below = top + line_height + margin - viewport.bottom();
        let distance = if above < px(0.) {
            above
        } else if below > px(0.) {
            below
        } else {
            return false;
        };
        self.list.scroll_by(distance);
        true
    }

    // ---- editing --------------------------------------------------------

    /// Replaces `range` with `text` and puts the caret after it.
    /// An edit that replaces `range` as its own undo step (find and replace).
    pub(crate) fn replace_selection_with(
        &mut self,
        range: Range<usize>,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        self.moved_since_edit = true;
        self.replace(range, text, cx);
        self.doc.seal_undo_group();
    }

    /// Like [`Editor::replace_selection_with`], but for text prepared off the UI thread
    /// ([`PreparedInsert`]): splicing it in is O(log n) even for megabytes of text, instead of
    /// building a new rope from a `&str` on this thread (see [`tachyon_doc::Document::edit_prepared`]'s
    /// doc comment). Used by Replace All's background path (`find::dispatch_replace_all`), which
    /// already has to build the replaced text off thread and so builds the `PreparedInsert` from
    /// it there too - measured (a 200 MB plain-text log, ~1.08 million matches, the whole file
    /// rewritten in one edit) at roughly a third the UI-thread cost of
    /// [`Editor::replace_selection_with`] on the same edit (223 ms -> 72 ms worst frame).
    pub(crate) fn replace_selection_with_prepared(
        &mut self,
        range: Range<usize>,
        insert: PreparedInsert,
        cx: &mut Context<Self>,
    ) {
        self.moved_since_edit = true;
        let now = Instant::now();
        self.replace_at(now, range, Insert::Prepared(insert), cx);
        self.charge_work("edit", now);
        self.doc.seal_undo_group();
    }

    pub(crate) fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.replace_at(now, range, Insert::Text(text), cx);
        self.charge_work("edit", now);
    }

    /// Charges the time since `started` to the frame-time overlay.
    fn charge_work(&mut self, label: &'static str, started: Instant) {
        if let Some(stats) = &mut self.frame_stats {
            stats.work(started);
        }
        if let Some(log) = &mut self.frame_log {
            log.work(label, started);
        }
    }

    fn replace_at(
        &mut self,
        now: Instant,
        range: Range<usize>,
        text: Insert,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_edit(cx) {
            return;
        }
        // Undo groups: typing runs group together; navigation, pauses, line
        // breaks and replacing a selection start new ones. An IME
        // composition (replacing its own marked text) stays one group.
        let paused = self.last_edit.is_none_or(|t| now - t > UNDO_GROUP_PAUSE);
        let composing = self.marked.as_ref() == Some(&range);
        let replaces_selection = range.len() > 1 && !composing;
        let multiline = text.as_str().contains('\n');
        if self.moved_since_edit || paused || multiline || replaces_selection {
            self.doc.seal_undo_group();
        }
        self.snapshot_scroll_top_block();
        let edited = match text {
            Insert::Text(text) => self.doc.edit(range, text),
            Insert::Prepared(insert) => self.doc.edit_prepared(range, insert),
        };
        let Ok(edit) = edited else { return };
        if multiline {
            self.doc.seal_undo_group();
        }
        self.last_edit = Some(now);
        self.moved_since_edit = false;
        let caret = edit.new_range().end;
        self.selection = caret..caret;
        self.reversed = false;
        self.marked = None;
        self.after_edit(cx);
    }

    fn after_edit(&mut self, cx: &mut Context<Self>) {
        self.editing = true;
        self.schedule_backup(cx);
        self.schedule_auto_save(cx);
        self.schedule_note_autosave(cx);
        self.goal_x = None;
        self.refresh_find(cx);
        self.reparse(self.head(), cx);
        self.update_active();
        self.reveal_cursor();
        cx.notify();
    }

    /// Offset of the first block in view.
    pub(crate) fn viewport_offset(&self) -> usize {
        match self.doc.blocks().len() {
            0 => 0,
            n => self.doc.block_range(self.list.logical_scroll_top().item_ix.min(n - 1)).start,
        }
    }

    fn snapshot_scroll_top_block(&mut self) {
        self.scroll_top_block_id = self
            .doc
            .blocks()
            .get(self.list.logical_scroll_top().item_ix)
            .map(tachyon_doc::Block::id);
    }

    /// Runs pending parse jobs: small ones inline, a large one on the
    /// background executor (one at a time; it continues when it lands). A
    /// large dirty range streams back in chunks, starting at `focus`: the
    /// caret after an edit (the view is about to reveal it), else the top of
    /// the viewport.
    fn reparse(&mut self, focus: usize, cx: &mut Context<Self>) {
        // Parse results keep the text in view where it is. After an edit the
        // list is behind the document, so there is no anchor; the caret is
        // revealed instead.
        let anchor = (!self.doc.has_splices()).then(|| self.viewport_offset());
        if self.scroll_top_block_id.is_none() && !self.doc.has_splices() {
            self.snapshot_scroll_top_block();
        }
        while self.parse_task.is_none() {
            let Some(job) = self.doc.parse_job_near(focus, tachyon_doc::PARSE_CHUNK) else {
                break;
            };
            if job.is_small() {
                let result = job.run();
                self.doc.apply(result);
                continue;
            }
            self.parse_task = Some(cx.spawn(async move |this, cx| {
                let result = cx.background_executor().spawn(async move { job.run() }).await;
                let _ = this.update(cx, |editor, cx| {
                    let started = Instant::now();
                    editor.parse_task = None;
                    // Blocks replacing the top one by a different number lose
                    // the scroll position. If the caret was on screen (just
                    // pasted), keep it there; otherwise keep the same text.
                    let caret_drawn =
                        editor.active_block().is_some_and(|i| editor.rendered.contains(&i));
                    let anchor = (!caret_drawn).then(|| editor.viewport_offset());
                    editor.snapshot_scroll_top_block();
                    editor.doc.apply(result);
                    if editor.apply_splices(anchor) && caret_drawn {
                        editor.scroll_to_caret();
                    }
                    let focus = editor.viewport_offset();
                    editor.reparse(focus, cx);
                    editor.update_active();
                    editor.charge_work("parse", started);
                    cx.notify();
                });
            }));
        }
        self.apply_splices(anchor);
    }

    /// Mirrors block-list changes into the list. `ListState::splice` resets
    /// the scroll offset to the top of a replaced item, so an edit inside a
    /// tall block scrolled half out of view would jump; for a one-for-one
    /// replacement keep the pixel offset instead.
    ///
    /// When the top block is replaced by a different number of blocks, the
    /// position within it is lost; with `anchor` (the byte offset of the top
    /// block before the change, when the text did not change) the view moves
    /// to the block now holding that byte. Anchoring on text matters for
    /// streamed parse results: each chunk also reparses the block after it,
    /// so without it the view would climb one chunk per result.
    /// Returns whether the top block was displaced.
    fn apply_splices(&mut self, anchor: Option<usize>) -> bool {
        let top_block_id = self.scroll_top_block_id.take();
        let splices = self.doc.take_splices();
        if splices.is_empty() {
            return false;
        }
        self.invalidate_outline();
        let top = self.list.logical_scroll_top();
        let orig_offset = top.offset_in_item;
        let (mut item, mut offset) = (top.item_ix, orig_offset);
        let mut displaced = false;
        let mut restore_top = false;
        let mut count = self.list.item_count();
        let mut remeasure_last: Option<usize> = None;
        for splice in splices {
            let Splice { old, new_len } = splice;
            let removed_tail = old.end == count && new_len == 0;
            let appended_tail = old.start == count && old.is_empty() && new_len > 0;
            if old.contains(&item) {
                if (old.len() == 1 && new_len == 1)
                    || (anchor.is_none() && new_len >= old.len() && item < old.start + new_len)
                {
                    // Preserves `item` and `offset` across 1->1 edits, N->N look-behind reparses,
                    // and N->N+k splits (e.g. `58..60 -> 3` when typing below a tall code block).
                    restore_top = true;
                } else {
                    item = old.start;
                    offset = px(0.);
                    displaced = true;
                }
            } else if old.end <= item {
                item = item - old.len() + new_len;
            }
            self.rendered = map_drawn(&self.rendered, &old, new_len);
            self.list.splice(old.clone(), new_len);
            count = count - old.len() + new_len;
            if removed_tail {
                remeasure_last = count.checked_sub(1);
            } else if appended_tail {
                remeasure_last = old.start.checked_sub(1);
            }
        }
        if let Some(last) = remeasure_last
            && last < self.list.item_count()
        {
            self.list.splice(last..last + 1, 1);
        }
        // If the exact block that was at the top of the viewport still exists after the splice
        // (matched by its stable `BlockId`), restore both its index and pixel offset.
        if let Some(id) = top_block_id
            && let Some(found) = self.doc.blocks().iter().position(|b| b.id() == id)
        {
            item = found;
            offset = orig_offset;
            displaced = false;
            restore_top = true;
        }
        if displaced && let Some(index) = anchor.and_then(|at| self.doc.block_at(at)) {
            self.list.scroll_to(ListOffset { item_ix: index, offset_in_item: px(0.) });
        } else if (restore_top || offset > px(0.)) && item < self.list.item_count() {
            self.list.scroll_to(ListOffset { item_ix: item, offset_in_item: offset });
        }
        displaced
    }

    /// Captures the caret's current vertical offset from the top of the viewport so mode
    /// switches can keep the user's line at the same spot on screen.
    pub(crate) fn capture_caret_viewport_y(&self) -> Option<Pixels> {
        let vp = self.list.viewport_bounds();
        if vp.size.height <= px(0.) {
            return None;
        }
        let cur_block = self.doc.block_at(self.head())?;
        if self.editing
            && self.rendered.contains(&cur_block)
            && let Some(y) = self.last_caret_viewport_y
            && y >= px(0.)
            && y < vp.size.height
        {
            return Some(y);
        }
        let b = self.list.bounds_for_item(cur_block)?;
        let r = self.doc.block_range(cur_block);
        let frac = if r.is_empty() {
            0.
        } else {
            ((self.head().saturating_sub(r.start)) as f32 / r.len() as f32).clamp(0., 1.)
        };
        let rel = b.top() + b.size.height * frac - vp.top();
        (rel >= px(0.) && rel < vp.size.height).then_some(rel)
    }

    /// Ensures the caret's block is laid out and schedules the next reveal to place it at
    /// `viewport_y` from the viewport top (or vertically centered when `None`).
    pub(crate) fn anchor_caret_at_viewport_y(&mut self, viewport_y: Option<Pixels>) {
        let Some(index) = self.doc.block_at(self.head()) else { return };
        self.reveal = true;
        self.reveal_recovery_used = false;
        self.reveal_target_y = Some((index, viewport_y));
        if !self.rendered.contains(&index) {
            self.list.scroll_to(ListOffset { item_ix: index, offset_in_item: px(0.) });
        }
    }

    /// Scrolls the caret's block to the top; the caret's line is brought
    /// into view when it paints.
    fn scroll_to_caret(&mut self) {
        self.reveal = true;
        if let Some(index) = self.active_block() {
            self.list.scroll_to(ListOffset { item_ix: index, offset_in_item: px(0.) });
        }
    }

    fn delete_toward(&mut self, cx: &mut Context<Self>, f: fn(&ropey::Rope, usize) -> usize) {
        self.flush_pending_paste(cx);
        let range = if self.selection.is_empty() {
            let head = self.head();
            let other = f(self.doc.buffer().rope(), head);
            head.min(other)..head.max(other)
        } else {
            self.selection.clone()
        };
        if !range.is_empty() {
            self.replace(range, "", cx);
        }
    }

    pub(crate) fn selected_text(&self) -> String {
        self.doc.buffer().rope().byte_slice(self.selection.clone()).to_string()
    }

    /// Opens the OS file manager with the current document selected.
    pub(crate) fn reveal_current_file(&mut self, cx: &mut Context<Self>) {
        self.open_menu_open = false;
        if let Some(path) = self.file().map(Path::to_path_buf) {
            cx.reveal_path(&path);
        } else {
            self.notice = Some("当前文档尚未保存，无法打开所在文件夹".into());
        }
        cx.notify();
    }

    pub(crate) fn mouse_down(
        &mut self,
        offset: usize,
        modifiers: gpui::Modifiers,
        click_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu_open = false;
        self.flush_pending_paste(cx);
        window.focus(&self.focus, cx);
        let extend = modifiers.shift;
        // Taken first, on every path: a position left behind would let a later margin click
        // (which never sets one) borrow this press's.
        let pressed_at = self.press_position.take();
        if modifiers.secondary() && !extend && click_count == 1 && self.follow_link(offset, cx) {
            return;
        }
        // View mode follows a link on a plain click, but on the release: a press that starts a
        // drag over linked text must still select it, so the link waits to see if it was a drag.
        self.press_on_link = (self.locked && !extend && click_count == 1)
            .then(|| pressed_at.zip(self.link_at(offset)).map(|(at, _)| (offset, at)))
            .flatten();
        self.goal_x = None;
        if click_count >= 2 && !extend {
            let rope = self.doc.buffer().rope();
            let start = movement::prev_word(rope, movement::next_grapheme(rope, offset));
            let end = movement::next_word(rope, start);
            self.move_to(start, false, cx);
            self.move_to(end, true, cx);
        } else {
            self.move_to(offset, extend, cx);
        }
        self.selecting = true;
    }

    /// The mouse button went up at `position`: in view mode, a press on a link follows it if it
    /// was a click - the release is within [`CLICK_SLOP`] of the press and no selection grew -
    /// not a drag that ended elsewhere (over text, in a margin or on an overlay).
    pub(crate) fn mouse_released(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.selecting = false;
        if let Some((offset, pressed)) = self.press_on_link.take()
            && self.selection.is_empty()
            && (position.x - pressed.x).abs() <= CLICK_SLOP
            && (position.y - pressed.y).abs() <= CLICK_SLOP
        {
            self.follow_link(offset, cx);
        }
    }

    pub(crate) fn mouse_drag(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selecting {
            self.move_to(offset, true, cx);
        }
    }

    /// A click that reached this handler missed every block's own text - `with_mouse` stops
    /// propagation once it handles one, so this only ever runs for a margin, a gap between
    /// blocks, the window's side gutters, or the space below the document. Below the *last*
    /// block of the whole document, puts the caret at the end (like [`Editor::document_end`]);
    /// otherwise finds the block nearest the click by its on-screen bounds (`Editor::item_bounds`)
    /// and the position nearest the click inside it (`nearest_offset_in_block`), then handles it
    /// exactly like an ordinary click there. Does nothing at all if no block's bounds are known
    /// yet (nothing has ever completed a frame): there is no "nearest" to fall back to.
    pub(crate) fn mouse_down_in_margin(
        &mut self,
        position: Point<Pixels>,
        modifiers: gpui::Modifiers,
        click_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // In Markdown mode, clicking blank space (margins, gaps, or below the document) never
        // switches a block into raw source mode; if a block is currently raw, leave editing so
        // the document renders cleanly, and collapse any active selection. Only clicking actual
        // text activates raw mode.
        if self.doc.mode() == DocMode::Markdown {
            let had_selection = !modifiers.shift && !self.selection.is_empty();
            if had_selection {
                let head = self.head();
                self.selection = head..head;
                self.selection_reversed = false;
            }
            self.selecting = false;
            self.press_on_link = None;
            self.open_menu_open = false;
            if self.editing {
                self.editing = false;
                self.marked = None;
                self.update_active();
                cx.notify();
            } else if had_selection {
                cx.notify();
            }
            return;
        }
        if self.doc.blocks().is_empty() {
            return self.mouse_down(0, modifiers, click_count, window, cx);
        }
        let mut nearest: Option<(usize, Bounds<Pixels>, Pixels)> = None;
        let mut bottom_most: Option<(usize, Pixels)> = None;
        for index in self.rendered.clone() {
            let Some(bounds) = self.item_bounds(index) else { continue };
            let distance = if position.y < bounds.top() {
                bounds.top() - position.y
            } else if position.y > bounds.bottom() {
                position.y - bounds.bottom()
            } else {
                px(0.)
            };
            if nearest.is_none_or(|(_, _, d)| distance < d) {
                nearest = Some((index, bounds, distance));
            }
            if bottom_most.is_none_or(|(_, b)| bounds.bottom() > b) {
                bottom_most = Some((index, bounds.bottom()));
            }
        }
        let Some((index, bounds, _)) = nearest else { return };
        if let Some((bottom_index, bottom)) = bottom_most
            && bottom_index + 1 == self.doc.blocks().len()
            && position.y >= bottom
        {
            return self.mouse_down(self.doc.len(), modifiers, click_count, window, cx);
        }
        let offset = self.nearest_offset_in_block(index, bounds, position, window);
        self.mouse_down(offset, modifiers, click_count, window, cx);
    }

    /// `index`'s current on-screen bounds: the last completed frame's snapshot
    /// (`window_item_bounds`, a cheap map lookup) when it already has it, else the list's own
    /// layout state directly. The snapshot lags by one frame right after `set_document` or a new
    /// window (it is taken from the *previous* frame's drawn range before this frame draws
    /// anything), so a click in the first frame or two would otherwise find nothing even though
    /// the list itself already has real bounds by then. Calling `ListState::bounds_for_item`
    /// directly is only unsafe from inside the list's own layout pass (`render_item`/
    /// `render_block`, already holding the same borrow for the frame), never from a mouse event
    /// handler like this one.
    fn item_bounds(&self, index: usize) -> Option<Bounds<Pixels>> {
        self.window_item_bounds.get(&index).copied().or_else(|| self.list.bounds_for_item(index))
    }

    /// Whether `index` currently renders as an editing card with its own inset
    /// (`render_raw_segment`'s border and padding around the source; skipped in `DocMode::Plain`,
    /// where a chunk is never drawn as a card). Matches `render_block`'s own choice, at block
    /// granularity: a container's single raw leaf, inside a list, quote or footnote, is not
    /// distinguished from the rest of that container here.
    fn has_raw_card(&self, index: usize) -> bool {
        if self.doc.mode() == DocMode::Plain {
            return false;
        }
        let Some(block) = self.doc.blocks().get(index) else { return false };
        let active = self.active_block() == Some(index);
        let leaf = if active { self.active_leaf() } else { None };
        block.is_stale() || (active && leaf.is_none())
    }

    /// The horizontal extent of `index`'s own text inside its row `bounds`: the centered content
    /// column `render_block` builds (`div().w_full().max_w(content_width).px_4()`), plus the raw
    /// editing card's own inset (`render_raw_segment`) when `has_raw_card`. Mirrors that layout
    /// without a stored one, since a non-active block's lines keep none. `window` supplies the
    /// current rem size (`px_4` is `1rem`, which follows zoom).
    fn text_area(&self, index: usize, bounds: Bounds<Pixels>, window: &Window) -> (Pixels, Pixels) {
        let rem = window.rem_size();
        let column_width = bounds.size.width.min(self.theme.content_width);
        let column_left = bounds.left() + (bounds.size.width - column_width) / 2.;
        let mut left = column_left + rem;
        let mut width = (column_width - rem * 2.).max(px(0.));
        if self.has_raw_card(index) {
            let inset = self.theme.scaled(crate::render::RAW_INSET) - px(1.);
            left += inset;
            width = (width - inset * 2.).max(px(0.));
        }
        (left, width)
    }

    /// The position closest to `position` inside block `index`, whose row is `bounds`: the
    /// source line nearest the click's y, then the visual row nearest it within that line (a
    /// long line wraps into several, estimated from `text_area`'s width and an average glyph
    /// width, the same idea `render_raw`'s own windowing uses for a segment's row count), then
    /// the character nearest the click's x within that row (the same average-glyph-width
    /// estimate). A rendered, non-active block keeps no per-glyph layout the way the active
    /// block's own [`TextLayout`] does, and shaping one just to hit-test a rare margin click
    /// would cost as much as drawing it. Walks the target line's own rope slice only up to the
    /// chosen column, never copying it, so a click beside an enormous single-line block costs
    /// only that column, not the whole line. Falls back to the block's start if it is empty
    /// (should not happen for a block `mouse_down_in_margin` already found bounds for).
    fn nearest_offset_in_block(
        &self,
        index: usize,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
        window: &Window,
    ) -> usize {
        let range = self.doc.block_range(index);
        if range.is_empty() {
            return range.start;
        }
        let code = matches!(
            self.doc.blocks()[index].parsed().kind,
            BlockKind::CodeBlock { .. } | BlockKind::Html
        );
        let text_size = if code { self.theme.code_size } else { self.theme.text_size };
        let line_height = text_size * if code { 1.45 } else { 1.6 };
        let (text_left, wrap_width) = self.text_area(index, bounds, window);
        let average_char_width = text_size * 0.55;
        let chars_per_row = ((wrap_width / average_char_width).floor().max(1.)) as usize;

        let rope = self.doc.buffer().rope();
        let first_line = rope.byte_to_line(range.start);
        let last_line = rope.byte_to_line(range.end.saturating_sub(1).max(range.start));
        let relative_y = (position.y - bounds.top()).max(px(0.));

        let mut consumed = px(0.);
        let mut line_start = range.start;
        let mut line_end = range.end;
        let mut row_in_line = 0usize;
        for line in first_line..=last_line {
            let start = rope.line_to_byte(line).max(range.start);
            let mut end = rope.line_to_byte(line + 1).min(range.end);
            if end > start && rope.byte(end - 1) == b'\n' {
                end -= 1;
            }
            let rows = rope.byte_slice(start..end).len_chars().div_ceil(chars_per_row).max(1);
            let height = line_height * rows as f32;
            if relative_y < consumed + height || line == last_line {
                line_start = start;
                line_end = end;
                row_in_line = (((relative_y - consumed) / line_height) as usize).min(rows - 1);
                break;
            }
            consumed += height;
        }

        let column_in_row = ((position.x - text_left).max(px(0.)) / average_char_width) as usize;
        let line_len = rope.byte_slice(line_start..line_end).len_chars();
        let column = (row_in_line * chars_per_row + column_in_row).min(line_len);

        let mut offset = line_start;
        for ch in rope.byte_slice(line_start..line_end).chars().take(column) {
            offset += ch.len_utf8();
        }
        offset
    }

    // ---- actions --------------------------------------------------------

    pub(crate) fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.bar_open() {
            return self.find_backspace(cx);
        }
        if self.auto_pair_backspace(cx) {
            return;
        }
        self.delete_toward(cx, movement::prev_grapheme);
    }
    pub(crate) fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.find_delete(cx) || self.bar_open() {
            return;
        }
        self.delete_toward(cx, movement::next_grapheme);
    }
    pub(crate) fn delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find_delete_word_left(cx) || self.bar_open() {
            return;
        }
        self.delete_toward(cx, movement::prev_word);
    }
    pub(crate) fn delete_word_right(
        &mut self,
        _: &DeleteWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find_delete_word_right(cx) || self.bar_open() {
            return;
        }
        self.delete_toward(cx, movement::next_word);
    }
    pub(crate) fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if !self.picker_move_left(cx) && !self.find_move_left(cx) {
            self.move_by(false, cx, movement::prev_grapheme);
        }
    }
    pub(crate) fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if !self.picker_move_right(cx) && !self.find_move_right(cx) {
            self.move_by(false, cx, movement::next_grapheme);
        }
    }
    pub(crate) fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if !self.picker_step(-1, cx)
            && !self.image_popup_step(-1, cx)
            && !self.math_hint_step(-1, cx)
            && !self.heading_link_popup_step(-1, cx)
        {
            self.vertical(-1, false, cx);
        }
    }
    pub(crate) fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if !self.picker_step(1, cx)
            && !self.image_popup_step(1, cx)
            && !self.math_hint_step(1, cx)
            && !self.heading_link_popup_step(1, cx)
        {
            self.vertical(1, false, cx);
        }
    }
    pub(crate) fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        if !self.find_move_word_left(cx) && !self.bar_open() {
            self.move_by(false, cx, movement::prev_word);
        }
    }
    pub(crate) fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        if !self.find_move_word_right(cx) && !self.bar_open() {
            self.move_by(false, cx, movement::next_word);
        }
    }
    /// Moves the caret to the start (`to_end = false`) or end (`to_end = true`) of the current
    /// wrapped visual line when the active block is laid out, falling back to the logical source
    /// line otherwise.
    fn visual_line_edge(&mut self, to_end: bool, select: bool, cx: &mut Context<Self>) {
        self.flush_pending_paste(cx);
        self.goal_x = None;
        let head = self.head();
        if let Some((layout, base)) = self.active_layout.clone()
            && head >= base
            && head - base <= layout.len()
            && let Some(position) = visual_caret_position(
                &layout,
                head - base,
                next_char_at(self.doc.buffer().rope(), head),
            )
        {
            let line_height = layout.line_height();
            let bounds = layout.bounds();
            let target_x = if to_end { bounds.right() } else { bounds.left() };
            let target = point(target_x, position.y + line_height / 2.);
            let (Ok(index) | Err(index)) = layout.index_for_position(target);
            let mut offset = base + index;
            let rope = self.doc.buffer().rope();
            if to_end
                && index > 0
                && visual_caret_position(&layout, index, next_char_at(rope, offset))
                    .is_some_and(|p| p.y > position.y + px(1.))
            {
                offset = movement::prev_grapheme(rope, offset);
            } else if !to_end
                && offset < rope.len_bytes()
                && visual_caret_position(&layout, index, next_char_at(rope, offset))
                    .is_some_and(|p| p.y + px(1.) < position.y)
            {
                offset = movement::next_grapheme(rope, offset);
            }
            return self.move_to(offset, select, cx);
        }
        let target = if to_end {
            movement::end(self.doc.buffer().rope(), head)
        } else {
            movement::home(self.doc.buffer().rope(), head)
        };
        self.move_to(target, select, cx);
    }

    pub(crate) fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        if !self.picker_move_home(cx) && !self.find_move_home(cx) {
            self.visual_line_edge(false, false, cx);
        }
    }
    pub(crate) fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        if !self.picker_move_end(cx) && !self.find_move_end(cx) {
            self.visual_line_edge(true, false, cx);
        }
    }
    pub(crate) fn document_start(
        &mut self,
        _: &DocumentStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        self.move_to(0, false, cx);
    }
    pub(crate) fn document_end(&mut self, _: &DocumentEnd, _: &mut Window, cx: &mut Context<Self>) {
        // Flushed here (not just inside `move_to`): `self.doc.len()` below must see the pending
        // paste's text, not the document from before it landed.
        self.flush_pending_paste(cx);
        self.goal_x = None;
        self.move_to(self.doc.len(), false, cx);
    }
    pub(crate) fn zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        let next = ZOOM_STEPS.iter().find(|&&z| z > self.theme.zoom + 0.001);
        self.set_zoom(next.copied().unwrap_or(self.theme.zoom), cx);
    }
    pub(crate) fn zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        let next = ZOOM_STEPS.iter().rev().find(|&&z| z < self.theme.zoom - 0.001);
        self.set_zoom(next.copied().unwrap_or(self.theme.zoom), cx);
    }
    pub(crate) fn zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        self.set_zoom(1., cx);
    }
    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        if zoom == self.theme.zoom {
            return;
        }
        self.theme = self.theme.clone().zoomed(zoom);
        self.goal_x = None;
        self.list.remeasure();
        self.reveal_cursor();
        let label = format!("{}%", (zoom * 100.).round() as u32);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |editor, cx| {
                editor.zoom_badge = None;
                cx.notify();
            });
        });
        self.zoom_badge = Some((label, task));
        cx.notify();
    }
    pub(crate) fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.page(-1, false, cx);
    }
    pub(crate) fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.page(1, false, cx);
    }
    pub(crate) fn select_page_up(
        &mut self,
        _: &SelectPageUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.page(-1, true, cx);
    }
    pub(crate) fn select_page_down(
        &mut self,
        _: &SelectPageDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.page(1, true, cx);
    }
    pub(crate) fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by(true, cx, movement::prev_grapheme);
    }
    pub(crate) fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by(true, cx, movement::next_grapheme);
    }
    pub(crate) fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, true, cx);
    }
    pub(crate) fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, true, cx);
    }
    pub(crate) fn select_word_left(
        &mut self,
        _: &SelectWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_by(true, cx, movement::prev_word);
    }
    pub(crate) fn select_word_right(
        &mut self,
        _: &SelectWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_by(true, cx, movement::next_word);
    }
    pub(crate) fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.visual_line_edge(false, true, cx);
    }
    pub(crate) fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.visual_line_edge(true, true, cx);
    }
    pub(crate) fn select_document_start(
        &mut self,
        _: &SelectDocumentStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        self.move_to(0, true, cx);
    }
    pub(crate) fn select_document_end(
        &mut self,
        _: &SelectDocumentEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goal_x = None;
        self.move_to(self.doc.len(), true, cx);
    }

    /// Inserts a display math block (`$$  $$\n`) as a single block at the caret and places the
    /// caret inside so the Typora-style live preview box opens immediately.
    pub(crate) fn insert_toc(&mut self, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        let start = self.selection.start;
        let at_line_start = start == 0 || self.doc.buffer().rope().byte(start - 1) == b'\n';
        let prefix = if at_line_start { "" } else { "\n" };
        let snippet = format!("{prefix}[TOC]\n");
        let caret = start + snippet.len();
        self.replace_selection_with(self.selection.clone(), &snippet, cx);
        self.move_to(caret, false, cx);
    }

    pub(crate) fn insert_horizontal_rule(&mut self, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        let start = self.selection.start;
        let at_line_start = start == 0 || self.doc.buffer().rope().byte(start - 1) == b'\n';
        let prefix = if at_line_start { "" } else { "\n" };
        let snippet = format!("{prefix}\n---\n\n");
        let caret = start + snippet.len();
        self.replace_selection_with(self.selection.clone(), &snippet, cx);
        self.move_to(caret, false, cx);
    }

    pub(crate) fn insert_blockquote(&mut self, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        let rope = self.doc.buffer().rope();
        let start = movement::home(rope, self.selection.start);
        let end = movement::end(rope, self.selection.end);
        let chunk = rope.byte_slice(start..end).to_string();
        let quoted: String =
            chunk.split('\n').map(|line| format!("> {line}")).collect::<Vec<_>>().join("\n");
        let caret = start + quoted.len();
        self.replace_selection_with(start..end, &quoted, cx);
        self.move_to(caret, false, cx);
    }

    pub(crate) fn insert_display_math(&mut self, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        let start = self.selection.start;
        let at_line_start = start == 0 || self.doc.buffer().rope().byte(start - 1) == b'\n';
        let prefix = if at_line_start { "" } else { "\n" };
        let snippet = format!("{prefix}$$  $$\n");
        let caret = start + prefix.len() + 3; // right inside `$$ | $$`
        let range = self.selection.clone();
        self.replace_selection_with(range, &snippet, cx);
        self.move_to(caret, false, cx);
    }
    pub(crate) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        // Flushed here for the same reason as `document_end`: `self.doc.len()` below.
        self.flush_pending_paste(cx);
        self.move_to(0, false, cx);
        self.move_to(self.doc.len(), true, cx);
    }
    /// Inserts a fenced code block inheriting the current line's indentation, placing the caret
    /// right after the opening fence so a language tag (e.g. `bash`) can be typed immediately.
    pub(crate) fn insert_code_block(&mut self, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        let start = self.selection.start;
        let rope = self.doc.buffer().rope();
        let line_start = movement::home(rope, start);
        let line_prefix = rope.byte_slice(line_start..start).to_string();
        let indent: String = line_prefix.chars().take_while(|&c| c == ' ' || c == '\t').collect();
        let needs_newline = !line_prefix.trim().is_empty();
        let prefix = if needs_newline { format!("\n{indent}") } else { String::new() };
        let snippet = format!("{prefix}```\n{indent}\n{indent}```\n");
        let caret = start + prefix.len() + 3; // right after opening ```
        let range = self.selection.clone();
        self.replace_selection_with(range, &snippet, cx);
        self.move_to(caret, false, cx);
    }

    /// Handles `Enter` on an opening code fence (auto-closes with matching indentation) or inside
    /// an indented fenced code block (preserves leading whitespace on each new line).
    fn code_fence_newline(&mut self, cx: &mut Context<Self>) -> bool {
        if self.locked || !self.selection.is_empty() || self.doc.mode() != DocMode::Markdown {
            return false;
        }
        let head = self.head();
        let Some(block_idx) = self.active_block() else { return false };
        let block_range = self.doc.block_range(block_idx);
        let rope = self.doc.buffer().rope();
        let line_start = movement::home(rope, head);
        let line_end = movement::end(rope, head);
        let line = rope.byte_slice(line_start..line_end).to_string();
        let block_before = rope.byte_slice(block_range.start..line_start).to_string();
        let block_after = rope.byte_slice(line_end..block_range.end).to_string();

        // Determine if we are currently inside an unclosed fence opened earlier in this block.
        let mut open_fence: Option<(char, usize, usize)> = None;
        for prev in block_before.lines() {
            if let Some((ch, len, has_info, qdepth)) = parse_fence_line(prev) {
                match open_fence {
                    None => open_fence = Some((ch, len, qdepth)),
                    Some((och, olen, oq))
                        if ch == och && len >= olen && !has_info && qdepth == oq =>
                    {
                        open_fence = None;
                    }
                    _ => {}
                }
            }
        }

        // Case A: caret at end of an opening fence line (`   ```bash|` or `> ```bash|`).
        if open_fence.is_none()
            && head == line_end
            && let Some((ch, len, _, qdepth)) = parse_fence_line(&line)
        {
            let (prefix, _) = fence_prefix(&line);
            let already_closed = block_after.lines().any(|l| {
                parse_fence_line(l).is_some_and(|(c, n, has_info, q)| {
                    c == ch && n >= len && !has_info && q == qdepth
                })
            });
            let (insert, caret) = if already_closed {
                let s = format!("\n{prefix}");
                let pos = head + s.len();
                (s, pos)
            } else {
                let closing: String = std::iter::repeat_n(ch, len).collect();
                let s = format!("\n{prefix}\n{prefix}{closing}");
                let pos = head + 1 + prefix.len();
                (s, pos)
            };
            self.replace_selection_with(head..head, &insert, cx);
            self.move_to(caret, false, cx);
            return true;
        }

        // Case B: inside an open fenced code block — preserve blockquote/leading indentation.
        if let Some((_, _, qdepth)) = open_fence {
            let rel = head.saturating_sub(line_start).min(line.len());
            let before_caret = &line[..rel];
            let prefix = if qdepth > 0 {
                fence_prefix(before_caret).0
            } else {
                let n = before_caret.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
                &before_caret[..n]
            };
            if !prefix.is_empty() {
                let insert = format!("\n{prefix}");
                let caret = head + insert.len();
                self.replace_selection_with(head..head, &insert, cx);
                self.move_to(caret, false, cx);
                return true;
            }
        }
        false
    }

    pub(crate) fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        // Enter can continue or end a list, which is not simple to queue like plain typed text
        // (see `replace_text_in_range`): flush a pending paste first, like the edits below.
        self.flush_pending_paste(cx);
        if self.bar_open() {
            return self.find_enter(window, cx);
        }
        if self.image_popup_confirm(cx)
            || self.math_hint_confirm(cx)
            || self.heading_link_popup_confirm(cx)
            || self.code_fence_newline(cx)
            || self.list_newline(cx)
            || self.table_newline(cx)
            || self.blockquote_newline(cx)
        {
            return;
        }
        self.replace(self.selection.clone(), "\n", cx);
    }
    /// Shift+Enter: the previous match while finding, else a hard line break within the
    /// paragraph (see [`Editor::hard_break`]), where Enter starts the next line as Markdown
    /// reads it (a space in a document).
    pub(crate) fn shift_newline(
        &mut self,
        _: &ShiftNewline,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_paste(cx);
        if self.bar_open() {
            return self.find_previous(&FindPrevious, window, cx);
        }
        let text = self.hard_break(self.selection.start);
        self.replace(self.selection.clone(), &text, cx);
    }
    pub(crate) fn tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        // Tab has no key_char an editor keystroke could ever queue as text (`lib::init`'s
        // intercept already flushes for it), but it also indents list items and switches
        // find-bar fields below, neither of which is simple to queue: flush explicitly too.
        self.flush_pending_paste(cx);
        if self.find_switch_field(cx)
            || self.heading_link_popup_confirm(cx)
            || self.list_indent(false, cx)
            || self.table_tab(false, cx)
            || self.inline_template_tab(false, cx)
        {
            return;
        }
        self.replace(self.selection.clone(), "    ", cx);
    }
    /// Shift+Tab: outdents list items (and switches find-bar fields).
    pub(crate) fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_paste(cx);
        if !self.find_switch_field(cx) && !self.list_indent(true, cx) && !self.table_tab(true, cx) {
            self.inline_template_tab(true, cx);
        }
    }
    pub(crate) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_paste(cx);
        if !self.selection.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.selected_text()));
        }
    }
    /// Copies the selection (or, with none, the document) rendered as HTML: as rich text where
    /// the application can put HTML on the clipboard (`HtmlClipboard`), with the Markdown as its
    /// plain-text form; elsewhere the HTML source as text.
    pub(crate) fn copy_as_html(
        &mut self,
        _: &CopyAsHtml,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_paste(cx);
        let markdown = if self.selection.is_empty() { self.text() } else { self.selected_text() };
        let html = tachyon_md::to_html(&markdown);
        let rich = cx.try_global::<HtmlClipboard>().map(|writer| writer.0);
        if !rich.is_some_and(|write| write(window, &html, &markdown)) {
            cx.write_to_clipboard(ClipboardItem::new_string(html));
        }
    }
    pub(crate) fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        self.flush_pending_paste(cx);
        if !self.selection.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.selected_text()));
            self.replace(self.selection.clone(), "", cx);
        }
    }
    pub(crate) fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_impl(true, window, cx);
    }

    pub(crate) fn paste_plain(
        &mut self,
        _: &PastePlain,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paste_impl(false, window, cx);
    }

    fn paste_impl(&mut self, allow_html: bool, _: &mut Window, cx: &mut Context<Self>) {
        // Pasting a query into the find bar edits no text, so view mode lets it through.
        if !self.bar_open() && self.refuse_edit(cx) {
            return;
        }
        self.flush_pending_paste(cx);
        let convert_html = allow_html
            && !self.bar_open()
            && self.doc.mode() == DocMode::Markdown
            && !self.in_code_block_at(self.head());
        let html_read = convert_html
            .then(|| cx.try_global::<HtmlClipboardReader>().map(|reader| reader.0))
            .flatten();
        if !self.bar_open()
            && let Some(read) = cx.try_global::<ClipboardReader>().map(|reader| reader.0)
        {
            return self.paste_read_off_thread(read, html_read, cx);
        }
        let started = Instant::now();
        let text = if let Some(read_html) = html_read
            && let Some(html) = read_html()
            && crate::html_to_md::should_convert_html(&html)
        {
            let md = crate::html_to_md::html_to_markdown(&html);
            if !md.is_empty() {
                Some(md)
            } else {
                cx.read_from_clipboard().and_then(|item| item.text())
            }
        } else {
            cx.read_from_clipboard().and_then(|item| item.text())
        };
        self.charge_work("clipboard", started);
        let Some(text) = text else {
            if !self.bar_open() {
                self.paste_clipboard_image(cx);
            }
            return;
        };
        if self.bar_open() {
            return self.find_input(&text, false, cx);
        }
        self.moved_since_edit = true;
        if text.len() <= tachyon_doc::UNPARSED_SPLIT_THRESHOLD {
            self.replace(self.selection.clone(), &text, cx);
            return;
        }
        let text: Arc<str> = text.into();
        let shared = Arc::clone(&text);
        let task = cx.spawn(async move |this, cx| prepare_paste(this, shared, cx).await);
        self.pending_paste =
            Some(PendingPaste { text: PasteText::Read(text), queued: String::new(), _task: task });
    }

    /// Pastes with the clipboard read on a background thread, then continues like `paste`.
    /// `claim` races this task against `flush_pending_paste`: whichever moves it off
    /// `CLAIM_IDLE` first is the only one that calls `read` (see the `CLAIM_*` docs above
    /// `PasteText`).
    fn paste_read_off_thread(
        &mut self,
        read: fn() -> Option<String>,
        html_read: Option<fn() -> Option<String>>,
        cx: &mut Context<Self>,
    ) {
        self.moved_since_edit = true;
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let claim = Arc::new(AtomicU8::new(CLAIM_IDLE));
        let claim_for_background = Arc::clone(&claim);
        let reading = cx.background_executor().spawn(async move {
            let won = claim_for_background
                .compare_exchange(CLAIM_IDLE, CLAIM_BACKGROUND, Ordering::AcqRel, Ordering::Acquire)
                .is_ok();
            // If this lost the race, `flush_pending_paste` already claimed the read and is doing
            // it on the UI thread right now: touching the clipboard here too is the two-thread
            // race that used to crash on Windows, so this task does nothing further.
            if won {
                let _ = sender.send(read_paste_payload(read, html_read));
            }
        });
        let task = cx.spawn(async move |this, cx| {
            reading.await;
            let text = this.update(cx, |editor, cx| editor.take_read_paste(cx)).ok().flatten();
            if let Some(text) = text {
                prepare_paste(this, text, cx).await;
            }
        });
        self.pending_paste = Some(PendingPaste {
            text: PasteText::Reading { receiver, read, html_read, claim },
            queued: String::new(),
            _task: task,
        });
    }

    /// The clipboard text read for the pending paste. Pastes it right away if it is small (and
    /// returns `None`); returns it to be prepared off the UI thread if it is large.
    fn take_read_paste(&mut self, cx: &mut Context<Self>) -> Option<Arc<str>> {
        let paste = self.pending_paste.as_mut()?;
        let PasteText::Reading { receiver, .. } = &paste.text else { return None };
        let Some(text) = receiver.try_recv().ok().flatten() else {
            let queued = self.pending_paste.take().map_or_else(String::new, |paste| paste.queued);
            if !self.paste_clipboard_image(cx) {
                self.apply_queued(queued, cx);
            }
            return None;
        };
        if text.len() <= tachyon_doc::UNPARSED_SPLIT_THRESHOLD {
            let queued = self.pending_paste.take().map_or_else(String::new, |paste| paste.queued);
            self.replace(self.selection.clone(), &text, cx);
            self.apply_queued(queued, cx);
            return None;
        }
        let text: Arc<str> = text.into();
        paste.text = PasteText::Read(Arc::clone(&text));
        Some(text)
    }

    /// Applies text queued on a pending paste (`replace_text_in_range`) at the caret the paste
    /// left, as its own edit and so its own undo step; a no-op when nothing was queued.
    fn apply_queued(&mut self, queued: String, cx: &mut Context<Self>) {
        if !queued.is_empty() {
            self.replace(self.selection.clone(), &queued, cx);
        }
    }

    /// Whether a paste is still being read or prepared (see `flush_pending_paste`).
    pub(crate) fn paste_pending(&self) -> bool {
        self.pending_paste.is_some()
    }

    /// Applies a paste still being read or prepared, on this thread, followed by any text
    /// queued on it. Called before any other input that cannot simply queue after the paste
    /// (see `replace_text_in_range`), so edits keep their order.
    ///
    /// Claims the read itself (`CLAIM_IDLE` -> `CLAIM_UI`) if `paste_read_off_thread`'s
    /// background task has not started yet, and then reads the clipboard exactly as `paste`
    /// would have. If the background task already claimed it, this must not read a second time
    /// (see the `CLAIM_*` docs above `PasteText`): it blocks on the background task's single
    /// result instead. That block is bounded in practice, not by a timeout: the background task,
    /// once it wins the claim, does nothing but call `read` (the same synchronous read this
    /// thread would otherwise do itself), so the wait is at most `read`'s own cost (Windows:
    /// `read_clipboard_text`'s ~50 ms `OpenClipboard` deadline plus ~12 ms to copy 5 MB), and
    /// usually much less, since the background task had a head start of however long the keys
    /// took to arrive after Ctrl+V. That is cheaper than what this used to do on a lost race:
    /// read the clipboard a second time, concurrently with the background task's own read.
    pub(crate) fn flush_pending_paste(&mut self, cx: &mut Context<Self>) {
        let Some(paste) = self.pending_paste.take() else { return };
        let text: Option<Arc<str>> = match paste.text {
            PasteText::Read(text) => Some(text),
            PasteText::Reading { receiver, read, html_read, claim } => {
                let started = Instant::now();
                let won = claim
                    .compare_exchange(CLAIM_IDLE, CLAIM_UI, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok();
                let text = if won {
                    read_paste_payload(read, html_read)
                } else {
                    receiver.recv().ok().flatten()
                };
                self.charge_work("clipboard", started);
                text.map(Into::into)
            }
        };
        if let Some(text) = text {
            self.replace(self.selection.clone(), &text, cx);
        }
        self.apply_queued(paste.queued, cx);
    }
    pub(crate) fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        self.flush_pending_paste(cx);
        self.snapshot_scroll_top_block();
        if let Some(edits) = self.doc.undo() {
            self.caret_after(&edits);
            self.moved_since_edit = true;
            self.after_edit(cx);
        }
    }
    pub(crate) fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        self.flush_pending_paste(cx);
        self.snapshot_scroll_top_block();
        if let Some(edits) = self.doc.redo() {
            self.caret_after(&edits);
            self.moved_since_edit = true;
            self.after_edit(cx);
        }
    }

    /// Closes the window, asking first if there are unsaved changes.
    pub(crate) fn toggle_bold(&mut self, _: &ToggleBold, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_inline_wrap("**", cx);
    }

    pub(crate) fn toggle_italic(
        &mut self,
        _: &ToggleItalic,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_inline_wrap("*", cx);
    }

    pub(crate) fn toggle_inline_code(
        &mut self,
        _: &ToggleInlineCode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_inline_wrap("`", cx);
    }

    pub(crate) fn toggle_strike(
        &mut self,
        _: &ToggleStrike,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_inline_wrap("~~", cx);
    }

    pub(crate) fn toggle_highlight(
        &mut self,
        _: &ToggleHighlight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_inline_wrap("==", cx);
    }

    pub(crate) fn jump_back(&mut self, _: &JumpBack, _: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.jump_back.pop() else { return };
        let cur = self.head().min(self.doc.len());
        if self.jump_forward.last().copied() != Some(cur) {
            self.jump_forward.push(cur);
            if self.jump_forward.len() > 64 {
                self.jump_forward.remove(0);
            }
        }
        self.navigating_jump = true;
        self.move_to(target.min(self.doc.len()), false, cx);
        self.navigating_jump = false;
        self.anchor_caret_at_viewport_y(None);
    }

    pub(crate) fn jump_forward(&mut self, _: &JumpForward, _: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.jump_forward.pop() else { return };
        let cur = self.head().min(self.doc.len());
        if self.jump_back.last().copied() != Some(cur) {
            self.jump_back.push(cur);
            if self.jump_back.len() > 64 {
                self.jump_back.remove(0);
            }
        }
        self.navigating_jump = true;
        self.move_to(target.min(self.doc.len()), false, cx);
        self.navigating_jump = false;
        self.anchor_caret_at_viewport_y(None);
    }

    pub(crate) fn toggle_typewriter_mode(
        &mut self,
        _: &ToggleTypewriterMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = !self.typewriter_mode;
        let val = if next { "true" } else { "false" };
        crate::settings::apply_setting(cx, "typewriter_mode", val, move |s| {
            s.typewriter_mode = next;
        });
        let msg = if next { "已开启打字机模式" } else { "已关闭打字机模式" };
        self.set_notice(msg.into(), cx);
    }

    pub(crate) fn clean_blank_lines(
        &mut self,
        _: &CleanBlankLines,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_edit(cx) {
            return;
        }
        self.flush_pending_paste(cx);
        let original = self.text();
        let (cleaned, removed) = clean_markdown_blank_lines(&original);
        if removed == 0 || cleaned == original {
            self.set_notice("文档已很整洁，无需清理".into(), cx);
            return;
        }
        let old_head = self.head();
        let doc_len = self.doc.len();
        self.replace_selection_with(0..doc_len, &cleaned, cx);
        let clamped = floor_char_boundary_str(&cleaned, old_head.min(cleaned.len()));
        self.move_to(clamped, false, cx);
        self.set_notice(format!("已清理 {removed} 个多余空行（Ctrl+Z 可撤销）").into(), cx);
    }

    pub(crate) fn insert_link_action(
        &mut self,
        _: &InsertLink,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc.mode() == DocMode::Markdown {
            self.insert_link_template(cx);
        }
    }

    pub(crate) fn heading_1(&mut self, _: &Heading1, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_heading(1, cx);
    }
    pub(crate) fn heading_2(&mut self, _: &Heading2, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_heading(2, cx);
    }
    pub(crate) fn heading_3(&mut self, _: &Heading3, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_heading(3, cx);
    }
    pub(crate) fn heading_4(&mut self, _: &Heading4, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_heading(4, cx);
    }
    pub(crate) fn heading_5(&mut self, _: &Heading5, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_heading(5, cx);
    }
    pub(crate) fn heading_6(&mut self, _: &Heading6, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_heading(6, cx);
    }

    /// Removes ATX Markdown heading markers (`#`..`######`) from every selected line (or the
    /// current line if the selection is empty), skipping fenced code blocks, as one undoable edit.
    pub(crate) fn clear_headings(
        &mut self,
        _: &ClearHeadings,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_edit(cx) || self.doc.mode() != DocMode::Markdown {
            return;
        }
        self.flush_pending_paste(cx);
        let rope = self.doc.buffer().rope();
        let start = movement::home(rope, self.selection.start);
        let end_pos = if self.selection.end > self.selection.start
            && self.selection.end == movement::home(rope, self.selection.end)
        {
            self.selection.end.saturating_sub(1)
        } else {
            self.selection.end
        };
        let end = movement::end(rope, end_pos);
        let chunk = rope.byte_slice(start..end).to_string();
        if self.in_code_block_at(start)
            && self.in_code_block_at(end)
            && !chunk.contains("```")
            && !chunk.contains("~~~")
        {
            self.set_notice("选中内容中没有标题".into(), cx);
            return;
        }
        let (stripped, removed) = strip_markdown_headings(&chunk);
        if removed == 0 || stripped == chunk {
            self.set_notice("选中内容中没有标题".into(), cx);
            return;
        }
        self.replace_selection_with(start..end, &stripped, cx);
        self.selection = start..(start + stripped.len());
        self.reversed = false;
        self.update_active();
        self.set_notice(format!("已取消 {removed} 处标题（Ctrl+Z 可撤销）").into(), cx);
    }

    pub(crate) fn move_line_up(&mut self, _: &MoveLineUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_lines(-1, cx);
    }

    pub(crate) fn move_line_down(
        &mut self,
        _: &MoveLineDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_lines(1, cx);
    }

    pub(crate) fn duplicate_line(
        &mut self,
        _: &DuplicateLine,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_edit(cx) {
            return;
        }
        let rope = self.doc.buffer().rope();
        let start = movement::home(rope, self.selection.start);
        let end_pos = if self.selection.end > self.selection.start
            && self.selection.end == movement::home(rope, self.selection.end)
        {
            self.selection.end.saturating_sub(1)
        } else {
            self.selection.end
        };
        let end = movement::end(rope, end_pos);
        let chunk = rope.byte_slice(start..end).to_string();
        let inserted = format!("\n{chunk}");
        let delta = inserted.len();
        let (sel_s, sel_e) = (self.selection.start + delta, self.selection.end + delta);
        self.replace_selection_with(end..end, &inserted, cx);
        self.selection = sel_s..sel_e;
        self.update_active();
        cx.notify();
    }

    fn toggle_inline_wrap(&mut self, delim: &str, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) || self.doc.mode() != DocMode::Markdown {
            return;
        }
        let d = delim.len();
        let sel = self.selection.clone();
        let doc_len = self.doc.len();
        if sel.is_empty() {
            let inserted = format!("{delim}{delim}");
            let caret = sel.start + d;
            self.replace_selection_with(sel, &inserted, cx);
            self.move_to(caret, false, cx);
            return;
        }
        let rope = self.doc.buffer().rope();
        let selected = self.selected_text();
        let delim_bytes = delim.as_bytes();
        let surrounded = sel.start >= d
            && sel.end + d <= doc_len
            && delim_bytes.iter().enumerate().all(|(k, &b)| rope.byte(sel.start - d + k) == b)
            && delim_bytes.iter().enumerate().all(|(k, &b)| rope.byte(sel.end + k) == b);
        if surrounded {
            let outer = (sel.start - d)..(sel.end + d);
            let new_start = sel.start - d;
            let new_end = new_start + selected.len();
            self.replace_selection_with(outer, &selected, cx);
            self.selection = new_start..new_end;
            self.update_active();
            cx.notify();
        } else if selected.len() >= d * 2
            && selected.starts_with(delim)
            && selected.ends_with(delim)
        {
            let inner = selected[d..selected.len() - d].to_owned();
            let new_end = sel.start + inner.len();
            self.replace_selection_with(sel.clone(), &inner, cx);
            self.selection = sel.start..new_end;
            self.update_active();
            cx.notify();
        } else {
            let wrapped = format!("{delim}{selected}{delim}");
            let new_start = sel.start + d;
            let new_end = new_start + selected.len();
            self.replace_selection_with(sel, &wrapped, cx);
            self.selection = new_start..new_end;
            self.update_active();
            cx.notify();
        }
    }

    fn toggle_heading(&mut self, level: usize, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) || self.doc.mode() != DocMode::Markdown {
            return;
        }
        let rope = self.doc.buffer().rope();
        let head = self.head();
        let start = movement::home(rope, head);
        let end = movement::end(rope, head);
        let line = rope.byte_slice(start..end).to_string();
        let hashes = line.bytes().take_while(|&b| b == b'#').count();
        let has_heading = (1..=6).contains(&hashes) && line.as_bytes().get(hashes) == Some(&b' ');
        let rest = if has_heading { &line[hashes + 1..] } else { &line };
        let new_line = if has_heading && hashes == level {
            rest.to_owned()
        } else {
            format!("{} {rest}", "#".repeat(level))
        };
        let delta = new_line.len() as isize - line.len() as isize;
        let new_caret = (head as isize + delta).max(start as isize) as usize;
        self.replace_selection_with(start..end, &new_line, cx);
        self.move_to(new_caret.min(self.doc.len()), false, cx);
    }

    fn move_lines(&mut self, dir: isize, cx: &mut Context<Self>) {
        if self.refuse_edit(cx) {
            return;
        }
        let rope = self.doc.buffer().rope();
        let total = rope.len_lines();
        let first_line = rope.byte_to_line(self.selection.start);
        let end_pos = if self.selection.end > self.selection.start
            && self.selection.end == movement::home(rope, self.selection.end)
        {
            self.selection.end.saturating_sub(1)
        } else {
            self.selection.end
        };
        let last_line = rope.byte_to_line(end_pos);
        let sel_s = self.selection.start;
        let sel_e = self.selection.end;
        if dir < 0 {
            if first_line == 0 {
                return;
            }
            let prev_start = rope.line_to_byte(first_line - 1);
            let prev_end = movement::end(rope, prev_start);
            let block_start = rope.line_to_byte(first_line);
            let block_end = movement::end(rope, rope.line_to_byte(last_line));
            let prev = rope.byte_slice(prev_start..prev_end).to_string();
            let block = rope.byte_slice(block_start..block_end).to_string();
            let replacement = format!("{block}\n{prev}");
            let shift = prev.len() + 1;
            self.replace_selection_with(prev_start..block_end, &replacement, cx);
            self.selection = sel_s.saturating_sub(shift)..sel_e.saturating_sub(shift);
            self.update_active();
            cx.notify();
        } else {
            if last_line + 1 >= total {
                return;
            }
            let block_start = rope.line_to_byte(first_line);
            let block_end = movement::end(rope, rope.line_to_byte(last_line));
            let next_start = rope.line_to_byte(last_line + 1);
            let next_end = movement::end(rope, next_start);
            if next_start == self.doc.len() {
                return;
            }
            let block = rope.byte_slice(block_start..block_end).to_string();
            let next = rope.byte_slice(next_start..next_end).to_string();
            let replacement = format!("{next}\n{block}");
            let shift = next.len() + 1;
            self.replace_selection_with(block_start..next_end, &replacement, cx);
            let len = self.doc.len();
            self.selection = (sel_s + shift).min(len)..(sel_e + shift).min(len);
            self.update_active();
            cx.notify();
        }
    }

    pub(crate) fn close_window(
        &mut self,
        _: &CloseWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_note() {
            // Refused (the window stays) if the note's text could not be saved.
            self.close_note(window, cx);
            return;
        }
        if self.should_close(window, cx) {
            window.remove_window();
        }
    }

    pub(crate) fn toggle_frame_stats(
        &mut self,
        _: &ToggleFrameStats,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.frame_stats = match self.frame_stats {
            Some(_) => None,
            None => Some(Default::default()),
        };
        cx.notify();
    }

    /// In view mode, says so and returns `true`: the caller must not touch the text. Otherwise
    /// `false`. Every way into the document (typing, paste, cut, undo, redo, find and replace,
    /// the list commands) ends in `replace_at`, which asks this first, so none can slip past.
    pub(crate) fn refuse_edit(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.locked {
            return false;
        }
        if self.notice.as_deref() != Some(VIEW_MODE_NOTICE) {
            self.notice = Some(VIEW_MODE_NOTICE.into());
            cx.notify();
        }
        true
    }

    /// `Ctrl+E`: flips view mode (see [`Editor::locked`]). Locking leaves no block raw and hides
    /// the caret, keeping its offset; unlocking brings both back where it is. A sticky note
    /// records the choice for its next start.
    /// Toggles folding of the Markdown section under heading `block_id`.
    pub(crate) fn toggle_heading_fold(&mut self, block_id: BlockId, cx: &mut Context<Self>) {
        if !self.folded_headings.remove(&block_id) {
            self.folded_headings.insert(block_id);
        }
        self.list.remeasure();
        cx.notify();
    }

    /// Whether `index` is hidden because an enclosing ancestor Markdown heading is folded.
    /// O(1) fast path when no heading is folded.
    pub(crate) fn block_hidden_by_folded_heading(&self, index: usize) -> bool {
        if self.folded_headings.is_empty() || self.doc.mode() != DocMode::Markdown || index == 0 {
            return false;
        }
        let blocks = self.doc.blocks();
        let my_level = match blocks.get(index).map(|b| &b.parsed().kind) {
            Some(BlockKind::Heading(level)) => *level,
            _ => 7,
        };
        let mut min_level_seen = my_level;
        for i in (0..index).rev() {
            if let BlockKind::Heading(level) = blocks[i].parsed().kind
                && level < min_level_seen
            {
                if self.folded_headings.contains(&blocks[i].id()) {
                    return true;
                }
                min_level_seen = level;
                if level == 1 {
                    break;
                }
            }
        }
        false
    }

    /// Whether heading at `index` (with `level`) has at least one following block before the next
    /// heading of equal or higher level.
    pub(crate) fn heading_has_section_content(&self, index: usize, level: u8) -> bool {
        let blocks = self.doc.blocks();
        let Some(next) = blocks.get(index + 1) else { return false };
        !matches!(next.parsed().kind, BlockKind::Heading(next_level) if next_level <= level)
    }

    /// Unfolds any folded ancestor heading containing `offset` so the caret never lands in a
    /// hidden block.
    pub(crate) fn unfold_ancestors_of(&mut self, offset: usize) {
        if self.folded_headings.is_empty() || self.doc.mode() != DocMode::Markdown {
            return;
        }
        let Some(index) = self.doc.block_at(offset) else { return };
        let blocks = self.doc.blocks();
        let my_level = match blocks.get(index).map(|b| &b.parsed().kind) {
            Some(BlockKind::Heading(level)) => *level,
            _ => 7,
        };
        let mut min_level_seen = my_level;
        let mut unfolded = false;
        for i in (0..index).rev() {
            if let BlockKind::Heading(level) = blocks[i].parsed().kind
                && level < min_level_seen
            {
                if self.folded_headings.remove(&blocks[i].id()) {
                    unfolded = true;
                }
                min_level_seen = level;
                if level == 1 {
                    break;
                }
            }
        }
        if unfolded {
            self.list.remeasure();
        }
    }

    pub(crate) fn toggle_view_mode(
        &mut self,
        _: &ToggleViewMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_paste(cx);
        let saved_y = self.capture_caret_viewport_y();
        self.locked = !self.locked;
        if self.locked
            && self.doc.mode() == DocMode::Plain
            && self.doc.len() as u64 <= tachyon_doc::MARKDOWN_SIZE_LIMIT
        {
            self.retag_to(DocMode::Markdown, cx);
        }
        self.editing = !self.locked;
        if self.notice.as_deref() == Some(VIEW_MODE_NOTICE) {
            self.notice = None;
        }
        self.update_active();
        self.anchor_caret_at_viewport_y(saved_y);
        if self.is_note() {
            crate::notes::notify_notes_changed(cx);
        }
        cx.notify();
    }

    /// `Ctrl+Shift+M`: switches between Markdown and plain-text display and editing, keeping the
    /// text, undo history and modified/saved state (retagging the same buffer, not reloading).
    /// Not persisted: the next launch reopens the file by its extension again. Refused, with the
    /// same notice the automatic Markdown-to-plain fallback shows, above `MARKDOWN_SIZE_LIMIT`:
    /// switching a document that large to Markdown risks the same multi-hundred-millisecond
    /// parse stall the size limit exists to avoid, and this action has no background path for it
    /// (see the doc comment on `Document::retagged`).
    pub(crate) fn toggle_text_mode(
        &mut self,
        _: &ToggleTextMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_paste(cx);
        let target = match self.doc.mode() {
            DocMode::Plain => DocMode::Markdown,
            DocMode::Markdown => DocMode::Plain,
        };
        if target == DocMode::Markdown && self.doc.len() as u64 > tachyon_doc::MARKDOWN_SIZE_LIMIT {
            self.notice = Some(crate::disk::oversized_markdown_notice());
            cx.notify();
            return;
        }
        if target == DocMode::Plain && self.locked {
            self.locked = false;
            self.editing = true;
            if self.notice.as_deref() == Some(VIEW_MODE_NOTICE) {
                self.notice = None;
            }
        }
        self.retag_to(target, cx);
        // A note's mode is the user's choice, kept across a reload and recorded in its state file
        // so a restart reopens it the same.
        if self.is_note() {
            self.record_note_choice(target == DocMode::Plain);
            crate::notes::notify_notes_changed(cx);
        }
        cx.notify();
    }

    /// Retags the document to `mode` (`Document::retagged`), keeping the caret at the same
    /// offset (clamped to the new length): the shared mechanics behind `toggle_text_mode` (a
    /// manual `Ctrl+Shift+M`) and `session::restore_view` (a session-recorded mode). Callers
    /// check `MARKDOWN_SIZE_LIMIT` themselves first - refusing is a per-caller decision (a
    /// notice for the manual toggle, a silent skip for a session written before the document
    /// grew) - this always retags.
    pub(crate) fn retag_to(&mut self, mode: DocMode, cx: &mut Context<Self>) {
        let saved_y = self.capture_caret_viewport_y();
        let caret = self.head().min(self.doc.len());
        let placeholder = std::mem::replace(&mut self.doc, Document::new_plain(""));
        self.doc = placeholder.retagged(mode);
        self.doc.take_splices();
        self.selection = 0..0;
        self.reversed = false;
        self.marked = None;
        self.active = None;
        self.active_layout = None;
        self.editing = !self.locked;
        self.notice = None;
        self.list.reset(self.doc.blocks().len());
        self.rendered = 0..0;
        self.outline_follow_scroll = false;
        self.outline_skip_scroll_sync = false;
        self.reset_outline_fold();
        self.update_active();
        self.reparse(0, cx);
        self.move_to(caret, false, cx);
        self.anchor_caret_at_viewport_y(saved_y);
    }

    /// After a save under a new name: switches the document's mode if the new extension calls
    /// for the other one (`mode_after_save_as`), keeping the text, caret and undo history.
    fn follow_extension(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.file.clone() else { return };
        let mode = mode_after_save_as(self.doc.mode(), &path, self.doc.len(), self.lossy);
        if let Some(mode) = mode {
            self.flush_pending_paste(cx);
            self.retag_to(mode, cx);
            cx.notify();
        }
    }

    pub(crate) fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_lossy_then(window, cx, |editor, window, cx| {
            editor.save_then(window, cx, |_, _| {});
        });
    }

    pub(crate) fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_lossy_then(window, cx, |editor, window, cx| {
            editor.prompt_path_then_save(window, cx, |_, _| {});
        });
    }

    /// If this document was decoded lossily (`self.lossy`: some bytes were not valid UTF-8, or it
    /// looked binary, and were replaced with U+FFFD when it was read - see `disk::load_document`),
    /// asks before `save`/`save_as` writes it, since that replaces the original bytes for good;
    /// otherwise runs `then` right away. Uses the same in-window-or-native prompt as the
    /// unsaved-changes-on-close prompt (`should_close`) - native on Windows/macOS, in-window on
    /// Linux, chosen once at startup (`tachyon_platform::has_native_prompts`).
    ///
    /// Asked once per Save/Save As, not once per overwrite attempt: gated here, before
    /// `write_to`'s own disk-changed-on-conflict prompt, rather than inside `write_to` itself,
    /// which `confirm_overwrite` can call again for the same logical save.
    fn confirm_lossy_then(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.lossy {
            return then(self, window, cx);
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "Save this file?",
            Some(
                "Some bytes in this file were not valid text and were replaced with \u{FFFD} \
                 when it was opened. Saving keeps the replacement text, not the original bytes.",
            ),
            &["Save Anyway", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(0) {
                let _ = this.update_in(cx, |editor, window, cx| then(editor, window, cx));
            }
        })
        .detach();
    }

    /// Saves to the associated file (asking for one if there is none), then
    /// runs `after` on success.
    fn save_then(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        after: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        self.flush_pending_paste(cx);
        match self.file.clone() {
            Some(path) => self.write_to(path, false, window, cx, after),
            None => self.prompt_path_then_save(window, cx, after),
        }
    }

    fn prompt_path_then_save(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        after: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        let directory = self
            .file
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let name = match self.file.as_ref().and_then(|p| p.file_name()) {
            Some(n) => n.to_string_lossy().into_owned(),
            None => {
                let h1 = self.first_h1_title();
                suggested_name_for_heading(self.doc.mode(), h1.as_deref())
            }
        };
        let chosen = cx.prompt_for_new_path(&directory, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.write_to(path, false, window, cx, after)
            });
        })
        .detach();
    }

    /// Returns the plain text of the first level-1 heading (`# ...`) in the document, if any.
    pub(crate) fn first_h1_title(&mut self) -> Option<String> {
        let index = self
            .doc
            .blocks()
            .iter()
            .position(|block| matches!(block.parsed().kind, BlockKind::Heading(1)))?;
        self.doc.ensure_ir(index);
        let ir = &self.doc.blocks()[index].parsed().ir;
        let title = ir.text.lines().next().unwrap_or("").trim();
        (!title.is_empty()).then(|| title.to_owned())
    }

    /// Schedules a debounced off-thread auto-save for regular files when `Settings::auto_save` is
    /// enabled. Skips unnamed buffers, sticky notes (which have their own autosave), lossy-decoded
    /// files, files with known external disk conflicts, and oversized plain files.
    pub(crate) fn schedule_auto_save(&mut self, cx: &mut Context<Self>) {
        if self.is_note() || self.lossy || self.disk_changed || !self.is_modified() {
            self.auto_save_task = None;
            return;
        }
        let Some(path) = self.file.clone() else {
            self.auto_save_task = None;
            return;
        };
        if self.doc.len() as u64 > tachyon_doc::LARGE_PLAIN_SIZE {
            self.auto_save_task = None;
            return;
        }
        let (enabled, delay_secs) = cx
            .try_global::<crate::Settings>()
            .map_or((true, 3), |s| (s.auto_save, s.auto_save_delay_secs));
        if !enabled {
            self.auto_save_task = None;
            return;
        }
        let delay = Duration::from_secs(delay_secs.clamp(1, 300));
        self.auto_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let snapshot = this
                .update(cx, |editor, _| {
                    if editor.is_note()
                        || editor.lossy
                        || editor.disk_changed
                        || !editor.is_modified()
                        || editor.file.as_ref() != Some(&path)
                    {
                        return None;
                    }
                    Some((
                        editor.doc.buffer().rope().clone(),
                        editor.doc.buffer().line_ending(),
                        editor.doc.buffer().history_position(),
                        editor.disk_stamp,
                    ))
                })
                .ok()
                .flatten();
            let Some((rope, line_ending, history_position, known)) = snapshot else { return };
            let target = path.clone();
            let written = cx
                .background_executor()
                .spawn(async move {
                    let unchanged = || {
                        known.is_none_or(|known| {
                            crate::disk::DiskStamp::of(&target)
                                .is_none_or(|current| current == known)
                        })
                    };
                    if !unchanged() {
                        return Ok(None);
                    }
                    let text = tachyon_text::saved_text(&rope, line_ending);
                    let ok = write_atomically_if(&target, text.as_bytes(), unchanged)?;
                    io::Result::Ok(ok.then(|| crate::disk::DiskStamp::of(&target)))
                })
                .await;
            let _ = this.update(cx, |editor, cx| {
                editor.auto_save_task = None;
                if editor.file.as_ref() != Some(&path) {
                    return;
                }
                match written {
                    Ok(Some(stamp)) => {
                        editor.settings_saved(&path, cx);
                        editor.disk_stamp = stamp;
                        editor.update_last_saved_from_stamp(stamp, true);
                        editor.disk_changed = false;
                        editor.disk_banner = None;
                        editor.disk_banner_dismissed = None;
                        editor.doc.seal_undo_group();
                        editor.saved_history_position = history_position;
                        editor.schedule_backup(cx);
                        cx.notify();
                    }
                    Ok(None) => {
                        editor.disk_changed = true;
                        cx.notify();
                    }
                    Err(_) => {}
                }
            });
        }));
    }

    /// Writes the text (original line endings restored) off the UI thread. Unless `force`, asks
    /// first if the file changed on disk since it was read or last written. The rope is cloned
    /// (O(1): `ropey` shares nodes via `Arc`) and the line-ending conversion itself
    /// (`tachyon_text::saved_text`, `O(document size)`) runs on the background executor, not
    /// here, so a save of a huge document never stalls a frame building the string to write.
    pub(crate) fn write_to(
        &mut self,
        path: PathBuf,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        after: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        use crate::disk::DiskStamp;
        let rope = self.doc.buffer().rope().clone();
        let line_ending = self.doc.buffer().line_ending();
        let history_position = self.doc.buffer().history_position();
        // Only the file this document came from has a version to protect.
        let same_file = !force && self.file.as_ref() == Some(&path);
        if same_file && self.disk_changed {
            // Known (or possibly) changed on disk already: ask before writing anything.
            return self.confirm_overwrite(path, window, cx, after);
        }
        let known = self.disk_stamp.filter(|_| same_file);
        cx.spawn_in(window, async move |this, cx| {
            let target = path.clone();
            let written = cx
                .background_executor()
                .spawn(async move {
                    // The file is unchanged, or gone (saving recreates it).
                    let unchanged = || {
                        known.is_none_or(|known| {
                            DiskStamp::of(&target).is_none_or(|current| current == known)
                        })
                    };
                    if !unchanged() {
                        return Ok(None);
                    }
                    let text = tachyon_text::saved_text(&rope, line_ending);
                    // Checked again right before the new file replaces the old one.
                    let written = write_atomically_if(&target, text.as_bytes(), unchanged)?;
                    io::Result::Ok(written.then(|| DiskStamp::of(&target)))
                })
                .await;
            let _ = this.update_in(cx, |editor, window, cx| match written {
                Ok(None) => editor.confirm_overwrite(path, window, cx, after),
                Ok(Some(stamp)) => {
                    editor.settings_saved(&path, cx);
                    editor.disk_stamp = stamp;
                    editor.update_last_saved_from_stamp(stamp, true);
                    editor.disk_changed = false;
                    editor.disk_banner = None;
                    editor.disk_banner_dismissed = None;
                    // Save As (or a first save) to a different name re-derives the mode from
                    // the new extension; an ordinary save keeps a manual `Ctrl+Shift+M` choice.
                    let renamed = editor.file.as_ref() != Some(&path);
                    editor.file = Some(path);
                    editor.saved_history_position = history_position;
                    if renamed {
                        editor.follow_extension(cx);
                    }
                    // The bytes now on disk are exactly what the document holds (U+FFFD in
                    // place of whatever did not decode the first time): the round trip is
                    // lossless from here on, so later saves need not ask again.
                    editor.lossy = false;
                    editor.auto_save_task = None;
                    editor.schedule_backup(cx);
                    editor.sync_title(window);
                    cx.notify();
                    after(window, cx);
                }
                Err(e) => {
                    let detail = format!("{}: {e}", path.display());
                    // The answer carries no choice; dropping the receiver just ignores it.
                    drop(window.prompt(
                        PromptLevel::Critical,
                        "Could not save",
                        Some(&detail),
                        &["OK"],
                        cx,
                    ));
                }
            });
        })
        .detach();
    }

    /// The file changed on disk since it was read: asks before overwriting it.
    fn confirm_overwrite(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        after: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        let name = path
            .file_name()
            .map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("{name} changed on disk"),
            Some("Another program changed the file since it was opened. Saving replaces its changes."),
            &["Overwrite", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.ok() == Some(0) {
                let _ = this.update_in(cx, |editor, window, cx| {
                    editor.write_to(path, true, window, cx, after)
                });
            }
        })
        .detach();
    }

    fn caret_after(&mut self, edits: &[tachyon_text::Edit]) {
        if let Some(last) = edits.last() {
            let caret = last.new_range().end.min(self.doc.len());
            self.selection = caret..caret;
            self.reversed = false;
            self.marked = None;
        }
    }

    // ---- UTF-16 helpers for the platform input handler -------------------

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let buffer = self.doc.buffer();
        buffer.utf16_to_byte(range.start)..buffer.utf16_to_byte(range.end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let buffer = self.doc.buffer();
        buffer.byte_to_utf16(range.start)..buffer.byte_to_utf16(range.end)
    }

    pub(crate) fn position_for_offset(&self, offset: usize) -> Option<Point<Pixels>> {
        let (layout, base) = self.active_layout.as_ref()?;
        let local = offset.checked_sub(*base).filter(|&l| l <= layout.len())?;
        visual_caret_position(layout, local, next_char_at(self.doc.buffer().rope(), offset))
    }
}

/// Leading blockquote + whitespace prefix before a code fence, returning `(prefix, quote_depth)`.
fn fence_prefix(line: &str) -> (&str, usize) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut quote_depth = 0;
    loop {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'>' {
            i += 1;
            quote_depth += 1;
            if i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
        } else {
            break;
        }
    }
    (&line[..i], quote_depth)
}

/// Parses a fenced code delimiter line (`   ```bash`, `> ```bash`, or `~~~`), returning
/// `(char, count, has_info, quote_depth)`.
fn parse_fence_line(line: &str) -> Option<(char, usize, bool, usize)> {
    let (prefix, quote_depth) = fence_prefix(line);
    let trimmed = &line[prefix.len()..];
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = trimmed[count..].trim();
    if first == '`' && rest.contains('`') {
        return None;
    }
    Some((first, count, !rest.is_empty(), quote_depth))
}

/// First Unicode scalar value starting at byte `offset` in `rope`, if any.
fn next_char_at(rope: &ropey::Rope, offset: usize) -> Option<char> {
    if offset >= rope.len_bytes() {
        return None;
    }
    rope.byte_slice(offset..rope.len_bytes()).chars().next()
}

/// Last Unicode scalar value ending at byte `offset` in `rope`, if any.
fn prev_char_at(rope: &ropey::Rope, offset: usize) -> Option<char> {
    if offset == 0 || offset > rope.len_bytes() {
        return None;
    }
    let ch_idx = rope.byte_to_char(offset);
    ch_idx.checked_sub(1).map(|i| rope.char(i))
}

fn auto_pair_enabled(cx: &App) -> bool {
    cx.try_global::<crate::Settings>().is_none_or(|s| s.auto_pair_markdown)
}

impl Editor {
    pub(crate) fn in_code_block_at(&self, offset: usize) -> bool {
        let Some(index) = self.doc.block_at(offset) else { return false };
        let parsed = self.doc.blocks()[index].parsed();
        let block_range = self.doc.block_range(index);
        if matches!(parsed.kind, BlockKind::CodeBlock { fenced: true, .. }) {
            let rel = offset.saturating_sub(block_range.start).min(block_range.len());
            let before = self
                .doc
                .buffer()
                .rope()
                .byte_slice(block_range.start..block_range.start + rel)
                .to_string();
            let mut open: Option<(u8, usize)> = None;
            if let Some(last_nl) = before.rfind('\n') {
                for line in before[..last_nl].split('\n') {
                    let (prefix, _) = fence_prefix(line);
                    let trimmed = line[prefix.len()..].trim_start();
                    let bytes = trimmed.as_bytes();
                    if let Some((fc, fl)) = open {
                        let run = bytes.iter().take_while(|&&b| b == fc).count();
                        if run >= fl && trimmed[run..].trim().is_empty() {
                            open = None;
                        }
                    } else if let Some(&fc) = bytes.first().filter(|&&b| b == b'`' || b == b'~') {
                        let run = bytes.iter().take_while(|&&b| b == fc).count();
                        if run >= 3 {
                            open = Some((fc, run));
                        }
                    }
                }
            }
            return open.is_some();
        }
        if matches!(parsed.kind, BlockKind::CodeBlock { .. } | BlockKind::Html) {
            return true;
        }
        let block_start = block_range.start;
        let rel = offset.saturating_sub(block_start);
        parsed.ir.leaves.iter().enumerate().any(|(leaf, range)| {
            if !(range.start <= rel && rel <= range.end) {
                return false;
            }
            let is_code_leaf = parsed.ir.lines.iter().any(|l| {
                l.leaf == leaf
                    && matches!(l.kind, tachyon_md::LineKind::Code | tachyon_md::LineKind::Html)
            });
            if !is_code_leaf {
                return false;
            }
            let leaf_start = block_start + range.start;
            let leaf_before = self
                .doc
                .buffer()
                .rope()
                .byte_slice(leaf_start..offset.min(block_start + range.end))
                .to_string();
            let mut open: Option<(u8, usize)> = None;
            let mut saw_fence = false;
            if let Some(last_nl) = leaf_before.rfind('\n') {
                for line in leaf_before[..last_nl].split('\n') {
                    let (prefix, _) = fence_prefix(line);
                    let trimmed = line[prefix.len()..].trim_start();
                    let bytes = trimmed.as_bytes();
                    if let Some((fc, fl)) = open {
                        let run = bytes.iter().take_while(|&&b| b == fc).count();
                        if run >= fl && trimmed[run..].trim().is_empty() {
                            open = None;
                        }
                    } else if let Some(&fc) = bytes.first().filter(|&&b| b == b'`' || b == b'~') {
                        let run = bytes.iter().take_while(|&&b| b == fc).count();
                        if run >= 3 {
                            open = Some((fc, run));
                            saw_fence = true;
                        }
                    }
                }
            }
            !saw_fence || open.is_some()
        })
    }

    /// Auto-pairs Markdown syntax symbols (`*`, `~`, `=`, `` ` ``, `$`, `_`, `"`, `[`, `(`, `{`)
    /// when typing with an empty selection in Markdown mode, including double-delimiter expansion
    /// (`*|*` -> `**|**`, `~|~` -> `~~|~~`, `=|=` -> `==|==`), 3-backtick code-fence escape
    /// (`` ``|`` `` + `` ` `` -> `` ```| ``), and closing-delimiter skip-over.
    fn try_auto_pair_markdown(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.locked || self.doc.mode() != DocMode::Markdown || text.len() != 1 {
            return false;
        }
        let ch = text.as_bytes()[0] as char;
        let head = self.head();
        let rope = self.doc.buffer().rope();
        let prev = prev_char_at(rope, head);
        let prev2 = prev.and_then(|c| prev_char_at(rope, head.saturating_sub(c.len_utf8())));
        let next = next_char_at(rope, head);
        let next2 = next.and_then(|c| next_char_at(rope, head + c.len_utf8()));

        // At the start of a line outside an existing code block (optional indentation / `>` quote
        // prefix), typing `` ` `` three times must never leave an unclosed 3+ backtick fence
        // (which would swallow every block below it in CommonMark and snap the viewport up):
        //   1st `` ` `` -> `` `|` ``  (2 backticks, not a fence)
        //   2nd `` ` `` -> `` ``| ``  (still 2 backticks, not a 4-backtick unclosed fence)
        //   3rd `` ` `` -> `` ```|\n{prefix}``` `` (closed immediately on the next line)
        let in_code_block = self.in_code_block_at(head);
        if ch == '`' {
            // Fallback for mid-line `` ``|`` `` + `` ` `` -> `` ```| `` (checked before
            // `in_code_block` because 4 backticks already parse as a code block).
            if prev == Some('`') && prev2 == Some('`') && next == Some('`') && next2 == Some('`') {
                self.replace(head..head + 2, "`", cx);
                return true;
            }
            if !in_code_block {
                let line_start = movement::home(rope, head);
                let line_end = movement::end(rope, head);
                let line = rope.byte_slice(line_start..line_end).to_string();
                let rel = head.saturating_sub(line_start).min(line.len());
                let (prefix, _) = fence_prefix(&line);
                let prefix_len = prefix.len();
                let rest = &line[prefix_len..];
                if rel >= prefix_len {
                    let before = &rest[..rel - prefix_len];
                    let after = &rest[rel - prefix_len..];
                    if before == "`" && after.trim_end() == "`" {
                        // 2nd backtick at line start: collapse `` `|` `` to `` ``| ``.
                        self.replace(head..head + 1, "`", cx);
                        return true;
                    }
                    if before == "``" && after.trim().is_empty() {
                        // 3rd backtick at line start: open and immediately close the fence on the
                        // next line so blocks below are never swallowed and scroll stays put.
                        let insert = format!("`\n{prefix}```");
                        self.replace(head..head, &insert, cx);
                        self.move_to(head + 1, false, cx);
                        return true;
                    }
                }
                // Extending an existing backtick run (e.g. `text``|` + `` ` ``) must insert a
                // single backtick rather than auto-pairing into 4 backticks (`text```|``).
                if prev == Some('`') && next != Some('`') {
                    return false;
                }
            }
        }
        // At the start of a line outside a code block, typing `$` a second time inside `$|$`
        // expands to `$$\n|$$` (no blank line, so it stays one unified editing block instead of
        // splitting into two blocks). On the first character typed right before `$$`, we split the
        // closing `$$` onto its own line (`$$\na|\n$$`) with live preview right below.
        if !in_code_block && ch != '$' {
            let line_start = movement::home(rope, head);
            let line_end = movement::end(rope, head);
            let line = rope.byte_slice(line_start..line_end).to_string();
            let rel = head.saturating_sub(line_start).min(line.len());
            let (prefix, _) = fence_prefix(&line);
            if rel == prefix.len() && line[rel..].trim_end() == "$$" && line_start > 0 {
                let prev_end = line_start - 1;
                let prev_start = movement::home(rope, prev_end);
                let prev_line = rope.byte_slice(prev_start..prev_end).to_string();
                let (prev_prefix, _) = fence_prefix(&prev_line);
                if prev_line[prev_prefix.len()..].trim() == "$$" {
                    let insert = format!("{ch}\n{prefix}");
                    self.replace(head..head, &insert, cx);
                    self.move_to(head + ch.len_utf8(), false, cx);
                    return true;
                }
            }
        }
        if ch == '$' && !in_code_block {
            let line_start = movement::home(rope, head);
            let line_end = movement::end(rope, head);
            let line = rope.byte_slice(line_start..line_end).to_string();
            let rel = head.saturating_sub(line_start).min(line.len());
            let (prefix, _) = fence_prefix(&line);
            let prefix_len = prefix.len();
            let rest = &line[prefix_len..];
            if rel >= prefix_len {
                let before = &rest[..rel - prefix_len];
                let after = &rest[rel - prefix_len..];
                if before == "$" && after.trim_end() == "$" {
                    let insert = format!("$\n{prefix}$");
                    let caret = head + 2 + prefix_len;
                    self.replace(head..head, &insert, cx);
                    self.move_to(caret, false, cx);
                    return true;
                }
            }
        }
        if in_code_block {
            // Inside fenced code blocks, pair code brackets and quotes (`()`, `[]`, `{}`, `""`,
            // `''`) without interfering with Markdown delimiters (`*`, `~`, `=`, `$`, `_`, `` ` ``).
            if matches!(ch, ']' | ')' | '}') && next == Some(ch) {
                self.move_to(head + 1, false, cx);
                return true;
            }
            if matches!(ch, '"' | '\'') {
                if next == Some(ch) {
                    self.move_to(head + 1, false, cx);
                    return true;
                }
                if next.is_some_and(char::is_alphanumeric)
                    || prev.is_some_and(char::is_alphanumeric)
                {
                    return false;
                }
                let pair = format!("{ch}{ch}");
                self.replace(head..head, &pair, cx);
                self.move_to(head + 1, false, cx);
                return true;
            }
            let close = match ch {
                '[' => ']',
                '(' => ')',
                '{' => '}',
                _ => return false,
            };
            if next.is_some_and(char::is_alphanumeric) {
                return false;
            }
            let pair = format!("{ch}{close}");
            self.replace(head..head, &pair, cx);
            self.move_to(head + 1, false, cx);
            return true;
        }

        // Skip over an already-inserted closing bracket.
        if matches!(ch, ']' | ')' | '}') && next == Some(ch) {
            self.move_to(head + 1, false, cx);
            return true;
        }

        // Symmetric Markdown delimiters (`*`, `~`, `=`, `` ` ``, `$`, `_`, `"`).
        if matches!(ch, '*' | '~' | '=' | '`' | '$' | '_' | '"') {
            if next == Some(ch) {
                let mut empty_pair = false;
                if ch != '"' && prev == Some(ch) {
                    let line_start = movement::home(rope, head);
                    let prev_start = head.saturating_sub(ch.len_utf8());
                    let prefix_str = rope.byte_slice(line_start..prev_start).to_string();
                    let dbl = format!("{ch}{ch}");
                    let open_doubles = prefix_str.matches(&dbl).count();
                    let is_opening_context = prev2.is_none_or(|c| {
                        c.is_whitespace()
                            || c == ch
                            || matches!(c, '(' | '[' | '{' | '>' | '（' | '【' | '，' | '：' | '、')
                            || open_doubles.is_multiple_of(2)
                    });
                    empty_pair = is_opening_context;
                }
                if empty_pair {
                    let pair = format!("{ch}{ch}");
                    self.replace(head..head, &pair, cx);
                    self.move_to(head + 1, false, cx);
                    return true;
                }
                self.move_to(head + 1, false, cx);
                return true;
            }
            if next.is_some_and(char::is_alphanumeric) {
                return false;
            }
            if matches!(ch, '_' | '"') && prev.is_some_and(char::is_alphanumeric) {
                return false;
            }
            let pair = format!("{ch}{ch}");
            self.replace(head..head, &pair, cx);
            self.move_to(head + 1, false, cx);
            return true;
        }

        // Asymmetric brackets (`[`, `(`, `{`).
        let close = match ch {
            '[' => ']',
            '(' => ')',
            '{' => '}',
            _ => return false,
        };
        if next.is_some_and(char::is_alphanumeric) {
            return false;
        }
        let pair = format!("{ch}{close}");
        self.replace(head..head, &pair, cx);
        self.move_to(head + 1, false, cx);
        true
    }

    /// Backspace inside an empty auto-paired delimiter (`*|*`, `~|~`, `=|=`, `[|]`, etc.) removes
    /// both characters together when `auto_pair_markdown` is enabled.
    fn auto_pair_backspace(&mut self, cx: &mut Context<Self>) -> bool {
        if self.locked
            || !self.selection.is_empty()
            || self.doc.mode() != DocMode::Markdown
            || !auto_pair_enabled(cx)
        {
            return false;
        }
        let head = self.head();
        let in_code = self.in_code_block_at(head);
        let rope = self.doc.buffer().rope();
        let (Some(prev), Some(next)) = (prev_char_at(rope, head), next_char_at(rope, head)) else {
            return false;
        };
        let is_pair = if in_code {
            matches!((prev, next), ('(', ')') | ('[', ']') | ('{', '}') | ('"', '"') | ('\'', '\''))
        } else {
            matches!(
                (prev, next),
                ('*', '*')
                    | ('~', '~')
                    | ('=', '=')
                    | ('`', '`')
                    | ('$', '$')
                    | ('_', '_')
                    | ('"', '"')
                    | ('[', ']')
                    | ('(', ')')
                    | ('{', '}')
            )
        };
        if is_pair {
            self.flush_pending_paste(cx);
            self.replace(head - prev.len_utf8()..head + next.len_utf8(), "", cx);
            return true;
        }
        false
    }
}

/// Visual caret position for `local` inside `layout`, resolving soft-wrap boundaries downstream.
///
/// GPUI's `TextLayout::position_for_index` maps a soft-wrap boundary index (the byte right before
/// the first character of a wrapped visual line) to the end of the preceding visual line. When
/// `next_char` is not a hard newline and the next character sits on a lower visual line, place
/// the caret at the left edge of that wrapped line so `Home`, clicks, and arrow movement match
/// what the user sees.
pub(crate) fn visual_caret_position(
    layout: &TextLayout,
    local: usize,
    next_char: Option<char>,
) -> Option<Point<Pixels>> {
    let pos = layout.position_for_index(local)?;
    if let Some(ch) = next_char
        && ch != '\n'
        && ch != '\r'
        && let Some(next_pos) = layout.position_for_index(local + ch.len_utf8())
        && next_pos.y > pos.y + px(1.)
    {
        return Some(point(layout.bounds().left(), next_pos.y));
    }
    Some(pos)
}

/// Lays out a sample line in every face the editor draws with, once per
/// process. A face's first use costs milliseconds (loading it and setting up
/// shaping), and in a new scratch window the first text drawn is often a
/// large paste, whose frame would pay for it.
fn warm_fonts(window: &Window, theme: &Theme, code_font: Option<&'static str>) {
    static WARMED: std::sync::Once = std::sync::Once::new();
    WARMED.call_once(|| {
        let sample = "The quick brown fox, 0123456789 ([{<*_`~|>}]).";
        let base = Font { family: theme.text_font.clone(), ..window.text_style().font() };
        let mut faces = vec![
            base.clone(),
            Font { weight: FontWeight::BOLD, ..base.clone() },
            Font { style: FontStyle::Italic, ..base.clone() },
            Font { weight: FontWeight::BOLD, style: FontStyle::Italic, ..base.clone() },
        ];
        if let Some(family) = code_font {
            faces.push(Font { family: family.into(), ..base.clone() });
            faces.push(Font { family: family.into(), weight: FontWeight::BOLD, ..base });
        }
        for font in faces {
            let run = TextRun {
                len: sample.len(),
                font,
                color: theme.text.primary,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window.text_system().layout_line(sample, theme.text_size, &[run], None);
        }
    });
}

/// The first installed monospace candidate.
fn installed_code_font(window: &Window) -> Option<&'static str> {
    crate::theme::installed_font(window, tachyon_platform::monospace_font_candidates())
}

/// Opens files dropped onto an editor window. Set by the application, which owns windows; without
/// it drops are ignored.
pub struct OpenPaths(pub std::rc::Rc<OpenPathsFn>);

/// Handler type for [`OpenPaths`].
pub type OpenPathsFn = dyn Fn(Vec<PathBuf>, &mut App);

impl gpui::Global for OpenPaths {}

/// Opens a stored sticky note, or focuses its window if it is already open. Set by the
/// application, which owns windows.
pub struct OpenNote(pub std::rc::Rc<OpenNoteFn>);

/// Handler type for [`OpenNote`].
pub type OpenNoteFn = dyn Fn(PathBuf, &mut App);

impl gpui::Global for OpenNote {}

/// A large paste whose text is being prepared off the UI thread.
struct PendingPaste {
    text: PasteText,
    /// Plain text typed while this paste was pending (`replace_text_in_range`), queued to apply
    /// right after it lands, as its own undo step; painted only once it does (see
    /// `Editor::apply_queued`).
    queued: String,
    /// Applies the prepared text when ready; dropped (canceled) when the
    /// paste is applied from `text` instead.
    _task: Task<()>,
}

/// States for [`PasteText::Reading`]'s `claim`: exactly one of the background task spawned by
/// `Editor::paste_read_off_thread` and `Editor::flush_pending_paste` may read the clipboard for a
/// given paste. Both race to move `claim` off `CLAIM_IDLE` with a `compare_exchange`; whichever
/// loses must not call `read` at all. That is what keeps two threads from ever being inside
/// `read_clipboard_text`'s `OpenClipboard`/`GlobalLock`/`CloseClipboard` span for the same paste
/// at once. Before this, a large paste plus a fast keystroke read the clipboard on both threads,
/// and on Windows the background read then faulted inside the `GlobalLock`ed text a few seconds
/// later (crash dumps in the Windows design check that followed #47).
const CLAIM_IDLE: u8 = 0;
const CLAIM_BACKGROUND: u8 = 1;
const CLAIM_UI: u8 = 2;

/// The text of a pending paste.
enum PasteText {
    /// Still being read from the clipboard: `claim` decides which thread performs the single
    /// read (see the `CLAIM_*` docs above); `read` is called by whichever thread wins it.
    Reading {
        receiver: std::sync::mpsc::Receiver<Option<String>>,
        read: fn() -> Option<String>,
        html_read: Option<fn() -> Option<String>>,
        claim: Arc<AtomicU8>,
    },
    Read(Arc<str>),
}

/// Normalizing, building the rope and pre-segmenting megabytes take milliseconds: does that off
/// the UI thread, then splices the result in, unless the paste was applied meanwhile.
async fn prepare_paste(this: gpui::WeakEntity<Editor>, text: Arc<str>, cx: &mut gpui::AsyncApp) {
    let insert = cx.background_executor().spawn(async move { PreparedInsert::new(&text) }).await;
    let _ = this.update(cx, |editor, cx| {
        if let Some(pending) = editor.pending_paste.take() {
            let now = Instant::now();
            editor.replace_at(now, editor.selection.clone(), Insert::Prepared(insert), cx);
            editor.charge_work("paste", now);
            editor.apply_queued(pending.queued, cx);
        }
    });
}

/// Puts HTML on the clipboard as rich text, with a plain-text form; returns whether it did. Set by
/// the application (`tachyon_platform::write_clipboard_html`); without it, or when it fails, Copy
/// as HTML copies the HTML source as text.
pub struct HtmlClipboard(pub fn(&Window, &str, &str) -> bool);

impl gpui::Global for HtmlClipboard {}

/// Reads the clipboard payload for a paste: when `html_read` is provided and returns semantic
/// web HTML, converts it to Markdown; otherwise falls back to the plain-text reader.
fn read_paste_payload(
    read: fn() -> Option<String>,
    html_read: Option<fn() -> Option<String>>,
) -> Option<String> {
    if let Some(read_html) = html_read
        && let Some(html) = read_html()
        && crate::html_to_md::should_convert_html(&html)
    {
        let md = crate::html_to_md::html_to_markdown(&html);
        if !md.is_empty() {
            return Some(md);
        }
    }
    read()
}

/// Reads the clipboard's HTML fragment off the UI thread (`tachyon_platform::clipboard_html_reader`)
/// so Markdown paste can convert copied web pages into Markdown without stalling a frame.
pub struct HtmlClipboardReader(pub fn() -> Option<String>);

impl gpui::Global for HtmlClipboardReader {}

/// Reads the clipboard's text off the UI thread. Set by the application where the platform
/// allows that (`tachyon_platform::clipboard_text_reader`); without it the clipboard is read
/// through GPUI on the UI thread, which takes ≈ 12 ms for 5 MB on Windows. Never called from two
/// threads at once for the same paste: see the `CLAIM_*` docs above `PasteText`.
pub struct ClipboardReader(pub fn() -> Option<String>);

impl gpui::Global for ClipboardReader {}

/// Text to insert: as is, or prepared off the UI thread.
enum Insert<'a> {
    Text(&'a str),
    Prepared(PreparedInsert),
}

impl Insert<'_> {
    fn as_str(&self) -> &str {
        match self {
            Insert::Text(text) => text,
            Insert::Prepared(insert) => insert.as_str(),
        }
    }
}

/// Maps the block indices drawn last frame through a splice replacing `old`
/// with `new_len` blocks. Replaced blocks that were drawn count as that many
/// of their replacements (the first ones): a drawn block split in two is
/// still near the viewport, but thousands of blocks replacing one are not
/// all in view.
pub(crate) fn map_drawn(drawn: &Range<usize>, old: &Range<usize>, new_len: usize) -> Range<usize> {
    let shift = |ix: usize| ix - old.len() + new_len;
    let start = if drawn.start < old.start {
        drawn.start
    } else if drawn.start >= old.end {
        shift(drawn.start)
    } else {
        old.start
    };
    let end = if drawn.end <= old.start {
        drawn.end
    } else if drawn.end > old.end {
        shift(drawn.end)
    } else {
        let replaced = drawn.end - drawn.start.max(old.start);
        old.start + replaced.min(new_len)
    };
    start..end.max(start)
}

/// Auto-dismiss duration for transient top banners (`Settings::banner_timeout_secs`, default 10 s).
pub(crate) fn banner_timeout(cx: &App) -> Duration {
    let secs = cx.try_global::<crate::Settings>().map_or(10, |s| s.banner_timeout_secs);
    Duration::from_secs(secs.clamp(1, 60))
}

/// Formats a file's last-saved timestamp relative to `now` in local time:
/// - same day: `HH:MM:SS`
/// - same year: `MM-DD HH:MM`
/// - different year: `YYYY-MM-DD HH:MM`
pub(crate) fn format_saved_time(
    saved: std::time::SystemTime,
    now: chrono::DateTime<chrono::Local>,
) -> String {
    use chrono::Datelike as _;
    let dt: chrono::DateTime<chrono::Local> = saved.into();
    if dt.date_naive() == now.date_naive() {
        dt.format("%H:%M:%S").to_string()
    } else if dt.year() == now.year() {
        dt.format("%m-%d %H:%M").to_string()
    } else {
        dt.format("%Y-%m-%d %H:%M").to_string()
    }
}

/// The name Save As offers for a document that has no file yet: `untitled.md` for Markdown,
/// `untitled.txt` for plain text, so the suggested extension agrees with the document's mode.
pub(crate) fn suggested_name(mode: DocMode) -> &'static str {
    match mode {
        DocMode::Markdown => "untitled.md",
        DocMode::Plain => "untitled.txt",
    }
}

/// Sanitizes a heading string into a safe filename stem (cross-platform, including Windows).
/// Returns `None` when nothing usable remains (or if the result is a reserved Windows device name).
pub(crate) fn sanitize_filename_stem(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut prev_space = false;
    for ch in raw.chars() {
        let invalid =
            matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control();
        if invalid || ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
        if out.chars().count() >= 80 {
            break;
        }
    }
    let trimmed = out.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    let reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Suggests a filename for an unsaved document: uses the first level-1 heading when present and
/// valid as a filename, otherwise falls back to [`suggested_name`].
pub(crate) fn suggested_name_for_heading(mode: DocMode, heading: Option<&str>) -> String {
    let ext = match mode {
        DocMode::Markdown => "md",
        DocMode::Plain => "txt",
    };
    match heading.and_then(sanitize_filename_stem) {
        Some(stem) => format!("{stem}.{ext}"),
        None => suggested_name(mode).to_owned(),
    }
}

/// Above this a plain document saved as `.md` stays plain: retagging parses the whole text on
/// the UI thread, and `PARSE_CHUNK` is how much of it the editor ever parses in one go there
/// (the same bound that keeps a keystroke's reparse under a frame). `Ctrl+Shift+M` still
/// switches a larger one on request, as it always has.
const SAVE_AS_MARKDOWN_LIMIT: usize = tachyon_doc::PARSE_CHUNK;

/// The mode a document in `mode` should switch to after being saved as `path`, if the new
/// extension calls for the other one: a Markdown document saved as `notes.log` becomes plain
/// text (always cheap), a plain one saved as `notes.md` becomes Markdown. `None` when nothing
/// changes, and when the switch would be to Markdown but the document is
/// - above [`SAVE_AS_MARKDOWN_LIMIT`] (parsing it here would stall a frame), or
/// - `lossy` (decoded from invalid or binary-looking bytes, which `load_document` also never
///   parses as Markdown).
pub(crate) fn mode_after_save_as(
    mode: DocMode,
    path: &Path,
    len: usize,
    lossy: bool,
) -> Option<DocMode> {
    let target = tachyon_doc::mode_for_extension(path);
    let to_markdown_is_unsafe =
        target == DocMode::Markdown && (len > SAVE_AS_MARKDOWN_LIMIT || lossy);
    (target != mode && !to_markdown_is_unsafe).then_some(target)
}

/// Writes `bytes` to a temporary file next to `path` and renames it over
/// `path`, so a crash or full disk never leaves a truncated file. Follows a
/// symlink to its target and keeps the target's permissions.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomically_if(path, bytes, || true).map(drop)
}

/// Like [`write_atomically`], but asks `still_ok` right before the new file replaces the old one
/// and leaves the old one if it says no (returning `false`): the latest point a concurrent change
/// by another program can be noticed.
pub(crate) fn write_atomically_if(
    path: &Path,
    bytes: &[u8],
    still_ok: impl FnOnce() -> bool,
) -> io::Result<bool> {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let temp = path.with_file_name(format!(".{}.tachyon-save", name.to_string_lossy()));
    let result = (|| {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if let Ok(metadata) = std::fs::metadata(&path) {
            std::fs::set_permissions(&temp, metadata.permissions())?;
        }
        if !still_ok() {
            return Ok(false);
        }
        std::fs::rename(&temp, &path).map(|()| true)
    })();
    if !matches!(result, Ok(true)) {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.doc.buffer().rope().byte_slice(range).to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selection),
            reversed: self.reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.find_end_composition();
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bar_open() {
            self.flush_pending_paste(cx);
            return self.find_input(text, false, cx);
        }
        // A plain committed character (or string) at the current selection: not an IME
        // composition (`marked` is `None`) or an explicit-range replace, so it is the common
        // case of typing right after Ctrl+V. Queue it on the pending paste instead of waiting
        // for its clipboard read and applying the whole paste synchronously on this keystroke's
        // frame; it is painted once the paste lands, right after it, as its own undo step (see
        // `apply_queued`).
        if range_utf16.is_none()
            && self.marked.is_none()
            && let Some(pending) = self.pending_paste.as_mut()
        {
            pending.queued.push_str(text);
            return;
        }
        self.flush_pending_paste(cx);
        // Pressing a Markdown syntax delimiter (`, *, _, ~, =, $, [, (, {, ", ') with a non-empty
        // selection in Markdown mode wraps the selection instead of replacing it, keeping the
        // inner text selected so pressing `*` or `=` twice produces `**bold**` / `==highlight==`.
        let auto_pair = auto_pair_enabled(cx);
        if auto_pair
            && range_utf16.is_none()
            && self.marked.is_none()
            && !self.selection.is_empty()
            && self.doc.mode() == DocMode::Markdown
            && let Some((open, close)) = markdown_wrap_pair(text)
        {
            let range = self.selection.clone();
            let start = range.start;
            let inner_len = range.len();
            let wrapped = format!("{open}{}{close}", self.selected_text());
            self.replace(range, &wrapped, cx);
            if !self.locked {
                self.selection = (start + open.len())..(start + open.len() + inner_len);
                self.reversed = false;
                self.doc.seal_undo_group();
                self.update_active();
                cx.notify();
            }
            return;
        }
        if auto_pair
            && range_utf16.is_none()
            && self.marked.is_none()
            && self.selection.is_empty()
            && self.try_auto_pair_markdown(text, cx)
        {
            return;
        }
        let range = range_utf16
            .map(|r| self.range_from_utf16(&r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection.clone());
        self.replace(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_pending_paste(cx);
        if self.bar_open() {
            return self.find_input(text, true, cx);
        }
        let range = range_utf16
            .map(|r| self.range_from_utf16(&r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection.clone());
        let start = range.start;
        self.replace(range, text, cx);
        let inserted = self.head() - start;
        self.marked = (inserted > 0).then(|| start..start + inserted);
        if let Some(selected) = new_selected_range_utf16 {
            // Relative to the start of the marked text, in UTF-16.
            let base16 = self.doc.buffer().byte_to_utf16(start);
            let selected = self.range_from_utf16(&(base16 + selected.start..base16 + selected.end));
            self.selection = selected;
            self.reversed = false;
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let start = self.position_for_offset(range.start)?;
        let end = self.position_for_offset(range.end).unwrap_or(start);
        let line_height = self.active_layout.as_ref()?.0.line_height();
        Some(Bounds::from_corners(start, point(end.x.max(start.x), end.y + line_height)))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let (layout, base) = self.active_layout.as_ref()?;
        let (Ok(index) | Err(index)) = layout.index_for_position(point);
        Some(self.doc.buffer().byte_to_utf16(base + index))
    }
}

/// Pair of delimiters to wrap around a non-empty selection when typing Markdown syntax characters.
/// Non-syntax characters return `None` and replace the selection as usual.
fn markdown_wrap_pair(text: &str) -> Option<(&'static str, &'static str)> {
    match text {
        "`" => Some(("`", "`")),
        "*" => Some(("*", "*")),
        "_" => Some(("_", "_")),
        "~" => Some(("~", "~")),
        "=" => Some(("=", "=")),
        "$" => Some(("$", "$")),
        "[" => Some(("[", "]")),
        "(" => Some(("(", ")")),
        "{" => Some(("{", "}")),
        "\"" => Some(("\"", "\"")),
        "'" => Some(("'", "'")),
        _ => None,
    }
}

fn floor_char_boundary_rope(rope: &ropey::Rope, idx: usize) -> usize {
    let len = rope.len_bytes();
    let mut at = idx.min(len);
    while at > 0 && at < len && (rope.byte(at) & 0xC0) == 0x80 {
        at -= 1;
    }
    at
}

fn floor_char_boundary_str(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Collapses runs of 2+ consecutive blank lines down to a single blank line and trims trailing
/// blank lines at EOF while leaving fenced code blocks (` ``` ` / `~~~`) untouched.
/// Returns `(cleaned_text, removed_blank_line_count)`.
pub(crate) fn clean_markdown_blank_lines(src: &str) -> (String, usize) {
    let had_trailing_nl = src.ends_with('\n');
    let mut out_lines: Vec<&str> = Vec::new();
    let mut in_fence: Option<(u8, usize)> = None;
    let mut consecutive_blanks = 0usize;
    let mut removed = 0usize;

    for raw in src.lines() {
        let trimmed = raw.trim_start_matches(' ');
        let indent = raw.len() - trimmed.len();
        if let Some((fc, open_len)) = in_fence {
            out_lines.push(raw);
            consecutive_blanks = 0;
            if indent <= 3 {
                let run = trimmed.bytes().take_while(|&b| b == fc).count();
                if run >= open_len && trimmed[run..].trim().is_empty() {
                    in_fence = None;
                }
            }
            continue;
        }
        if indent <= 3
            && let Some(&first) = trimmed.as_bytes().first()
            && (first == b'`' || first == b'~')
        {
            let run = trimmed.bytes().take_while(|&b| b == first).count();
            if run >= 3 && (first == b'~' || !trimmed[run..].contains('`')) {
                in_fence = Some((first, run));
                consecutive_blanks = 0;
                out_lines.push(raw);
                continue;
            }
        }
        if raw.trim().is_empty() {
            consecutive_blanks += 1;
            if consecutive_blanks <= 1 {
                out_lines.push("");
            } else {
                removed += 1;
            }
        } else {
            consecutive_blanks = 0;
            out_lines.push(raw);
        }
    }

    while out_lines.last().is_some_and(|l| l.is_empty()) {
        out_lines.pop();
        removed += 1;
    }

    let mut out = out_lines.join("\n");
    if !out.is_empty() && (had_trailing_nl || removed > 0) {
        out.push('\n');
    }
    (out, removed)
}

/// Strips ATX Markdown heading markers (`#`..`######`, including inside blockquotes) from every
/// line in `src` while leaving fenced code blocks untouched.
/// Returns `(stripped_text, removed_heading_count)`.
pub(crate) fn strip_markdown_headings(src: &str) -> (String, usize) {
    let mut out_lines: Vec<String> = Vec::new();
    let mut in_fence: Option<(u8, usize)> = None;
    let mut removed = 0usize;

    for raw_line in src.split('\n') {
        let (raw, cr) = match raw_line.strip_suffix('\r') {
            Some(s) => (s, "\r"),
            None => (raw_line, ""),
        };
        let bytes = raw.as_bytes();
        let mut pos = 0usize;
        loop {
            let mut p = pos;
            let mut sp = 0usize;
            while p < bytes.len() && bytes[p] == b' ' && sp < 3 {
                p += 1;
                sp += 1;
            }
            if p < bytes.len() && bytes[p] == b'>' {
                p += 1;
                if p < bytes.len() && bytes[p] == b' ' {
                    p += 1;
                }
                pos = p;
            } else {
                break;
            }
        }
        let quote_prefix = &raw[..pos];
        let after_quote = &raw[pos..];
        let trimmed = after_quote.trim_start_matches(' ');
        let indent = after_quote.len() - trimmed.len();

        if let Some((fc, open_len)) = in_fence {
            out_lines.push(raw_line.to_owned());
            if indent <= 3 {
                let run = trimmed.bytes().take_while(|&b| b == fc).count();
                if run >= open_len && trimmed[run..].trim().is_empty() {
                    in_fence = None;
                }
            }
            continue;
        }
        if indent <= 3
            && let Some(&first) = trimmed.as_bytes().first()
            && (first == b'`' || first == b'~')
        {
            let run = trimmed.bytes().take_while(|&b| b == first).count();
            if run >= 3 && (first == b'~' || !trimmed[run..].contains('`')) {
                in_fence = Some((first, run));
                out_lines.push(raw_line.to_owned());
                continue;
            }
        }

        if indent <= 3 {
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes)
                && trimmed.as_bytes().get(hashes).is_none_or(|&b| b == b' ' || b == b'\t')
            {
                let rest = trimmed[hashes..].trim_start_matches([' ', '\t']);
                let trimmed_end = rest.trim_end_matches([' ', '\t']);
                let without_hashes = trimmed_end.trim_end_matches('#');
                let body = if without_hashes.len() < trimmed_end.len()
                    && (without_hashes.is_empty() || without_hashes.ends_with([' ', '\t']))
                {
                    without_hashes.trim_end_matches([' ', '\t'])
                } else {
                    rest
                };
                removed += 1;
                if body.is_empty() {
                    out_lines.push(format!("{}{cr}", quote_prefix.trim_end_matches(' ')));
                } else {
                    out_lines.push(format!("{quote_prefix}{body}{cr}"));
                }
                continue;
            }
        }
        out_lines.push(raw_line.to_owned());
    }

    (out_lines.join("\n"), removed)
}
