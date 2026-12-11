//! Pickers: a bar with a filter and a list to choose from. Go to heading (`Ctrl+Shift+O`) lists
//! the document's headings; Open recent (`Ctrl+R`/`Ctrl+P`) lists recently opened files; Insert
//! table (`tables.rs`) accepts `rows x cols`.
//! Typing filters (case-insensitive substring or, failing that, subsequence, closest matches
//! first), Up / Down choose, Enter or a click picks, Escape closes. Input is routed here through
//! the find bar's entry points while a picker is open.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{App, Context, Global, Window};
use tachyon_md::BlockKind;

use crate::editor::{Editor, GoToHeading, OpenPaths, OpenRecent};

/// Rows shown at once; the list scrolls to keep the chosen one in view.
pub(crate) const VISIBLE_ROWS: usize = 12;

/// What picking a row does.
pub(crate) enum Pick {
    /// Moves the caret to this source offset.
    Offset(usize),
    /// Opens this file (in a new window, through [`OpenPaths`]).
    File(PathBuf),
    /// Reopens this sticky note (or focuses it), through [`crate::editor::OpenNote`].
    Note(PathBuf),
    /// Exports the current document (`export.rs`).
    Export(crate::export::ExportFormat),
}

pub(crate) struct Item {
    pub(crate) label: String,
    /// Shown muted after the label (a file's folder).
    pub(crate) detail: Option<String>,
    /// Indent level (a heading's level).
    pub(crate) indent: u8,
    /// Shown right-aligned after `detail` (a command's current keyboard shortcut).
    pub(crate) shortcut: Option<String>,
    /// A leading checkmark drawn in front of `label` (the command palette's active theme row).
    /// Kept out of `label` itself rather than folded into its text: `filter`'s ranking
    /// (`fuzzy_rank`) matches and tie-breaks on `label`, so if the mark were part of it, the
    /// three theme rows - otherwise identical apart from the name - would rank differently
    /// depending only on which one currently carries the mark, reordering the list every time
    /// the active theme changed instead of keeping a fixed order.
    pub(crate) marked: bool,
    pub(crate) pick: Pick,
}

pub(crate) struct Picker {
    pub(crate) title: &'static str,
    /// Shown when there is nothing to pick at all.
    pub(crate) empty: &'static str,
    /// Identity of an in-flight note-folder read. Replacing or closing the picker drops it.
    note_request: Option<Rc<()>>,
    pub(crate) query: String,
    /// Byte offset of the caret inside `query` (always on a UTF-8 char boundary).
    pub(crate) cursor: usize,
    /// Bytes immediately before `cursor` in `query` that are an uncommitted IME composition.
    composing: usize,
    pub(crate) items: Vec<Item>,
    /// Indices into `items` that match the query, in order.
    pub(crate) matches: Vec<usize>,
    /// Index into `matches` of the chosen row.
    pub(crate) selected: usize,
    /// Set while the "Insert table" input overlay is open: the query is `rows, cols` (e.g.
    /// `3,4`, empty for `3,3`), not a list filter.
    pub(crate) table_input: bool,
    /// Selected column alignment in the "Insert table" overlay.
    pub(crate) table_align: crate::tables::TableAlign,
    /// Set while the "Export document" picker is open.
    pub(crate) export_picker: bool,
    /// Whether PDF / HTML exports should include a generated Table of Contents.
    pub(crate) export_toc: bool,
    /// Why the typed value was refused (table input).
    pub(crate) problem: Option<String>,
}

impl Picker {
    pub(crate) fn new(
        title: &'static str,
        empty: &'static str,
        items: Vec<Item>,
        selected: usize,
    ) -> Self {
        let mut picker = Picker {
            title,
            empty,
            note_request: None,
            query: String::new(),
            cursor: 0,
            composing: 0,
            items,
            matches: Vec::new(),
            selected,
            table_input: false,
            table_align: crate::tables::TableAlign::Left,
            export_picker: false,
            export_toc: false,
            problem: None,
        };
        picker.filter();
        picker
    }

    fn filter(&mut self) {
        if self.table_input {
            self.problem = None;
            return;
        }
        let query = self.query.to_lowercase();
        let mut ranked: Vec<(usize, (u8, usize, usize))> = (0..self.items.len())
            .filter_map(|i| {
                let item = &self.items[i];
                let haystack = match &item.detail {
                    Some(detail) => format!("{} {detail}", item.label),
                    None => item.label.clone(),
                };
                fuzzy_rank(&haystack, &query).map(|rank| (i, rank))
            })
            .collect();
        ranked.sort_by_key(|&(_, rank)| rank);
        self.matches = ranked.into_iter().map(|(i, _)| i).collect();
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
    }

