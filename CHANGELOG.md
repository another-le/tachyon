# Changelog

All notable user-visible changes are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- Fixed clicking blank space (margins, gaps, or below the document) in Markdown mode not clearing
  an active text selection.
- Fixed CJK emphasis parsing when CJK punctuation sits directly between a bold/italic word and a
  bold/italic inline code span (e.g. `` **空闲**；**`0`** `` or `` **`1`**；**繁忙** ``).
- Fixed HTML-to-Markdown paste flattening nested lists inside ordered list items (e.g. `<ul>`
  inside `<li>` of `<ol>`) by tracking actual CommonMark marker column widths (`- ` = 2, `1. ` =
  3, `10. ` = 4) instead of a fixed 2-space indent per depth.
- Added native extensible arrow rendering (`\xrightarrow`, `\xleftarrow`, `\xleftrightarrow`,
  `\xRightarrow`, `\xLeftarrow`, `\xLeftrightarrow`, `\xhookrightarrow`, `\xhookleftarrow`,
  `\xmapsto`, `\xtwoheadrightarrow`, `\xtwoheadleftarrow`, and `\xlongequal` with optional
  `[below]` and `{above}` labels) in the 2D math renderer so CJK and ASCII labeled arrows stretch
  cleanly to match their labels.
- Fixed long lines containing inline math (`$...$`) overflowing past the right edge or forcing a
  line break right before the inline formula by tokenizing inline-math prose for natural wrapping.
- Added `open_at_end` setting (enabled by default, in Settings → 文件与会话) so opening a document
  jumps directly to the end instead of the beginning.
- Added cursor movement and mid-string editing (`Left`/`Right`/`Home`/`End`/`Ctrl+Left`/`Ctrl+Right`/
  `Delete`/`Ctrl+Backspace`/`Ctrl+Delete`) in the Find & Replace input fields.
- Added in-document `#heading` anchor link jumping (`Ctrl+Click` in Markdown mode or plain click in
  view mode, with `Alt+Left` jump-back) and a caret-anchored heading dropdown popup when typing
  `[label](#...)` (matching the image-path candidate popup UX).
- Fixed CJK emphasis parsing when CJK punctuation precedes/follows bold or italic ASCII punctuation
  such as inline code (e.g. `` 引用串：**`1, 2, 3`** `` or `` **`a`**。 ``).
- Added right-click "取消选中标题" (`ClearHeadings`) to strip all Markdown headings (`#`..`######`,
  including inside blockquotes, while preserving `#` comments in fenced code blocks) within the
  selected text in one undoable step.
- Fixed a Windows crash when pasting copied rich-text HTML starting with a short tag before CJK
  text (e.g. `<em>(考点提示：...)</em>`), fixed UTF-8 boundary slicing in quick inserts
  (`[TOC]`/horizontal rule/display math), task checkbox toggles, and caret jump restoration, and
  added a crash log hook (`%LOCALAPPDATA%\tachyon\crash.log`).
- Fixed HTML/PDF/PNG export: injects `<base href="file:///...">` so relative local images load,
  strips leading YAML frontmatter, renders LaTeX math and Mermaid diagrams as inline SVGs in styled
  HTML/PDF/PNG, and improves long-document PNG height estimation up to 32,000 px.
- Added CJK-friendly `**bold**` and `*italic*` support for delimiters adjacent to CJK punctuation
  (e.g. `站在**三个进程（工人）**的视角`, `一个**“自动挡”工具**`).
- Fixed nested images in lists/blockquotes ignoring indentation, and kept leaf-level editing when
  the caret rests on a blank line inside/after a list or blockquote.
- Mode switches (`Markdown` ↔ `源码` ↔ `只读预览`) now keep the caret line at its pre-switch
  vertical position in the viewport instead of jumping to center.
- Added clipboard image paste (`Ctrl+V` for screenshots or copied image files) and drag-and-drop
  local image insertion (saved into `pictures/` next to the document; prefers native PNG from the
  Windows clipboard, converts BMP bitmaps to PNG, and fills alt text `[]` with the file name).
- Fixed Markdown images with empty alt text (`![](path.png)`) not displaying in rendered blocks.
- When editing the final block of a Markdown document, its active raw-editing box now keeps all
  trailing blank lines visible (middle blocks remain unchanged).
- Upgraded the right-click context menu with Cut / Copy / Paste / Paste Plain / Select All / Copy
  as HTML (with shortcut hints), a selection quick-formatting pill bar (`B`/`I`/`S`/`</>`/`==`),
  quick inserts (`[TOC]` / horizontal rule / blockquote), image reveal & copy-path actions, a
  "清理多余空行" (clean redundant blank lines) action, and accurate table-menu height clamping.
- Added caret jump history (`Alt+Left` / `Alt+Right`), optional Typewriter Mode (`typewriter_mode`
  in Settings → 编辑与 Markdown), customizable pasted-image folder (`image_folder` in Settings →
  文件与会话, default `pictures`), and inline New Note (`+`) / Rename (`✎`) in the sidebar Files
  tab.
- Added Markdown formatting shortcuts (`Ctrl+B`, `Ctrl+I`, `Ctrl+K`, `Ctrl+Shift+K`,
  `Ctrl+Shift+X`, `Ctrl+1..6`), line move/duplicate (`Alt+Up/Down`, `Ctrl+Shift+D`), and table
  right-click row/column insert & delete actions.
- Added a `大纲` / `文件` tab switcher to the left sidebar to browse and open sibling notes in the
  current folder.
- Added clickable inline `[TOC]` card rendering and a collapsible YAML frontmatter metadata card.
- Added a bottom-left last-saved timestamp badge (next to the outline toggle button, and kept
  visible while the outline sidebar is open) showing `已保存 HH:MM:SS` / `上次保存 ... · 未保存` /
  `未保存` (switching to `MM-DD HH:MM` or `YYYY-MM-DD HH:MM` for older files). Updated only on
  load, reload, and save (including auto-save), never per frame.
- Improved LaTeX math compatibility across complex documents: renders `$$...$$` display math inside
  blockquotes (even immediately after a text line), strips `%` comments / `\notag` / `\label` /
  `\\[2ex]` row-height args, maps MathJax aliases (`\infin`, `\exist`, `\grad`, `\degree`,
  `\cfrac`, `\rm`/`\bf`/`\it`/`\cal`/`\Bbb`/`\frak`), supports per-row `\tag1`/`\tag{1}` in
  `align*` and `$...$` inside `\text{...}`, and falls back to the 2D renderer with system CJK fonts
  for formulas containing Chinese text.
- Typing `$$` at the start of a line now immediately expands into a multi-line display math block
  (`$$\n|\n$$`) with the caret on the middle line and the live formula preview shown below.
- Fixed switching between Markdown and Source (`Ctrl+Shift+M` / 「源码」) losing the viewport
  scroll position: `retag_to` now clears the stale rendered range and scrolls directly to the
  caret's block and line.
- Upgraded inline math (`$...$`) to render with the same publication-grade STIX Two Math TeX SVG
  engine (and 2D native fallback) as display math, supporting nested superscripts/subscripts like
  `$x^{y^z}=(1+e^x)^{-2xy^w}$`, fractions, roots, and sums seamlessly inline.
