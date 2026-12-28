use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use futures::StreamExt as _;
use gpui::{
    App, Bounds, Context, Global, KeyBinding, PathPromptOptions, Pixels, Point, QuitMode,
    SharedString, Size, TitlebarOptions, WindowAppearance, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowOptions, actions, point, prelude::*, px, size,
};
use tachyon_doc::Document;
use tachyon_editor::{Editor, Theme};
use tachyon_platform::{Listener, TrayEvent};

use crate::cli::{self, Cli};
use crate::startup::Startup;
use crate::whats_new;

actions!(tachyon, [Quit, NewWindow, Open, OpenSettings, WhatsNew, NewNote]);

fn app_key_bindings(settings: &tachyon_editor::Settings) -> Vec<KeyBinding> {
    let mut bindings = Vec::new();
    let mut bind = |id: &str, default: &str, make: fn(&str) -> KeyBinding| {
        let key = settings.shortcuts.get(id).map(String::as_str).unwrap_or(default);
        if !key.is_empty() && gpui::Keystroke::parse(key).is_ok() {
            bindings.push(make(key));
        }
    };
    bind("tachyon::Quit", "secondary-q", |k| KeyBinding::new(k, Quit, None));
    bind("tachyon::NewWindow", "secondary-n", |k| KeyBinding::new(k, NewWindow, None));
    bind("tachyon::Open", "secondary-o", |k| KeyBinding::new(k, Open, None));
    bindings
}

const APP_ID: &str = "tachyon";

/// The Windows AppUserModelID: what groups Tachyon's windows under one taskbar icon and what the
/// jump list (`tachyon_platform::update_jump_list`) attaches to. Set once, below, through GPUI's
/// own `App::set_app_identity` rather than calling `SetCurrentProcessExplicitAppUserModelID`
/// directly from `tachyon-platform`: GPUI already owns this call (`gpui_windows`'s
/// `WindowsPlatform::set_app_identity`), skips it automatically when the process has MSIX package
/// identity (which supplies its own AUMID), and there is no separate per-window AUMID anywhere in
/// GPUI's Windows backend to duplicate or fall out of sync with - one process-wide call is the
/// whole mechanism. `SetCurrentProcessExplicitAppUserModelID` itself is documented as a single
/// in-process assignment (no I/O); this is not independently benchmarked here (no Windows
/// machine in this environment), but `cargo xtask bench-startup` on Windows should show no change
/// since the call happens after `startup.mark("platform_ready")`, nowhere near the paint budget.
const APP_USER_MODEL_ID: &str = "DailenG.Tachyon";
const SAMPLE: &str = include_str!("sample.md");

enum Source {
    Sample,
    /// An unsaved document backed up by an earlier session (hot exit).
    Restored(tachyon_editor::Restored),
    /// An empty, untitled document (New Window).
    Blank,
    Clipboard,
    File(PathBuf),
    /// This version's embedded CHANGELOG notes (see `whats_new`), opened as an ordinary
    /// untitled document: on demand (the command palette's "What's new" row) or once, after an
    /// update (`check_whats_new`).
    WhatsNew {
        version: String,
        /// The version recorded before this launch, so the window can show every release since
        /// it. `None` on demand (the palette row), which shows the current release only.
        from: Option<String>,
    },
}

impl Source {
    fn from_cli(cli: Cli) -> Vec<Source> {
        // Absolute paths: the file is read later on another thread, and the
        // path is shown and saved to independently of the working directory.
        let mut sources: Vec<Source> = cli
            .files
            .into_iter()
            .map(|file| Source::File(std::path::absolute(&file).unwrap_or(file)))
            .collect();
        if cli.paste {
            sources.push(Source::Clipboard);
        }
        if sources.is_empty() && !cli.note {
            sources.push(Source::Sample);
        }
        sources
    }

    fn title(&self) -> SharedString {
        match self {
            Source::Sample => "Tachyon".into(),
            Source::Restored(restored) => match &restored.file {
                Some(path) => Source::File(path.clone()).title(),
                None => "Tachyon".into(),
            },
            Source::Blank => "Tachyon".into(),
            Source::Clipboard => "Clipboard - Tachyon".into(),
            Source::File(path) => {
                let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
                format!("{name} - Tachyon").into()
            }
            Source::WhatsNew { version, .. } => format!("What's new in Tachyon {version}").into(),
        }
    }
}

/// One window to open, together with any session state to reapply: its recorded bounds and
/// maximized state (used in place of the ordinary cascade, `open_window`) and view - caret,
/// scroll, mode - reapplied once the document is in place (`fill`/`apply_view`). `state.target`
/// itself goes unused here: it was already spent choosing `source` (`restore_sources`). `None`
/// for an ordinary open with nothing recorded - a CLI file, New Window, a bare hot-exit backup
/// the session did not know about - which gets the usual cascade and a fresh caret at the top.
struct Opening {
    source: Source,
    state: Option<tachyon_editor::WindowState>,
    /// A one-line notice ("Could not find ... from the last session") shown once the document
    /// settles - attached to exactly one `Opening` in a restored batch (`missing_files_notice`).
    notice: Option<SharedString>,
}

impl Opening {
    fn plain(source: Source) -> Self {
        Opening { source, state: None, notice: None }
    }
}

/// How the process ends. A resident primary outlives its windows so later
/// launches skip process and GPU start-up (docs/adr/0004).
struct Lifecycle {
    resident: bool,
    /// Quit was requested: the last window closing ends the process even
    /// when resident.
    quitting: bool,
    report_launches: bool,
    /// This process claimed the single-instance channel (`main::claim_instance`'s
    /// `Claim::Primary`), as opposed to a standalone (`-n`) process: only the primary compares
    /// and records the What's new version (`check_whats_new_after_first_window`).
    is_primary: bool,
}

impl Global for Lifecycle {}