    /// The `rows` in view (at least one): indices into `matches`, keeping `selected` visible.
    pub(crate) fn window(&self, rows: usize) -> std::ops::Range<usize> {
        let rows = rows.max(1);
        let first = self.selected.saturating_sub(rows - 1);
        first..(first + rows).min(self.matches.len())
    }
}

/// Ranks `query_lower` (already lowercased) against `haystack` for the picker's filter: `None`
/// if it does not match at all. Lower sorts first. A case-insensitive substring match beats a
/// subsequence match (every query character appears in order, not necessarily contiguous, so
/// abbreviations like "tpm" still find "Toggle plain-text mode"); within each kind, a match
/// starting right at a word boundary beats one in the middle of a word, then an earlier or
/// tighter match beats a later or looser one, then a shorter haystack beats a longer one (a more
/// specific match). An empty query matches everything, tied, so a stable sort keeps the
/// original order (document order for headings, most-recent-first for files).
fn fuzzy_rank(haystack: &str, query_lower: &str) -> Option<(u8, usize, usize)> {
    if query_lower.is_empty() {
        return Some((0, 0, 0));
    }
    let hay_lower = haystack.to_lowercase();
    if let Some(pos) = hay_lower.find(query_lower) {
        let at_word_start = pos == 0 || !hay_lower.as_bytes()[pos - 1].is_ascii_alphanumeric();
        return Some((if at_word_start { 0 } else { 1 }, pos, hay_lower.len()));
    }
    let mut rest = hay_lower.chars();
    let mut skipped = 0usize;
    for q in query_lower.chars() {
        loop {
            match rest.next() {
                Some(c) if c == q => break,
                Some(_) => skipped += 1,
                None => return None,
            }
        }
    }
    Some((2, skipped, hay_lower.len()))
}

/// Recently opened files, most recent first, kept in a file (one path per line). Set by the
/// application; without it Open recent lists nothing.
pub struct RecentFiles {
    path: PathBuf,
    /// Serializes read-modify-write updates from several windows.
    lock: Arc<Mutex<()>>,
}

impl Global for RecentFiles {}

/// What `RecentFiles::note` tells the OS whenever the recent-files list changes: the Windows
/// taskbar/Start jump list (`update_jump_list`), the freedesktop recently-used list
/// (`note_recently_used`). Set by the application (to `tachyon_platform`'s free functions);
/// without it - as in every test, and any window before the application finishes start-up - `note`
/// only updates its own file and tells the OS nothing, the same graceful absence `RecentFiles`
/// itself has. Kept as a global of plain function pointers, not a direct `tachyon-platform` call
/// from here, so this crate's tests never touch a real per-user path
/// (`tachyon_platform::note_recently_used`'s freedesktop implementation resolves `$XDG_DATA_HOME`/
/// `$HOME` from the real environment, which a test has no reason to sandbox).
#[derive(Clone, Copy)]
pub struct RecentFilesOs {
    pub update_jump_list: fn(&[PathBuf]),
    pub note_recently_used: fn(&Path),
}

impl Global for RecentFilesOs {}

/// How many files Open recent remembers.
const RECENT_LIMIT: usize = 30;

impl RecentFiles {
    pub fn new(path: PathBuf) -> Self {
        RecentFiles { path, lock: Arc::new(Mutex::new(())) }
    }

    /// The most recently opened or saved file that still exists on disk, if any.
    pub fn latest(&self) -> Option<PathBuf> {
        Self::read(&self.path).into_iter().find(|path| path.is_file())
    }

    fn read(path: &Path) -> Vec<PathBuf> {
        std::fs::read_to_string(path)
            .map(|text| text.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect())
            .unwrap_or_default()
    }