- Improved HTML-to-Markdown paste for partial browser/Electron/AI-chat selections: restores
  enclosing `<ul>`/`<ol>`/`<table>`/`<blockquote>` context for bare `<li>`/`<tr>`/`<td>`
  fragments, extracts clean `$...$`/`$$...$$` LaTeX from KaTeX formulas without duplication, and
  supports CSS `font-weight`/`font-style`/`text-decoration` spans (Google Docs / Word / Feishu).
- Added configurable Auto-Save (`auto_save`, default on; `auto_save_delay_secs`, default 3 s,
  selectable 1 / 3 / 5 / 10 / 30 s in Settings → 文件与会话) that atomically saves modified files
  with an existing path off the UI thread after a typing pause, while skipping unnamed drafts,
  lossy files, and files modified externally on disk.
- Fixed viewport jumping upward when typing a fenced code block (` ``` `) in the middle of a
  document: the 2nd backtick at line start no longer produces an unclosed 4-backtick fence, and
  the 3rd backtick immediately inserts the matching closing ` ``` ` on the next line so blocks
  below are never swallowed.
- Smart HTML-to-Markdown paste (`Ctrl+V` in Markdown mode): copying formatted content from web
  pages (GitHub, ChatGPT, Notion, blogs, etc.) now reads the Windows `HTML Format` clipboard
  payload off the UI thread and converts headings, emphasis, links, images, lists/tasks, quotes,
  fenced code blocks, and GFM tables into Markdown; press `Ctrl+Shift+V` to paste as plain text.
- Added configurable `banner_timeout_secs` setting (default 10 s, selectable 3 / 5 / 10 / 15 / 30 s
  in Settings → 文件与会话) controlling auto-dismiss duration for transient top banners (startup
  last-file prompt and export completion notice).
- Opening a file now reuses the current window when it is an empty, unmodified blank document, and
  opens a new window when the current document already has content.
- Fixed Settings panel right-edge clipping and aligned the font dropdowns cleanly beneath their
  selectors.
- Added VS Code-style code folding for all fenced code blocks (matching multi-line `{...}`,
  `[...]`, `(...)` and indentation-based blocks like Python/YAML, with per-line `▾`/`▸` gutter
  arrows, syntax highlighting preserved, and 全部折叠/全部展开/复制/编辑 header controls).
- Added live bracket matching: placing or clicking the caret next to `(`, `)`, `[`, `]`, `{`, or
  `}` highlights both the bracket and its matching partner.
- Added body (`font_family`) and code (`code_font_family`) font dropdown selectors plus a live
  font preview card in Settings → 外观与布局, listing installed system fonts with live per-option
  previews and system-default fallbacks.
- Auto-pairing inside fenced code blocks now pairs code brackets and quotes (`()`, `[]`, `{}`,
  `""`, `''`, with closing-character skip-over and paired Backspace) while continuing to skip
  Markdown-only delimiters (`*`, `~`, `=`, `$`, `_`).
- Zooming (`Ctrl`+scroll / `Ctrl+=` / `Ctrl+-`) now scales only the document content (text,
  headings, code blocks, math, images, lists) while keeping all UI chrome (toolbar icons, settings
  panel, outline sidebar, find bar, banners, and menus) at a steady 100% scale.
- Saving or exporting an unsaved document now defaults the filename to the document's first
  level-1 heading (`# ...`, sanitized for cross-platform filenames), falling back to `untitled`
  only when no level-1 heading is present.
- Launching Tachyon directly with no file arguments now opens a clean new document and shows a
  5-second auto-dismissing top banner displaying the last opened file's name (clicking「打开」
  loads it into the window; ignoring it for 5 seconds dismisses the banner and keeps the new
  document).
- Fixed duplicate windows when opening the same file a second time (via Explorer double-click,
  Open dialog, Recent Files, drag-and-drop, or links): Tachyon now activates and jumps directly to
  the existing window holding that document while still exiting cleanly when the last window closes.
- Removed in-app "更新日志" (What's New) and "关于" (About) toolbar buttons, Settings toggle, and
  automatic startup What's New popup.
- Editor windows now always open maximized by default.
- Outline sidebar fold state is now strictly scoped to the current window lifecycle: opening a file
  or launching Tachyon always defaults to showing the top two relative heading levels (fixing a race
  where async file loading skipped the initial fold pass and left all heading levels expanded).
- Replaced the Command Palette (`Ctrl+Shift+P` / `F1` / right-click) and list-only Preferences
  picker with a Chinese 6-module visual Settings panel (`⚙ 设置` button in the bottom-left corner
  or `Ctrl+,`), organizing all settings, actions, and customizable keyboard shortcuts (persisted
  as `shortcut.<action>` entries in `settings.toml`).
- Changed the default shortcut for toggling between Markdown and plain-text / source mode from
  `Ctrl+Shift+M` to `Alt+/`.
- `Home` / `End` (and `Shift+Home` / `Shift+End`) now move to the start/end of the current wrapped
  visual line instead of jumping to the start/end of the entire paragraph, and the caret at a
  soft-wrap boundary is strictly placed at the visual start of the wrapped line instead of the end
  of the preceding line.
- Removed the rotating "Pro Tip" watermark overlay behind the document.
- Each launch now opens as an independent process by default (no background resident single-instance
  daemon unless explicitly requested with `--resident` / `--background`), so multiple Markdown files
  can be opened independently and closing the window exits cleanly. Launching Tachyon directly with
  no file arguments automatically reopens the most recently opened existing file (when
  `restore_session` is enabled).
- Clicking blank space (margins, gaps, below the document, or past the end of a rendered line) in
  Markdown mode no longer switches a block into raw source mode and instead leaves editing so the
  document stays rendered; only clicking directly on text opens the raw editing card.
- Clicking a Markdown block to edit it raw no longer shows an extra blank line below the block's
  content from its trailing block-separator newline; pressing Enter or moving the caret onto a
  blank line or the end of the file still shows that line as before.

### Added

- Integrated pure-Rust publication-grade TeX math engine (`latex-rust` with embedded STIX Two Math
  font outlines) rendered asynchronously to 2x-oversampled SVG (`MathRenderer`, zero startup impact,
  with seamless fallback to the native 2D renderer while typing incomplete formulas), plus
  right-aligned `\tag{...}` equation numbering and vertical AxMath-style `\command` autocomplete.
- Bidirectional footnote cross-reference navigation: `Ctrl+click` (`Cmd+click` on macOS) on a
  footnote reference (`[^1]`) jumps to its definition (`[^1]: ...`), and `Ctrl+click` on the
  footnote definition's `[1]` badge or `[^1]:` jumps back to its reference in the document body.
- Expanded zero-dependency syntax highlighting in fenced code blocks (dedicated lexers for
  Bash/Shell/PowerShell commands, flags, and `$VAR`s; HTML/XML/SVG/Vue; CSS/SCSS/Less;
  YAML/TOML/INI/env; Dockerfile; Diff/Patch; Lua; Ruby), 5 built-in selectable code highlight
  themes (`tachyon`, `github`, `onedark`, `monokai`, `nord` under Settings → 「外观与布局」 →
  「代码高亮配色」), and a language badge + one-click 「复制」 button header on rendered fenced
  code blocks.
- Background disk-change watcher (1 s interval, started after the first frame) and configurable
  `external_change` setting (Settings → 「文件与会话」 → 「外部修改文件时」: `自动更新` vs
  `顶部提示栏`): automatically reloads externally modified files in real time or displays a
  persistent top banner with a clickable「重新加载」button and manual `✕` close button.
- Configurable Markdown syntax auto-pairing (`auto_pair_markdown`, enabled by default, toggleable
  under Settings → 「编辑与 Markdown」 → 「Markdown 符号自动匹配」): auto-pairs `*`, `~`, `=`,
  `` ` ``, `$`, `_`, `"`, `[`, `(`, `{` when typing (including double-delimiter expansion like
  `**|**`, `~~|~~`, `==|==`, 3-backtick code-fence escape, closing skip-over, and paired Backspace
  deletion) and gates selection wrapping.