pub fn run(cli: Cli, listener: Option<Listener>, mut startup: Startup) {
    startup.set_report(cli.startup_report);
    // Whether this process claimed the single-instance channel: only it should compare and
    // record the What's new version (`check_whats_new`), never a standalone (`-n`) or forwarded
    // launch. Resident only makes sense for the primary too: it needs the same channel.
    let is_primary = listener.is_some();
    let resident = cli.resident() && is_primary;
    let report_launches = cli.report_launches && resident;
    let system_appearance = tachyon_platform::query_system_appearance();
    // Hot exit: the primary backs up unsaved documents and restores them at the next start.
    // Settings are read on a thread while GPUI starts; the first window waits briefly for them.
    let settings_file = tachyon_platform::config_dir().map(|dir| dir.join("settings.toml"));
    let settings_read = settings_file.clone().map(|file| {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            let _ = sender.send(tachyon_editor::Settings::parse(&text).0);
        });
        receiver
    });
    // Session restore (issue #79): the session file is read on its own thread, in parallel with
    // settings, so both share the one `SETTINGS_WAIT` budget below rather than doubling it.
    // Whether it is actually *used* depends on `Settings::restore_session`, known only once
    // `settings` itself arrives - reading it unconditionally here costs nothing extra to decide
    // that (a small local file), and skips a second round trip through this same thread setup.
    let session_file = tachyon_platform::state_dir()
        .map(|dir| dir.join(format!("session-{}.txt", crate::instance_id())));
    let session_read = listener.as_ref().and_then(|_| session_file.clone()).map(|file| {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ = sender.send(tachyon_editor::read_session(&file));
        });
        receiver
    });
    // Sticky notes (issue #69) have their own small state file, read the same way and
    // sharing the same start-up budget (`SETTINGS_WAIT`, below) - never gated by
    // `restore_session`: notes are outside the regular session on purpose (ADR 0009).
    let notes_state_file = tachyon_platform::state_dir()
        .map(|dir| dir.join(format!("notes-{}.txt", crate::instance_id())));
    let notes_state_read = listener.as_ref().and_then(|_| notes_state_file.clone()).map(|file| {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ = sender.send(tachyon_editor::read_notes_state(&file));
        });
        receiver
    });
    let primary_backups = listener
        .as_ref()
        .and_then(|_| tachyon_platform::state_dir())
        .map(|dir| tachyon_editor::Backups::new(dir.join("backups").join(crate::instance_id())));
    // Window lifetime is ours to manage (resident mode); GPUI would otherwise
    // quit when the last window closes on Linux and Windows.
    gpui_platform::application().with_quit_mode(QuitMode::Explicit).run(move |cx: &mut App| {
        startup.mark("platform_ready");
        cx.set_global(startup);
        cx.set_global(Lifecycle { resident, quitting: false, report_launches, is_primary });
        cx.set_global(tachyon_editor::AppInfo {
            version: env!("CARGO_PKG_VERSION").into(),
            resident,
        });
        // Windows only in effect (see `tachyon_platform::register_restart`'s Linux/macOS
        // no-ops): only a resident primary is worth bringing back after a reboot or sign-in -
        // a standalone (`-n`) or secondary process holds no hot-exit backups of its own to
        // restore. Negligible cost (two function pointers into a global), same class as the
        // `AppInfo` global just above.
        if is_primary && resident {
            cx.set_global(tachyon_editor::RestartRegistration {
                register: tachyon_platform::register_restart,
                unregister: tachyon_platform::unregister_restart,
            });
        }
        if is_primary && let Some(file) = session_file.clone() {
            cx.set_global(SessionPath(file));
        }
        if is_primary && let Some(file) = notes_state_file.clone() {
            cx.set_global(NotesStatePath(file));
        }
        if let Some(dir) = tachyon_platform::documents_dir() {
            cx.set_global(tachyon_editor::NotesDir(dir.join("tachyon").join("notes")));
        }
        cx.set_global(tachyon_editor::NotesChanged(refresh_notes_state));
        cx.set_global(tachyon_editor::OpenFolder(|cx, dir| cx.open_with_system(dir)));
        // A plain function pointer: nothing of the renderer runs until a diagram is drawn.
        cx.set_global(tachyon_editor::MermaidRenderer(render_mermaid));
        cx.set_global(tachyon_editor::MathRenderer(render_math));
        if is_primary && resident {
            cx.set_global(tachyon_editor::StickyHotkeyRegistration { sync: sync_hotkey });
        }

        // Before any window opens or a notification could be posted (`App::set_app_identity`'s
        // own requirement); negligible cost on Linux and macOS (a string clone into the
        // platform's own state, not a no-op, but not I/O either), and skipped by GPUI itself on
        // an MSIX install (package identity already supplies the AUMID there).
        cx.set_app_identity(APP_USER_MODEL_ID, "Tachyon");

        cx.set_global(tachyon_editor::AppKeyBindings(app_key_bindings));
        cx.bind_keys(app_key_bindings(&tachyon_editor::Settings::default()));
        cx.on_action(|_: &OpenSettings, cx| {
            let Some(file) = cx.try_global::<tachyon_editor::SettingsFile>().map(|f| f.0.clone())
            else {
                return;
            };
            if !file.exists() {
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&file, tachyon_editor::DEFAULT_SETTINGS);
            }
            open_paths(vec![file], cx);
        });
        cx.on_action(|_: &NewWindow, cx| {
            show_window(Opening::plain(Source::Blank), cx);
        });
        cx.on_action(|_: &NewNote, cx| {
            open_note_window(NoteSource::New, cx);
        });
        cx.on_action(|_: &WhatsNew, cx| {
            if whats_new::has_notes() {
                open_window(
                    Opening::plain(Source::WhatsNew {
                        version: whats_new::current_version(),
                        from: None,
                    }),
                    cx,
                );
            }
        });
        cx.on_action(|_: &Open, cx| {
            let chosen = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: None,
            });
            cx.spawn(async move |cx| {
                if let Ok(Ok(Some(paths))) = chosen.await {
                    cx.update(|cx| open_paths(paths, cx));
                }
            })
            .detach();
        });
        cx.set_global(tachyon_editor::OpenPaths(std::rc::Rc::new(open_paths)));
        cx.set_global(tachyon_editor::OpenNote(std::rc::Rc::new(open_or_focus_note)));
        tachyon_editor::init(cx);
        if let Some(dir) = tachyon_platform::state_dir() {
            let recent = dir.join(format!("recent-{}.txt", crate::instance_id()));
            cx.set_global(tachyon_editor::RecentFiles::new(recent));
        }
        cx.set_global(tachyon_editor::RecentFilesOs {
            // A private instance (`TACHYON_INSTANCE_ID` set, e.g. by a benchmark or a test) has
            // its own recent-files list (see the `RecentFiles::new` call just above), but the
            // jump list is scoped to the whole app, not to one instance's recent files list the
            // way `RecentFiles` itself is (see `app::run`'s `RecentFilesOs`), so a private
            // instance updating it would overwrite the real jump list with its own, unrelated
            // recent files.
            update_jump_list: if crate::is_default_instance() {
                tachyon_platform::update_jump_list
            } else {
                |_| {}
            },
            note_recently_used: tachyon_platform::note_recently_used,
        });
        cx.set_global(tachyon_editor::HtmlClipboard(|window, html, text| {
            tachyon_platform::write_clipboard_html(window, html, text)
        }));
        if let Some(read) = tachyon_platform::clipboard_text_reader() {
            cx.set_global(tachyon_editor::ClipboardReader(read));
        }
        if let Some(read_html) = tachyon_platform::clipboard_html_reader() {
            cx.set_global(tachyon_editor::HtmlClipboardReader(read_html));
        }
        if let Some(read_image) = tachyon_platform::clipboard_image_reader() {
            cx.set_global(tachyon_editor::ImageClipboardReader(read_image));
        }
        if !tachyon_platform::has_native_prompts() {
            cx.set_prompt_builder(tachyon_editor::keyboard_prompt);
        }
        // Quitting closes every window through the editor, so unsaved
        // changes are asked about; the last window closing quits the app.
        cx.on_action(|_: &Quit, cx| {
            cx.global_mut::<Lifecycle>().quitting = true;
            // With backups, windows close without asking: their unsaved text comes back next time.
            let hot_exit = cx.try_global::<tachyon_editor::Settings>().is_none_or(|s| s.hot_exit);
            if hot_exit && cx.has_global::<tachyon_editor::Backups>() {
                cx.set_global(tachyon_editor::HotExit);
            }
            // Deferred: the action is dispatched from inside a window update,
            // and updating that window again from here would fail.
            cx.defer(|cx| {
                // Session restore (issue #79): written first, while every window is still open
                // and, outside that update, readable - the window Quit came from included.
                write_session_now(cx);
                // Notes first get their text onto disk: a note typed into but not yet saved has no
                // file, so no record in the notes state, until its first save names it.
                let all_saved = flush_every_note(cx);
                write_notes_state_now(cx);
                if !all_saved {
                    // Quit is called off: the unsaved note(s) stay open with their notice, and
                    // the app goes back to normal, so later saves and closes record state again.
                    cx.global_mut::<Lifecycle>().quitting = false;
                    if cx.has_global::<tachyon_editor::HotExit>() {
                        cx.remove_global::<tachyon_editor::HotExit>();
                    }
                    return;
                }
                let windows = cx.windows();
                if windows.is_empty() {
                    cx.quit();
                }
                for window in windows {
                    let _ = window.update(cx, |_, window, cx| {
                        window.dispatch_action(Box::new(tachyon_editor::CloseWindow), cx)
                    });
                }
            });
        });
        cx.on_window_closed(|cx, _| {
            let lifecycle = cx.global::<Lifecycle>();
            if cx.windows().is_empty() && (!lifecycle.resident || lifecycle.quitting) {
                cx.quit();
            }
            // Kept current as windows come and go, so a crash or power loss restores what was
            // open recently rather than what was open at the last Quit. Not while quitting: Quit
            // itself wrote the session before closing the windows one by one.
            refresh_session(cx);
            refresh_notes_state(cx);
        })
        .detach();
        // Every quit that did not come from Tachyon's own Quit action: on Windows, the OS ending
        // the session. GPUI handles `WM_ENDSESSION` on its own windows by running these observers
        // and then calling `std::process::exit`, so this is the one place guaranteed to run
        // before the process ends, and the windows are all still open here (GPUI clears them only
        // after the observers return). Synchronous on purpose: the returned future is only given
        // a short timeout.
        cx.on_app_quit(|cx| {
            if !cx.global::<Lifecycle>().quitting {
                save_for_session_end(cx);
            }
            async {}
        })
        .detach();

        // Where windows learn the system appearance late, wait briefly for our own query so the
        // first frame is not painted in the wrong theme. A portal that is still starting up is
        // not waited for.
        if let Some(query) = system_appearance {
            if let Ok(dark) = query.recv_timeout(APPEARANCE_WAIT) {
                cx.set_global(tachyon_editor::AppearanceHint { dark });
            }
            cx.global_mut::<Startup>().mark("appearance");
        }

        if let Some(listener) = listener {
            serve_forwarded_launches(listener, cx);
            if resident {
                show_tray(cx);
            }
            prepare_ready_window(cx);
            if report_launches {
                report_line("tachyon-ready");
            }
        }

        // Settings and the session file share one 15 ms budget rather than each waiting up to
        // 15 ms of their own: both threads were spawned back to back, above, well before this
        // point, so in practice neither wait is anywhere near the full budget.
        let deadline = Instant::now() + SETTINGS_WAIT;
        let settings = settings_read
            .and_then(|read| {
                read.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok()
            })
            .unwrap_or_default();
        let session_windows: Vec<tachyon_editor::WindowState> = session_read
            .and_then(|read| {
                read.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok()
            })
            .unwrap_or_default();
        let notes_state: Vec<tachyon_editor::NoteWindowState> = notes_state_read
            .and_then(|read| {
                read.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok()
            })
            .unwrap_or_default();
        let restore_session = settings.restore_session;
        // Every listed note whose file still exists reopens (issue #69) - unconditional,
        // unlike the regular session: notes are not gated by `restore_session` (ADR 0009).
        let mut note_openings: Vec<NoteSource> = tachyon_editor::existing_notes(notes_state)
            .into_iter()
            .map(|note| NoteSource::Restore {
                path: note.path,
                bounds: note.bounds,
                pinned: note.pinned,
                plain: note.plain,
                locked: note.locked,
            })
            .collect();
        let primary_backups = primary_backups.filter(|_| settings.hot_exit);
        let has_custom_shortcuts = !settings.shortcuts.is_empty();
        cx.set_global(settings);
        if has_custom_shortcuts {
            tachyon_editor::sync_key_bindings(cx);
        }
        if let Some(file) = settings_file {
            cx.set_global(tachyon_editor::SettingsFile(file));
        }
        // Documents left unsaved by the last Quit come back (primary instance only, so two
        // processes never restore the same backups).
        let restored_backups: Vec<tachyon_editor::Restored> = match &primary_backups {
            Some(backups) => backups.restore(),
            None => Vec::new(),
        };
        if let Some(backups) = primary_backups {
            cx.set_global(backups);
        }
        let had_unsaved_backups = !restored_backups.is_empty();
        // With `restore_session` off, only hot-exit backups come back. With `restore_session` on
        // and no file arguments, open a fresh blank document and offer the last opened file in a
        // 5-second top banner rather than automatically reopening it.
        let mut missing = Vec::new();
        let last_session_file = session_windows.iter().find_map(|w| match &w.target {
            tachyon_editor::Target::File(path) if path.exists() => Some(path.clone()),
            _ => None,
        });
        let mut session_openings: Vec<Opening> = if restore_session && had_unsaved_backups {
            restore_sources(session_windows, restored_backups, &mut missing)
        } else {
            restored_backups.into_iter().map(|r| Opening::plain(Source::Restored(r))).collect()
        };
        let had_session_openings = !session_openings.is_empty();
        if let Some(notice) = missing_files_notice(&missing)
            && had_session_openings
        {
            session_openings[0].notice = Some(notice);
        }
        // A background start with nothing to open (login autostart) stays
        // windowless until the first launch arrives, which brings the restored documents along.
        let about = cli.about;
        let note = cli.note;
        let windowless_background = resident && cli.background && cli.opens_nothing();
        let mut offer_last: Option<PathBuf> = None;
        let mut openings: Vec<Opening> = if windowless_background {
            cx.set_global(PendingRestore(session_openings));
            // No window will open to carry the theme to the tray's context menu (Windows) the
            // way `open_window` and `prepare_ready_window` do, so it is resolved here instead,
            // the one time this path is windowless.
            tachyon_platform::set_popup_menu_dark(resolved_dark(cx));
            // No first frame will come either: register for restart, and sync the sticky-note
            // hotkey, right away rather than waiting for one that never happens - and reopen
            // any restored notes right away for the same reason (issue #69).
            tachyon_editor::sync_restart_registration(cx);
            tachyon_editor::sync_sticky_hotkey(cx);
            for note in note_openings.drain(..) {
                open_note_window(note, cx);
            }
            Vec::new()
        } else if about {
            // `--about` shows the About window, not a document window; restored documents (hot
            // exit, and a full session) still come back, the same as any other launch.
            session_openings
        } else if had_session_openings && cli.opens_nothing() {
            session_openings
        } else if !had_session_openings && cli.opens_nothing() && !cli.startup_report && !note {
            if restore_session {
                offer_last = cx
                    .try_global::<tachyon_editor::RecentFiles>()
                    .and_then(tachyon_editor::RecentFiles::latest)
                    .or(last_session_file);
            }
            vec![Opening::plain(Source::Blank)]
        } else {
            session_openings
                .into_iter()
                .chain(Source::from_cli(cli).into_iter().map(Opening::plain))
                .collect()
        };
        // Only reached when the session/backups batch above was empty (`had_session_openings`
        // false): the notice then belongs on whatever opens first instead - the CLI's own
        // sources, or (with nothing given either) the sample window `Source::from_cli` falls
        // back to.
        if !had_session_openings
            && let Some(notice) = missing_files_notice(&missing)
            && let Some(first) = openings.first_mut()
        {
            first.notice = Some(notice);
        }
        // Opens the first window right away; every other one - the rest of a restored session,
        // or several CLI files - waits for its first frame (`on_next_frame`, below), so creating
        // more platform windows synchronously (40-60 ms each on Windows - docs/adr/0004) never
        // delays it (docs/adr/0009-session-restore.md).
        let mut first_handle: Option<WindowHandle<Editor>> = None;
        let mut deferred: Vec<Opening> = Vec::new();
        for opening in openings {
            if first_handle.is_some() {
                deferred.push(opening);
                continue;
            }
            if let Some(handle) = open_window(opening, cx) {
                first_handle = Some(handle);
            }
            // Else: this source failed to open (an OS error); try the next one for the first
            // window, the same resilience the original single-pass loop had.
        }
        if let Some(handle) = first_handle {
            if let Some(last_file) = offer_last {
                let _ = handle.update(cx, |editor, window, cx| {
                    editor.offer_last_file(last_file, window, cx);
                });
            }
            cx.global_mut::<Startup>().mark("window_open");
            // Set synchronously, before any forwarded launch reaching `show_window` could
            // possibly race it (both run on this same executor, but only one at a time): a
            // second `check_whats_new` for the same process would be harmless (idempotent
            // once the version file already matches), just redundant.
            if is_primary {
                cx.set_global(WhatsNewChecked);
            }
            let _ = handle.update(cx, |_, window, _| {
                window.on_next_frame(move |_, cx| {
                    if cx.global_mut::<Startup>().finish() {
                        cx.quit();
                        return;
                    }
                    if is_primary {
                        check_whats_new(cx);
                        // After the first frame, never before it (issue #80); a no-op unless
                        // `RestartRegistration`/`StickyHotkeyRegistration` were set above
                        // (resident primary only).
                        tachyon_editor::sync_restart_registration(cx);
                        tachyon_editor::sync_sticky_hotkey(cx);
                    }
                    for opening in deferred {
                        open_window(opening, cx);
                    }
                    for note in note_openings {
                        open_note_window(note, cx);
                    }
                });
            });
        } else {
            // Nothing opened as the first window (every source failed, or an `--about`-only
            // launch with no session/hot-exit backups to restore): restored notes have no
            // frame to wait for either, so they open right away, the same as the windowless
            // `--background` branch above (already drained to empty there, so this is a no-op
            // in that case).
            for note in note_openings {
                open_note_window(note, cx);
            }
        }
        if note {
            open_note_window(NoteSource::New, cx);
        }
        if about {
            tachyon_editor::open_about(cx);
        }
        cx.activate(true);
    });
}

const WINDOW_SIZE: Size<Pixels> = size(px(900.), px(1000.));

/// Room kept free for the frame and title bar around the window's content. The bounds GPUI takes
/// are the client area, and on Windows the frame is added outside them. A 1000 px window on a
/// 1080p screen at 125 % (816 px of work area) otherwise opened with its title bar above the
/// screen and its bottom edge under the taskbar. The Windows 11 frame is about 31 px.
const FRAME_ALLOWANCE: Pixels = px(48.);

/// Room kept below a window's content for the frame's bottom edge, which Windows draws outside the
/// client rectangle GPUI positions (about 13 px at 125 %). Without it a window placed as low as its
/// content allows ran 16 physical px under the taskbar.
const BOTTOM_FRAME: Pixels = px(24.);

/// One title-bar height: how far down and right each new window cascades from the last one.
const CASCADE_STEP: Pixels = px(32.);

/// Windows opened so far (real ones from `open_window`, and a hidden prepared-ahead one from
/// `prepare_ready_window`), oldest first, each with the origin it opened at: for
/// `initial_bounds`'s cascade (the next window offsets from the most recently opened one that is
/// still open) and for the session file's window order (`write_session_now`). Closed windows are
/// dropped lazily, the next time `last_window_origin` runs, so closing costs nothing extra.
struct WindowCascade(Vec<(WindowHandle<Editor>, Point<Pixels>)>);

impl Global for WindowCascade {}

/// Remembers `handle`, opened at `origin`, as the most recently opened window.
fn track_window(handle: WindowHandle<Editor>, origin: Point<Pixels>, cx: &mut App) {
    if cx.has_global::<WindowCascade>() {
        cx.global_mut::<WindowCascade>().0.push((handle, origin));
    } else {
        cx.set_global(WindowCascade(vec![(handle, origin)]));
    }
}

/// The screen position of the most recently opened window that is still open, or `None` if
/// there is not one (nothing has opened yet, or every window opened so far has since closed).
///
/// A window that cannot be updated right now is not necessarily closed: GPUI takes a window out
/// of its map while that window is being updated, and a new window is usually opened from an
/// action the focused window is handling (`Ctrl+N`, a palette row). So a window is dropped only
/// when it is gone from `App::windows`, and a live one that is busy contributes the origin it
/// opened at instead of its current one.
fn last_window_origin(cx: &mut App) -> Option<Point<Pixels>> {
    cx.try_global::<WindowCascade>()?;
    let open: Vec<_> = cx.windows().iter().map(|window| window.window_id()).collect();
    let cascade = &mut cx.global_mut::<WindowCascade>().0;
    cascade.retain(|(handle, _)| open.contains(&handle.window_id()));
    let (handle, opened_at) = *cascade.last()?;
    // `window_bounds`, not `bounds`: the same coordinates a window is created with (the normal,
    // unmaximized client rectangle); `bounds` is offset from them on Windows.
    let current = handle.update(cx, |_, window, _| window.window_bounds().get_bounds().origin);
    Some(current.unwrap_or(opened_at))
}

/// Where a new window of `size` should go: `CASCADE_STEP` down and right from `last` (the most
/// recently opened window still open), or `base` - the centered position `initial_bounds` also
/// falls back to for the very first window - if `last` is `None` or the offset would put the
/// window outside `work_area` (it wraps back to `base` rather than walking further off-screen).
/// Pure and independent of any live display or window, so it is unit-tested directly
/// (`tests::cascade_origin_*`) without opening one.
fn cascade_origin(
    last: Option<Point<Pixels>>,
    base: Point<Pixels>,
    size: Size<Pixels>,
    work_area: Bounds<Pixels>,
) -> Point<Pixels> {
    let Some(last) = last else { return base };
    let x = last.x + CASCADE_STEP;
    if x < work_area.origin.x || x + size.width > work_area.origin.x + work_area.size.width {
        return base;
    }
    // Down too while there is room. On a short screen the window fitted to it leaves only
    // `FRAME_ALLOWANCE` spare (less than two steps at 1080p and 125 %), so it stops at the lowest
    // position that still keeps the window inside the work area and only steps right from
    // there: a new window never lands exactly on the last one.
    let lowest = work_area.origin.y + work_area.size.height - size.height - BOTTOM_FRAME;
    let y = (last.y + CASCADE_STEP).min(lowest).max(work_area.origin.y);
    point(x, y)
}