    /// Moves `file` to the front of the list, off the UI thread; also mirrors the change to the
    /// OS's own recent-files surface, when the application has set [`RecentFilesOs`] (the Windows
    /// taskbar jump list; the freedesktop recently-used list) - which is why this runs on open,
    /// save *and* backup restore alike: every path that means the same thing `Open recent` itself
    /// would show a new entry for.
    pub(crate) fn note(file: &Path, cx: &App) {
        let Some(recent) = cx.try_global::<RecentFiles>() else { return };
        let Some(entry) = file.to_str().map(str::to_owned) else { return };
        let (path, lock) = (recent.path.clone(), Arc::clone(&recent.lock));
        let os = cx.try_global::<RecentFilesOs>().copied();
        cx.background_executor()
            .spawn(async move {
                let _guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let mut files = Self::read(&path);
                files.retain(|f| f.to_str() != Some(entry.as_str()));
                files.insert(0, PathBuf::from(&entry));
                files.truncate(RECENT_LIMIT);
                let text: String =
                    files.iter().filter_map(|f| f.to_str()).map(|f| format!("{f}\n")).collect();
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = crate::editor::write_atomically(&path, text.as_bytes());
                if let Some(os) = os {
                    (os.update_jump_list)(&files);
                    (os.note_recently_used)(Path::new(&entry));
                }
            })
            .detach();
    }
}

impl Editor {
    pub(crate) fn go_to_heading(
        &mut self,
        _: &GoToHeading,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let caret = self.selection.start;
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
        let mut items = Vec::with_capacity(heading_indices.len());
        for (index, level) in heading_indices {
            // A heading's own `ir` may have been dropped if it was far from the viewport
            // (`Document::evict`, report fix 6); restore it here, since the picker needs every
            // heading's text document-wide, regardless of scroll position.
            self.doc.ensure_ir(index);
            let ir = &self.doc.blocks()[index].parsed().ir;
            let start = self.doc.block_range(index).start;
            items.push(Item {
                label: ir.text.lines().next().unwrap_or("").trim().to_owned(),
                detail: None,
                indent: level.saturating_sub(1),
                shortcut: None,
                marked: false,
                pick: Pick::Offset(start + ir.visible_to_source(0)),
            });
        }
        // Start at the heading the caret is under.
        let selected = items
            .iter()
            .rposition(|item| matches!(item.pick, Pick::Offset(offset) if offset <= caret))
            .unwrap_or(0);
        self.open_picker(Picker::new("Go to heading", "no headings", items, selected), cx);
    }

    pub(crate) fn open_recent(&mut self, _: &OpenRecent, _: &mut Window, cx: &mut Context<Self>) {
        let files =
            cx.try_global::<RecentFiles>().map(|r| RecentFiles::read(&r.path)).unwrap_or_default();
        let items = files
            .into_iter()
            .filter(|file| self.file.as_deref() != Some(file.as_path()))
            .map(|file| Item {
                label: file.file_name().map_or_else(
                    || file.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                ),
                detail: file.parent().map(|dir| dir.display().to_string()),
                indent: 0,
                shortcut: None,
                marked: false,
                pick: Pick::File(file),
            })
            .collect();
        self.open_picker(Picker::new("Open recent", "no recent files", items, 0), cx);
    }

    pub(crate) fn open_picker(&mut self, picker: Picker, cx: &mut Context<Self>) {
        self.find = None;
        self.picker = Some(picker);
        cx.notify();
    }