- Automatic Markdown blockquote continuation on `Enter` (`> ...`, `> > ...`), stepping out one
  nesting level on an empty quote line and exiting on a top-level empty quote line, plus
  multi-level nested vertical bar rendering (`| | |`) and visual paragraph spacing inside
  blockquotes and loose/multi-paragraph lists (distinct from hard line breaks).
- Scroll-beyond-last-line bottom overscroll padding (45% of viewport height) on the document list so
  writing on the last line can still be scrolled comfortably toward the middle of the window.
- Auto-closing and auto-indenting fenced code blocks on `Enter` (including inside list items and
  blockquotes such as `   ```bash` or `> ```bash`, preserving the container prefix on every
  subsequent line), plus right-click "插入代码块".
- Typora-style live 2D math preview while editing `$$...$$` display formulas, plus caret-anchored
  LaTeX `\command` autocomplete (`↑`/`↓`/`Enter`) and quick-insert formula chips.
- Inline `<u>...</u>` underline rendering, multi-level unordered list markers (`•` / `◦` / `▪` /
  `▫`), and styled footnote definitions with `[label]` badges.
- Native LaTeX math rendering for inline (`$...$`) and 2D display (`$$...$$`) formulas (fractions,
  square roots, stacked limits, scripts, matrices/cases), plus right-click "插入行间公式".
- Right-click "插入图片" / "插入链接" templates with `Tab`/`Shift+Tab` slot jumping, an image
  path helper bar with native file picker, relative/absolute image path autocomplete, and
  `靠左`/`居中`/`靠右` image alignment (`#left`/`#center`/`#right`).
- Inline `==highlighted==` Markdown mark rendering (hides the `==` delimiters in rendered view and
  highlights the enclosed text; also exports as `<mark>` in HTML/PDF).
- Live outline sidebar synchronization while scrolling the document body (tracks the viewport's top
  visible section in addition to caret movement).
- Multi-mode Find/Replace toggles in the find bar: Case Sensitive (`Aa`), Whole Word (`整词`), and
  Regular Expression (`.*`).
- Interactive folding for Markdown heading sections (`▾`/`▸` beside each heading) and ```json /
  ```jsonc fenced code blocks (per-node `{...}`/`[...]` folding plus Expand/Collapse all).
- Transient zoom percentage badge (e.g. `125%`) when zooming with `Ctrl+wheel` or zoom shortcuts.
- Bottom-right O(1) document statistics badge showing character and line count (plus selected
  character count when text is selected).
- Clickable previous/next (`↑`/`↓`), replace/replace-all, and close (`✕`) buttons with `a/b` match
  counter in the Find & Replace bar.
- Middle-mouse-button auto-scrolling (click or hold-drag the middle button to display an anchor
  badge and scroll smoothly at a speed proportional to pointer distance; click or press Esc to
  exit).
- Document export (`导出` button in the top toolbar) supporting styled HTML (`.html`), unstyled
  semantic HTML (`.html`), PDF (`.pdf`), and PNG image (`.png`) via the system's headless
  Edge/Chrome with zero added installer size.
- Compact top toolbar for common file, search, Markdown, view-mode, and sticky-note actions, keeping
  the Settings panel focused on persistent preferences and shortcuts.
- Quick Markdown table generation and editing: "Insert table..." in the command palette /
  right-click menu lets you type `rows x cols` (e.g. `3x4`, or press Enter for `3x3`), Enter
  after a header row adds the separator and first data row, Enter continues new rows, Enter on an
  empty row exits the table, and Tab / Shift+Tab moves between cells.
