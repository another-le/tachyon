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

/// Builds a standalone UTF-8 HTML document with clean typography and print CSS.
pub(crate) fn build_styled_html(title: &str, markdown: &str, include_toc: bool) -> String {
    let raw_body = tachyon_md::to_html(markdown);
    let body = if include_toc { add_toc_and_heading_ids(&raw_body) } else { raw_body };
    let title = escape_html(title);
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{title}</title>\n<style>{EXPORT_CSS}</style>\n</head>\n\
         <body>\n{body}</body>\n</html>\n"
    )
}

/// Builds a minimal semantic UTF-8 HTML document with no embedded stylesheet.
pub(crate) fn build_plain_html(title: &str, markdown: &str, include_toc: bool) -> String {
    let raw_body = tachyon_md::to_html(markdown);
    let body = if include_toc { add_toc_and_heading_ids(&raw_body) } else { raw_body };
    let title = escape_html(title);
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>{title}</title>\n</head>\n<body>\n{body}</body>\n</html>\n"
    )
}

fn estimate_png_height(markdown: &str) -> u32 {
    let lines = markdown.lines().count().max(1) as u32;
    let wrapped_extra = (markdown.chars().count() as u32) / 42;
    (400 + (lines + wrapped_extra) * 28).clamp(900, 16000)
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
) -> std::io::Result<()> {
    match format {
        ExportFormat::HtmlStyled => {
            let html = build_styled_html(title, markdown, include_toc);
            crate::editor::write_atomically(dest, html.as_bytes())
        }
        ExportFormat::HtmlPlain => {
            let html = build_plain_html(title, markdown, include_toc);
            crate::editor::write_atomically(dest, html.as_bytes())
        }
        ExportFormat::Pdf => {
            let html = build_styled_html(title, markdown, include_toc);
            let tmp = temp_html_path();
            std::fs::write(&tmp, html.as_bytes())?;
            let result = tachyon_platform::export_html_to_pdf(&tmp, dest);
            let _ = std::fs::remove_file(&tmp);
            result
        }
        ExportFormat::Png => {
            // PNG image export omits the TOC.
            let html = build_styled_html(title, markdown, false);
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
        let chosen = cx.prompt_for_new_path(&directory, Some(&suggested));
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            let _ = this.update(cx, |editor, cx| {
                editor.set_notice(format!("正在导出 {}...", format.label()).into(), cx);
            });
            let dest = path.clone();
            let result = executor
                .spawn(async move { perform_export(format, &title, &markdown, include_toc, &dest) })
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
}