    /// Lists the notes folder and opens the picker. The directory read happens off the UI thread;
    /// a missing folder opens an empty picker ("no notes") rather than an error.
    pub fn open_note_picker(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = crate::notes::notes_folder(cx) else {
            self.open_picker(Picker::new("Reopen sticky note", "no notes", Vec::new(), 0), cx);
            return;
        };
        let request = Rc::new(());
        let mut picker = Picker::new("Reopen sticky note", "loading notes...", Vec::new(), 0);
        picker.note_request = Some(request.clone());
        self.open_picker(picker, cx);
        cx.spawn(async move |editor, cx| {
            let notes = cx
                .background_executor()
                .spawn(async move { crate::notes::stored_notes(&dir) })
                .await;
            let now = std::time::SystemTime::now();
            let _ = editor.update(cx, |editor, cx| {
                let Some(picker) = editor.picker.as_mut() else { return };
                if !picker
                    .note_request
                    .as_ref()
                    .is_some_and(|current| Rc::ptr_eq(current, &request))
                {
                    return;
                }
                let (items, notice): (Vec<Item>, Option<String>) = match notes {
                    Ok(notes) => (
                        notes
                            .into_iter()
                            .map(|note| {
                                let age = now.duration_since(note.modified).unwrap_or_default();
                                let label = note
                                    .path
                                    .file_stem()
                                    .map(|stem| stem.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| note.path.display().to_string());
                                Item {
                                    label,
                                    detail: Some(crate::notes::relative_age(age)),
                                    indent: 0,
                                    shortcut: None,
                                    marked: false,
                                    pick: Pick::Note(note.path),
                                }
                            })
                            .collect(),
                        None,
                    ),
                    Err(error) => {
                        (Vec::new(), Some(format!("Could not list sticky notes: {error}")))
                    }
                };
                picker.empty = if notice.is_some() { "notes unavailable" } else { "no notes" };
                picker.items = items;
                picker.note_request = None;
                picker.filter();
                if let Some(notice) = notice {
                    editor.set_notice(notice.into(), cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Closes the picker without picking a row. A click outside it (`render::picker_bar`'s
    /// backdrop) uses this so the same click does not also move the caret.
    pub(crate) fn dismiss_picker(&mut self, cx: &mut Context<Self>) {
        if self.picker.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn picker_input(&mut self, text: &str, composing: bool, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.picker else { return };
        let cursor = picker.cursor.min(picker.query.len());
        let start = cursor.saturating_sub(picker.composing);
        let text = text.lines().next().unwrap_or("");
        picker.query.replace_range(start..cursor, text);
        picker.cursor = start + text.len();
        picker.composing = if composing { text.len() } else { 0 };
        picker.selected = 0;
        picker.filter();
        cx.notify();
    }

    pub(crate) fn picker_backspace(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.picker else { return };
        picker.composing = 0;
        let cursor = picker.cursor.min(picker.query.len());
        if cursor > 0
            && let Some((prev, _)) = picker.query[..cursor].char_indices().next_back()
        {
            picker.query.replace_range(prev..cursor, "");
            picker.cursor = prev;
            picker.filter();
            cx.notify();
        }
    }

    pub(crate) fn picker_move_left(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(picker) = &mut self.picker else { return false };
        picker.composing = 0;
        let cursor = picker.cursor.min(picker.query.len());
        if let Some((prev, _)) = picker.query[..cursor].char_indices().next_back() {
            picker.cursor = prev;
            cx.notify();
        }
        true
    }

    pub(crate) fn picker_move_right(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(picker) = &mut self.picker else { return false };
        picker.composing = 0;
        let cursor = picker.cursor.min(picker.query.len());
        if let Some(ch) = picker.query[cursor..].chars().next() {
            picker.cursor = cursor + ch.len_utf8();
            cx.notify();
        }
        true
    }

    pub(crate) fn picker_move_home(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(picker) = &mut self.picker else { return false };
        picker.composing = 0;
        picker.cursor = 0;
        cx.notify();
        true
    }

    pub(crate) fn picker_move_end(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(picker) = &mut self.picker else { return false };
        picker.composing = 0;
        picker.cursor = picker.query.len();
        cx.notify();
        true
    }

    pub(crate) fn picker_end_composition(&mut self) {
        if let Some(picker) = &mut self.picker {
            picker.composing = 0;
        }
    }

    /// Up / Down while a picker is open: moves the choice, wrapping. Returns whether it did.
    pub(crate) fn picker_step(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(picker) = &mut self.picker else { return false };
        let n = picker.matches.len();
        if n > 0 {
            picker.selected = (picker.selected as isize + delta).rem_euclid(n as isize) as usize;
            cx.notify();
        }
        true
    }

    /// Picks the chosen row (or match `row`) and closes the picker.
    pub(crate) fn picker_pick(
        &mut self,
        row: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.picker.take() else { return };
        let row = row.unwrap_or(picker.selected);
        let Some(&index) = picker.matches.get(row) else {
            cx.notify();
            return;
        };
        match &picker.items[index].pick {
            Pick::Offset(offset) => self.move_to(*offset, false, cx),
            Pick::File(file) => {
                let file = file.clone();
                cx.defer(move |cx: &mut App| {
                    if let Some(open) = cx.try_global::<OpenPaths>().map(|o| o.0.clone()) {
                        open(vec![file], cx);
                    }
                });
            }
            Pick::Note(path) => {
                let path = path.clone();
                cx.defer(move |cx: &mut App| {
                    if let Some(open) =
                        cx.try_global::<crate::editor::OpenNote>().map(|open| open.0.clone())
                    {
                        open(path, cx);
                    }
                });
            }
            Pick::Export(format) => {
                self.export_as(*format, picker.export_toc, window, cx);
            }
        }
        cx.notify();
    }
}
