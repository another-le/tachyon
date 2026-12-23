//! Document export: styled HTML, plain (unstyled) HTML, PDF, and PNG image.
//! HTML exports write directly in pure Rust; PDF and PNG render a temporary styled HTML file
//! off the UI thread through the system's headless Edge/Chrome (`tachyon_platform`), keeping
//! the binary small and startup untouched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{Context, Window};

use crate::editor::{Editor, Export};
use crate::picker::{Item, Pick, Picker};

/// Supported document export formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportFormat {
    Pdf,
    HtmlStyled,
    HtmlPlain,
    Png,
}

impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            ExportFormat::Pdf => "pdf",
            ExportFormat::HtmlStyled | ExportFormat::HtmlPlain => "html",
            ExportFormat::Png => "png",
        }
    }

    fn label(self) -> &'static str {
        match self {
            ExportFormat::Pdf => "PDF",
            ExportFormat::HtmlStyled => "HTML",
            ExportFormat::HtmlPlain => "HTML (无样式)",
            ExportFormat::Png => "PNG",
        }
    }
}

/// Extra context passed into export rendering off the UI thread.
#[derive(Clone, Default)]
pub(crate) struct ExportContext {
    pub(crate) source_dir: Option<PathBuf>,
    pub(crate) math: Option<fn(&str, bool) -> Result<String, String>>,
    pub(crate) mermaid: Option<fn(&str, bool) -> Result<String, String>>,
}