/// `WINDOW_SIZE`, shrunk to fit with its frame in the primary display's work area. The very
/// first window (nothing yet tracked in `WindowCascade`, so `last_window_origin` is a plain
/// global lookup - no cost added before its first frame) is centered there; every later one
/// cascades from the last still-open one (`cascade_origin`).
fn initial_bounds(cx: &mut App) -> Bounds<Pixels> {
    let Some(display) = cx.primary_display() else {
        return Bounds::centered(None, WINDOW_SIZE, cx);
    };
    let visible = display.visible_bounds();
    let fitted = size(
        WINDOW_SIZE.width.min(visible.size.width - FRAME_ALLOWANCE),
        WINDOW_SIZE.height.min(visible.size.height - FRAME_ALLOWANCE),
    );
    let centered = Bounds::centered_at(visible.center(), fitted);
    let last = last_window_origin(cx);
    Bounds { origin: cascade_origin(last, centered.origin, fitted, visible), size: fitted }
}

/// A session-recorded window's bounds, fitted to `work_area`: monitors change between sessions,
/// so a window recorded on a since-removed or now-smaller display must not open partly or wholly
/// off screen. Shrinks to fit exactly like `initial_bounds` shrinks `WINDOW_SIZE` (leaving
/// `FRAME_ALLOWANCE` for the frame - the same allowance applies to a restored window's own
/// recorded size), then keeps the origin inside the work area. Pure and independent of any live
/// display, so it is unit-tested directly (`tests::fit_to_work_area_*`).
fn fit_to_work_area(bounds: Bounds<Pixels>, work_area: Bounds<Pixels>) -> Bounds<Pixels> {
    let fitted = size(
        bounds.size.width.min(work_area.size.width - FRAME_ALLOWANCE).max(px(1.)),
        bounds.size.height.min(work_area.size.height - FRAME_ALLOWANCE).max(px(1.)),
    );
    let max_x = (work_area.origin.x + work_area.size.width - fitted.width).max(work_area.origin.x);
    let max_y = (work_area.origin.y + work_area.size.height - fitted.height - BOTTOM_FRAME)
        .max(work_area.origin.y);
    let x = bounds.origin.x.max(work_area.origin.x).min(max_x);
    let y = bounds.origin.y.max(work_area.origin.y).min(max_y);
    Bounds { origin: point(x, y), size: fitted }
}

/// `fit_to_work_area` against the current primary display, or `initial_bounds`'s own cascade if
/// there is none at all.
fn clamp_to_work_area(bounds: Bounds<Pixels>, cx: &mut App) -> Bounds<Pixels> {
    let Some(display) = cx.primary_display() else { return initial_bounds(cx) };
    fit_to_work_area(bounds, display.visible_bounds())
}

/// How long start-up waits for the settings file to be read (it is small and local) - shared
/// with the session file (`run`), which is read on its own thread the same way.
const SETTINGS_WAIT: std::time::Duration = std::time::Duration::from_millis(15);

/// How long start-up waits for the system appearance (see `query_system_appearance`).
const APPEARANCE_WAIT: std::time::Duration = std::time::Duration::from_millis(15);

fn window_options(title: SharedString, show: bool, bounds: WindowBounds) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(bounds),
        titlebar: Some(TitlebarOptions { title: Some(title), ..Default::default() }),
        app_id: Some(APP_ID.to_owned()),
        show,
        focus: show,
        ..Default::default()
    }
}

/// The document `source` opens with; files are loaded in the background. A file's window shows
/// immediately with a placeholder (never a frozen or empty-looking window while a huge file
/// streams in off the UI thread; see `load_file`).
fn initial_document(source: &Source, cx: &App) -> Document {
    match source {
        Source::Sample => Document::new(SAMPLE),
        Source::Clipboard => Document::new(
            &cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default(),
        ),
        Source::File(path) => {
            let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
            Document::new(&format!("Loading {name}...\n"))
        }
        Source::Blank | Source::Restored(_) => Document::new(""),
        Source::WhatsNew { version, from } => {
            Document::new(&whats_new::notes(from.as_deref(), version))
        }
    }
}

/// The document `opening.source` opens with, at its recorded bounds and maximized state if
/// `opening.state` is `Some` (clamped to the current work area, `clamp_to_work_area`), else the
/// ordinary cascade (`initial_bounds`). Its caret, scroll, mode and any notice are reapplied
/// once the document itself is in place (`fill`/`apply_view`): immediately for a restored
/// backup, once the read finishes for a file (`load_file`).
fn open_window(opening: Opening, cx: &mut App) -> Option<WindowHandle<Editor>> {
    let Opening { source, state, notice } = opening;
    let title = source.title();
    let window_bounds = match &state {
        Some(state) => WindowBounds::Maximized(clamp_to_work_area(state.bounds, cx)),
        None => WindowBounds::Maximized(initial_bounds(cx)),
    };
    let view = state.map(|s| (s.caret, s.scroll, s.mode));
    let options = window_options(title.clone(), true, window_bounds);
    let result = cx.open_window(options, move |window, cx| {
        tachyon_platform::set_window_icon(window);
        // Set before the window's first frame paints, so DWM never shows the OS dark-mode
        // setting's color for an instant: Tachyon keeps the native title bar, and it should
        // follow the theme the editor is about to render with, not the system's. The tray's
        // context menu (Windows) follows the same value, so a new window's theme choice also
        // becomes the menu's next time it shows.
        let dark = Theme::for_window(window, cx).dark;
        tachyon_platform::set_title_bar_dark(window, dark);
        tachyon_platform::set_popup_menu_dark(dark);
        // `Editor::sync_title` otherwise overwrites this window's title every frame with the
        // usual file-name/scratch-buffer rule, which has no notion of "What's new".
        let fixed_title = matches!(source, Source::WhatsNew { .. }).then(|| title.to_string());
        let app_notice = take_pending_hotkey_notice(cx);
        cx.new(|cx| {
            let mut editor = Editor::with_document(initial_document(&source, cx), window, cx);
            if let Some(fixed_title) = fixed_title {
                editor.set_title_override(fixed_title);
            }
            if let Some(app_notice) = app_notice {
                editor.set_app_notice(app_notice, cx);
            }
            fill(&mut editor, source, view, notice, cx);
            editor
        })
    });
    match result {
        Ok(handle) => {
            track_window(handle, window_bounds.get_bounds().origin, cx);
            Some(handle)
        }
        Err(e) => {
            eprintln!("tachyon: failed to open window: {e:#}");
            None
        }
    }
}

/// What a new editor gets beyond its initial document: a file loads in the background, a backup
/// is adopted - then, for a session-restored window (`view` or `notice` carrying anything),
/// reapplied once the document is actually in place (`apply_view`).
fn fill(
    editor: &mut Editor,
    source: Source,
    view: Option<(usize, usize, tachyon_doc::DocMode)>,
    notice: Option<SharedString>,
    cx: &mut Context<Editor>,
) {
    match source {
        Source::File(path) => load_file(path, view, notice, cx),
        Source::Restored(restored) => {
            editor.adopt_backup(restored, cx);
            apply_view(editor, view, notice, cx);
            editor.rest_after_load(cx);
        }
        Source::Clipboard => {
            apply_view(editor, view, notice, cx);
            editor.rest_after_load(cx);
        }
        Source::Sample | Source::Blank | Source::WhatsNew { .. } => {
            apply_view(editor, view, notice, cx);
        }
    }
}

/// Reapplies a session-recorded caret, scroll and mode (`Editor::restore_view`) and any notice
/// (`Editor::set_notice`), once the document is settled - the shared tail of every branch in
/// `fill` and `load_file`. Both are no-ops (`None`) for an ordinary open.
fn apply_view(
    editor: &mut Editor,
    view: Option<(usize, usize, tachyon_doc::DocMode)>,
    notice: Option<SharedString>,
    cx: &mut Context<Editor>,
) {
    if let Some((caret, scroll, mode)) = view {
        editor.restore_view(caret, scroll, mode, cx);
    }
    if let Some(notice) = notice {
        editor.set_notice(notice, cx);
    }
}

/// Documents restored at a background start, opened with the first launch.
struct PendingRestore(Vec<Opening>);

impl Global for PendingRestore {}

fn take_pending_restore(cx: &mut App) -> Vec<Opening> {
    if cx.has_global::<PendingRestore>() {
        cx.remove_global::<PendingRestore>().0
    } else {
        Vec::new()
    }
}

/// Reads and builds the document (Markdown or plain text, chosen and size-checked by
/// `tachyon_editor::load_document`) on the background executor, so opening a huge file never
/// blocks window creation or a frame; the window already shows the "Loading ..." placeholder
/// above until this replaces it.
fn load_file(
    path: PathBuf,
    view: Option<(usize, usize, tachyon_doc::DocMode)>,
    notice: Option<SharedString>,
    cx: &mut Context<Editor>,
) {
    cx.spawn(async move |editor, cx| {
        let read_path = path.clone();
        let outcome = cx
            .background_executor()
            .spawn(async move {
                tachyon_editor::load_document(&read_path, tachyon_editor::SoftBreaks::Space)
            })
            .await;
        let updated = editor.update(cx, |editor, cx| match outcome {
            Ok(tachyon_editor::LoadOutcome::Loaded(loaded)) => {
                editor.set_loaded(*loaded, cx);
                editor.set_file(path, cx);
                if view.is_some() {
                    apply_view(editor, view, notice, cx);
                } else {
                    editor.position_after_open(cx);
                    apply_view(editor, None, notice, cx);
                }
                editor.rest_after_load(cx);
            }
            // Neither is associated with the file: saving must not overwrite it with the
            // message, and Save As still prompts as it would for a fresh scratch buffer.
            Ok(tachyon_editor::LoadOutcome::Refused(message)) => {
                editor.set_document(Document::new(&format!("{message}\n")), cx);
                if let Some(notice) = notice {
                    editor.set_notice(notice, cx);
                }
            }
            Err(e) => {
                editor.set_document(
                    Document::new(&format!("Could not read {}: {e}\n", path.display())),
                    cx,
                );
                if let Some(notice) = notice {
                    editor.set_notice(notice, cx);
                }
            }
        });
        // After the editor's own update, where its window can be read again: the file is now
        // part of what a restart would reopen. Skipped if the window closed while loading.
        if updated.is_ok() {
            cx.update(refresh_session);
        }
    })
    .detach();
}

/// A resident instance's window created in advance and hidden, so a launch
/// only fills and shows it: creating a window costs 40-60 ms on Windows, and
/// the ready window also already has its final size, which saves resizing
/// its render targets while it is shown (docs/adr/0004).
struct ReadyWindow(Option<WindowHandle<Editor>>);

impl Global for ReadyWindow {}

/// Prepared after a launch's first frame, so the work never competes with it.
const READY_WINDOW_DELAY: std::time::Duration = std::time::Duration::from_millis(100);

fn ready_windows_enabled(cx: &App) -> bool {
    let lifecycle = cx.global::<Lifecycle>();
    lifecycle.resident && !lifecycle.quitting && tachyon_platform::keeps_hidden_windows_hidden()
}

fn has_ready_window(cx: &App) -> bool {
    cx.try_global::<ReadyWindow>().is_some_and(|ready| ready.0.is_some())
}

fn prepare_ready_window(cx: &mut App) {
    if !ready_windows_enabled(cx) || has_ready_window(cx) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(READY_WINDOW_DELAY).await;
        cx.update(|cx| {
            if !ready_windows_enabled(cx) || has_ready_window(cx) {
                return;
            }
            let bounds = initial_bounds(cx);
            let options = window_options("Tachyon".into(), false, WindowBounds::Maximized(bounds));
            match cx.open_window(options, |window, cx| cx.new(|cx| Editor::new("", window, cx))) {
                Ok(handle) => {
                    // A hidden window only gets its final size when shown,
                    // and resizing the render targets then takes ≈ 20 ms.
                    // Without DWM's open animation the window appears as soon as it is
                    // shown, and its first frame is drawn sooner (docs/adr/0004). The size is
                    // the fitted one, so a small screen's work area still holds the window.
                    let _ = handle.update(cx, |_, window, cx| {
                        // Never `Window::resize` alone on Windows: it activates the hidden window,
                        // so keystrokes meant for the visible one went to this one.
                        let device = bounds.size.to_device_pixels(window.scale_factor());
                        if !tachyon_platform::resize_without_activating(
                            window,
                            device.width.0,
                            device.height.0,
                        ) {
                            window.resize(bounds.size);
                        }
                        tachyon_platform::disable_window_transitions(window);
                        tachyon_platform::set_window_icon(window);
                        // Same reasoning as in `open_window`: set before this window is ever
                        // shown, so its title bar never flips visibly to match Tachyon's theme.
                        let dark = Theme::for_window(window, cx).dark;
                        tachyon_platform::set_title_bar_dark(window, dark);
                        tachyon_platform::set_popup_menu_dark(dark);
                    });
                    track_window(handle, bounds.origin, cx);
                    cx.set_global(ReadyWindow(Some(handle)));
                }
                Err(e) => eprintln!("tachyon: could not prepare a window ({e:#})"),
            }
        });
    })
    .detach();
}