- A collapsible left outline sidebar (opened from the bottom-left `Outline` button or "Toggle
  outline" in the command palette) listing the document's headings indented by level, defaulting to
  all collapsed with a header `Expand`/`Collapse` all button and per-heading subtree folding
  (`▾`/`▸`), highlighting the current section, jumping to any heading on click, scrolling with a
  draggable scrollbar thumb, and dragging its right edge to resize width (or dragging far left to
  close it). Closed by default so start-up and distraction-free editing are unaffected.
- Draggable left and right edges on the centered Markdown content column so you can adjust
  `content_width` directly by dragging, automatically saved to `settings.toml`.
- Typing Markdown syntax delimiters (`` ` ``, `*`, `_`, `~`, `=`, `$`, `[`, `(`, `{`, `"`, `'`)
  while text is selected in Markdown mode wraps the selection instead of replacing it, keeping the
  inner text selected so pressing `*`, `=`, or `~` twice produces `**bold**`, `==highlight==`, or
  `~~strikethrough~~`. Non-syntax characters replace the selection as usual.
- A Chocolatey package: `choco install tachyon` installs the signed Windows build with a Start
  menu shortcut and `tachyon` on the PATH, and `choco upgrade tachyon` updates it. Upgrading or
  uninstalling closes a Tachyon running from the package first; uninstalling also removes the
  sign-in autostart of users signed in at the time, and keeps settings and documents. Source in
  `packaging/chocolatey/`.

## [1.5.0] - 2026-10-12

### Changed

- The What's new window shows every release since the version you updated from, newest first, with
  a line saying where the range starts. Updating from 1.3.0 to 1.5.0 used to show only the 1.5.0
  notes; it now shows 1.4.0, 1.4.1, 1.4.2 and 1.5.0. A fresh install, an unreadable record, or
  opening it from the command palette still shows the current release only.

### Added

- `.json`, `.jsonc` and `.json5` files now have syntax colour (strings, numbers, `true`/`false`/
  `null`, and `//` and `/* */` comments), in the same theme colours as fenced code in Markdown (#113).
  The file still opens as plain text and edits as before: colour is computed for the part on screen
  as it is drawn, never for the whole file. Files over 5 MB stay uncoloured, so the large-file path
  is unchanged. Other plain-text files (logs, TOML, YAML and so on) are not coloured.

## [1.4.2] - 2026-10-12

### Changed

- A sticky note shows each line as you typed it. A single Enter used to join the lines into one
  paragraph (`ABC BCC EAI`), as CommonMark says; in a note, where every line is deliberate, each
  line now stays on its own line. Documents are unchanged, so hard-wrapped Markdown files still
  reflow to the window. Copy as HTML still follows CommonMark.

### Added

- `Shift+Enter` inserts a hard line break (a backslash then a newline) inside a paragraph, in
  documents and notes, the way Typora and Obsidian do. In a list item the new line stays inside
  the item; in plain-text mode, a code block, or on an empty line it is an ordinary newline. In the
  find bar it still steps to the previous match.

## [1.4.1] - 2026-10-12

### Added

- View mode, for reading and copying rather than editing (#129). `Ctrl+E`, the "Toggle view mode"
  row in the command palette, and an `EDIT`/`VIEW` button in a sticky note's header (next to
  `MD`/`TXT`) lock the text: no block turns into raw Markdown, no caret is drawn, and typing,
  pasting, cutting, undo and find-and-replace change nothing (a one-line notice says "View mode
  - Ctrl+E to edit"). Dragging or double-clicking still selects rendered text and `Ctrl+C` copies
  it, a click on a link opens it, and task boxes still toggle. A sticky note remembers the
  setting across restarts, so a checklist note can reopen locked.
- Windows: "Open Default apps settings" in the command palette opens the page where Tachyon can
  be chosen as the default app for a file type (#123).

## [1.4.0] - 2026-10-12

### Added

- A `sticky_folder` setting chooses where sticky notes are saved (a plain path; empty, the
  default, keeps `<Documents>/tachyon/notes`). It applies to notes saved from then on: nothing is
  moved, an existing note keeps its file, and "Reopen sticky note" lists the folder that is set.
  A folder that cannot be written keeps the text in the note and says so. The new command
  palette row "Open sticky notes folder" opens the folder in use, so a changed path never hides
  your notes. A `#` inside a quoted setting value (a folder named `C#`) is no longer taken for a
  comment (#109).
- Sticky notes can be plain text: a `MD`/`TXT` button in the note header (next to the pin) switches
  the note between Markdown and plain text, the same switch as `Ctrl+Shift+M`. Each note
  remembers its mode across restarts; its file stays `.md` (#115).
- A `sticky_default_mode` setting (`"markdown"` or `"plain"`, default `"markdown"`) chooses the
  mode a new sticky note starts in. It is in Preferences too (#116).
- Save As follows the new extension: an untitled Markdown document saved as `server.log` or
  `data.json` becomes plain text (no Markdown parsing, `#` stays literal), and a plain-text
  document saved as `notes.md` becomes Markdown (up to 128 KiB, and never for binary or
  garbled text, so it cannot stall a frame; `Ctrl+Shift+M` still switches larger ones). The text,
  caret and undo history are kept. Save As suggests `untitled.txt` for a plain-text document. A
  plain Save keeps a mode you chose with `Ctrl+Shift+M` (#123).
- "Open with Tachyon" is offered for more text files: `.json`, `.jsonc`, `.toml`, `.yaml`,
  `.yml`, `.ini`, `.cfg`, `.conf`, `.csv`, `.tsv`, `.xml`, `.env`, `.gitignore` and
  `.editorconfig` on Windows (next to `.txt`, `.text`, `.log`), and the matching MIME types in
  the Linux desktop entry. They open in plain-text mode (#123).
- Clicking a task-list checkbox toggles it (`[ ]` / `[x]`) in the source, as its own undo step,
  without moving the caret, starting a selection, or turning the block into raw Markdown. Works
  in every window, in nested lists, numbered lists and quotes; sticky notes autosave the change
  (#129).
- Mermaid diagrams: a fenced code block marked `mermaid` shows as a diagram when the caret is
  elsewhere (click it to edit the source). Rendered in the background by a bundled renderer, so
  typing never waits and documents without diagrams cost nothing. A diagram that does not parse
  stays code, with the reason underneath. The `mermaid` setting turns this off.
- Preferences (`Ctrl+,`): every setting in one list with its current value and what it does, even
  when the settings file is empty or from an older version. Pick a row to flip it, step to its
  next value, or type a new one (a value Tachyon does not accept says why and changes nothing).
  Changes apply to every window at once and keep the file's comments. "Open settings file" in the
  command palette still opens the file.
- Reset all settings to defaults, from Preferences or the command palette: asks first, then
  rewrites the settings file with every setting and its comment, keeping the old file as
  `settings.toml.bak`.
- Website: the orbit ring around the hero screenshot is animated, with four small nods to the
  physics of tachyons (escape velocity, arriving before leaving, a reversed jump and a Cherenkov
  lap). A picker under the screenshot chooses one (on phones: tap the screenshot) and the site
  remembers the choice; otherwise one plays at random. Under reduced motion the ring stays
  still. The ring now also shows on phones.
- Website: a new page, "What is a tachyon?", explains the particle behind the name at four reading
  levels (ELI5, ELI13, Standard, ELI-PhD), with interactive diagrams of energy against speed,
  spacetime and simultaneity, the tachyonic antitelephone (3D, drag to turn) and Cherenkov
  radiation, plus cited references. It works without JavaScript and under reduced motion; the 3D
  library loads only when that diagram scrolls into view.

### Changed

- Unsaved documents are marked with `*` in the window title (`*notes.md - Tachyon`), the
  Windows convention, instead of a bullet (#112).
- `Ctrl+,` opens Preferences instead of the settings file.

## [1.3.0] - 2026-10-04

### Changed

- New app icon, matching the concept artwork: the gradient Tachyon symbol on a navy tile with a
  gradient border. Small sizes (taskbar, tray, title bar) use a simplified symbol drawn for each
  size, so the icon no longer looks like a "3" at 16-32 px.
- Windows: the icon is sharp at every size, including Explorer's large and extra-large views,
  the Start menu, Alt+Tab and high display scaling (it previously stopped at 64 px).
- The website follows the concept artwork and design system: light by default (dark when your
  system is), the real Tachyon logo, "Write faster. Think further.", the Instant / Pure Markdown /
  Distraction-free features, and a new screenshot in the hero (heading, table, highlighted code
  and tasks around a raw paragraph) inside the concept's orbit ring. The hero fits the first
  screen, the header leads with Download, and the page self-hosts its font (Inter) and icons, so
  it needs no font or icon service. New favicon and social preview image. The screenshot gallery
  is recaptured from the current build, and wide tables and commands show a scroll hint on phones.
- Windows (installed package): Markdown and text files get their own document icons in
  Explorer instead of the app icon, so a file no longer looks like the app.
- The About window follows the concept artwork: the Tachyon logo, a one-line tagline, a
  "Faster than light" divider, then version, website, source, support and license above the
  Environment details. On a screen too short for it, such as a 1080p display at 150 %, the
  window fits the screen and its details scroll, so Copy details and Close stay visible.

## [1.2.0] - 2026-09-30

### Added

- The command palette also opens with `F1`, and with a right-click in the document, when
  `Ctrl+Shift+P` is taken by another app.
- Clicking outside the command palette, Go to heading, or Open recent closes it. That click does
  not also move the caret.
- Reopen a closed sticky note from the command palette ("Reopen sticky note...") or, on Windows,
  the tray. The list is the notes folder, newest first. A note that is already open is focused
  instead of opened again.
- The command palette shows the global sticky-note hotkey next to "New sticky note" (Windows).
- A setting `start_without_active_block`: opening a file, restoring a session, or pasting a
  whole document leaves every block rendered. A click or keystroke starts editing.
- An overlay scrollbar appears while scrolling or while the pointer is on the right edge, then
  hides. It does not reserve layout width. `scrollbar = "never"` turns it off.

## [1.1.1] - 2026-09-29

### Fixed

- Windows: a sticky note can be dragged by its header again. The header's mouse-down handler
  consumed the press, so the OS never started the drag (resizing from the edges was unaffected).
  A double-click on the header is still ignored rather than maximizing the note.

## [1.1.0] - 2026-09-29

### Added

- A "What's new" window: after an update, the next launch opens the running version's CHANGELOG
  section as an ordinary untitled Markdown document - titled "What's new in Tachyon X.Y.Z",
  readable, editable, and closing without a save prompt unless you edit it - once, the first
  time that version starts. The command palette's "What's new" row opens it again at any time,
  and its "Show what's new after updates" row (`whats_new = true` in `settings.toml`) turns the
  automatic prompt off without stopping the version from being recorded, so it never shows twice
  for the same update. The notes are embedded in the binary at build time from `CHANGELOG.md`
  (the section for the running version, or `Unreleased` if there is none yet), so showing them
  needs no network access and nothing can fail offline; a build with no `CHANGELOG.md` (a
  `crates.io`-style package) simply never shows the window. The version last seen lives in a
  small file next to hot-exit backups and recent files, checked off the UI thread after the
  first window's first frame, so nothing is added to the startup path.
- `content_width` setting: a CSS-style text column width, `"820px"` (or a bare `820`) scaled by
  zoom like before, or a percentage of the window like `"80%"`; `"100%"` is the widest it can get,
  with a minimum gap to the window frame always kept, at every width and zoom. Applies live on
  settings save, like `theme` and `tips`. Command palette rows `Width: 680px`/`820px`/`1100px`/
  `100%` set it through the same path as the theme rows, with a check on the current value.
- Windows: a resident instance with hot exit on now registers for an OS restart
  (`RegisterApplicationRestart`), so turning on "Automatically save my restartable apps and
  restart them when I sign back in" (Settings > Accounts > Sign-in options) brings Tachyon back
  with its unsaved documents after a reboot, a Windows Update install, or signing out and back
  in - the same windowless start login autostart already uses. Registered only after the first
  window's first frame, never before it, and unregistered the moment hot exit is turned off. A
  session end (logoff, sign-out, shutdown or restart) now writes every open window's
  unsaved-document backup and the session file before the process ends, closing a gap where text
  edited in the last 1.5 s before the session ended could be lost; the shutdown shows a "Tachyon
  is saving unsaved documents" reason while it runs. This is a best effort, not an unconditional
  guarantee: a document that still could not be backed up is reported to stderr rather than lost
  silently.
- Session restore, on top of hot exit: Quit now writes a small session file (each open window's
  file or backup id, position, size, maximized state, caret, scroll and Markdown/plain-text
  mode, before the windows close; also kept current as windows close and files load, so a crash
  or power loss restores what was open recently), and the next start with no files on the command
  line reopens
  everything in the same places - clean files too, not just the unsaved documents hot exit
  already restored. A launch with files restores the session first, then opens and focuses the
  new files. A missing file is skipped, listed in a one-line notice on the first restored
  window; window bounds are clamped to fit the current display, since monitors change between
  sessions. `restore_session = true` (default on) in `settings.toml`, and a "Restore session on
  start" command palette row; off keeps today's hot-exit-only behavior and deletes the session
  file. Each window's position, size and maximized state are recorded as they change while the
  window is on screen, so a window minimized when the session is saved comes back as it was. Closing the last window keeps what it showed for next time, as closing an app does
  (`app::write_session_now`, `tachyon_editor::session`; [ADR
  0009](docs/adr/0009-session-restore.md)).
- Sticky notes (issue #69): `tachyon --note`, the global hotkey in `sticky_hotkey` (Windows only;
  default `"win+shift+n"`, empty turns it off), the command palette's "New sticky note" row, or
  the tray's "New sticky note" item opens a small, compact (360x360) always-on-top window with its
  own drag/pin/close header instead of the native title bar. Each note is a Markdown file,
  autosaved with no Save prompt to `<Documents>/tachyon/notes/`, named from its first heading or
  line (a timestamp if there is nothing usable), the name fixed after its first save; an empty
  note writes no file, and one emptied out is deleted. `sticky_on_top` (default on) sets whether a
  new note starts always-on-top, toggled per note with its pin button or `Ctrl+Shift+T`; on
  Linux, where there is no OS-level always-on-top yet, the pin button does not appear. A note can
  fade to `sticky_unfocused_opacity` (0.3 to 1.0, default 1.0/off) while its window is not
  focused. On a resident start, every note that was open reopens where it was, including a
  windowless `--background` start - kept in its own state file, entirely outside the regular
  session and hot exit. Linux has no general global-hotkey API on Wayland, so a compositor
  keybinding calling `tachyon --note` takes its place (see the README) ([ADR
  0010](docs/adr/0010-sticky-notes.md)).

### Fixed

- Windows: typing straight after a launch now reaches the window that opened. About 100 ms after
  the first frame, the resident instance prepares the hidden window that the next launch reuses,
  and resizing it activated it, so keystrokes went to an invisible window until you clicked the
  visible one. It is now resized without being activated (`SWP_NOACTIVATE`).

- Undo (or redo) back to exactly the text last saved now clears the title's dirty marker and lets
  the window close without asking, instead of staying "modified" as long as any edit had ever
  happened since the save. The buffer tracks a stable id for its position in the undo/redo history
  (`Buffer::history_position`) rather than a plain incrementing edit counter, so a save remembers
  that position and `is_modified` compares against it - an O(1) integer check, not a text
  comparison, so it stays cheap on a huge document. Retyping the same characters by hand instead
  of undoing/redoing back to them is a new edit and still counts as modified.
- The command palette's checked theme row no longer moves to the end of the list and reorders the
  other two: the checkmark shown on the current theme was part of the same text the filter ranks
  and sorts by, so whichever theme was current sorted after the other two instead of the three
  staying in a fixed order. The checkmark is now drawn from a separate flag, never part of the
  ranked text.
- New windows no longer open at exactly the same screen position. Each one now offsets about one
  title-bar height down and right from the most recently opened window that is still open. On a
  screen too short to step down (a window fitted to 1080p at 125 % has under two steps to spare),
  it keeps stepping right at the lowest position that still fits; it wraps back to the centered
  position only when it would pass the right edge of the display's work area. The very first
  window of a run is still centered, with no extra work before its first frame.
- A setting the command palette adds to `settings.toml` (one the file did not have yet) is now
  written after a blank line under its own comment, instead of directly below whatever comment
  the file happened to end with, where it read as belonging to another setting.
- Windows: a secondary instance (`TACHYON_INSTANCE_ID` set, as benchmarks and tests use) no longer
  overwrites the real taskbar/Start jump list with its own private recent-files list. The jump
  list is scoped to the whole app (its AppUserModelID), unlike `Open recent`'s list, which is
  per-instance; only the default instance updates it now.

## [1.0.0] - 2026-09-28

### Added

- An About window: the owner's signature artwork (a light-ink variant for the dark theme),
  version (and the full MSIX package version, for a packaged install), and an Environment table
  (platform, install kind, resident or standalone, update channel derived from the packaged
  version, and clickable Settings/Backups paths and project website). Opens from the command
  palette's "About Tachyon" row, the Windows tray's "About Tachyon" item above "Quit Tachyon", or
  `tachyon --about` on the command line (forwarded to a running instance like other launches).
  Reused if already open; `Escape` or its Close button closes it. The signature is embedded in
  the binary (`assets/brand/signature.png`, `signature-light.png`) and decoded only when the
  window opens, never on the startup path.
- Command palette (`Ctrl+Shift+P`/`Cmd+Shift+P`): every user-facing action (New window, Open,
  Save/Save As, Close window, Quit, Find/Replace/Find next/previous, Go to heading, Open recent,
  Copy as HTML, Toggle plain-text mode, Zoom in/out/reset, Undo/Redo, Select all, Document
  start/end, the frame-time overlay, Open settings file, About Tachyon) plus the theme and hot
  exit settings, which apply at once and persist to `settings.toml` without disturbing its
  comments or other keys. Reuses the picker overlay: type to filter (case-insensitive substring,
  then subsequence, closest match first), Up/Down/Enter/Escape as in the other pickers; each row
  shows its current keyboard shortcut, read from the real keymap. `Ctrl+P`/`Cmd+P` is a
  quick-open shortcut for the same Open recent list. Nothing is built until the palette opens.
  The palette, Go to heading and Open recent now open a fifth of the way down the window instead
  of against its top edge.
- Markdown mode no longer costs memory and frame time proportional to a whole oversized block:
  a fresh open streams the parse back in 4 MiB windows instead of copying the whole file into one
  `String` first; a run of verbatim text split across parser events (a long fenced code block,
  one source-map span per line before) now merges into one span per unbroken run instead of one
  per line; the active block's raw source, or a rendered block's line list, above a size
  threshold is drawn as a window of segments/lines near the viewport instead of the whole block,
  with the rest reserved as plain height so scrolling and the scrollbar stay correct; and an
  off-screen block's parsed content is dropped and re-derived on demand when it scrolls back into
  view, so a well-structured multi-megabyte document's memory stays close to what is on screen
  instead of growing with everything that was ever visible. A 15 MiB Markdown file shaped like a
  giant fenced code block, one no-blank-line paragraph, or one unwrapped line - which used to risk
  gigabytes of memory and multi-second, unresponsive frames on open - now peaks at 300-480 MB with
  no frame over 16.7 ms opening it.
- Plain-text mode: any file that is not Markdown by extension (`.md`, `.markdown`, `.mdown`,
  `.mkd`, `.mkdn`, `.mdx`; anything else) opens as literal text, syntax hidden nowhere - `#`, `*`
  and the rest stay exactly what you typed. `Ctrl+Shift+M` toggles the current document between
  plain and Markdown, keeping its text and undo history; toggling to Markdown is refused, with a
  notice, above 16 MiB (a full parse at that size risks a visible stall), and a Markdown file that
  large opens as plain text automatically with the same notice.
- Large and unusual files no longer risk crashing or freezing Tachyon. Files are streamed in from
  disk in 1 MiB chunks instead of read into one `String` first, so opening a huge file no longer
  doubles its peak memory; invalid UTF-8 is replaced with U+FFFD instead of failing to open
  (Save / Save As then asks "Save Anyway" or "Cancel" first, since saving would replace the
  original bytes for good), and files over 2 GiB are refused outright with a message rather than
  risking exhausting memory. A single pathologically long line (no `\n` for a long stretch, as in
  some logs and single-line minified files) is split into ≤ 8 KiB display-only chunks so it never
  costs a full layout at once; the caret still moves through it, with arrow keys, exactly as if it
  were one continuous line. A document over 64 MiB is backed up (hot exit) only on quit or close,
  not after every pause in typing, and both backups and saves build the text to write off the UI
  thread from a cloned snapshot of the buffer. Find on a document over 5 MiB runs on the
  background executor instead of the keystroke's frame, showing "searching…" until it lands.

- The app icon (tray, windows, taskbar, executable, Linux launcher) is the new Tachyon mark; the
  raster icons use the simplified mark (the same art as the website's favicon) at 16–32 px. `cargo xtask icons`
  regenerates the icon from `assets/brand/`.
- Windows: `tachyon.exe` carries its icon and version information (Explorer, Task Manager,
  pinned taskbar buttons).
- `tachyon --desktop-entry on|off` (Linux) adds Tachyon to the application launcher and "Open
  with" menus, with its icon, or removes it.
- `cargo xtask dist` packs a release archive: the binary with the README, changelog and licenses
  (`.zip` on Windows, `.tar.gz` elsewhere).
- Pushing a `vX.Y.Z` tag runs `.github/workflows/release.yml`: it checks the tag against the
  workspace version, builds `cargo xtask dist` on Windows, Linux and macOS, signs `tachyon.exe`
  with Azure Trusted Signing before packing it, and publishes a GitHub Release with the three
  archives, a `SHA256SUMS.txt`, and notes from the matching changelog section. `workflow_dispatch`
  runs the same build as a dry run that uploads the archives as workflow artifacts without
  creating a release; signing is skipped with a warning when the Azure secrets are not configured.
- Windows: a signed MSIX installer (`cargo xtask msix`) and a `Tachyon.appinstaller` published
  with each GitHub Release, so `Add-AppxPackage -AppInstallerFile` (or just opening the
  `.appinstaller`) installs Tachyon and checks for updates on every launch. The package registers
  an App Execution Alias (`tachyon` from any terminal), `.md`/`.markdown` and (as a separate
  `plaintext` association, since plain-text mode opens them too) `.txt`/`.text`/`.log` file
  associations, and
  disables MSIX's write virtualization so settings, backups and autostart use the same real
  locations as the `.zip` build; `--autostart on` targets the execution alias instead of the
  versioned install path when run from an MSIX install, so it survives updates. The release
  workflow signs and verifies the MSIX the same way as `tachyon.exe`.
- Versioning: the MSIX version is now `X.Y.Z.B`, with stable releases keeping `B = 0` and a new
  nightly channel ([`.github/workflows/nightly.yml`](.github/workflows/nightly.yml)) using its
  own always-increasing build number instead, so every merge to `main` produces a signed MSIX
  strictly newer than the last nightly and the current stable release; an installed nightly picks
  it up automatically ([ADR 0007](docs/adr/0007-versions-and-release-channels.md)).
- Local images are shown in rendered text (paths relative to the document, absolute or `file:`);
  remote images still show their alt text.
- Settings (`Ctrl+,` opens `settings.toml`): theme (system, dark or light), zoom of new windows,
  hot exit on or off, and whether the rotating tip (below) shows. Saving the file applies the
  theme and the tip setting to open windows.
- A faint "Pro Tip" line (`tips = true`, on by default) behind the document, near the bottom of
  the window: one tip per window, naming a real bound key (`Ctrl+Shift+P` opens the command
  palette, `Ctrl+Shift+M` switches Markdown and plain text, `Escape` leaves editing, `Ctrl+R`
  opens a recent file, `Ctrl+F` finds text, `Ctrl+Shift+O` jumps to a heading) or `Ctrl+click`
  to open a link, rotating through the list as windows open. It sits behind the document (typed
  text paints over it) and never captures clicks or becomes selectable.
- Open recent (`Ctrl+R`): pick one of the last 30 files you opened or saved; type to filter by
  name or folder.
- Recent files reach two OS-native surfaces, not just `Open recent`: on Windows, right-clicking
  the taskbar or Start icon shows a "Recent" jump-list category (newest first, up to 10) and a
  "New window" task; on Linux and BSD, opened and saved files are added to the freedesktop
  recently-used list (`~/.local/share/recently-used.xbel`), which GTK and Qt file choosers read
  as their own "Recent" list. Both update off the UI thread whenever `Open recent`'s own list
  changes (open, save, or a backup restored). The portable `.exe` sets an explicit
  AppUserModelID (`DailenG.Tachyon`) so the jump list attaches to the right taskbar icon; an
  MSIX install already has one from its package identity.
- Files changed by another program reload when you return to the window, unless you have unsaved
  changes; saving over such a change asks first.
- Copy as HTML (`Ctrl+Shift+C`): the selection, or the whole document, rendered as HTML. On
  Windows it is pasted as formatted text in Word, Outlook, Teams and browsers (plain-text targets
  get the Markdown); on Linux and macOS the HTML source is copied as text.
- Hot exit: Quit no longer asks about unsaved changes. Unsaved documents (scratch text and edited
  files) are backed up as you type and reopen, still unsaved, at the next start. Closing a single
  window still asks.
- Syntax highlighting in fenced code blocks (Rust, Python, JavaScript/TypeScript, C-family,
  Go, Java, C#, shells, PowerShell, SQL, JSON, TOML, YAML), in both themes, also while editing.
- Go to heading (`Ctrl+Shift+O`): type to filter the document's headings, `Enter` or a click
  jumps.
- Lists continue on `Enter` with the next bullet, number or an unchecked task box; `Enter` on an
  empty item moves it up a level or ends the list. `Tab` / `Shift+Tab` nest and un-nest list
  items (all the selected ones), renumbering ordered lists.
- Block-swap Markdown editor: the block holding the caret shows and edits its raw Markdown, every
  other block is rendered (headings, emphasis, code, links, lists, task lists, quotes, tables,
  rules, math). Files and the clipboard (`--paste`) open in it; files are read and parsed off the
  UI thread.
- Editing: arrows, word and line movement, selection (keyboard and mouse), copy/cut/paste,
  undo/redo, IME composition.
- In lists, quotes and footnotes only the item or paragraph under the caret switches to raw
  Markdown; the rest stays rendered.
- The view follows the caret's line, so typing in a long code block keeps the scroll position; it
  also stays at the caret after a long paste and jumps with `Ctrl+End` in long documents.
- `TACHYON_FRAME_LOG=<path>`: per-frame timing log (busy and render time, work by kind, key to
  paint latency) for measurements.
- Frame-time overlay, toggled with `Ctrl+Alt+F`: UI-thread time per frame, including edits,
  pastes and applied parse results that run back to back with it.
- Incremental Markdown parsing: keystrokes reparse only the affected blocks; large pastes are
  parsed in the background in 128 KiB chunks, starting at the caret, so the visible text is
  formatted first. Large pastes are also prepared off the UI thread, so a 5 MB paste no longer
  holds up a frame. Only blocks whose reference links now resolve differently are reparsed when
  definitions change.
- Save (`Ctrl+S`) and Save As (`Ctrl+Shift+S`): atomic writes that keep the file's line endings
  and permissions; the title shows unsaved changes. Closing a window or quitting with unsaved
  changes asks first. On Linux the prompt works from the keyboard (Tab/arrows, Enter, Escape).
- Single-instance handoff: a second launch forwards its files to the running instance and exits
  (named pipe on Windows, Unix socket on Linux/macOS). `-n` / `--new-instance` opts out.
- Resident mode: the instance keeps running after its last window closes so later launches open in
  about 30 ms. Default on Windows (`--no-resident` opts out), opt-in elsewhere (`--resident`).
  `--background` starts it without a window, `--autostart on|off` does that at login,
  `--status` and `--quit` report on and end it; `Ctrl+Q` quits for real. On Windows
  a resident instance keeps a hidden window ready, shown without the open animation, so a launch
  draws it within about 5 ms of the resident instance receiving it (about 23 ms from starting the
  launching process).
  `cargo xtask bench-startup --warm` measures such launches (`--gap-ms` spaces them).
- `--startup-report` and `cargo xtask bench-startup` for measuring launch-to-first-frame latency
  against the 50 ms budget.
- `Ctrl+Q` / `Cmd+Q` quits, `Ctrl+W` / `Cmd+W` closes the window.
- An app icon, and on Windows a tray icon while Tachyon runs resident: click it for a new window;
  its menu has "New window" and "Quit Tachyon".
- `Ctrl+click` (`Cmd+click` on macOS) on a link opens it: web and mail links in the browser or
  mail client, links to Markdown and text files in a Tachyon window. Other links are ignored.
- Bare `http://` and `https://` URLs in text are shown and followed as links, as on GitHub.
- Zoom: `Ctrl+=` / `Ctrl+-` step from 50 % to 300 %, `Ctrl+0` resets. Text, indents and
  spacing scale together; zoom is per window.
- A light theme. The theme follows the system appearance, including changes while running; on
  Linux the first frame is already in the right theme (Tachyon asks the desktop portal at
  start-up instead of waiting for GPUI to).
- Find (`Ctrl+F`): typed text goes to the find bar, matches are highlighted in rendered and raw
  text, `Enter` / `Shift+Enter` (`F3` / `Shift+F3`) step through them, `Escape` closes. Lowercase
  queries ignore case. A selection on one line becomes the query. Replace (`Ctrl+H`): `Tab`
  switches to the replacement, `Enter` replaces the selected match, `Ctrl+Enter` replaces all
  (one undo step).
- `Ctrl+N` opens a new window, `Ctrl+O` opens files (each in its own window), and files dropped
  onto a window open too. `Page Up` / `Page Down` move by a screen (`Shift` selects).
- File paths given on the command line are made absolute before loading.

### Changed

- Clicking below the last block now puts the caret at the document's end instead of leaving it
  wherever it was; clicking beside or between blocks (margins, window gutters, gaps) now goes to
  the nearest block, at the position closest to the click, instead of doing nothing. `Escape`,
  when no find bar, picker or prompt is open, now leaves edit mode: every block renders (the
  active block's own raw view returns to rendered) and the caret stops painting, though it keeps
  its offset; the next click, keystroke, caret movement or edit resumes editing right there.
  `Escape` also collapses a selection to a caret. Plain text has no raw/rendered distinction, so
  `Escape` does nothing there.

- New light and dark palettes from the design direction: navy-tinted surfaces and deep-navy text,
  one brand-blue accent, and syntax colors that all meet 4.5:1 contrast (muted text and code
  comments were below it on the editing card and code backgrounds).
- Find matches are underlined, and the current match has a thicker underline and a stronger fill
  (it used to look like a plain selection). The editing card, find bar, pickers, prompt and task
  boxes have visible 1 px control borders; the selected picker row is solid accent. The find bar,
  pickers and prompt fit windows down to 480 × 360, and the Linux prompt no longer dims the
  document behind a translucent backdrop.
- The find, replace and picker fields have a 1 px border that turns accent on the field receiving
  typing, and a painted caret (the caret character showed color fringes on Windows). While the
  find bar or a picker takes typing, the document caret is hidden, so only one caret shows.
- The find bar no longer covers the match it points at: revealing a match keeps it below the bar,
  and at the top of the document the text moves down under an open bar.
- Windows: the native title bar follows Tachyon's theme (the `theme` setting, or the system
  appearance with `theme = "system"`) instead of the system dark-mode setting; it was dark above a
  light document.

### Fixed

- A new window now fits on small or scaled screens. It used to open at 1000 px regardless, so at
  1080p with 125 % scaling its title bar started above the screen and its bottom edge went under
  the taskbar. It now shrinks so the window, frame included, fits the work area.
- The MSIX package now includes its resource index (`resources.pri`). Without it, the Windows
  taskbar ignored the small icon sizes and showed the large-icon art on an accent-colored square.
- Typing into the active block of a Markdown file shaped like one giant fenced code block or one
  no-blank-line paragraph (many megabytes, no blank line anywhere to split it) no longer costs
  20-61 ms on the keystroke's frame. `Document::stale_block` no longer copies and rescans the
  whole stale block on every keystroke to look for a new pre-segmenter boundary: a block that
  large already had none before the edit (ADR 0005's segmenter invariant), so which of "definitely
  a fence" (no boundary is ever possible) or "definitely not" (any new boundary can only appear
  near the edit) it is is told from its own first line, and only a small window around the edit is
  rescanned either way - and that rescan itself now walks the rope's own chunks instead of copying
  the range into a `String` first. `Editor::render_raw` also splits an oversized active block into
  ~4 KiB segments instead of ~16 KiB ones, so re-shaping the one segment a keystroke touches stays
  cheap regardless of the block's own size. Measured (Linux, release, a 15 MiB single-block file,
  40 keystrokes at 60 ms each): worst frame at the middle 28.7 ms → 15.8 ms (fenced) and
  49.2 ms → 9.4 ms (paragraph); at the end of the file 61.0 ms → 13.5 ms (fenced) and
  41.4 ms → 8.7 ms (paragraph); no frame over budget after the fix, versus most frames over it
  before. Normal-file typing, a 5 MB paste and `cargo bench -p tachyon-doc`'s keystroke p99 are
  unaffected.
- A large paste's streamed background parse could invent a footnote: the presegmenter that picks
  provisional chunk boundaries tracked fenced code but not `<div>`-style HTML blocks, so a fence
  marker swallowed as literal HTML content could desync its notion of "inside a fence" from the
  real parser, and a later boundary it proposed as safe (after what looked like a blank line
  outside any fence) could land inside a fence that was genuinely still open. A window starting
  there then read a `[^label]: text`-shaped line of code as a real footnote definition and
  resolved a `[^label]` reference further down the same window against it - unlike the equivalent
  bug already fixed for link reference definitions, nothing rechecked the reference once the
  window's start was reparsed correctly, because the document-wide footnote set it depends on
  never actually changed (the phantom definition never left that one mis-windowed parse). The
  presegmenter now recognizes an open HTML block exactly like an open fence and never proposes a
  cut inside either; typing into a huge single block that opens with an HTML tag (the same shape
  the keystroke-cost fix above targets) now always rescans the whole block rather than risking
  the same misread through that fix's bounded-window shortcut, which does not hold for a
  construct that, unlike a fence, ends at the next blank line.
- Table grid lines are 1 px: neighboring cells drew two lines side by side (2 px at 100 %, and
  visibly heavier than card and field borders at 150 %).
- Windows: the tray icon's context menu ("New window", "Quit Tachyon") now follows Tachyon's
  resolved theme instead of always rendering light, matching the native title bar
  (`set_popup_menu_dark`; an undocumented `uxtheme.dll` mode switch, Windows 10 1903+, the same one
  Windows Terminal and Notepad++ use, since `TrackPopupMenuEx` has no documented dark-mode option).
- Typing right after pasting a large text no longer stalls a frame: the typed text is queued and
  inserted right after the paste lands, instead of the whole paste being inserted on the
  keystroke's frame (25-72 ms for 5 MB).
- The last step of a large paste's background parse no longer costs a frame: the document-wide
  link and footnote table is rebuilt on the parse thread (it took up to 17 ms on the UI thread for
  a 5 MB paste on Windows).
- Windows: pasting a large text and typing right away could crash Tachyon a few seconds later.
  The clipboard is now read once per paste, on one thread; a key typed before the background read
  finishes waits for that read instead of reading the clipboard again.
- The in-window prompt (Linux) ignored the `theme` setting and followed the system appearance.
- A large paste could keep a stray link: while its parse streamed in, a window that started
  inside a fenced code block read a line of code as a link definition, and a `[label]` further
  down kept linking to it after the code was parsed correctly.
- Windows: `Ctrl+V` no longer stalls the window while the clipboard is read (≈ 12 ms for 5 MB);
  the text is read on a background thread.
- Linux: bold and italic text rendered in the regular face unless IBM Plex Sans was installed.
  GPUI asks for that family and its fallback fonts come in the regular face only; Tachyon now
  picks the first installed family from a list (Noto Sans, Ubuntu, Cantarell, DejaVu Sans, ...).
- Large pastes no longer stall the window: a 5 MB paste now costs a few milliseconds on the UI
  thread before and after its background parse (it was hundreds).
- Editing a line after a paragraph-continuation line could leave a block rendered differently
  from a full reparse (look-behind now reaches the previous blank line).
- Exit with an error instead of hanging when no display server is available on Linux.
- Plain-text mode: undoing or redoing more than one change in a single undo group (for example,
  a burst of typed keystrokes, or "Replace All") no longer costs time proportional to the whole
  document. Each change in the group is now re-chunked against the buffer state it individually
  produced, the same as typing, instead of the whole group being applied first and every change
  in it separately triggering a re-chunk of everything from the edit to the end of the document.
- Plain-text mode: any edit that changed the line count by an amount that is not a multiple of
  256 (pressing `Enter`, pasting or deleting lines) re-chunked and re-rendered the entire rest of
  the document, not just the edited part (487 ms for one `Enter` near the top of a 1,000,000-line
  log). Chunk boundaries no longer have to match a from-scratch chunking of the whole document;
  an edit now re-chunks only the block(s) it touched, splitting one that grew past the maximum
  and merging one that fell under the minimum with its next neighbor, so the cost and the number
  of blocks touched no longer depend on the document's size.
- Replace All on a document large enough for background find (over 5 MiB) silently replaced only
  the first 10,000 matches - the display highlight cap - with no notice, instead of every match
  (up to ~530,000 on a 200 MB log, or 2.7 million on a 1 GB one). It now scans and replaces every
  match, off the UI thread, as one undo step; the find bar shows "replacing…" while it runs and
  "Replaced <count>" once it lands.
- Forwarded launches are acknowledged by the running instance; a launch is no longer lost when the
  secondary process exits before the primary has read it (seen as a flaky test on Windows CI), and
  a secondary whose primary does not reply starts standalone.