/// Clean print- and screen-friendly stylesheet embedded in styled HTML, PDF, and PNG exports.
const EXPORT_CSS: &str = r#"
:root { color-scheme: light; }
* { box-sizing: border-box; }
body {
  margin: 0 auto;
  max-width: 820px;
  padding: 36px 40px;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Microsoft YaHei", "PingFang SC", sans-serif;
  font-size: 16px;
  line-height: 1.7;
  color: #1f2328;
  background: #ffffff;
  word-wrap: break-word;
}
h1, h2, h3, h4, h5, h6 { margin: 1.4em 0 0.6em; font-weight: 600; line-height: 1.3; }
h1 { font-size: 2em; padding-bottom: 0.25em; border-bottom: 1px solid #d0d7de; }
h2 { font-size: 1.5em; padding-bottom: 0.2em; border-bottom: 1px solid #eaeef2; }
h3 { font-size: 1.25em; }
p, ul, ol, blockquote, pre, table { margin: 0 0 1em; }
ul, ol { padding-left: 1.8em; }
li + li { margin-top: 0.25em; }
a { color: #0969da; text-decoration: none; }
a:hover { text-decoration: underline; }
code {
  font-family: "Cascadia Code", "JetBrains Mono", Consolas, Menlo, monospace;
  font-size: 0.9em;
  background: #f6f8fa;
  padding: 0.15em 0.35em;
  border-radius: 4px;
}
pre {
  background: #f6f8fa;
  padding: 14px 16px;
  border-radius: 6px;
  overflow-x: auto;
  line-height: 1.5;
}
pre code { background: none; padding: 0; font-size: 0.88em; }
mark { background: #fef08a; color: inherit; padding: 0 0.15em; border-radius: 2px; }
blockquote {
  margin-left: 0;
  padding: 0.2em 1em;
  color: #57606a;
  border-left: 3px solid #d0d7de;
}
table { border-collapse: collapse; width: 100%; }
th, td { border: 1px solid #d0d7de; padding: 8px 12px; text-align: left; }
th { background: #f6f8fa; font-weight: 600; }
hr { border: 0; border-top: 1px solid #d0d7de; margin: 1.5em 0; }
img { max-width: 100%; height: auto; }
.toc {
  background: #f6f8fa;
  border: 1px solid #d0d7de;
  border-radius: 6px;
  padding: 14px 18px;
  margin-bottom: 1.5em;
}
.toc-title { font-weight: 600; margin-bottom: 0.5em; font-size: 0.95em; color: #57606a; }
.toc ul { list-style: none; margin: 0; padding-left: 0; }
.toc li { margin: 0.22em 0; }
.toc li.toc-l2 { padding-left: 1.1em; }
.toc li.toc-l3 { padding-left: 2.2em; }
.toc li.toc-l4 { padding-left: 3.3em; }
.toc li.toc-l5 { padding-left: 4.4em; }
.toc li.toc-l6 { padding-left: 5.5em; }
.math-display { text-align: center; margin: 1em 0; overflow-x: auto; }
.math-display svg { max-width: 100%; height: auto; }
.math-inline svg { display: inline-block; vertical-align: middle; }
.mermaid-diagram { text-align: center; margin: 1em 0; overflow-x: auto; }
.mermaid-diagram svg { max-width: 100%; height: auto; }
@media print {
  body { max-width: none; padding: 0; }
  pre, blockquote, table { page-break-inside: avoid; }
}
"#;

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Strips inline HTML tags (`<code>`, `<strong>`, etc.) to extract plain heading text for TOC.
fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Injects `id="toc-N"` anchors onto `<h1>`..`<h6>` tags in `body` and prepends a `<nav class="toc">`
/// table of contents when at least one heading is present.
pub(crate) fn add_toc_and_heading_ids(body: &str) -> String {
    let mut anchored = String::with_capacity(body.len() + 128);
    let mut entries: Vec<(u8, usize, String)> = Vec::new();
    let bytes = body.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        if bytes[pos] == b'<'
            && pos + 3 < bytes.len()
            && bytes[pos + 1] == b'h'
            && (b'1'..=b'6').contains(&bytes[pos + 2])
            && bytes[pos + 3] == b'>'
        {
            let level = bytes[pos + 2] - b'0';
            let close_tag = format!("</h{level}>");
            if let Some(rel_end) = body[pos + 4..].find(&close_tag) {
                let inner = &body[pos + 4..pos + 4 + rel_end];
                let id_num = entries.len() + 1;
                let text = strip_html_tags(inner).trim().to_owned();
                if !text.is_empty() {
                    entries.push((level, id_num, text));
                }
                anchored.push_str(&format!("<h{level} id=\"toc-{id_num}\">{inner}{close_tag}"));
                pos = pos + 4 + rel_end + close_tag.len();
                continue;
            }
        }
        let Some(ch) = body[pos..].chars().next() else { break };
        anchored.push(ch);
        pos += ch.len_utf8();
    }
    if entries.is_empty() {
        return anchored;
    }
    let min_level = entries.iter().map(|&(l, _, _)| l).min().unwrap_or(1);
    let mut toc = String::from("<nav class=\"toc\">\n<div class=\"toc-title\">目录</div>\n<ul>\n");
    for (level, id_num, text) in entries {
        let depth = (level.saturating_sub(min_level) + 1).min(6);
        toc.push_str(&format!(
            "<li class=\"toc-l{depth}\"><a href=\"#toc-{id_num}\">{text}</a></li>\n"
        ));
    }
    toc.push_str("</ul>\n</nav>\n");
    toc.push_str(&anchored);
    toc
}

/// Strips a leading YAML frontmatter block (`---\n...\n---`) so exports do not render raw keys.
pub(crate) fn strip_frontmatter(markdown: &str) -> &str {
    let rest = if let Some(r) = markdown.strip_prefix("---\r\n") {
        r
    } else if let Some(r) = markdown.strip_prefix("---\n") {
        r
    } else {
        return markdown;
    };
    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        offset += line.len();
        if trimmed == "---" || trimmed == "..." {
            return &rest[offset..];
        }
    }
    markdown
}

/// Builds a `<base href="file:///.../">` tag so relative local images resolve from temp HTML.
pub(crate) fn base_href_tag(source_dir: &Path) -> String {
    let raw = source_dir.to_string_lossy().replace('\\', "/");
    let mut encoded = String::with_capacity(raw.len() + 16);
    encoded.push_str("file://");
    if !raw.starts_with('/') {
        encoded.push('/');
    }
    for ch in raw.chars() {
        match ch {
            ' ' => encoded.push_str("%20"),
            '%' => encoded.push_str("%25"),
            '#' => encoded.push_str("%23"),
            '?' => encoded.push_str("%3F"),
            '"' => encoded.push_str("%22"),
            '<' => encoded.push_str("%3C"),
            '>' => encoded.push_str("%3E"),
            _ => encoded.push(ch),
        }
    }
    if !encoded.ends_with('/') {
        encoded.push('/');
    }
    format!("<base href=\"{encoded}\">\n")
}

/// Extracts Mermaid code blocks and LaTeX math into placeholders rendered as inline `<svg>` after
/// `tachyon_md::to_html`, keeping code blocks and inline code untouched.
fn render_markdown_with_context(markdown: &str, ctx: &ExportContext) -> String {
    let body_md = strip_frontmatter(markdown);
    if ctx.math.is_none() && ctx.mermaid.is_none() {
        return tachyon_md::to_html(body_md);
    }
    let mut placeholders: Vec<(String, String)> = Vec::new();
    let mut rewritten = String::with_capacity(body_md.len());
    let mut push_slot = |html_frag: String| -> String {
        let token = format!("TACHYONEXPORTPLACEHOLDER{}END", placeholders.len());
        placeholders.push((token.clone(), html_frag));
        token
    };

    let lines: Vec<&str> = body_md.split_inclusive('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        let fence_char = trimmed.as_bytes().first().copied();
        if matches!(fence_char, Some(b'`' | b'~')) {
            let fc = fence_char.unwrap_or(b'`') as char;
            let fence_len = trimmed.bytes().take_while(|&b| b == fc as u8).count();
            if fence_len >= 3 {
                let info = trimmed[fence_len..].trim();
                let is_mermaid = info
                    .split_whitespace()
                    .next()
                    .is_some_and(|l| l.eq_ignore_ascii_case("mermaid"));
                let mut end_i = i + 1;
                let mut code = String::new();
                while end_i < lines.len() {
                    let t = lines[end_i].trim_start();
                    let cl = t.bytes().take_while(|&b| b == fc as u8).count();
                    if cl >= fence_len && t[cl..].trim().is_empty() {
                        break;
                    }
                    code.push_str(lines[end_i]);
                    end_i += 1;
                }
                if is_mermaid
                    && end_i < lines.len()
                    && let Some(render_mermaid) = ctx.mermaid
                    && let Ok(svg) = render_mermaid(&code, false)
                {
                    let tok = push_slot(format!("<div class=\"mermaid-diagram\">{svg}</div>"));
                    rewritten.push_str(&tok);
                    rewritten.push('\n');
                    i = end_i + 1;
                    continue;
                }
                for l in &lines[i..=(end_i.min(lines.len() - 1))] {
                    rewritten.push_str(l);
                }
                i = end_i + 1;
                continue;
            }
        }
        // Standalone multi-line `$$ ... $$` display math block.
        if trimmed.trim() == "$$" && ctx.math.is_some() {
            let mut end_i = i + 1;
            let mut latex = String::new();
            while end_i < lines.len() && lines[end_i].trim() != "$$" {
                latex.push_str(lines[end_i]);
                end_i += 1;
            }
            if end_i < lines.len() && !latex.trim().is_empty() {
                let html = render_math_export(latex.trim(), true, ctx.math);
                let tok = push_slot(html);
                rewritten.push_str(&tok);
                rewritten.push('\n');
                i = end_i + 1;
                continue;
            }
        }
        // Inline `$...$` / single-line `$$...$$` outside backtick code spans.
        rewritten.push_str(&replace_inline_math_line(line, ctx.math, &mut push_slot));
        i += 1;
    }

    let mut html = tachyon_md::to_html(&rewritten);
    for (token, frag) in placeholders {
        let wrapped = format!("<p>{token}</p>");
        if html.contains(&wrapped) && frag.starts_with("<div ") {
            html = html.replace(&wrapped, &frag);
        } else {
            html = html.replace(&token, &frag);
        }
    }
    html
}

fn render_math_export(
    latex: &str,
    display: bool,
    renderer: Option<fn(&str, bool) -> Result<String, String>>,
) -> String {
    if let Some(render) = renderer
        && let Ok(svg) = render(latex, false)
    {
        return if display {
            format!("<div class=\"math-display\">{svg}</div>")
        } else {
            format!("<span class=\"math-inline\">{svg}</span>")
        };
    }
    let fallback = escape_html(&crate::math::format_inline_latex(latex));
    if display {
        format!("<div class=\"math-display\">{fallback}</div>")
    } else {
        format!("<span class=\"math-inline\">{fallback}</span>")
    }
}

fn replace_inline_math_line(
    line: &str,
    renderer: Option<fn(&str, bool) -> Result<String, String>>,
    push_slot: &mut impl FnMut(String) -> String,
) -> String {
    if !line.contains('$') || renderer.is_none() {
        return line.to_owned();
    }
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    while i < len {
        // Skip inline backtick code spans.
        if bytes[i] == b'`' {
            let start = i;
            let ticks = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let mut j = i + ticks;
            let mut found = None;
            while j < len {
                if bytes[j] == b'`' {
                    let cl = bytes[j..].iter().take_while(|&&b| b == b'`').count();
                    if cl == ticks {
                        found = Some(j + cl);
                        break;
                    }
                    j += cl;
                } else {
                    j += 1;
                }
            }
            let end = found.unwrap_or(len);
            out.push_str(&line[start..end]);
            i = end;
            continue;
        }
        if bytes[i] == b'\\' && i + 1 < len && bytes[i + 1] == b'$' {
            out.push_str("\\$");
            i += 2;
            continue;
        }
        if bytes[i] == b'$' {
            let display = i + 1 < len && bytes[i + 1] == b'$';
            let d = if display { 2 } else { 1 };
            let inner_start = i + d;
            let mut j = inner_start;
            let mut found = None;
            while j + d <= len {
                if bytes[j] == b'\\' && j + 1 < len {
                    j += 2;
                    continue;
                }
                if bytes[j] == b'$' && (!display || (j + 1 < len && bytes[j + 1] == b'$')) {
                    let inner = &line[inner_start..j];
                    let ok = if display {
                        !inner.trim().is_empty()
                    } else {
                        !inner.is_empty()
                            && !inner.starts_with(char::is_whitespace)
                            && !inner.ends_with(char::is_whitespace)
                            && !inner.contains('\n')
                    };
                    if ok {
                        found = Some(j);
                        break;
                    }
                }
                j += 1;
            }
            if let Some(close) = found {
                let inner = line[inner_start..close].trim();
                let frag = render_math_export(inner, display, renderer);
                out.push_str(&push_slot(frag));
                i = close + d;
                continue;
            }
        }
        let Some(ch) = line[i..].chars().next() else { break };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Builds a standalone UTF-8 HTML document with clean typography and print CSS.
pub(crate) fn build_styled_html(title: &str, markdown: &str, include_toc: bool) -> String {
    build_styled_html_with_context(title, markdown, include_toc, &ExportContext::default())
}

/// Builds a standalone UTF-8 HTML document using document base path, math, and Mermaid renderers.
pub(crate) fn build_styled_html_with_context(
    title: &str,
    markdown: &str,
    include_toc: bool,
    ctx: &ExportContext,
) -> String {
    let raw_body = render_markdown_with_context(markdown, ctx);
    let body = if include_toc { add_toc_and_heading_ids(&raw_body) } else { raw_body };
    let title = escape_html(title);
    let base = ctx.source_dir.as_deref().map(base_href_tag).unwrap_or_default();
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         {base}<title>{title}</title>\n<style>{EXPORT_CSS}</style>\n</head>\n\
         <body>\n{body}</body>\n</html>\n"
    )
}

/// Builds a minimal semantic UTF-8 HTML document with no embedded stylesheet.
pub(crate) fn build_plain_html(title: &str, markdown: &str, include_toc: bool) -> String {
    let raw_body = tachyon_md::to_html(strip_frontmatter(markdown));
    let body = if include_toc { add_toc_and_heading_ids(&raw_body) } else { raw_body };
    let title = escape_html(title);
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>{title}</title>\n</head>\n<body>\n{body}</body>\n</html>\n"
    )
}

fn estimate_png_height(markdown: &str) -> u32 {
    let body = strip_frontmatter(markdown);
    let lines = body.lines().count().max(1) as u32;
    let wrapped_extra = (body.chars().count() as u32) / 42;
    let images = body.matches("![").count() as u32 * 360;
    let math_blocks = (body.matches("$$").count() / 2) as u32 * 90;
    let code_blocks = (body.matches("```").count() / 2) as u32 * 40;
    let tables = body.lines().filter(|l| l.trim_start().starts_with('|')).count() as u32 * 12;
    (480 + (lines + wrapped_extra) * 28 + images + math_blocks + code_blocks + tables)
        .clamp(900, 32000)
}

fn temp_html_path() -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("tachyon-export-{}-{n}.html", std::process::id()))
}

fn perform_export(
    format: ExportFormat,
    title: &str,
    markdown: &str,
    include_toc: bool,
    dest: &Path,
    ctx: &ExportContext,
) -> std::io::Result<()> {
    match format {
        ExportFormat::HtmlStyled => {
            let html = build_styled_html_with_context(title, markdown, include_toc, ctx);
            crate::editor::write_atomically(dest, html.as_bytes())
        }
        ExportFormat::HtmlPlain => {
            let html = build_plain_html(title, markdown, include_toc);
            crate::editor::write_atomically(dest, html.as_bytes())
        }
        ExportFormat::Pdf => {
            let html = build_styled_html_with_context(title, markdown, include_toc, ctx);
            let tmp = temp_html_path();
            std::fs::write(&tmp, html.as_bytes())?;
            let result = tachyon_platform::export_html_to_pdf(&tmp, dest);
            let _ = std::fs::remove_file(&tmp);
            result
        }
        ExportFormat::Png => {
            // PNG image export omits the TOC.
            let html = build_styled_html_with_context(title, markdown, false, ctx);
            let tmp = temp_html_path();
            std::fs::write(&tmp, html.as_bytes())?;
            let height = estimate_png_height(markdown);
            let result = tachyon_platform::export_html_to_png(&tmp, dest, height);
            let _ = std::fs::remove_file(&tmp);
            result
        }
    }
}

impl Editor {
    /// Action handler for `editor::Export`: opens the export format picker.
    pub(crate) fn export_action(&mut self, _: &Export, _: &mut Window, cx: &mut Context<Self>) {
        self.open_export_picker(cx);
    }

    /// Opens the export format picker (PDF, styled HTML, unstyled HTML, PNG image).
    pub(crate) fn open_export_picker(&mut self, cx: &mut Context<Self>) {
        let items = vec![
            Item {
                label: "PDF 文档 (.pdf)".to_owned(),
                detail: Some("文档分享、打印（调用系统 Edge/Chrome 无头导出）".to_owned()),
                indent: 0,
                shortcut: None,
                marked: false,
                pick: Pick::Export(ExportFormat::Pdf),
            },
            Item {
                label: "HTML 网页（带样式）(.html)".to_owned(),
                detail: Some("保留完整排版样式，开箱即用".to_owned()),
                indent: 0,
                shortcut: None,
                marked: false,
                pick: Pick::Export(ExportFormat::HtmlStyled),
            },
            Item {
                label: "HTML 网页（无样式）(.html)".to_owned(),
                detail: Some("纯语义 HTML，方便二次开发".to_owned()),
                indent: 0,
                shortcut: None,
                marked: false,
                pick: Pick::Export(ExportFormat::HtmlPlain),
            },
            Item {
                label: "PNG 图片 (.png)".to_owned(),
                detail: Some("将文章导出为高清图片".to_owned()),
                indent: 0,
                shortcut: None,
                marked: false,
                pick: Pick::Export(ExportFormat::Png),
            },
        ];
        let mut picker = Picker::new("导出文档", "", items, 0);
        picker.export_picker = true;
        self.open_picker(picker, cx);
    }

    /// Prompts for the output path and exports the current document in `format` off the UI thread.
    pub(crate) fn export_as(
        &mut self,
        format: ExportFormat,
        include_toc: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = self
            .file
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let file_stem = self
            .file
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty());
        let stem = file_stem
            .or_else(|| {
                self.first_h1_title().as_deref().and_then(crate::editor::sanitize_filename_stem)
            })
            .unwrap_or_else(|| "untitled".to_owned());
        let suggested = format!("{stem}.{}", format.extension());
        let title = stem;
        let markdown = self.text();
        let export_ctx = ExportContext {
            source_dir: self.file.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf),
            math: cx.try_global::<crate::MathRenderer>().map(|r| r.0),
            mermaid: cx.try_global::<crate::MermaidRenderer>().map(|r| r.0),
        };
        let chosen = cx.prompt_for_new_path(&directory, Some(&suggested));
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            let _ = this.update(cx, |editor, cx| {
                editor.set_notice(format!("正在导出 {}...", format.label()).into(), cx);
            });
            let dest = path.clone();
            let result = executor
                .spawn(async move {
                    perform_export(format, &title, &markdown, include_toc, &dest, &export_ctx)
                })
                .await;
            let _ = this.update(cx, |editor, cx| match result {
                Ok(()) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    let msg: gpui::SharedString = format!("已导出: {name}").into();
                    editor.set_notice(msg.clone(), cx);
                    let timeout = crate::editor::banner_timeout(cx);
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(timeout).await;
                        let _ = this.update(cx, |editor, cx| {
                            if editor.notice.as_ref() == Some(&msg) {
                                editor.notice = None;
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
                Err(error) => {
                    editor.set_notice(format!("导出失败: {error}").into(), cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styled_html_embeds_css_and_escapes_title() {
        let html = build_styled_html("A <B> & C", "# Hello\n\n**bold**\n", false);
        assert!(html.contains("<title>A &lt;B&gt; &amp; C</title>"));
        assert!(html.contains("<style>"));
        assert!(html.contains("<h1>Hello</h1>"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(!html.contains("<nav class=\"toc\">"));
    }

    #[test]
    fn plain_html_has_no_stylesheet() {
        let html = build_plain_html("Doc", "- item\n", false);
        assert!(!html.contains("<style>"));
        assert!(html.contains("<ul>"));
        assert!(html.contains("<li>item</li>"));
    }

    #[test]
    fn toc_option_injects_nav_and_heading_anchors() {
        let html = build_styled_html("Doc", "# Top\n\n## Sub\n\ntext\n", true);
        assert!(html.contains("<nav class=\"toc\">"));
        assert!(html.contains("<a href=\"#toc-1\">Top</a>"));
        assert!(html.contains("<a href=\"#toc-2\">Sub</a>"));
        assert!(html.contains("<h1 id=\"toc-1\">Top</h1>"));
        assert!(html.contains("<h2 id=\"toc-2\">Sub</h2>"));
    }

    #[test]
    fn export_injects_base_href_strips_frontmatter_and_renders_math_and_mermaid() {
        fn fake_math(s: &str, _: bool) -> Result<String, String> {
            Ok(format!("<svg data-math=\"{}\"></svg>", escape_html(s)))
        }
        fn fake_mermaid(s: &str, _: bool) -> Result<String, String> {
            Ok(format!("<svg data-mermaid=\"{}\"></svg>", escape_html(s.trim())))
        }
        let ctx = ExportContext {
            source_dir: Some(PathBuf::from(r"C:\notes\my docs")),
            math: Some(fake_math),
            mermaid: Some(fake_mermaid),
        };
        let md = "---\ntitle: Demo\n---\n\nInline $x^2$ and `keep $y$`\n\n$$\na+b\n$$\n\n\
                  ```mermaid\ngraph LR\n  A-->B\n```\n";
        let html = build_styled_html_with_context("Demo", md, false, &ctx);
        assert!(html.contains("<base href=\"file:///C:/notes/my%20docs/\">"));
        assert!(!html.contains("title: Demo"));
        assert!(html.contains("<span class=\"math-inline\"><svg data-math=\"x^2\"></svg></span>"));
        assert!(html.contains("<code>keep $y$</code>"));
        assert!(html.contains("<div class=\"math-display\"><svg data-math=\"a+b\"></svg></div>"));
        assert!(html.contains("<div class=\"mermaid-diagram\"><svg data-mermaid=\"graph LR"));
    }
}