/// The ready window, filled with `opening`'s source; `opening` back if there is none. Boxed,
/// since an `Opening` is large and this `Err` is the common path whenever no window is ready. A
/// session-restored window never reaches this: see `show_window`.
fn take_ready_window(opening: Opening, cx: &mut App) -> Result<WindowHandle<Editor>, Box<Opening>> {
    if !ready_windows_enabled(cx) || !has_ready_window(cx) {
        return Err(Box::new(opening));
    }
    let Some(handle) = cx.global_mut::<ReadyWindow>().0.take() else {
        return Err(Box::new(opening));
    };
    // Closed behind our back (e.g. by the OS): open a window normally.
    if handle.update(cx, |_, _, _| ()).is_err() {
        return Err(Box::new(opening));
    }
    let Opening { source, notice, .. } = opening;
    let doc = initial_document(&source, cx);
    let title = source.title();
    let app_notice = take_pending_hotkey_notice(cx);
    let _ = handle.update(cx, |editor, window, cx| {
        window.set_window_title(&title);
        editor.set_document(doc, cx);
        if let Some(app_notice) = app_notice {
            editor.set_app_notice(app_notice, cx);
        }
        fill(editor, source, None, notice, cx);
    });
    Ok(handle)
}

/// If any open editor window already holds `path`, activates that window and returns its handle
/// so the same document is never opened twice.
fn focus_existing_file(path: &Path, cx: &mut App) -> Option<WindowHandle<Editor>> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    for window in cx.windows() {
        let Some(handle) = window.downcast::<Editor>() else { continue };
        let matches = handle
            .read_with(cx, |editor, _| {
                editor.file().is_some_and(|open| {
                    std::fs::canonicalize(open).unwrap_or_else(|_| open.to_path_buf()) == target
                })
            })
            .unwrap_or(false);
        if matches {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            cx.activate(true);
            return Some(handle);
        }
    }
    None
}

/// If the active window (or any visible open editor window) is still an empty, unmodified blank
/// document, loads `path` into it in-place instead of spawning an extra window.
fn reuse_blank_window(path: &Path, cx: &mut App) -> Option<WindowHandle<Editor>> {
    let ready = cx.try_global::<ReadyWindow>().and_then(|r| r.0);
    let active = cx.active_window().and_then(|w| w.downcast::<Editor>());
    let candidates =
        active.into_iter().chain(cx.windows().into_iter().filter_map(|w| w.downcast::<Editor>()));
    for handle in candidates {
        if ready == Some(handle) {
            continue;
        }
        let blank = handle.read_with(cx, |editor, _| editor.is_empty_blank()).unwrap_or(false);
        if blank {
            let file = path.to_path_buf();
            let _ = handle.update(cx, |editor, window, cx| {
                editor.open_file_in_place(file, window, cx);
                window.activate_window();
            });
            cx.activate(true);
            return Some(handle);
        }
    }
    None
}

/// Opens `opening` and brings it to the front: in the ready window if there is one, else in a
/// new window. If `opening` targets a file already open in another window, activates that window
/// instead of opening a duplicate; if the current window is an empty blank document, reuses it.
fn show_window(opening: Opening, cx: &mut App) -> Option<WindowHandle<Editor>> {
    if let Source::File(ref path) = opening.source {
        if let Some(existing) = focus_existing_file(path, cx) {
            return Some(existing);
        }
        if opening.state.is_none()
            && let Some(reused) = reuse_blank_window(path, cx)
        {
            return Some(reused);
        }
    }
    let handle = if opening.state.is_some() {
        open_window(opening, cx)
    } else {
        match take_ready_window(opening, cx) {
            Ok(handle) => Some(handle),
            Err(opening) => open_window(*opening, cx),
        }
    }?;
    // Covers the one path the initial-sources loop in `run` cannot: a `--background` primary
    // with nothing to open (login autostart) stays windowless until a forwarded launch (which
    // reaches this same function) finally opens one.
    check_whats_new_after_first_window(&handle, cx);
    let _ = handle.update(cx, |_, window, _| window.activate_window());
    let prepare = handle.update(cx, |_, window, _| {
        window.on_next_frame(|_, cx| prepare_ready_window(cx));
    });
    prepare.ok().map(|()| handle)
}

/// Opens each path in its own window (Open dialog, files dropped onto a window).
fn open_paths(paths: Vec<PathBuf>, cx: &mut App) {
    for path in paths.into_iter().filter(|path| !path.is_dir()) {
        let path = std::path::absolute(&path).unwrap_or(path);
        show_window(Opening::plain(Source::File(path)), cx);
    }
    cx.activate(true);
}

// ---------------------------------------------------------------------------------------------
// Sticky notes (issue #69): quick, autosaved Markdown windows. `tachyon_editor::notes` holds the
// naming rules and the state-file format; everything here is the window itself - creating one,
// restoring the notes state file's own list at start-up, and the global hotkey that opens one
// from anywhere.
// ---------------------------------------------------------------------------------------------

/// A sticky note's default size: 360x360 logical pixels, cascaded like any other window
/// (`cascade_origin`, reused - it is pure and does not care which cascade feeds it) but tracked
/// separately from ordinary document windows (`NoteCascade`, not `WindowCascade`): a note must
/// never appear in `write_session_now`'s own walk, since it is outside the regular session on
/// purpose (ADR 0009).
const NOTE_SIZE: Size<Pixels> = size(px(360.), px(360.));

/// Notes opened so far, oldest first, each with the origin it opened at - `WindowCascade`'s own
/// counterpart for notes, used only by `initial_note_bounds`'s cascade and `write_notes_state_now`'s
/// walk (never the regular session file's).
struct NoteCascade(Vec<(WindowHandle<Editor>, Point<Pixels>)>);

impl Global for NoteCascade {}

fn track_note_window(handle: WindowHandle<Editor>, origin: Point<Pixels>, cx: &mut App) {
    if cx.has_global::<NoteCascade>() {
        cx.global_mut::<NoteCascade>().0.push((handle, origin));
    } else {
        cx.set_global(NoteCascade(vec![(handle, origin)]));
    }
}

/// `last_window_origin`'s own counterpart for notes.
fn last_note_origin(cx: &mut App) -> Option<Point<Pixels>> {
    cx.try_global::<NoteCascade>()?;
    let open: Vec<_> = cx.windows().iter().map(|window| window.window_id()).collect();
    let cascade = &mut cx.global_mut::<NoteCascade>().0;
    cascade.retain(|(handle, _)| open.contains(&handle.window_id()));
    let (handle, opened_at) = *cascade.last()?;
    let current = handle.update(cx, |_, window, _| window.window_bounds().get_bounds().origin);
    Some(current.unwrap_or(opened_at))
}

/// `NOTE_SIZE`, shrunk to fit the primary display's work area exactly like `initial_bounds`
/// shrinks `WINDOW_SIZE`; the first note is centered there, every later one cascades from the last
/// still-open note (`cascade_origin`).
fn initial_note_bounds(cx: &mut App) -> Bounds<Pixels> {
    let Some(display) = cx.primary_display() else {
        return Bounds::centered(None, NOTE_SIZE, cx);
    };
    let visible = display.visible_bounds();
    let fitted = size(
        NOTE_SIZE.width.min(visible.size.width - FRAME_ALLOWANCE),
        NOTE_SIZE.height.min(visible.size.height - FRAME_ALLOWANCE),
    );
    let centered = Bounds::centered_at(visible.center(), fitted);
    let last = last_note_origin(cx);
    Bounds { origin: cascade_origin(last, centered.origin, fitted, visible), size: fitted }
}

/// `clamp_to_work_area`'s own counterpart for a restored note, falling back to
/// `initial_note_bounds` instead of `initial_bounds` (`fit_to_work_area` itself is shared: pure,
/// and independent of which cascade it is for).
fn clamp_note_to_work_area(bounds: Bounds<Pixels>, cx: &mut App) -> Bounds<Pixels> {
    let Some(display) = cx.primary_display() else { return initial_note_bounds(cx) };
    fit_to_work_area(bounds, display.visible_bounds())
}

/// What a note window opens with: blank (the hotkey, `--note`, the palette row, the tray) or
/// restored from the notes state file at a resident start, at its own recorded bounds and pin
/// state.
enum NoteSource {
    New,
    /// A closed note opened from the picker, at the default size and place.
    Reopen {
        path: PathBuf,
    },
    Restore {
        path: PathBuf,
        bounds: Bounds<Pixels>,
        pinned: bool,
        /// The mode recorded for the note: plain text rather than Markdown.
        plain: bool,
        /// Recorded as in view mode (read-only).
        locked: bool,
    },
}

/// A note's window options: its own compact size, a title bar the application draws itself
/// (`tachyon_editor::Editor::render`'s compact header - drag area, pin, close - covers
/// everywhere the native one would have been; see `TitlebarOptions::appears_transparent`'s own
/// doc comment), and `WindowBackgroundAppearance::Transparent` only when translucency is
/// actually on (`sticky_unfocused_opacity < 1.0`) - requesting it unconditionally would cost
/// every note a compositor blend even at the fully-opaque default. `focus` is false for a
/// restored note, so it opens without taking focus from the active window.
fn note_window_options(bounds: Bounds<Pixels>, translucent: bool, focus: bool) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { appears_transparent: true, ..Default::default() }),
        app_id: Some(APP_ID.to_owned()),
        // A transparent background only where the translucency is drawn by Tachyon itself; on
        // Windows the OS fades the whole window instead (`Editor::apply_note_opacity`).
        window_background: if translucent && !tachyon_platform::supports_window_opacity() {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        },
        is_minimizable: false,
        show: true,
        focus,
        ..Default::default()
    }
}

/// Opens a sticky note window (issue #69): blank, or restored from disk at its own bounds and
/// pin state. Always-on-top is applied right away (`tachyon_platform::set_always_on_top`) -
/// `Editor::make_note` only records the pin *state*; making the OS call is the application's job,
/// the same way `set_title_bar_dark` is. Bounds/visibility observers keep the notes state file
/// current for the rest of this window's life (a move, a resize, or the pin toggling from inside
/// the note); `refresh_notes_state` also runs once right after it opens, so a brand new blank
/// note is recorded as soon as its first autosave gives it a file, not only when it next moves.
fn open_note_window(source: NoteSource, cx: &mut App) -> Option<WindowHandle<Editor>> {
    let settings = cx.try_global::<tachyon_editor::Settings>().cloned().unwrap_or_default();
    // A new note is always the user's request (hotkey, `--note`, tray, palette), so it comes to
    // the front; restored notes open where they were without taking focus from anything.
    let activate = matches!(source, NoteSource::New | NoteSource::Reopen { .. });
    // New notes start in `sticky_default_mode`; a restored one in the mode recorded for it; a
    // reopened one is a file picked from the list, with no record, so Markdown as it always was.
    let (bounds, pinned, path, plain, locked) = match source {
        NoteSource::New => {
            (initial_note_bounds(cx), settings.sticky_on_top, None, settings.sticky_plain, false)
        }
        NoteSource::Reopen { path } => {
            (initial_note_bounds(cx), settings.sticky_on_top, Some(path), false, false)
        }
        NoteSource::Restore { path, bounds, pinned, plain, locked } => {
            (clamp_note_to_work_area(bounds, cx), pinned, Some(path), plain, locked)
        }
    };
    let translucent = settings.sticky_unfocused_opacity < 1.0;
    let notice = take_pending_hotkey_notice(cx);
    let options = note_window_options(bounds, translucent, activate);
    let result = cx.open_window(options, move |window, cx| {
        tachyon_platform::set_window_icon(window);
        let dark = Theme::for_window(window, cx).dark;
        tachyon_platform::set_title_bar_dark(window, dark);
        tachyon_platform::set_always_on_top(window, pinned);
        cx.new(|cx| {
            let mut editor = Editor::with_document(Document::new(""), window, cx);
            editor.make_note(pinned);
            // Before the file loads, so its first frame already shows no raw block.
            editor.set_note_locked(locked);
            if let Some(notice) = notice.clone() {
                editor.set_app_notice(notice, cx);
            }
            match path.clone() {
                Some(path) => {
                    editor.reserve_note_file(path.clone());
                    load_note_file(path, plain, cx);
                }
                // Blank: nothing to parse yet, so switching now costs nothing.
                None if plain => editor.set_note_plain(true, cx),
                None => {}
            }
            editor
        })
    });
    match result {
        Ok(handle) => {
            track_note_window(handle, bounds.origin, cx);
            let _ = handle.update(cx, |_, window, cx| {
                // `focus: true` alone only shows the window activated when Windows' foreground
                // lock allows it, which on the test machine was the first note only; later ones
                // opened behind the active window. `activate_window` works around the lock the
                // same way `show_window` does for an ordinary window.
                if activate {
                    window.activate_window();
                }
                // Again once the window is on screen, retried until it sticks: set while it was
                // still being built, the pin did not stick for a note that opened without focus,
                // and on a windowless `--background` start even the first-frame call left the
                // note without `WS_EX_TOPMOST` (only the IME window it owned got it) while a later
                // call worked (ADR 0010).
                window.on_next_frame(move |window, cx| {
                    let Some(editor) = window.root::<Editor>().flatten() else { return };
                    editor.read(cx).apply_note_opacity(window, cx);
                    if !editor.read(cx).apply_note_pin(window) {
                        retry_note_pin(handle, cx);
                    }
                });
                cx.observe_window_bounds(window, |_, _, cx| cx.defer(refresh_notes_state)).detach();
                cx.observe_window_visibility(window, |_, _, _, cx| cx.defer(refresh_notes_state))
                    .detach();
            });
            refresh_notes_state(cx);
            Some(handle)
        }
        Err(e) => {
            eprintln!("tachyon: failed to open a sticky note: {e:#}");
            None
        }
    }
}

/// Re-applies a note's pin (`Editor::apply_note_pin`) on a short backoff until the window's
/// always-on-top state matches it, giving up after about three seconds (the window stays as it
/// is, and the next activation change applies the pin again). Stops early once the window is
/// gone.
fn retry_note_pin(handle: WindowHandle<Editor>, cx: &mut App) {
    const DELAYS_MS: [u64; 6] = [50, 100, 200, 400, 800, 1600];
    cx.spawn(async move |cx| {
        for delay in DELAYS_MS {
            cx.background_executor().timer(std::time::Duration::from_millis(delay)).await;
            let applied = handle.update(cx, |editor, window, _| editor.apply_note_pin(window));
            if applied.unwrap_or(true) {
                return;
            }
        }
    })
    .detach();
}

