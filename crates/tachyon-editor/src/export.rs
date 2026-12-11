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

/// Builds a standalone UTF-8 HTML document with clean typography and print CSS.
pub(crate) fn build_styled_html(title: &str, markdown: &str) -> String {
    let body = tachyon_md::to_html(markdown);
    let title = escape_html(title);
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{title}</title>\n<style>{EXPORT_CSS}</style>\n</head>\n\
         <body>\n{body}</body>\n</html>\n"
    )
}

/// Builds a minimal semantic UTF-8 HTML document with no embedded stylesheet.
pub(crate) fn build_plain_html(title: &str, markdown: &str) -> String {
    let body = tachyon_md::to_html(markdown);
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
    dest: &Path,
) -> std::io::Result<()> {
    match format {
        ExportFormat::HtmlStyled => {
            let html = build_styled_html(title, markdown);
            crate::editor::write_atomically(dest, html.as_bytes())
        }
        ExportFormat::HtmlPlain => {
            let html = build_plain_html(title, markdown);
            crate::editor::write_atomically(dest, html.as_bytes())
        }
        ExportFormat::Pdf => {
            let html = build_styled_html(title, markdown);
            let tmp = temp_html_path();
            std::fs::write(&tmp, html.as_bytes())?;
            let result = tachyon_platform::export_html_to_pdf(&tmp, dest);
            let _ = std::fs::remove_file(&tmp);
            result
        }
        ExportFormat::Png => {
            let html = build_styled_html(title, markdown);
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
        self.open_picker(Picker::new("导出文档", "", items, 0), cx);
    }

    /// Prompts for the output path and exports the current document in `format` off the UI thread.
    pub(crate) fn export_as(
        &mut self,
        format: ExportFormat,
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
        let stem = self
            .file
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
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
                .spawn(async move { perform_export(format, &title, &markdown, &dest) })
                .await;
            let _ = this.update(cx, |editor, cx| match result {
                Ok(()) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    editor.set_notice(format!("已导出: {name}").into(), cx);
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
        let html = build_styled_html("A <B> & C", "# Hello\n\n**bold**\n");
        assert!(html.contains("<title>A &lt;B&gt; &amp; C</title>"));
        assert!(html.contains("<style>"));
        assert!(html.contains("<h1>Hello</h1>"));
        assert!(html.contains("<strong>bold</strong>"));
    }

    #[test]
    fn plain_html_has_no_stylesheet() {
        let html = build_plain_html("Doc", "- item\n");
        assert!(!html.contains("<style>"));
        assert!(html.contains("<ul>"));
        assert!(html.contains("<li>item</li>"));
    }
}
