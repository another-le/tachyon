//! The block-swap Markdown editor: a GPUI view over a `tachyon_doc::Document`.
//! The block holding the caret is shown and edited as raw Markdown; all other
//! blocks are rendered with their syntax hidden.

mod about;
mod backup;
mod disk;
mod editor;
mod export;
mod find;
mod frame_log;
mod frame_stats;
mod html_to_md;
mod json_fold;
mod links;
mod lists;
mod math;
mod media;
mod mermaid;
mod movement;
mod notes;
mod outline;
mod picker;
mod prompt;
mod render;
mod scrollbar;
mod session;
mod settings;
mod settings_panel;
mod tables;
mod theme;

pub use crate::about::{About, AboutView, AppInfo, open_about};
pub use crate::backup::{Backups, HotExit, Restored};
pub use crate::disk::{LoadOutcome, Loaded, load_document, oversized_markdown_notice};
pub use crate::editor::{
    ClipboardReader, CloseWindow, Editor, HtmlClipboard, HtmlClipboardReader, InsertTable,
    KEY_CONTEXT, OpenNote, OpenPaths, Save, SaveAs, key_bindings, key_bindings_for,
};
pub use crate::math::MathRenderer;
pub use crate::media::ImageClipboardReader;
pub use crate::mermaid::MermaidRenderer;
pub use crate::notes::{
    NoteWindowState, NotesChanged, NotesDir, OpenFolder, existing_notes, read_notes_state,
    write_notes_state,
};
pub use crate::picker::{RecentFiles, RecentFilesOs};
pub use crate::prompt::keyboard_prompt;
pub use crate::session::{MAX_SESSION_WINDOWS, Target, WindowState, read_session, write_session};
pub use crate::settings::{
    AppKeyBindings, ContentWidth, DEFAULT_SETTINGS, RestartRegistration, Settings, SettingsFile,
    StickyHotkeyRegistration, ThemeChoice, sync_restart_registration, sync_sticky_hotkey,
};
pub use crate::theme::{AppearanceHint, Theme};
pub use tachyon_md::SoftBreaks;

/// Rebuilds the live GPUI keymap from the current [`Settings`] (applying any custom shortcuts in
/// `settings.shortcuts`) for both editor actions and app-level actions (`AppKeyBindings`).
pub fn sync_key_bindings(cx: &mut gpui::App) {
    let settings = cx.try_global::<Settings>().cloned().unwrap_or_default();
    cx.clear_key_bindings();
    cx.bind_keys(key_bindings_for(&settings));
    if let Some(app_bindings) = cx.try_global::<AppKeyBindings>().copied() {
        cx.bind_keys((app_bindings.0)(&settings));
    }
}

/// Registers the editor's key bindings, and applies a large paste still being prepared before
/// any keystroke that cannot simply be queued after it, so edits keep their order (a key typed
/// right after Ctrl+V lands after the pasted text) without every keystroke waiting on the
/// paste's clipboard read and re-inserting the whole paste on its own frame: plain typed text
/// queues instead (see `Editor::replace_text_in_range`), landing once the paste does.
pub fn init(cx: &mut gpui::App) {
    sync_key_bindings(cx);
    cx.on_action(|_: &About, cx| {
        open_about(cx);
    });
    cx.intercept_keystrokes(|event, window, cx| {
        if let Some(Some(editor)) = window.root::<Editor>() {
            let recorded = editor.update(cx, |editor, cx| {
                if editor.is_recording_shortcut() {
                    editor.record_shortcut_keystroke(&event.keystroke, cx);
                    return true;
                }
                if let Some(log) = &mut editor.frame_log {
                    log.key();
                }
                // The keymap check only runs while a paste is pending, not on every keystroke.
                if editor.paste_pending() && !can_queue_as_text(&event.keystroke, cx) {
                    editor.flush_pending_paste(cx);
                }
                false
            });
            if recorded {
                cx.stop_propagation();
            }
        }
    })
    .detach();
}

/// Whether `keystroke` can only ever become plain text input, so a pending paste can be queued
/// past it (`Editor::replace_text_in_range`) instead of flushed here before dispatch: no ctrl,
/// alt, platform or function modifier (shift is fine - it does not turn a character key into an
/// action), a printable `key_char` (a control character means a bound key whose `key_char`
/// happens to be set, like Enter's or Tab's, not typed text), and no key binding claims it.
/// Checked against the whole keymap with no context, so this only ever errs toward flushing
/// (broader than any one context's bindings, never narrower) - cheaper than resolving the actual
/// dispatch path, and it only runs while a paste is pending.
fn can_queue_as_text(keystroke: &gpui::Keystroke, cx: &gpui::App) -> bool {
    let modifiers = keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
        return false;
    }
    let Some(key_char) = &keystroke.key_char else { return false };
    if key_char.chars().any(char::is_control) {
        return false;
    }
    let input = std::slice::from_ref(keystroke);
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    !keymap.bindings().any(|binding| binding.match_keystrokes(input) == Some(false))
}

#[cfg(test)]
mod tests;