/// Reads a restored note's file in the background (`tachyon_editor::load_document`, the same
/// Markdown/plain-text/size-limit rules any other file gets), off the UI thread. Unlike an
/// ordinary window's `load_file`, there is no "Loading..." placeholder (a note is always small
/// enough that this is brief) and nothing recorded to reapply once it lands (notes keep no
/// caret/scroll - see `tachyon_editor::notes`'s own module doc comment; its mode is recorded,
/// and `plain` applies it); a file that
/// vanished or failed to read between the state file listing it and this read running is left as
/// a blank, unnamed note rather than showing an error string in a small chrome-less window - it
/// simply never had this path assigned, so its own next autosave (typing something) names it
/// afresh.
fn load_note_file(path: PathBuf, plain: bool, cx: &mut Context<Editor>) {
    cx.spawn(async move |editor, cx| {
        let read_path = path.clone();
        let outcome = cx
            .background_executor()
            .spawn(async move {
                // A note shows its lines as typed; parsed that way here, off the UI thread, so
                // installing the document does not reparse it.
                tachyon_editor::load_document(&read_path, tachyon_editor::SoftBreaks::Line)
            })
            .await;
        let _ = editor.update(cx, |editor, cx| {
            if let Ok(tachyon_editor::LoadOutcome::Loaded(loaded)) = outcome {
                editor.set_loaded(*loaded, cx);
                // The file was opened by its extension (`.md`: Markdown); the note's recorded
                // mode applies on top, keeping the text just loaded.
                if plain {
                    editor.set_note_plain(true, cx);
                }
                editor.adopt_note_file(path, cx);
                editor.rest_after_load(cx);
            } else {
                editor.clear_pending_note_file();
            }
        });
    })
    .detach();
}

/// Where the notes state file lives for this instance - set only for a resident primary, the
/// same gating `SessionPath` uses: a standalone or secondary process never restores or persists
/// notes of its own.
struct NotesStatePath(PathBuf);

impl Global for NotesStatePath {}

/// Every currently open note's record (`Editor::note_window_state`), via `NoteCascade` - the
/// counterpart to `write_session_now`'s own walk over `WindowCascade`, kept as a wholly separate
/// pass since a note is never in that file (ADR 0009).
fn write_notes_state_now(cx: &mut App) {
    let Some(path) = cx.try_global::<NotesStatePath>().map(|p| p.0.clone()) else { return };
    let handles: Vec<WindowHandle<Editor>> = cx
        .try_global::<NoteCascade>()
        .map_or_else(Vec::new, |cascade| cascade.0.iter().map(|(handle, _)| *handle).collect());
    let mut notes = Vec::new();
    for handle in handles {
        if let Ok(Some(state)) = handle.update(cx, |editor, _, _| editor.note_window_state()) {
            notes.push(state);
        }
    }
    let _ = tachyon_editor::write_notes_state(&path, &notes);
}

/// Rewrites the notes state file for the notes open right now: a note's set changing (opened,
/// closed, named for the first time), moving, resizing, or its pin toggling
/// (`tachyon_editor::NotesChanged`'s own hook, set to this once in `run`).
fn refresh_notes_state(cx: &mut App) {
    // Not while quitting: Quit wrote the state for every open note before closing them, and each
    // note's close afterward would otherwise rewrite it without the notes already gone, ending
    // with an empty list and nothing to restore.
    if !cx.global::<Lifecycle>().quitting {
        write_notes_state_now(cx);
    }
}

/// A one-line notice ("the sticky-note hotkey is already in use") set aside for the next note or
/// window to show, when none is open yet at the moment the conflict is discovered (most often
/// start-up, before the first window opens). Applied directly to whatever is already open
/// instead, when there is one (`notify_hotkey_conflict`).
struct PendingHotkeyNotice(SharedString);

impl Global for PendingHotkeyNotice {}

/// Opens `path` as a sticky note, or focuses the window that already has it open.
fn open_or_focus_note(path: PathBuf, cx: &mut App) {
    for window in cx.windows() {
        let Some(editor) = window.downcast::<Editor>() else { continue };
        let same = editor.update(cx, |editor, _, _| editor.is_note_file(&path)).unwrap_or(false);
        if same {
            let _ = editor.update(cx, |_, window, _| window.activate_window());
            cx.activate(true);
            return;
        }
    }
    open_note_window(NoteSource::Reopen { path }, cx);
    cx.activate(true);
}

/// Opens the reopen-note picker in a visible window, or a new window if none is open.
fn show_note_picker(cx: &mut App) {
    let ready = cx.try_global::<ReadyWindow>().and_then(|ready| ready.0);
    let handle =
        cx.windows().into_iter().filter_map(|window| window.downcast::<Editor>()).find(|handle| {
            Some(*handle) != ready
                && handle.update(cx, |_, window, _| window.is_visible()).unwrap_or(false)
        });
    if let Some(handle) = handle {
        let _ = handle.update(cx, |editor, window, cx| {
            window.activate_window();
            editor.open_note_picker(cx);
        });
        cx.activate(true);
        return;
    }
    if let Some(handle) = show_window(Opening::plain(Source::Blank), cx) {
        let _ = handle.update(cx, |editor, _, cx| editor.open_note_picker(cx));
    }
}

fn take_pending_hotkey_notice(cx: &mut App) -> Option<SharedString> {
    if cx.has_global::<PendingHotkeyNotice>() {
        Some(cx.remove_global::<PendingHotkeyNotice>().0)
    } else {
        None
    }
}

/// Shows `message` in every window open right now, as an application notice that a file finishing
/// loading does not clear (`Editor::set_app_notice`), or - nothing open yet - queues it for the
/// next note or window to open (`take_pending_hotkey_notice`). The hidden window kept ready for
/// the next launch does not count as open.
///
/// Deferred: the conflict is found inside a window's own update (the first window's
/// `on_next_frame`, or a settings save), and GPUI refuses to update a window from inside its own
/// update, so an immediate `handle.update` on that window failed silently and no notice showed.
fn notify_hotkey_conflict(message: SharedString, cx: &mut App) {
    cx.defer(move |cx| deliver_hotkey_conflict(message, cx));
}

/// `notify_hotkey_conflict`'s delivery, outside any window update.
fn deliver_hotkey_conflict(message: SharedString, cx: &mut App) {
    let ready = cx.try_global::<ReadyWindow>().and_then(|ready| ready.0);
    let open: Vec<WindowHandle<Editor>> = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<Editor>())
        .filter(|editor| Some(*editor) != ready)
        .collect();
    if open.is_empty() {
        cx.set_global(PendingHotkeyNotice(message));
        return;
    }
    for handle in open {
        let message = message.clone();
        let _ = handle.update(cx, |editor, _, cx| editor.set_app_notice(message, cx));
    }
}

/// The global hotkey currently registered for `sticky_hotkey`, if any - `None` while the setting
/// is empty, unsupported on this platform, or a previous attempt failed. Compared against the
/// setting's own current text (`sync_hotkey`) so a settings save that did not actually change
/// `sticky_hotkey` never unregisters and re-registers for nothing.
struct StickyHotkey {
    /// The hotkey the setting asks for (`None`: off or unparseable), whether or not it registered.
    hotkey: Option<tachyon_platform::Hotkey>,
    _guard: Option<tachyon_platform::GlobalHotkey>,
}

impl Global for StickyHotkey {}

/// Registers `hotkey`, forwarding a press to this process's own async loop over a channel - the
/// same pattern `show_tray` uses for its own platform thread: `on_press` runs on
/// `tachyon_platform`'s dedicated hotkey thread, so it cannot touch GPUI state directly.
fn register_sticky_hotkey(
    hotkey: tachyon_platform::Hotkey,
    cx: &mut App,
) -> Result<tachyon_platform::GlobalHotkey, tachyon_platform::HotkeyError> {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
    let guard = tachyon_platform::register_global_hotkey(
        hotkey,
        Box::new(move || {
            let _ = tx.unbounded_send(());
        }),
    )?;
    cx.spawn(async move |cx| {
        while rx.next().await.is_some() {
            cx.update(|cx| {
                open_note_window(NoteSource::New, cx);
                cx.activate(true);
            });
        }
    })
    .detach();
    Ok(guard)
}

/// `tachyon_editor::StickyHotkeyRegistration`'s `sync` implementation: diffs the `sticky_hotkey`
/// setting against whatever is currently registered (`StickyHotkey`), and only touches the
/// platform hotkey if it actually changed - called once after the first frame and again on every
/// settings save (`tachyon_editor::sync_sticky_hotkey`'s own doc comment). An empty setting or an
/// unsupported platform (`HotkeyError::Unsupported` - Linux and macOS today) both mean no hotkey,
/// quietly; only `HotkeyError::InUse` is surfaced to the user (`notify_hotkey_conflict`) - the
/// one failure a person can actually do something about (close whatever else is using it, or
/// change the setting).
fn sync_hotkey(cx: &mut App) {
    let spec = cx
        .try_global::<tachyon_editor::Settings>()
        .map(|settings| settings.sticky_hotkey.clone())
        .unwrap_or_default();
    let wanted = tachyon_platform::Hotkey::parse(&spec);
    // Compared as parsed hotkeys, so "win+shift+n" and "Win+Shift+N" are the same one.
    if cx.try_global::<StickyHotkey>().is_some_and(|current| current.hotkey == wanted) {
        return;
    }
    // The old registration goes first: Windows refuses to register a combination this process
    // still holds, and a changed setting would otherwise report its own hotkey as in use.
    if cx.has_global::<StickyHotkey>() {
        cx.remove_global::<StickyHotkey>();
    }
    let guard = match wanted {
        None => None,
        Some(hotkey) => match register_sticky_hotkey(hotkey, cx) {
            Ok(guard) => Some(guard),
            Err(tachyon_platform::HotkeyError::InUse) => {
                eprintln!("tachyon: the sticky-note hotkey ({spec}) is already in use");
                notify_hotkey_conflict(
                    format!("The sticky-note hotkey ({spec}) is already in use by another app")
                        .into(),
                    cx,
                );
                None
            }
            Err(tachyon_platform::HotkeyError::Unsupported) => None,
            Err(tachyon_platform::HotkeyError::Failed(message)) => {
                eprintln!("tachyon: could not register the sticky-note hotkey: {message}");
                None
            }
        },
    };
    cx.set_global(StickyHotkey { hotkey: wanted, _guard: guard });
}

/// A line for `cargo xtask bench-startup`, flushed immediately.
fn report_line(line: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}

/// Marker: `check_whats_new` has already been scheduled once for this process (see
/// `check_whats_new_after_first_window`, and the initial-sources loop in `run` which sets this
/// itself for the common case).
struct WhatsNewChecked;

impl Global for WhatsNewChecked {}

/// Schedules `check_whats_new` after `handle`'s next frame, but only the first time this is
/// called for the whole process (`WhatsNewChecked`) and only for the primary instance
/// (`Lifecycle::is_primary`). Exists for `show_window`: a `--background` primary with nothing to
/// open (login autostart) has no window for the initial-sources loop in `run` to hook, so its
/// first real window - opened later by a forwarded launch, always through `show_window` - has to
/// carry this instead.
fn check_whats_new_after_first_window(handle: &WindowHandle<Editor>, cx: &mut App) {
    if !cx.global::<Lifecycle>().is_primary || cx.has_global::<WhatsNewChecked>() {
        return;
    }
    cx.set_global(WhatsNewChecked);
    let _ = handle.update(cx, |_, window, _| {
        window.on_next_frame(|_, cx| check_whats_new(cx));
    });
}

/// After the first window's first frame, primary instances only (`check_whats_new`'s callers
/// gate on `is_primary`/`Lifecycle::is_primary`; a forwarded launch never reaches `run` at all,
/// and `--quit`/`--status` never reach `run` either): reads the version last seen against this
/// launch's (`whats_new::current_version`) off the UI thread, updates the record if it is stale,
/// and, if it changed, the record was written successfully, the `whats_new` setting allows it,
/// and there is anything embedded to show (`whats_new::should_open_window`), opens the notes as
/// a new window. A record that failed to write (an unwritable state directory) is logged once
/// and never opens a window itself - showing it anyway would reopen it on every single launch,
/// since there would be no way to remember it was already shown.
fn check_whats_new(cx: &mut App) {
    let Some(state_dir) = tachyon_platform::state_dir() else { return };
    let path = state_dir.join(format!("whats-new-{}.txt", crate::instance_id()));
    let current = whats_new::current_version();
    // In-app What's New popup is disabled; keep silent version recording without opening a window.
    let enabled = false;
    let has_notes = whats_new::has_notes();
    cx.spawn(async move |cx| {
        let record_version = current.clone();
        let log_path = path.clone();
        let (check, recorded, previous) = cx
            .background_executor()
            .spawn(async move { whats_new::read_and_record(&path, &record_version) })
            .await;
        if !recorded {
            eprintln!("tachyon: could not record the What's new version at {}", log_path.display());
            return;
        }
        if whats_new::should_open_window(check, enabled, has_notes) {
            cx.update(|cx| {
                open_window(
                    Opening::plain(Source::WhatsNew { version: current, from: previous }),
                    cx,
                );
            });
        }
    })
    .detach();
}

/// Where the session file (issue #79) lives for this instance: set once at start-up when this
/// process is the primary and has a state directory - the same gating hot exit's own `Backups`
/// uses (`run`).
struct SessionPath(PathBuf);

impl Global for SessionPath {}

/// Matches the session file's recorded windows, in order, against what actually exists now: a
/// file path against the filesystem, a backup id against what `Backups::restore` found on disk
/// (`restored`, oldest first). Any hot-exit backup left over - not referenced by the session (a
/// crash before the next Quit, or `restore_session` turned on since the last one) - still comes
/// back, appended in `Backups::restore`'s own order, exactly as hot exit alone would restore it.
/// Missing files are pushed onto `missing`, for the caller to turn into a notice
/// (`missing_files_notice`); a missing backup id has no file to name and is silently skipped -
/// the same as if `Ctrl+W`'s "Don't Save" had already removed it.
fn restore_sources(
    session: Vec<tachyon_editor::WindowState>,
    mut restored: Vec<tachyon_editor::Restored>,
    missing: &mut Vec<PathBuf>,
) -> Vec<Opening> {
    let mut openings = Vec::new();
    for window in session {
        let target = window.target.clone();
        match target {
            tachyon_editor::Target::File(path) => {
                if path.exists() {
                    openings.push(Opening {
                        source: Source::File(path),
                        state: Some(window),
                        notice: None,
                    });
                } else {
                    missing.push(path);
                }
            }
            tachyon_editor::Target::Backup(slot) => {
                if let Some(index) = restored.iter().position(|r| r.slot == slot) {
                    let restored_doc = restored.remove(index);
                    openings.push(Opening {
                        source: Source::Restored(restored_doc),
                        state: Some(window),
                        notice: None,
                    });
                }
            }
        }
    }
    openings.extend(restored.into_iter().map(|r| Opening::plain(Source::Restored(r))));
    openings
}

/// A one-line notice for the files a session restore could not reopen, shown on the first
/// window a batch opens (`Editor::set_notice`, through `Opening::notice`) - `None` if nothing
/// was missing.
fn missing_files_notice(missing: &[PathBuf]) -> Option<SharedString> {
    if missing.is_empty() {
        return None;
    }
    let names: Vec<String> = missing.iter().map(|p| p.display().to_string()).collect();
    let noun = if missing.len() == 1 { "a file" } else { "files" };
    Some(SharedString::from(format!(
        "Could not find {noun} from the last session: {}",
        names.join(", ")
    )))
}

/// Writes the session file - each open window's file or backup id, bounds, maximized state,
/// caret, scroll and mode, in the order they were opened (`WindowCascade`) - if the setting
/// allows it. Called from every path that reaches Quit (`Ctrl+Q`, `tachyon --quit`, the tray's
/// Quit) before the windows close, and (Windows session end, `WM_ENDSESSION`) from the same
/// handler hot exit's own `backup_now` runs from. A window with nothing worth remembering (an
/// empty, unmodified scratch buffer) is skipped (`Editor::session_state`).
fn write_session_now(cx: &mut App) {
    let Some(path) = cx.try_global::<SessionPath>().map(|p| p.0.clone()) else { return };
    if cx.try_global::<tachyon_editor::Settings>().is_none_or(|s| !s.restore_session) {
        // Off: no session is kept, and an older file must not come back if it is turned on
        // again later.
        let _ = std::fs::remove_file(&path);
        return;
    }
    // With no document window open at all (the last one just closed, or a resident instance
    // quitting from the tray while windowless), the file keeps what was open the last time any
    // were: closing the last window is how most people close an app, and on Windows a resident
    // instance keeps running after it, so a reboot would otherwise reopen nothing. Only open
    // windows are counted, not the hidden one kept ready for the next launch.
    let ready = cx.try_global::<ReadyWindow>().and_then(|ready| ready.0);
    // A note window never counts: it is never part of this file (ADR 0009), so its own
    // opening or closing must not make an otherwise-windowless instance rewrite this one -
    // that would wipe what was open the last time an ordinary document window was.
    let any_open = cx.windows().into_iter().any(|window| {
        window.downcast::<Editor>().is_some_and(|editor| {
            Some(editor) != ready
                && editor.update(cx, |editor, _, _| !editor.is_note()).unwrap_or(false)
        })
    });
    if !any_open {
        return;
    }
    let handles: Vec<WindowHandle<Editor>> = cx
        .try_global::<WindowCascade>()
        .map_or_else(Vec::new, |cascade| cascade.0.iter().map(|(handle, _)| *handle).collect());
    let mut windows = Vec::new();
    for handle in handles {
        if let Ok(Some(state)) =
            handle.update(cx, |editor, window, cx| editor.session_state(window, cx))
        {
            windows.push(state);
        }
    }
    let _ = tachyon_editor::write_session(&path, &windows);
}

/// Rewrites the session file for the windows open now, unless Quit is under way (Quit writes it
/// itself, before it closes the windows). For changes to the set of windows: one closing, a file
/// finishing loading.
fn refresh_session(cx: &mut App) {
    if !cx.global::<Lifecycle>().quitting {
        write_session_now(cx);
    }
}

/// Writes every window's hot-exit backup and the session file, without closing anything: what the
/// OS ending the session (logoff, shutdown, a restart for an update) needs before the process
/// ends. Runs from GPUI's own quit path (`on_app_quit`, above) and from the tray's
/// `WM_ENDSESSION` handler, whichever gets there first; running twice only rewrites the same
/// files.
fn save_for_session_end(cx: &mut App) {
    backup_every_window_for_session_end(cx);
    write_session_now(cx);
    write_notes_state_now(cx);
}

/// The resident instance's tray icon (Windows), removed when the app quits.
struct TrayIcon {
    _tray: tachyon_platform::Tray,
}

impl Global for TrayIcon {}

/// Whether Tachyon's resolved theme is dark, by the same rule `Theme::for_window` applies, but
/// usable with no window: a resident instance can stay windowless in the background
/// (`--background` with nothing to open) until the first launch arrives, and the tray's context
/// menu (Windows) can show before that. Prefers the `AppearanceHint` set before GPUI's own
/// window exists, else asks the platform directly (`App::window_appearance`, unlike
/// `Window::appearance`, needs no window), then applies the `theme` setting (`Settings::dark`).
fn resolved_dark(cx: &App) -> bool {
    let hint = cx.try_global::<tachyon_editor::AppearanceHint>().map(|hint| hint.dark);
    let system = hint.unwrap_or_else(|| {
        matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)
    });
    cx.try_global::<tachyon_editor::Settings>().map_or(system, |settings| settings.dark(system))
}

/// How long the tray thread blocks a Windows session-end message
/// ([`TrayEvent::EndSession`]) waiting for every window's backup to finish, before giving up and
/// letting `WM_ENDSESSION` return anyway: the process may be killed right after that, so waiting
/// forever would risk losing the backup entirely if the UI thread were ever wedged, in exchange
/// for, at worst, an incomplete backup instead of none. `tachyon_platform`'s tray module
/// registers a shutdown block reason (`ShutdownBlockReasonCreate`) for exactly this wait, so
/// Windows shows its own "Tachyon is preventing shutdown" screen (with the reason) rather than
/// silently appearing hung - the user can see why and choose to force it - which is why this can
/// afford to be generous rather than racing the ~5 s `HungAppTimeout` an unexplained wait would
/// risk.
const END_SESSION_BACKUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// What the tray thread forwards to this process's async loop: an ordinary [`TrayEvent`], or a
/// session-end request carrying the reply [`show_tray`]'s tray thread is blocked on.
enum TrayMessage {
    Event(TrayEvent),
    EndingSession(std::sync::mpsc::SyncSender<()>),
}

/// Writes every open window's unsaved-document backup synchronously: a Windows session end
/// (logoff, sign-out, shutdown or restart) reaching [`TrayEvent::EndSession`]. Never closes a
/// window - hot exit's usual typing-pause backup (`Editor::schedule_backup`) already covers the
/// ordinary case; this only covers whatever text has not been backed up yet when the session
/// ends first. A window whose backup could not be written (a full disk, a state directory that
/// went away) is reported to stderr by its title: there is no time left for a user-facing notice
/// this late, but the failure should still be visible somewhere durable rather than silently
/// losing the text.
/// Writes every open sticky note's text to its file now (`Editor::flush_note`), so each has a file
/// and so a record in the notes state.
///
/// Returns whether every note saved. A note that could not be (an unwritable `sticky_folder`) has
/// no other copy, so Quit must not close it.
fn flush_every_note(cx: &mut App) -> bool {
    let mut all_saved = true;
    for window in cx.windows() {
        if let Some(editor) = window.downcast::<Editor>() {
            let _ = editor.update(cx, |editor, _, cx| {
                if editor.is_note() && !editor.flush_note(cx) {
                    all_saved = false;
                }
            });
        }
    }
    all_saved
}

fn backup_every_window_for_session_end(cx: &mut App) {
    for window in cx.windows() {
        if let Some(editor) = window.downcast::<Editor>() {
            let outcome = editor.update(cx, |editor, _, cx| {
                // A sticky note is never a hot-exit backup (`notes.rs`'s own module doc
                // comment): its own file is flushed here instead, the same synchronous,
                // cannot-be-deferred write `backup_for_session_end` is for an ordinary window.
                let safe = if editor.is_note() {
                    editor.flush_note(cx)
                } else {
                    editor.backup_for_session_end(cx)
                };
                (editor.title(), safe)
            });
            if let Ok((title, false)) = outcome {
                eprintln!("tachyon: could not back up \"{title}\" before session end");
            }
        }
    }
}

/// Shows the tray icon: clicking it opens a window, its menu opens a window or quits. A Windows
/// session end backs up every window's unsaved text before the process can be killed: the tray
/// thread's `on_event` call for [`TrayEvent::EndSession`] blocks (see
/// [`END_SESSION_BACKUP_TIMEOUT`]) until this process's own async loop, below, has run
/// [`backup_every_window_for_session_end`] and replied - `tachyon_platform`'s tray module relies
/// on that block to keep `WM_ENDSESSION`'s window procedure from returning any earlier.
fn show_tray(cx: &mut App) {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<TrayMessage>();
    let Some(tray) = tachyon_platform::Tray::show("Tachyon", move |event| match event {
        TrayEvent::EndSession => {
            let (done_tx, done_rx) = std::sync::mpsc::sync_channel(0);
            if tx.unbounded_send(TrayMessage::EndingSession(done_tx)).is_ok()
                && done_rx.recv_timeout(END_SESSION_BACKUP_TIMEOUT).is_err()
            {
                // The UI thread did not reply in time (wedged, or a very large number of
                // windows): explicit rather than silently letting `WM_ENDSESSION` return with no
                // record of why the backup may be incomplete.
                eprintln!(
                    "tachyon: timed out waiting {END_SESSION_BACKUP_TIMEOUT:?} for session-end \
                     backups; continuing without them"
                );
            }
        }
        event => {
            let _ = tx.unbounded_send(TrayMessage::Event(event));
        }
    }) else {
        return;
    };
    cx.set_global(TrayIcon { _tray: tray });
    // Without this the process would exit with the icon still shown until the pointer passes
    // over it.
    cx.on_app_quit(|cx| {
        if cx.has_global::<TrayIcon>() {
            cx.remove_global::<TrayIcon>();
        }
        async {}
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Some(message) = rx.next().await {
            match message {
                TrayMessage::Event(event) => {
                    cx.update(|cx| match event {
                        TrayEvent::Open => {
                            let pending = take_pending_restore(cx);
                            if pending.is_empty() {
                                show_window(Opening::plain(Source::Blank), cx);
                            }
                            for opening in pending {
                                show_window(opening, cx);
                            }
                            cx.activate(true);
                        }
                        TrayEvent::About => {
                            tachyon_editor::open_about(cx);
                            cx.activate(true);
                        }
                        TrayEvent::NewNote => {
                            open_note_window(NoteSource::New, cx);
                            cx.activate(true);
                        }
                        TrayEvent::ReopenNote => show_note_picker(cx),
                        TrayEvent::Quit => cx.dispatch_action(&Quit),
                        // Intercepted above, before it ever reaches this channel.
                        TrayEvent::EndSession => {}
                    });
                }
                TrayMessage::EndingSession(done) => {
                    // Outside any window update, so every window is readable; the session file
                    // is what a restart after the reboot (issue #80) reopens.
                    cx.update(save_for_session_end);
                    let _ = done.send(());
                }
            }
        }
    })
    .detach();
}

/// Moves launches forwarded by secondary processes from the listener thread
/// onto the main thread and opens them there.
fn serve_forwarded_launches(listener: Listener, cx: &mut App) {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
    // Accepted once queued for the main thread; fails only while quitting.
    listener.spawn(move |args| tx.unbounded_send(args).is_ok());
    cx.spawn(async move |cx| {
        while let Some(args) = rx.next().await {
            let Ok(cli::Command::Run(cli)) = cli::parse(args) else { continue };
            let received = Instant::now();
            if cli.quit {
                cx.update(|cx| cx.dispatch_action(&Quit));
                continue;
            }
            if cli.about {
                cx.update(|cx| {
                    tachyon_editor::open_about(cx);
                    cx.activate(true);
                });
                continue;
            }
            if cli.note {
                cx.update(|cx| {
                    open_note_window(NoteSource::New, cx);
                    cx.activate(true);
                });
                continue;
            }
            cx.update(|cx| {
                let report = cx.global::<Lifecycle>().report_launches;
                let pending = take_pending_restore(cx);
                let openings: Vec<Opening> = if !pending.is_empty() && cli.opens_nothing() {
                    pending
                } else if pending.is_empty() && cli.opens_nothing() && !cli.note {
                    vec![Opening::plain(Source::Blank)]
                } else {
                    pending
                        .into_iter()
                        .chain(Source::from_cli(cli).into_iter().map(Opening::plain))
                        .collect()
                };
                for opening in openings {
                    if let Some(handle) = show_window(opening, cx)
                        && report
                    {
                        let _ = handle.update(cx, |_, window, _| {
                            window.on_next_frame(move |window, _| {
                                let us = received.elapsed().as_micros();
                                report_line(&format!("tachyon-launch first_frame_us={us}"));
                                window.remove_window();
                            });
                        });
                    }
                }
                cx.activate(true);
            });
        }
    })
    .detach();
}

/// [`tachyon_editor::MermaidRenderer`]: Mermaid source to SVG, run on the background executor
/// (ADR 0012). The renderer's own theme supplies the diagram colors, light or dark to match the
/// editor; its solid background is made transparent so the diagram sits on the editor's canvas.
fn render_mermaid(source: &str, dark: bool) -> Result<String, String> {
    use mermaid_rs_renderer::{RenderOptions, Theme};
    let mut theme = if dark { Theme::dark() } else { Theme::modern() };
    theme.background = "transparent".to_owned();
    let options = RenderOptions { theme, ..RenderOptions::default() };
    mermaid_rs_renderer::render_with_options(source, options).map_err(|error| {
        // The renderer's messages are one line; keep the first in case one is not.
        error.to_string().lines().next().unwrap_or("could not be drawn").to_owned()
    })
}

/// Strips unescaped `% ...` LaTeX line comments while preserving `\%`.
fn strip_tex_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut cut = line.len();
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if bytes[i] == b'%' {
                cut = i;
                break;
            }
            i += 1;
        }
        out.push_str(&line[..cut]);
        if cut < line.len() && line.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

fn normalize_math_environments(source: &str) -> String {
    let mut s = source.to_owned();
    for (from, to) in [
        ("\\begin{align*}", "\\begin{aligned}"),
        ("\\end{align*}", "\\end{aligned}"),
        ("\\begin{align}", "\\begin{aligned}"),
        ("\\end{align}", "\\end{aligned}"),
        ("\\begin{eqnarray*}", "\\begin{aligned}"),
        ("\\end{eqnarray*}", "\\end{aligned}"),
        ("\\begin{eqnarray}", "\\begin{aligned}"),
        ("\\end{eqnarray}", "\\end{aligned}"),
        ("\\begin{split}", "\\begin{aligned}"),
        ("\\end{split}", "\\end{aligned}"),
        ("\\begin{gather*}", "\\begin{gathered}"),
        ("\\end{gather*}", "\\end{gathered}"),
        ("\\begin{gather}", "\\begin{gathered}"),
        ("\\end{gather}", "\\end{gathered}"),
        ("\\begin{multline*}", "\\begin{gathered}"),
        ("\\end{multline*}", "\\end{gathered}"),
        ("\\begin{multline}", "\\begin{gathered}"),
        ("\\end{multline}", "\\end{gathered}"),
        ("\\begin{smallmatrix}", "\\begin{matrix}"),
        ("\\end{smallmatrix}", "\\end{matrix}"),
        ("\\begin{equation*}", ""),
        ("\\end{equation*}", ""),
        ("\\begin{equation}", ""),
        ("\\end{equation}", ""),
    ] {
        if s.contains(from) {
            s = s.replace(from, to);
        }
    }
    s
}

/// Normalizes common MathJax/KaTeX extensions for `latex-rust`:
/// - strips `%` line comments, `\notag`/`\nonumber`/`\label{...}`, and `\\[2ex]` spacing args
/// - maps top-level `align*`/`align`/`gather*`/`equation*`/`split` environments to
///   `aligned`/`gathered` (supported by `latex-rust`)
/// - maps `\infin` -> `\infty`, `\exist` -> `\exists`, `\grad` -> `\nabla`, `\degree` -> `^\circ`,
///   `\cfrac` -> `\dfrac`, and old TeX font switches (`\rm`, `\bf`, `\it`, `\cal`, `\Bbb`, `\frak`)
/// - rewrites inline `$...$` inside `\text{...}` and per-row `\tag1`/`\tag{1}` inside `align*`.
fn normalize_tex_for_svg(source: &str) -> String {
    let stripped = normalize_math_environments(&strip_tex_comments(source));
    let source = stripped.as_str();
    let mut out = String::with_capacity(source.len());
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Strip optional vertical spacing after `\\` (e.g. `\\[2ex]` -> `\\`).
        if bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'\\') {
            out.push_str("\\\\");
            i += 2;
            let mut j = i;
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            if bytes.get(j) == Some(&b'[')
                && let Some(close) = source[j + 1..].find(']')
                && close <= 16
            {
                i = j + 1 + close + 1;
            }
            continue;
        }
        if bytes[i] == b'\\' {
            // Strip `\notag`, `\nonumber`, and TeX size switches unsupported by `latex-rust`.
            if let Some(cmd) = [
                "\\notag",
                "\\nonumber",
                "\\LARGE",
                "\\Large",
                "\\large",
                "\\small",
                "\\normalsize",
                "\\tiny",
                "\\scriptsize",
                "\\footnotesize",
                "\\huge",
                "\\Huge",
            ]
            .iter()
            .find(|&&c| {
                source[i..].starts_with(c)
                    && !bytes.get(i + c.len()).is_some_and(u8::is_ascii_alphabetic)
            })
            .copied()
            {
                i += cmd.len();
                continue;
            }
            // Strip `\middle` prefix before a delimiter (`\middle\|` -> `\|`, `\middle|` -> `|`).
            if source[i..].starts_with("\\middle")
                && !bytes.get(i + 7).is_some_and(u8::is_ascii_alphabetic)
            {
                i += 7;
                continue;
            }
            // Rewrite `\pmod{arg}` -> `\quad(\mathrm{mod}\; arg)`.
            if source[i..].starts_with("\\pmod{")
                && let Some((arg, next_i)) = read_braced_arg(source, i + 5)
            {
                out.push_str("\\quad(\\mathrm{mod}\\;");
                out.push_str(arg);
                out.push(')');
                i = next_i;
                continue;
            }
            // Rewrite `\xlongequal{arg}` -> `\overset{arg}{=}`.
            if source[i..].starts_with("\\xlongequal{")
                && let Some((arg, next_i)) = read_braced_arg(source, i + 11)
            {
                out.push_str("\\overset{");
                out.push_str(arg);
                out.push_str("}{=}");
                i = next_i;
                continue;
            }
            // Rewrite `\sideset{left}{right}{op}` -> `{}^{}{left} op {right}`.
            if source[i..].starts_with("\\sideset{")
                && let Some((left, i1)) = read_braced_arg(source, i + 8)
                && let Some((right, i2)) = read_braced_arg(source, i1)
                && let Some((op, i3)) = read_braced_arg(source, i2)
            {
                out.push_str("{}");
                out.push_str(left);
                out.push(' ');
                out.push_str(op);
                out.push_str("{}");
                out.push_str(right);
                i = i3;
                continue;
            }
            // Rewrite `\not>` / `\not<` / `\not=` / `\not\in` into standard negated relations.
            if source[i..].starts_with("\\not")
                && !bytes.get(i + 4).is_some_and(u8::is_ascii_alphabetic)
            {
                let mut pos = i + 4;
                while pos < bytes.len() && bytes[pos] == b' ' {
                    pos += 1;
                }
                if bytes.get(pos) == Some(&b'>') {
                    out.push_str("\\ngtr");
                    i = pos + 1;
                    continue;
                }
                if bytes.get(pos) == Some(&b'<') {
                    out.push_str("\\nless");
                    i = pos + 1;
                    continue;
                }
                if bytes.get(pos) == Some(&b'=') {
                    out.push_str("\\neq");
                    i = pos + 1;
                    continue;
                }
                if source[pos..].starts_with("\\in")
                    && !bytes.get(pos + 3).is_some_and(u8::is_ascii_alphabetic)
                {
                    out.push_str("\\notin");
                    i = pos + 3;
                    continue;
                }
            }
            // Rewrite `\eqref{label}` -> `\text{(label)}` and `\ref{label}` -> `\text{label}`.
            if source[i..].starts_with("\\eqref{")
                && let Some((arg, next_i)) = read_braced_arg(source, i + 6)
            {
                out.push_str("\\text{(");
                out.push_str(arg.trim());
                out.push_str(")}");
                i = next_i;
                continue;
            }
            if source[i..].starts_with("\\ref{")
                && let Some((arg, next_i)) = read_braced_arg(source, i + 4)
            {
                out.push_str("\\text{");
                out.push_str(arg.trim());
                out.push('}');
                i = next_i;
                continue;
            }
            // Strip `\label{...}`.
            if source[i..].starts_with("\\label{")
                && let Some(close) = source[i + 7..].find('}')
            {
                i += 7 + close + 1;
                continue;
            }
            // Simple command aliases.
            const ALIASES: &[(&str, &str)] = &[
                ("\\infin", "\\infty"),
                ("\\exist", "\\exists"),
                ("\\grad", "\\nabla"),
                ("\\degree", "{}^{\\circ}"),
                ("\\cfrac", "\\dfrac"),
                ("\\rm", "\\mathrm"),
                ("\\bf", "\\mathbf"),
                ("\\it", "\\mathit"),
                ("\\mit", "\\mathit"),
                ("\\sf", "\\mathsf"),
                ("\\tt", "\\mathtt"),
                ("\\cal", "\\mathcal"),
                ("\\Bbb", "\\mathbb"),
                ("\\frak", "\\mathfrak"),
                ("\\scr", "\\mathcal"),
                ("\\Alpha", "\\mathrm{A}"),
                ("\\Beta", "\\mathrm{B}"),
                ("\\Epsilon", "\\mathrm{E}"),
                ("\\Zeta", "\\mathrm{Z}"),
                ("\\Eta", "\\mathrm{H}"),
                ("\\Iota", "\\mathrm{I}"),
                ("\\Kappa", "\\mathrm{K}"),
                ("\\Mu", "\\mathrm{M}"),
                ("\\Nu", "\\mathrm{N}"),
                ("\\Omicron", "\\mathrm{O}"),
                ("\\omicron", "o"),
                ("\\Rho", "\\mathrm{P}"),
                ("\\Tau", "\\mathrm{T}"),
                ("\\Chi", "\\mathrm{X}"),
                ("\\varkappa", "\\kappa"),
                ("\\lbrace", "\\{"),
                ("\\rbrace", "\\}"),
                ("\\lVert", "\\|"),
                ("\\rVert", "\\|"),
                ("\\lvert", "|"),
                ("\\rvert", "|"),
                ("\\gets", "\\leftarrow"),
                ("\\land", "\\wedge"),
                ("\\lor", "\\vee"),
                ("\\lnot", "\\neg"),
                ("\\fbox", "\\boxed"),
                ("\\overparen", "\\widehat"),
                ("\\LaTeX", "\\mathrm{LaTeX}"),
                ("\\bmod", "\\,\\mathrm{mod}\\,"),
                ("\\varnothing", "\\emptyset"),
            ];
            if let Some(&(from, to)) = ALIASES.iter().find(|&&(from, _)| {
                source[i..].starts_with(from)
                    && !bytes.get(i + from.len()).is_some_and(u8::is_ascii_alphabetic)
            }) {
                // Convert `{\rm d}` -> `\mathrm{d}` when old TeX switch is followed by space+token.
                let after = i + from.len();
                if matches!(
                    from,
                    "\\rm"
                        | "\\bf"
                        | "\\it"
                        | "\\mit"
                        | "\\sf"
                        | "\\tt"
                        | "\\cal"
                        | "\\Bbb"
                        | "\\frak"
                        | "\\scr"
                ) && bytes.get(after) == Some(&b' ')
                {
                    let mut j = after + 1;
                    while j < bytes.len() && bytes[j] == b' ' {
                        j += 1;
                    }
                    if let Some(&b) = bytes.get(j)
                        && b.is_ascii_alphanumeric()
                    {
                        out.push_str(to);
                        out.push('{');
                        out.push(b as char);
                        out.push('}');
                        i = j + 1;
                        continue;
                    }
                }
                out.push_str(to);
                i = after;
                continue;
            }
            // Rewrite per-row `\tag{...}`, `\tag*{...}`, `\tag1`, `\tag*1` (unsupported inside
            // `latex-rust` `align*` rows) into right-spaced equation labels `\qquad\text{(...)}`.
            if source[i..].starts_with("\\tag")
                && !bytes.get(i + 4).is_some_and(u8::is_ascii_alphabetic)
            {
                let (starred, mut pos) =
                    if bytes.get(i + 4) == Some(&b'*') { (true, i + 5) } else { (false, i + 4) };
                while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                    pos += 1;
                }
                if bytes.get(pos) == Some(&b'{') {
                    let mut depth = 1usize;
                    let mut j = pos + 1;
                    while j < bytes.len() && depth > 0 {
                        if bytes[j] == b'\\' && j + 1 < bytes.len() {
                            j += 2;
                            continue;
                        }
                        if bytes[j] == b'{' {
                            depth += 1;
                        } else if bytes[j] == b'}' {
                            depth -= 1;
                        }
                        j += 1;
                    }
                    if depth == 0 {
                        let label = source[pos + 1..j - 1].trim();
                        if starred {
                            out.push_str("\\qquad\\text{");
                            out.push_str(label);
                            out.push('}');
                        } else {
                            out.push_str("\\qquad\\text{(");
                            out.push_str(label);
                            out.push_str(")}");
                        }
                        i = j;
                        continue;
                    }
                } else if let Some(&b) = bytes.get(pos)
                    && b.is_ascii_alphanumeric()
                {
                    let label = &source[pos..pos + 1];
                    if starred {
                        out.push_str("\\qquad\\text{");
                        out.push_str(label);
                        out.push('}');
                    } else {
                        out.push_str("\\qquad\\text{(");
                        out.push_str(label);
                        out.push_str(")}");
                    }
                    i = pos + 1;
                    continue;
                }
            }
            let cmd = ["\\text{", "\\textrm{", "\\mbox{", "\\hbox{"]
                .iter()
                .find(|&&c| source[i..].starts_with(c))
                .copied();
            if let Some(cmd) = cmd {
                let open = i + cmd.len() - 1;
                let mut depth = 1usize;
                let mut j = open + 1;
                while j < bytes.len() && depth > 0 {
                    if bytes[j] == b'\\' && j + 1 < bytes.len() {
                        j += 2;
                        continue;
                    }
                    if bytes[j] == b'{' {
                        depth += 1;
                    } else if bytes[j] == b'}' {
                        depth -= 1;
                    }
                    j += 1;
                }
                if depth == 0 {
                    let inner = &source[open + 1..j - 1];
                    if inner.contains('$') {
                        let cmd_name = &cmd[..cmd.len() - 1];
                        let mut k = 0;
                        let ib = inner.as_bytes();
                        let mut in_math = false;
                        let mut seg_start = 0;
                        while k < ib.len() {
                            if ib[k] == b'\\' && k + 1 < ib.len() {
                                k += 2;
                                continue;
                            }
                            if ib[k] == b'$' {
                                let seg = &inner[seg_start..k];
                                if !seg.is_empty() {
                                    if in_math {
                                        out.push(' ');
                                        out.push_str(seg);
                                        out.push(' ');
                                    } else {
                                        out.push_str(cmd_name);
                                        out.push('{');
                                        out.push_str(seg);
                                        out.push('}');
                                    }
                                }
                                in_math = !in_math;
                                k += 1;
                                seg_start = k;
                                continue;
                            }
                            k += 1;
                        }
                        let tail = &inner[seg_start..];
                        if !tail.is_empty() {
                            if in_math {
                                out.push(' ');
                                out.push_str(tail);
                            } else {
                                out.push_str(cmd_name);
                                out.push('{');
                                out.push_str(tail);
                                out.push('}');
                            }
                        }
                        i = j;
                        continue;
                    }
                }
            }
        }
        let ch = source[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    rewrite_tex_over(&out)
}

fn read_braced_arg(source: &str, open_brace: usize) -> Option<(&str, usize)> {
    let bytes = source.as_bytes();
    if bytes.get(open_brace) != Some(&b'{') {
        return None;
    }
    let mut depth = 1usize;
    let mut j = open_brace + 1;
    while j < bytes.len() && depth > 0 {
        if bytes[j] == b'\\' && j + 1 < bytes.len() {
            j += 2;
            continue;
        }
        if bytes[j] == b'{' {
            depth += 1;
        } else if bytes[j] == b'}' {
            depth -= 1;
        }
        j += 1;
    }
    (depth == 0).then(|| (&source[open_brace + 1..j - 1], j))
}

/// Rewrites TeX `{a \over b}` groups into `\frac{a}{b}` for `latex-rust`.
fn rewrite_tex_over(source: &str) -> String {
    if !source.contains("\\over") {
        return source.to_owned();
    }
    let mut out = String::with_capacity(source.len());
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{'
            && let Some((inner, next_i)) = read_braced_arg(source, i)
            && let Some(pos) = find_top_level_over(inner)
        {
            let num = inner[..pos].trim();
            let den = inner[pos + 5..].trim();
            out.push_str("\\frac{");
            out.push_str(&rewrite_tex_over(num));
            out.push_str("}{");
            out.push_str(&rewrite_tex_over(den));
            out.push('}');
            i = next_i;
            continue;
        }
        let Some(ch) = source[i..].chars().next() else { break };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_top_level_over(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if depth == 0
                && s[i..].starts_with("\\over")
                && !bytes.get(i + 5).is_some_and(u8::is_ascii_alphabetic)
            {
                return Some(i);
            }
            i += 2;
            continue;
        }
        if bytes[i] == b'{' {
            depth += 1;
        } else if bytes[i] == b'}' {
            depth = depth.saturating_sub(1);
        }
        i += 1;
    }
    None
}

/// [`tachyon_editor::MathRenderer`]: publication-grade TeX math layout (`latex-rust` with
/// embedded STIX Two Math outlines) to self-contained SVG, run on the background executor.
fn render_math(source: &str, dark: bool) -> Result<String, String> {
    static FONT: std::sync::OnceLock<Result<latex_rust::MathFont, String>> =
        std::sync::OnceLock::new();
    let font = FONT
        .get_or_init(|| latex_rust::MathFont::stix_two_math().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(Clone::clone)?;
    let mut opts = latex_rust::SvgOptions::new();
    opts.font_size_pt = latex_rust::Dim::from_i64(16);
    opts.display = true;
    opts.color = if dark {
        latex_rust::Color::rgb(0xeb, 0xf2, 0xfa)
    } else {
        latex_rust::Color::rgb(0x17, 0x23, 0x35)
    };
    let normalized = normalize_tex_for_svg(source);
    latex_rust::latex_to_svg(&normalized, font, &opts).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK_AREA: Bounds<Pixels> = Bounds {
        origin: point(px(0.), px(0.)),
        size: Size { width: px(1920.), height: px(1080.) },
    };

    #[test]
    fn render_math_handles_cases_with_inline_dollar_inside_text() {
        let src = "f(n)=\n\\begin{cases}\nn/2,&\\text{if $n$ is even}\\\\\n\
                   3n+1,&\\text{if $n$ is odd}\n\\end{cases}";
        let svg = render_math(src, false).expect("cases with $n$ inside \\text renders to SVG");
        assert!(svg.contains("<svg"), "{svg}");

        let align_src = "\\begin{align*}\nv+m&=0&\\text{Given}\\tag1\\\\\n\
                         -w&=-w+0&\\text{additive identity}\\tag2\\\\\n\
                         -w+0&=-w+(v+w)&\\text{equations $(1)$ and $(2)$}\n\\end{align*}";
        let align_svg =
            render_math(align_src, false).expect("align* with per-row \\tag1/\\tag2 renders");
        assert!(align_svg.contains("<svg"), "{align_svg}");

        let commented = "% comment\n\\lim\\limits_{n\\to\\infin}(1+\\dfrac{1}{n})^n=e";
        assert!(render_math(commented, false).is_ok());

        for sample in [
            "\\Alpha(\\alpha)\\Beta(\\beta)\\Omicron(\\omicron)\\varkappa",
            "\\frac{a}{b}\\quad {a\\over b}",
            "\\left\\langle q\\middle\\|\\dfrac{x}{y}\\middle|p\\right\\rangle",
            "\\sideset{^1_2}{^3_4}{\\bigotimes}",
            "\\fbox{a+b+c+d}",
            "a \\equiv b \\pmod{2}",
            "{\\LARGE A}{\\Large A}{\\large A}A{\\small A}",
            "\\LaTeX",
            "\\degree",
            "\\lvert\\!\\rvert\\quad\\lvert\\,\\rvert\\quad\\lvert\\;\\rvert",
            "\\eqref{A}\\quad\\ref{A}",
            "\\bigl(\\begin{smallmatrix}a&b\\\\c&d\\end{smallmatrix}\\bigr)",
            "\\left[\\begin{array}{cc|c}1&2&3\\\\4&5&6\\end{array}\\right]",
        ] {
            let res = render_math(sample, false);
            assert!(res.is_ok(), "sample `{sample}` failed: {res:?}");
        }
    }
    const WIN_SIZE: Size<Pixels> = size(px(900.), px(1000.));
    const BASE: Point<Pixels> = point(px(510.), px(40.));

    #[test]
    fn cascade_origin_centers_the_very_first_window() {
        assert_eq!(cascade_origin(None, BASE, WIN_SIZE, WORK_AREA), BASE);
    }

    #[test]
    fn cascade_origin_steps_down_and_right_from_the_last_window() {
        let last = point(px(100.), px(0.));
        let expected = point(last.x + CASCADE_STEP, last.y + CASCADE_STEP);
        assert_eq!(cascade_origin(Some(last), BASE, WIN_SIZE, WORK_AREA), expected);
    }

    #[test]
    fn cascade_origin_wraps_back_to_the_centered_position_past_the_right_edge() {
        // One step further would push the 900 px wide window past the 1920 px work area.
        let last = point(px(1000.), px(50.));
        assert_eq!(cascade_origin(Some(last), BASE, WIN_SIZE, WORK_AREA), BASE);
    }

    #[test]
    fn cascade_origin_steps_right_only_when_there_is_no_room_to_step_down() {
        // The winlab case: 1080p at 125 % leaves a 816 px tall work area and a window fitted to
        // it (768 px), so no step down fits. Each new window must still move, never land exactly
        // on the last one, and keep its frame on screen.
        let work_area = Bounds {
            origin: point(px(0.), px(0.)),
            size: Size { width: px(1536.), height: px(816.) },
        };
        let size = Size { width: px(900.), height: px(768.) };
        let base = point(px(318.), px(24.));
        let bottom = work_area.origin.y + work_area.size.height;
        let first = cascade_origin(Some(base), base, size, work_area);
        let second = cascade_origin(Some(first), base, size, work_area);
        // Never lower than leaves room for the frame's bottom edge (here: exactly the centered
        // height), then right only.
        let lowest = bottom - size.height - BOTTOM_FRAME;
        assert_eq!(first, point(base.x + CASCADE_STEP, lowest));
        assert_eq!(second, point(first.x + CASCADE_STEP, lowest));
    }

    #[test]
    fn cascade_origin_wraps_above_a_work_area_that_does_not_start_at_the_origin() {
        // A work area offset by a taskbar or a second monitor to its left/above.
        let work_area = Bounds {
            origin: point(px(1920.), px(40.)),
            size: Size { width: px(1920.), height: px(1040.) },
        };
        // A window with room below it in this 1040 px tall area: it steps down and right.
        let short = size(px(900.), px(800.));
        let last = point(px(1920.), px(40.));
        let expected = point(last.x + CASCADE_STEP, last.y + CASCADE_STEP);
        assert_eq!(cascade_origin(Some(last), BASE, short, work_area), expected);

        // Cascading from well left of the work area's own top-left wraps, rather than landing
        // outside it.
        let last = point(px(1000.), px(40.));
        assert_eq!(cascade_origin(Some(last), BASE, WIN_SIZE, work_area), BASE);
    }

    #[test]
    fn fit_to_work_area_shrinks_and_repositions_a_window_from_a_removed_display() {
        // Recorded on a display far larger than, and positioned off, today's work area.
        let recorded = Bounds {
            origin: point(px(3000.), px(3000.)),
            size: Size { width: px(2560.), height: px(1440.) },
        };
        let fitted = fit_to_work_area(recorded, WORK_AREA);
        assert!(fitted.size.width <= WORK_AREA.size.width - FRAME_ALLOWANCE);
        assert!(fitted.size.height <= WORK_AREA.size.height - FRAME_ALLOWANCE);
        assert!(fitted.origin.x >= WORK_AREA.origin.x);
        assert!(fitted.origin.y >= WORK_AREA.origin.y);
        assert!(fitted.origin.x + fitted.size.width <= WORK_AREA.origin.x + WORK_AREA.size.width);
        assert!(
            fitted.origin.y + fitted.size.height + BOTTOM_FRAME
                <= WORK_AREA.origin.y + WORK_AREA.size.height
        );
    }

    #[test]
    fn fit_to_work_area_leaves_a_window_that_already_fits_alone() {
        let recorded = Bounds { origin: point(px(100.), px(50.)), size: WIN_SIZE };
        assert_eq!(fit_to_work_area(recorded, WORK_AREA), recorded);
    }

    #[test]
    fn fit_to_work_area_keeps_a_negative_origin_on_screen() {
        // A window recorded on a monitor to the left of/above the primary one, since removed.
        let recorded = Bounds { origin: point(px(-1200.), px(-400.)), size: WIN_SIZE };
        let fitted = fit_to_work_area(recorded, WORK_AREA);
        assert!(fitted.origin.x >= WORK_AREA.origin.x);
        assert!(fitted.origin.y >= WORK_AREA.origin.y);
    }

    fn window_state(target: tachyon_editor::Target, caret: usize) -> tachyon_editor::WindowState {
        tachyon_editor::WindowState {
            target,
            bounds: Bounds { origin: point(px(0.), px(0.)), size: WIN_SIZE },
            maximized: false,
            caret,
            scroll: 0,
            mode: tachyon_doc::DocMode::Markdown,
        }
    }

    #[test]
    fn missing_files_notice_names_missing_files_and_is_none_when_nothing_is_missing() {
        assert_eq!(missing_files_notice(&[]), None);
        let notice = missing_files_notice(&[PathBuf::from("/a/gone.md")]).expect("one missing");
        assert!(notice.contains("gone.md"), "{notice}");
    }

    #[test]
    fn restore_sources_reopens_existing_files_skips_missing_ones_and_matches_backups() {
        let dir =
            std::env::temp_dir().join(format!("tachyon-restore-sources-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let backups_dir = dir.join("backups");
        std::fs::create_dir_all(&backups_dir).expect("temp dir");

        let kept = dir.join("kept.md");
        std::fs::write(&kept, "kept\n").expect("write");
        let missing_path = dir.join("gone.md"); // never created: "no longer exists".

        let slot = backups_dir.join("00000000000000000000001-0000.md");
        std::fs::write(&slot, "unsaved text\n").expect("write");

        let session = vec![
            window_state(tachyon_editor::Target::File(kept.clone()), 10),
            window_state(tachyon_editor::Target::File(missing_path.clone()), 20),
            window_state(tachyon_editor::Target::Backup(slot.clone()), 30),
        ];
        let restored = tachyon_editor::Backups::new(backups_dir).restore();
        assert_eq!(restored.len(), 1, "fixture sanity");

        let mut missing = Vec::new();
        let openings = restore_sources(session, restored, &mut missing);

        assert_eq!(missing, [missing_path], "the missing file is reported");
        assert_eq!(openings.len(), 2, "the missing file opens no window");
        assert!(matches!(&openings[0].source, Source::File(p) if *p == kept));
        assert_eq!(openings[0].state.as_ref().map(|s| s.caret), Some(10));
        assert!(matches!(&openings[1].source, Source::Restored(r) if r.slot == slot));
        assert_eq!(openings[1].state.as_ref().map(|s| s.caret), Some(30));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_sources_appends_unreferenced_hot_exit_backups_after_the_session() {
        let dir = std::env::temp_dir()
            .join(format!("tachyon-restore-sources-leftover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        // Two backups on disk that no session ever recorded (a crash before Quit could write
        // one, or the setting turned on since): both must still come back, hot exit's own
        // guarantee, independent of session restore.
        std::fs::write(dir.join("00000000000000000000001-0000.md"), "one\n").expect("write");
        std::fs::write(dir.join("00000000000000000000002-0000.md"), "two\n").expect("write");
        let restored = tachyon_editor::Backups::new(dir.clone()).restore();
        assert_eq!(restored.len(), 2, "fixture sanity");

        let mut missing = Vec::new();
        let openings = restore_sources(Vec::new(), restored, &mut missing);

        assert!(missing.is_empty());
        assert_eq!(openings.len(), 2);
        assert!(openings.iter().all(|o| o.state.is_none()), "no session state for a bare leftover");
        assert!(matches!(&openings[0].source, Source::Restored(r) if r.text == "one\n"));
        assert!(matches!(&openings[1].source, Source::Restored(r) if r.text == "two\n"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
