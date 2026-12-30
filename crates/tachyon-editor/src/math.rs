//! Pure-Rust LaTeX math parser and native GPUI 2D formula renderer.
//!
//! - Inline math (`$...$`) is formatted via [`format_inline_latex`] into crisp Unicode mathematical
//!   notation so it flows and wraps naturally inside text lines.
//! - Display math (`$$...$$`) is parsed into a [`MathNode`] AST and rendered via
//!   [`render_display_math`] as a centered 2D GPUI element tree (stacked fractions, square roots
//!   with overbars, stacked big-operator limits, superscripts/subscripts, matrices/cases/aligned).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, Global, Image, ImageFormat, IntoElement, MouseButton,
    MouseDownEvent, ObjectFit, PathBuilder, Pixels, SharedString, Size, StyledImage as _, canvas,
    div, img, point, prelude::*, px, size,
};

use crate::editor::Editor;
use crate::theme::Theme;

/// Renders LaTeX math source to a self-contained SVG (using `latex-rust` + STIX Two Math).
/// Installed by the application binary; when absent (or while a formula is still rendering /
/// incomplete mid-keystroke), display math falls back to the native GPUI 2D renderer below.
#[derive(Clone, Copy)]
pub struct MathRenderer(pub fn(&str, bool) -> Result<String, String>);

impl Global for MathRenderer {}

const MATH_CACHE_LIMIT: usize = 128;
const MATH_OVERSAMPLE: f32 = 2.;

/// Cached state of one rendered LaTeX SVG formula.
#[derive(Clone)]
pub(crate) enum MathSvg {
    Pending,
    Ready(Arc<Image>, Size<Pixels>),
    Failed,
}

/// Per-window cache of rendered LaTeX SVG formulas keyed by `(source, dark)`.
#[derive(Default)]
pub(crate) struct MathDiagrams {
    entries: HashMap<u64, (MathSvg, u64)>,
    clock: u64,
}

impl MathDiagrams {
    fn make_room(&mut self) {
        if self.entries.len() < MATH_CACHE_LIMIT {
            return;
        }
        let mut stamps: Vec<u64> = self.entries.values().map(|&(_, stamp)| stamp).collect();
        stamps.sort_unstable();
        let cutoff = stamps[self.entries.len() - MATH_CACHE_LIMIT / 2]
            .min(self.clock.saturating_sub(MATH_CACHE_LIMIT as u64));
        self.entries.retain(|_, &mut (_, stamp)| stamp >= cutoff);
    }
}

fn math_key(source: &str, dark: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    dark.hash(&mut hasher);
    hasher.finish()
}

/// Rewrites the `<svg>` root's `width`/`height` (in `pt` or `px`) to `MATH_OVERSAMPLE` times its
/// logical pixel size so GPUI rasterizes it sharply on HiDPI screens while keeping `viewBox` intact.
fn oversample_math_svg(svg: &str) -> Option<(String, Size<Pixels>)> {
    let svg_start = svg.find("<svg")?;
    let root_end = svg_start + svg[svg_start..].find('>')?;
    let root = &svg[svg_start..root_end];
    let attr = |name: &str| -> Option<(std::ops::Range<usize>, f32)> {
        let start = root.find(&format!(" {name}=\""))? + name.len() + 3;
        let len = root[start..].find('"')?;
        let raw = &root[start..start + len];
        let (num_str, scale) = if let Some(s) = raw.strip_suffix("pt") {
            (s, 4.0 / 3.0)
        } else {
            (raw.trim_end_matches("px"), 1.0)
        };
        let value = num_str.parse::<f32>().ok()? * scale;
        (value.is_finite() && value > 0.)
            .then_some((svg_start + start..svg_start + start + len, value))
    };
    let (w_range, w_px) = attr("width")?;
    let (h_range, h_px) = attr("height")?;
    let shown = size(px(w_px), px(h_px));
    let (first, second) = if w_range.start < h_range.start {
        ((w_range, w_px), (h_range, h_px))
    } else {
        ((h_range, h_px), (w_range, w_px))
    };
    let mut out = String::with_capacity(svg.len() + 16);
    out.push_str(&svg[..first.0.start]);
    out.push_str(&(first.1 * MATH_OVERSAMPLE).to_string());
    out.push_str(&svg[first.0.end..second.0.start]);
    out.push_str(&(second.1 * MATH_OVERSAMPLE).to_string());
    out.push_str(&svg[second.0.end..]);
    Some((out, shown))
}

fn render_math_guarded(
    render: fn(&str, bool) -> Result<String, String>,
    source: &str,
    dark: bool,
) -> Option<(String, Size<Pixels>)> {
    std::panic::catch_unwind(|| render(source, dark))
        .ok()
        .and_then(Result::ok)
        .and_then(|svg| oversample_math_svg(&svg))
}

impl Editor {
    /// Returns the cached TeX-rendered SVG for `latex` (stripped of `\tag{...}`), scheduling a
    /// background render on first sight so the UI thread never blocks.
    pub(crate) fn math_svg(&mut self, latex: &str, cx: &mut Context<Self>) -> Option<MathSvg> {
        let render = cx.try_global::<MathRenderer>()?.0;
        let (cleaned, _) = extract_math_tag(latex);
        let source = cleaned.trim();
        let has_cjk = source.lines().any(|line| {
            let bytes = line.as_bytes();
            let mut cut = bytes.len();
            let mut i = 0;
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
            line[..cut].chars().any(|c| c as u32 >= 0x2E80)
        });
        let has_mathjax_ext = source.contains("\\require{")
            || source.contains("\\cancel")
            || source.contains("\\bcancel")
            || source.contains("\\xcancel")
            || source.contains("\\enclose")
            || source.contains("\\verb")
            || source.contains("\\begin{CD}")
            || source.contains("\\xrightarrow")
            || source.contains("\\xleftarrow")
            || source.contains("\\xleftrightarrow")
            || source.contains("\\xRightarrow")
            || source.contains("\\xLeftarrow")
            || source.contains("\\xLeftrightarrow")
            || source.contains("\\xhookrightarrow")
            || source.contains("\\xhookleftarrow")
            || source.contains("\\xmapsto")
            || source.contains("\\xtwoheadrightarrow")
            || source.contains("\\xtwoheadleftarrow")
            || has_array_vbar(source);
        if source.is_empty()
            || has_cjk
            || has_mathjax_ext
            || source.contains("\\color{")
            || source.contains("\\textcolor{")
        {
            // STIX Two Math has no CJK glyphs and `latex-rust` does not support `\color`,
            // MathJax cancel/enclose/verb, or generous spacing around `|` in `array`; let the
            // native 2D GPUI renderer draw these cleanly.
            return None;
        }
        let dark = self.theme.dark;
        let key = math_key(source, dark);
        self.math_diagrams.clock += 1;
        let now = self.math_diagrams.clock;
        if let Some((entry, stamp)) = self.math_diagrams.entries.get_mut(&key) {
            *stamp = now;
            return Some(entry.clone());
        }
        self.math_diagrams.make_room();
        self.math_diagrams.entries.insert(key, (MathSvg::Pending, now));
        let source_owned = source.to_owned();
        cx.spawn(async move |editor, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { render_math_guarded(render, &source_owned, dark) })
                .await;
            let next = match result {
                Some((svg, shown)) => MathSvg::Ready(
                    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())),
                    shown,
                ),
                None => MathSvg::Failed,
            };
            let _ = editor.update(cx, |editor, cx| {
                if let Some((slot, _)) = editor.math_diagrams.entries.get_mut(&key) {
                    *slot = next;
                    editor.list.remeasure();
                    cx.notify();
                }
            });
        })
        .detach();
        Some(MathSvg::Pending)
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct StrikeFlags {
    horiz: bool,
    vert: bool,
    up_diag: bool,
    down_diag: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExtArrowKind {
    Right,
    Left,
    LeftRight,
    DoubleRight,
    DoubleLeft,
    DoubleLeftRight,
    HookRight,
    HookLeft,
    Mapsto,
    TwoHeadRight,
    TwoHeadLeft,
    Equal,
}

impl ExtArrowKind {
    fn unicode_arrow(self) -> &'static str {
        match self {
            Self::Right => "\u{27f6}",
            Self::Left => "\u{27f5}",
            Self::LeftRight => "\u{27f7}",
            Self::DoubleRight => "\u{27f9}",
            Self::DoubleLeft => "\u{27f8}",
            Self::DoubleLeftRight => "\u{27fa}",
            Self::HookRight => "\u{21aa}",
            Self::HookLeft => "\u{21a9}",
            Self::Mapsto => "\u{27fc}",
            Self::TwoHeadRight => "\u{21a0}",
            Self::TwoHeadLeft => "\u{219e}",
            Self::Equal => "=",
        }
    }
}

#[derive(Clone, Debug)]
enum MathNode {
    Ident(String),
    Number(String),
    Op(String),
    Text(String),
    Code(String),
    Space(f32),
    Newline,
    Frac {
        num: Vec<MathNode>,
        den: Vec<MathNode>,
    },
    Binom {
        n: Vec<MathNode>,
        k: Vec<MathNode>,
    },
    Sqrt {
        index: Option<Vec<MathNode>>,
        body: Vec<MathNode>,
    },
    SupSub {
        base: Box<MathNode>,
        sup: Option<Vec<MathNode>>,
        sub: Option<Vec<MathNode>>,
    },
    BigOp {
        sym: &'static str,
        sub: Option<Vec<MathNode>>,
        sup: Option<Vec<MathNode>>,
    },
    Delim {
        left: String,
        right: String,
        body: Vec<MathNode>,
    },
    Accent {
        glyph: &'static str,
        overbar: bool,
        body: Vec<MathNode>,
    },
    Underline(Vec<MathNode>),
    Matrix {
        left: &'static str,
        right: &'static str,
        aligned: bool,
        rows: Vec<Vec<Vec<MathNode>>>,
        col_bars: Vec<usize>,
        row_bars: Vec<usize>,
    },
    Styled {
        bold: bool,
        upright: bool,
        body: Vec<MathNode>,
    },
    Colored(gpui::Hsla, Vec<MathNode>),
    Boxed(Vec<MathNode>),
    Overset {
        top: Vec<MathNode>,
        base: Vec<MathNode>,
    },
    ExtArrow {
        kind: ExtArrowKind,
        top: Vec<MathNode>,
        bottom: Option<Vec<MathNode>>,
    },
    Strike {
        flags: StrikeFlags,
        label: Option<Vec<MathNode>>,
        body: Vec<MathNode>,
    },
}

fn has_array_vbar(source: &str) -> bool {
    let mut rest = source;
    while let Some(idx) = rest.find("\\begin{array}") {
        rest = &rest[idx + 13..];
        let trimmed = rest.trim_start();
        if let Some(after) = trimmed.strip_prefix('{')
            && let Some(close) = after.find('}')
            && after[..close].contains('|')
        {
            return true;
        }
    }
    false
}

/// Formats inline LaTeX (`$...$`) into clean Unicode mathematical text for inline flow.
#[allow(dead_code)]
pub(crate) fn format_inline_latex(src: &str) -> String {
    let nodes = parse_latex(src);
    let mut out = String::with_capacity(src.len());
    render_inline_nodes(&nodes, &mut out);
    if out.is_empty() { src.trim().to_owned() } else { out }
}

fn render_inline_nodes(nodes: &[MathNode], out: &mut String) {
    for node in nodes {
        render_inline_node(node, out);
    }
}

fn render_inline_node(node: &MathNode, out: &mut String) {
    match node {
        MathNode::Ident(s) | MathNode::Number(s) | MathNode::Text(s) | MathNode::Code(s) => {
            out.push_str(s)
        }
        MathNode::Op(s) => {
            if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('(') && !out.ends_with('[')
            {
                out.push(' ');
            }
            out.push_str(s);
            out.push(' ');
        }
        MathNode::Space(em) => {
            if *em >= 0.2 && !out.ends_with(' ') {
                out.push(' ');
            }
        }
        MathNode::Newline => out.push_str("; "),
        MathNode::Binom { n, k } => {
            out.push('(');
            render_inline_nodes(n, out);
            out.push_str(", ");
            render_inline_nodes(k, out);
            out.push(')');
        }
        MathNode::Underline(body) => render_inline_nodes(body, out),
        MathNode::Frac { num, den } => {
            let mut n = String::new();
            let mut d = String::new();
            render_inline_nodes(num, &mut n);
            render_inline_nodes(den, &mut d);
            let n = n.trim();
            let d = d.trim();
            if let Some(vulgar) = vulgar_fraction(n, d) {
                out.push(vulgar);
            } else {
                let wrap_n = n.chars().count() > 1 && n.contains(' ');
                let wrap_d = d.chars().count() > 1 && d.contains(' ');
                if wrap_n {
                    out.push('(');
                    out.push_str(n);
                    out.push(')');
                } else {
                    out.push_str(n);
                }
                out.push('/');
                if wrap_d {
                    out.push('(');
                    out.push_str(d);
                    out.push(')');
                } else {
                    out.push_str(d);
                }
            }
        }
        MathNode::Sqrt { index, body } => {
            if let Some(idx) = index {
                let mut s = String::new();
                render_inline_nodes(idx, &mut s);
                push_superscript(s.trim(), out);
            }
            out.push('\u{221a}');
            let mut b = String::new();
            render_inline_nodes(body, &mut b);
            let b = b.trim();
            if b.chars().count() > 1 {
                out.push('(');
                out.push_str(b);
                out.push(')');
            } else {
                out.push_str(b);
            }
        }
        MathNode::SupSub { base, sup, sub } => {
            render_inline_node(base, out);
            if let Some(sub_nodes) = sub {
                let mut s = String::new();
                render_inline_nodes(sub_nodes, &mut s);
                push_subscript(s.trim(), out);
            }
            if let Some(sup_nodes) = sup {
                let mut s = String::new();
                render_inline_nodes(sup_nodes, &mut s);
                push_superscript(s.trim(), out);
            }
        }
        MathNode::BigOp { sym, sub, sup } => {
            out.push_str(sym);
            if let Some(sub_nodes) = sub {
                let mut s = String::new();
                render_inline_nodes(sub_nodes, &mut s);
                push_subscript(s.trim(), out);
            }
            if let Some(sup_nodes) = sup {
                let mut s = String::new();
                render_inline_nodes(sup_nodes, &mut s);
                push_superscript(s.trim(), out);
            }
        }
        MathNode::Delim { left, right, body } => {
            out.push_str(left);
            render_inline_nodes(body, out);
            out.push_str(right);
        }
        MathNode::Accent { glyph, body, .. } => {
            render_inline_nodes(body, out);
            out.push_str(glyph);
        }
        MathNode::Matrix { left, right, rows, .. } => {
            out.push_str(left);
            for (r, row) in rows.iter().enumerate() {
                if r > 0 {
                    out.push_str("; ");
                }
                for (c, cell) in row.iter().enumerate() {
                    if c > 0 {
                        out.push_str(", ");
                    }
                    render_inline_nodes(cell, out);
                }
            }
            out.push_str(right);
        }
        MathNode::Styled { body, .. }
        | MathNode::Colored(_, body)
        | MathNode::Boxed(body)
        | MathNode::Strike { body, .. } => {
            render_inline_nodes(body, out);
        }
        MathNode::Overset { top, base } => {
            render_inline_nodes(base, out);
            out.push('(');
            render_inline_nodes(top, out);
            out.push(')');
        }
        MathNode::ExtArrow { kind, top, bottom } => {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(kind.unicode_arrow());
            if !top.is_empty() {
                out.push('(');
                render_inline_nodes(top, out);
                out.push(')');
            }
            if let Some(bot) = bottom
                && !bot.is_empty()
            {
                out.push('[');
                render_inline_nodes(bot, out);
                out.push(']');
            }
            out.push(' ');
        }
    }
}

fn vulgar_fraction(n: &str, d: &str) -> Option<char> {
    Some(match (n, d) {
        ("1", "2") => '\u{00bd}',
        ("1", "3") => '\u{2153}',
        ("2", "3") => '\u{2154}',
        ("1", "4") => '\u{00bc}',
        ("3", "4") => '\u{00be}',
        ("1", "5") => '\u{2155}',
        ("1", "8") => '\u{215b}',
        _ => return None,
    })
}

fn push_superscript(s: &str, out: &mut String) {
    let mut converted = String::new();
    for ch in s.chars() {
        if let Some(sup) = to_superscript(ch) {
            converted.push(sup);
        } else {
            out.push('^');
            if s.chars().count() > 1 {
                out.push('(');
                out.push_str(s);
                out.push(')');
            } else {
                out.push_str(s);
            }
            return;
        }
    }
    out.push_str(&converted);
}

fn push_subscript(s: &str, out: &mut String) {
    let mut converted = String::new();
    for ch in s.chars() {
        if let Some(sub) = to_subscript(ch) {
            converted.push(sub);
        } else {
            out.push('_');
            if s.chars().count() > 1 {
                out.push('(');
                out.push_str(s);
                out.push(')');
            } else {
                out.push_str(s);
            }
            return;
        }
    }
    out.push_str(&converted);
}

fn to_superscript(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '\u{2070}',
        '1' => '\u{00b9}',
        '2' => '\u{00b2}',
        '3' => '\u{00b3}',
        '4' => '\u{2074}',
        '5' => '\u{2075}',
        '6' => '\u{2076}',
        '7' => '\u{2077}',
        '8' => '\u{2078}',
        '9' => '\u{2079}',
        '+' => '\u{207a}',
        '-' | '\u{2212}' => '\u{207b}',
        '=' => '\u{207c}',
        '(' => '\u{207d}',
        ')' => '\u{207e}',
        'n' => '\u{207f}',
        'i' => '\u{2071}',
        ' ' => ' ',
        _ => return None,
    })
}

fn to_subscript(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '\u{2080}',
        '1' => '\u{2081}',
        '2' => '\u{2082}',
        '3' => '\u{2083}',
        '4' => '\u{2084}',
        '5' => '\u{2085}',
        '6' => '\u{2086}',
        '7' => '\u{2087}',
        '8' => '\u{2088}',
        '9' => '\u{2089}',
        '+' => '\u{208a}',
        '-' | '\u{2212}' => '\u{208b}',
        '=' => '\u{208c}',
        '(' => '\u{208d}',
        ')' => '\u{208e}',
        'a' => '\u{2090}',
        'e' => '\u{2091}',
        'o' => '\u{2092}',
        'x' => '\u{2093}',
        'h' => '\u{2095}',
        'k' => '\u{2096}',
        'l' => '\u{2097}',
        'm' => '\u{2098}',
        'n' => '\u{2099}',
        'p' => '\u{209a}',
        's' => '\u{209b}',
        't' => '\u{209c}',
        'i' => '\u{1d62}',
        'j' => '\u{2c7c}',
        'r' => '\u{1d63}',
        'u' => '\u{1d64}',
        'v' => '\u{1d65}',
        ' ' => ' ',
        _ => return None,
    })
}

/// Extracts a `\tag{...}` or `\tag*{...}` equation label from `latex`, returning
/// `(body_without_tag, formatted_tag)` so display math can center the formula and right-align
/// the equation number `(1)`.
fn extract_math_tag(latex: &str) -> (String, Option<String>) {
    let bytes = latex.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Multi-row environments with multiple `\tag`s (e.g. `\tag1` and `\tag2` on separate
        // rows of `align*`) are left for the TeX normalizer to render per-row.
        if latex.matches("\\tag").count() > 1 {
            return (latex.to_owned(), None);
        }
        if bytes[i..].starts_with(b"\\tag") {
            let after_cmd = i + 4;
            let (starred, mut pos) = if bytes.get(after_cmd) == Some(&b'*') {
                (true, after_cmd + 1)
            } else {
                (false, after_cmd)
            };
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if bytes.get(pos) == Some(&b'{') {
                let mut depth = 1usize;
                let content_start = pos + 1;
                let mut j = content_start;
                while j < bytes.len() && depth > 0 {
                    match bytes[j] {
                        b'\\' => j += 2,
                        b'{' => {
                            depth += 1;
                            j += 1;
                        }
                        b'}' => {
                            depth -= 1;
                            j += 1;
                        }
                        _ => j += 1,
                    }
                }
                if depth == 0 {
                    let raw_tag = latex[content_start..j - 1].trim();
                    let formatted =
                        if starred { raw_tag.to_owned() } else { format!("({raw_tag})") };
                    let mut body = String::with_capacity(latex.len());
                    body.push_str(&latex[..i]);
                    body.push_str(&latex[j..]);
                    return (body, Some(formatted));
                }
            } else if let Some(&b) = bytes.get(pos)
                && b.is_ascii_alphanumeric()
            {
                let raw_tag = &latex[pos..pos + 1];
                let formatted = if starred { raw_tag.to_owned() } else { format!("({raw_tag})") };
                let mut body = String::with_capacity(latex.len());
                body.push_str(&latex[..i]);
                body.push_str(&latex[pos + 1..]);
                return (body, Some(formatted));
            }
        }
        i += latex[i..].chars().next().map_or(1, char::len_utf8);
    }
    (latex.to_owned(), None)
}

/// Renders an inline math span (`$...$`) using the same publication-grade STIX Two Math TeX SVG
/// engine (`MathSvg::Ready`) as display math, scaled harmoniously for inline prose, with a native
/// 2D layout fallback while pending or on malformed input.
pub(crate) fn render_inline_math(
    latex: &str,
    svg: Option<MathSvg>,
    theme: &Theme,
    offset: usize,
    cx: &mut Context<Editor>,
) -> AnyElement {
    const INLINE_SVG_SCALE: f32 = 0.78;
    let body = if let Some(MathSvg::Ready(image, shown)) = svg {
        let w = shown.width * theme.zoom * INLINE_SVG_SCALE;
        let h = shown.height * theme.zoom * INLINE_SVG_SCALE;
        img(image).w(w).h(h).max_w_full().object_fit(ObjectFit::Contain).into_any_element()
    } else {
        let nodes = parse_latex(latex.trim());
        let base_sz = theme.text_size * 1.05;
        if nodes.is_empty() {
            div().text_color(theme.text.muted).child(latex.to_owned()).into_any_element()
        } else {
            render_seq(&nodes, theme, base_sz, false, false)
        }
    };
    let editor = cx.entity();
    div()
        .flex_none()
        .max_w_full()
        .flex()
        .items_center()
        .px(px(2.))
        .font_family("Times New Roman")
        .line_height(gpui::relative(1.1))
        .cursor_pointer()
        .text_color(theme.text.primary)
        .child(body)
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            editor.update(cx, |editor, cx| {
                editor.mouse_down(offset, event.modifiers, event.click_count, window, cx);
            });
        })
        .into_any_element()
}

/// Renders a display math block (`$$...$$`) as a centered formula card: uses the publication-grade
/// TeX SVG (`MathSvg::Ready`) when available and falls back seamlessly to the native 2D renderer.
pub(crate) fn render_display_math(
    latex: &str,
    svg: Option<MathSvg>,
    theme: &Theme,
    offset: usize,
    cx: &mut Context<Editor>,
) -> AnyElement {
    let (cleaned, tag) = extract_math_tag(latex);
    let body = if let Some(MathSvg::Ready(image, shown)) = svg {
        let w = shown.width * theme.zoom;
        let h = shown.height * theme.zoom;
        img(image).w(w).h(h).max_w_full().object_fit(ObjectFit::Contain).into_any_element()
    } else {
        let nodes = parse_latex(&cleaned);
        let base_sz = theme.text_size * 1.4;
        if nodes.is_empty() {
            div()
                .text_color(theme.text.muted)
                .text_size(theme.text_size)
                .child("空公式（点击编辑）")
                .into_any_element()
        } else {
            render_seq(&nodes, theme, base_sz, false, false)
        }
    };
    let editor = cx.entity();
    div()
        .relative()
        .w_full()
        .my_1p5()
        .py_2p5()
        .px_4()
        .rounded(theme.radius_small)
        .bg(theme.surface.code.opacity(0.45))
        .font_family("Times New Roman")
        .line_height(gpui::relative(1.15))
        .flex()
        .justify_center()
        .items_center()
        .cursor_pointer()
        .text_color(theme.text.primary)
        .child(body)
        .children(tag.map(|t| {
            div()
                .absolute()
                .right_4()
                .text_size(theme.text_size * 1.05)
                .text_color(theme.text.muted)
                .child(t)
        }))
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.mouse_down(offset, event.modifiers, event.click_count, window, cx);
            });
            cx.stop_propagation();
        })
        .into_any_element()
}

/// Clean live preview pane shown directly beneath an active `$$...$$` raw editing card.
/// Uses the TeX SVG renderer when valid and falls back to the native 2D renderer while typing.
pub(crate) fn render_live_math_preview(
    latex: &str,
    svg: Option<MathSvg>,
    theme: &Theme,
    _cx: &mut Context<Editor>,
) -> AnyElement {
    let trimmed = latex.trim();
    let base_sz = theme.text_size * 1.4;
    let (cleaned, tag) = extract_math_tag(trimmed);
    let preview_body = if cleaned.trim().is_empty() {
        div()
            .font_family(theme.text_font.clone())
            .text_size(theme.scaled(px(12.)))
            .text_color(theme.text.muted)
            .child("输入 LaTeX 公式实时预览，输入 \\ 触发候选符号列表")
            .into_any_element()
    } else if let Some(MathSvg::Ready(image, shown)) = svg {
        let w = shown.width * theme.zoom;
        let h = shown.height * theme.zoom;
        img(image).w(w).h(h).max_w_full().object_fit(ObjectFit::Contain).into_any_element()
    } else {
        let nodes = parse_latex(&cleaned);
        render_seq(&nodes, theme, base_sz, false, false)
    };

    div()
        .relative()
        .w_full()
        .mt_1()
        .pt_2p5()
        .pb_1p5()
        .px_4()
        .border_t_1()
        .border_color(theme.border.subtle)
        .font_family("Times New Roman")
        .line_height(gpui::relative(1.15))
        .min_h(theme.scaled(px(36.)))
        .flex()
        .justify_center()
        .items_center()
        .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
        })
        .child(preview_body)
        .children(tag.map(|t| {
            div()
                .absolute()
                .right_4()
                .text_size(theme.text_size * 1.05)
                .text_color(theme.text.muted)
                .child(t)
        }))
        .into_any_element()
}

/// One LaTeX autocomplete suggestion.
pub(crate) struct MathHint {
    pub(crate) cmd: &'static str,
    pub(crate) insert: &'static str,
    /// Byte offset inside `insert` where the caret should land after insertion.
    pub(crate) caret_offset: usize,
    pub(crate) preview: &'static str,
    pub(crate) desc: &'static str,
}

const fn h(
    cmd: &'static str,
    insert: &'static str,
    caret_offset: usize,
    preview: &'static str,
    desc: &'static str,
) -> MathHint {
    MathHint { cmd, insert, caret_offset, preview, desc }
}

const MATH_HINTS: &[MathHint] = &[
    h(r"\frac", r"\frac{}{}", 6, "a/b", "分式"),
    h(r"\dfrac", r"\dfrac{}{}", 7, "a/b", "显示分式"),
    h(r"\tfrac", r"\tfrac{}{}", 7, "a/b", "行内分式"),
    h(r"\sqrt", r"\sqrt{}", 6, "\u{221a}\u{25a1}", "平方根"),
    h(r"\sum", r"\sum_{i=1}^{n}", 14, "\u{2211}", "求和"),
    h(r"\int", r"\int_{0}^{1}", 12, "\u{222b}", "积分"),
    h(r"\iint", r"\iint_{D}", 9, "\u{222c}", "二重积分"),
    h(r"\oint", r"\oint_{C}", 9, "\u{222e}", "环路积分"),
    h(r"\oiint", r"\oiint_{\partial\Omega}", 23, "\u{222f}", "闭曲面积分"),
    h(r"\prod", r"\prod_{i=1}^{n}", 15, "\u{220f}", "连乘"),
    h(r"\lim", r"\lim_{x \to 0}", 14, "lim", "极限"),
    h(r"\tag", r"\tag{1}", 5, "(1)", "公式编号"),
    h(r"\mathrm", r"\mathrm{d}", 8, "d", "正体符号"),
    h(r"\alpha", r"\alpha", 6, "\u{03b1}", "alpha"),
    h(r"\beta", r"\beta", 5, "\u{03b2}", "beta"),
    h(r"\gamma", r"\gamma", 6, "\u{03b3}", "gamma"),
    h(r"\delta", r"\delta", 6, "\u{03b4}", "delta"),
    h(r"\Delta", r"\Delta", 6, "\u{0394}", "Delta"),
    h(r"\varepsilon", r"\varepsilon", 11, "\u{03b5}", "epsilon"),
    h(r"\theta", r"\theta", 6, "\u{03b8}", "theta"),
    h(r"\lambda", r"\lambda", 7, "\u{03bb}", "lambda"),
    h(r"\mu", r"\mu", 3, "\u{03bc}", "mu"),
    h(r"\pi", r"\pi", 3, "\u{03c0}", "pi"),
    h(r"\rho", r"\rho", 4, "\u{03c1}", "rho"),
    h(r"\sigma", r"\sigma", 6, "\u{03c3}", "sigma"),
    h(r"\tau", r"\tau", 4, "\u{03c4}", "tau"),
    h(r"\varphi", r"\varphi", 7, "\u{03c6}", "phi"),
    h(r"\varPhi", r"\varPhi", 7, "\u{03a6}", "Phi"),
    h(r"\omega", r"\omega", 6, "\u{03c9}", "omega"),
    h(r"\Omega", r"\Omega", 6, "\u{03a9}", "Omega"),
    h(r"\infty", r"\infty", 6, "\u{221e}", "无穷大"),
    h(r"\pm", r"\pm", 3, "\u{00b1}", "正负号"),
    h(r"\times", r"\times", 6, "\u{00d7}", "乘号"),
    h(r"\div", r"\div", 4, "\u{00f7}", "除号"),
    h(r"\cdot", r"\cdot", 5, "\u{00b7}", "点乘"),
    h(r"\cdots", r"\cdots", 6, "\u{22ef}", "居中省略号"),
    h(r"\ldots", r"\ldots", 6, "\u{2026}", "底部省略号"),
    h(r"\le", r"\le", 3, "\u{2264}", "小于等于"),
    h(r"\ge", r"\ge", 3, "\u{2265}", "大于等于"),
    h(r"\ne", r"\ne", 3, "\u{2260}", "不等于"),
    h(r"\approx", r"\approx", 7, "\u{2248}", "约等于"),
    h(r"\equiv", r"\equiv", 6, "\u{2261}", "恒等于"),
    h(r"\to", r"\to", 3, "\u{2192}", "右箭头"),
    h(r"\xrightarrow", r"\xrightarrow{}", 13, "\u{27f6}", "带标签右箭头"),
    h(r"\xleftarrow", r"\xleftarrow{}", 12, "\u{27f5}", "带标签左箭头"),
    h(r"\Rightarrow", r"\Rightarrow", 11, "\u{21d2}", "推出"),
    h(r"\Leftrightarrow", r"\Leftrightarrow", 15, "\u{21d4}", "等价"),
    h(r"\in", r"\in", 3, "\u{2208}", "属于"),
    h(r"\notin", r"\notin", 6, "\u{2209}", "不属于"),
    h(r"\subset", r"\subset", 7, "\u{2282}", "子集"),
    h(r"\cup", r"\cup", 4, "\u{222a}", "并集"),
    h(r"\cap", r"\cap", 4, "\u{2229}", "交集"),
    h(r"\forall", r"\forall", 7, "\u{2200}", "任意"),
    h(r"\exists", r"\exists", 7, "\u{2203}", "存在"),
    h(r"\flat", r"\flat", 5, "\u{266d}", "降号"),
    h(r"\lfloor", r"\lfloor  \rfloor", 8, "\u{230a}\u{25a1}\u{230b}", "向下取整"),
    h(r"\lceil", r"\lceil  \rceil", 7, "\u{2308}\u{25a1}\u{2309}", "向上取整"),
    h(r"\partial", r"\partial", 8, "\u{2202}", "偏导"),
    h(r"\nabla", r"\nabla", 6, "\u{2207}", "梯度"),
    h(r"\sin", r"\sin ", 5, "sin", "正弦"),
    h(r"\cos", r"\cos ", 5, "cos", "余弦"),
    h(r"\tan", r"\tan ", 5, "tan", "正切"),
    h(r"\ln", r"\ln ", 4, "ln", "自然对数"),
    h(r"\log", r"\log ", 5, "log", "对数"),
    h(r"\vec", r"\vec{}", 5, "x\u{20d7}", "向量"),
    h(r"\hat", r"\hat{}", 5, "x\u{0302}", "尖帽"),
    h(r"\bar", r"\bar{}", 5, "x\u{0304}", "上横线"),
    h(r"\overline", r"\overline{}", 10, "x\u{0304}", "长上划线"),
    h(r"\mathbb", r"\mathbb{R}", 9, "\u{211d}", "黑板粗体"),
    h(r"\mathbf", r"\mathbf{}", 8, "x", "粗体"),
    h(r"\text", r"\text{}", 6, "abc", "正体文本"),
    h(r"\left", r"\left(  \right)", 7, "( )", "自适应括号"),
    h(r"\begin{pmatrix}", r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}", 16, "(M)", "圆括号矩阵"),
    h(r"\begin{bmatrix}", r"\begin{bmatrix} a & b \\ c & d \end{bmatrix}", 16, "[M]", "方括号矩阵"),
    h(
        r"\begin{cases}",
        r"\begin{cases} x, & x \ge 0 \\ -x, & x < 0 \end{cases}",
        14,
        "{",
        "分段函数",
    ),
    h(r"\begin{aligned}", r"\begin{aligned} a &= b \\ c &= d \end{aligned}", 16, "=", "多行对齐"),
];

impl Editor {
    /// Extracts the inner LaTeX if `raw` is a `$$...$$` display math block.
    pub(crate) fn display_math_inner(raw: &str) -> Option<&str> {
        let trimmed = raw.trim();
        let inner = trimmed.strip_prefix("$$")?.strip_suffix("$$")?;
        Some(inner)
    }

    /// If `caret` (byte offset into `raw`) sits inside any `$$...$$` pair (including inside a
    /// blockquote or mixed paragraph like `>效果:\n>$$\n>...\n>$$`), returns the inner LaTeX with
    /// leading blockquote `>` prefixes stripped from each line. Inline backtick code spans are
    /// skipped so `` `$$...$$` `` never triggers a preview.
    pub(crate) fn display_math_at_caret(raw: &str, caret: usize) -> Option<String> {
        let caret = caret.min(raw.len());
        let bytes = raw.as_bytes();
        let mut i = 0;
        let mut open: Option<usize> = None;
        while i < bytes.len() {
            if bytes[i] == b'`' && open.is_none() {
                let tick_start = i;
                while i < bytes.len() && bytes[i] == b'`' {
                    i += 1;
                }
                let tick_len = i - tick_start;
                let mut found = false;
                while i < bytes.len() {
                    if bytes[i] == b'`' {
                        let close_start = i;
                        while i < bytes.len() && bytes[i] == b'`' {
                            i += 1;
                        }
                        if i - close_start == tick_len {
                            found = true;
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                if !found {
                    break;
                }
                continue;
            }
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if bytes[i] == b'$' && bytes.get(i + 1) == Some(&b'$') {
                if let Some(start) = open.take() {
                    if caret >= start && caret <= i + 2 {
                        let inner = &raw[start + 2..i];
                        let mut cleaned = String::with_capacity(inner.len());
                        for line in inner.lines() {
                            let mut s = line.trim_start();
                            while let Some(rest) = s.strip_prefix('>') {
                                s = rest.strip_prefix(' ').unwrap_or(rest).trim_start();
                            }
                            if !cleaned.is_empty() {
                                cleaned.push('\n');
                            }
                            cleaned.push_str(s);
                        }
                        let trimmed = cleaned.trim();
                        if !trimmed.is_empty() {
                            return Some(trimmed.to_owned());
                        }
                    }
                } else {
                    open = Some(i);
                }
                i += 2;
                continue;
            }
            i += 1;
        }
        None
    }

    /// If `caret` (byte offset into `raw`) sits inside a single-line inline math span `$...$`
    /// (excluding `$$...$$`), returns the inner LaTeX slice so a live preview can render below.
    pub(crate) fn inline_math_at_caret(raw: &str, caret: usize) -> Option<&str> {
        let caret = caret.min(raw.len());
        let line_start = raw[..caret].rfind('\n').map_or(0, |i| i + 1);
        let line_end = raw[caret..].find('\n').map_or(raw.len(), |i| caret + i);
        let line = &raw[line_start..line_end];
        let rel = caret - line_start;
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut open: Option<usize> = None;
        while i < bytes.len() {
            if bytes[i] == b'`' && open.is_none() {
                let tick_start = i;
                while i < bytes.len() && bytes[i] == b'`' {
                    i += 1;
                }
                let tick_len = i - tick_start;
                // Skip until matching backtick run (inline code span).
                let mut found = false;
                while i < bytes.len() {
                    if bytes[i] == b'`' {
                        let close_start = i;
                        while i < bytes.len() && bytes[i] == b'`' {
                            i += 1;
                        }
                        if i - close_start == tick_len {
                            found = true;
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                if !found {
                    break;
                }
                continue;
            }
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'$' {
                if bytes.get(i + 1) == Some(&b'$') {
                    // Skip `$$` delimiter.
                    i += 2;
                    continue;
                }
                if let Some(start) = open.take() {
                    if rel > start && rel <= i {
                        return Some(&line[start + 1..i]);
                    }
                } else {
                    open = Some(i);
                }
            }
            i += 1;
        }
        None
    }

    /// Detects an active `\prefix` command being typed inside `$...$` or `$$...$$`.
    /// Returns `(replace_range, matching_hints)`.
    pub(crate) fn active_math_hints(
        &self,
    ) -> Option<(std::ops::Range<usize>, Vec<&'static MathHint>)> {
        if !self.editing || self.locked || !self.selection.is_empty() {
            return None;
        }
        if self.find.is_some() || self.picker.is_some() || self.settings_panel.is_some() {
            return None;
        }
        let head = self.head();
        if self.in_code_block_at(head) {
            return None;
        }
        let block_idx = self.active_block()?;
        let block_range = self.doc.block_range(block_idx);
        let block_text = self.doc.buffer().rope().byte_slice(block_range.clone()).to_string();
        let rel = head.checked_sub(block_range.start)?;
        if rel == 0 || rel > block_text.len() {
            return None;
        }
        // Check if caret is inside `$$...$$` or `$...$`.
        let in_display = Self::display_math_inner(&block_text).is_some()
            || Self::display_math_at_caret(&block_text, rel).is_some();
        let in_inline = !in_display && is_inside_inline_dollar(&block_text, rel);
        if !in_display && !in_inline {
            return None;
        }
        // Scan backward for `\command` (ASCII letters only after `\`).
        let before = &block_text[..rel];
        let bs = before.rfind('\\')?;
        let after_bs = &before[bs + 1..];
        if !after_bs.chars().all(|c| c.is_ascii_alphabetic() || c == '{') {
            return None;
        }
        let prefix = &before[bs..];
        let prefix_lower = prefix.to_ascii_lowercase();
        let matches: Vec<&'static MathHint> = MATH_HINTS
            .iter()
            .filter(|h| h.cmd.to_ascii_lowercase().starts_with(&prefix_lower))
            .take(12)
            .collect();
        if matches.is_empty() {
            return None;
        }
        Some(((block_range.start + bs)..head, matches))
    }

    pub(crate) fn math_hint_step(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some((_, hints)) = self.active_math_hints() else { return false };
        let cur = self.math_hint_selected.min(hints.len() - 1) as isize;
        self.math_hint_selected = (cur + delta).rem_euclid(hints.len() as isize) as usize;
        cx.notify();
        true
    }

    pub(crate) fn math_hint_confirm(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((range, hints)) = self.active_math_hints() else { return false };
        let idx = self.math_hint_selected.min(hints.len() - 1);
        let hint = hints[idx];
        self.apply_math_hint(range, hint, cx);
        true
    }

    fn apply_math_hint(
        &mut self,
        range: std::ops::Range<usize>,
        hint: &'static MathHint,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_edit(cx) {
            return;
        }
        self.math_hint_selected = 0;
        let start = range.start;
        self.replace_selection_with(range, hint.insert, cx);
        self.move_to(start + hint.caret_offset.min(hint.insert.len()), false, cx);
    }

    /// Caret-anchored LaTeX command autocomplete popup.
    pub(crate) fn math_hint_popup(
        &self,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (range, hints) = self.active_math_hints()?;
        let caret_pos = self.position_for_offset(self.head())?;
        let theme = &self.theme;
        let panel_w = (viewport.width - crate::render::OVERLAY_MARGIN * 2.).min(px(280.));
        let line_h =
            self.active_layout.as_ref().map_or(theme.text_size * 1.6, |(l, _)| l.line_height());
        let left = caret_pos
            .x
            .min(
                (viewport.width - panel_w - crate::render::OVERLAY_MARGIN)
                    .max(crate::render::OVERLAY_MARGIN),
            )
            .max(crate::render::OVERLAY_MARGIN);
        let below = caret_pos.y + line_h + px(6.);
        let top = if below + px(210.) <= viewport.height {
            below
        } else {
            (caret_pos.y - px(210.)).max(px(40.))
        };

        let selected = self.math_hint_selected.min(hints.len() - 1);
        let btn_sz = px(12.);
        let accent = theme.accent;
        let on_accent = theme.text.on_accent;
        let hover_bg = theme.surface.code;
        let primary = theme.text.primary;
        let muted = theme.text.muted;
        let radius = theme.radius_small;

        let mut list_col = div()
            .id("math-hint-list")
            .max_h(px(240.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_0p5();
        for (i, hint) in hints.into_iter().enumerate() {
            let ed = cx.entity();
            let r = range.clone();
            let is_sel = i == selected;
            let num_label = format!("{}.", i + 1);
            let glyph_color = if is_sel { on_accent } else { primary };
            let glyph_box = if matches!(hint.cmd, r"\frac" | r"\dfrac" | r"\tfrac") {
                div()
                    .w(px(30.))
                    .h(px(24.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(div().w(px(6.)).h(px(6.)).mb(px(1.5)).bg(glyph_color.opacity(0.65)))
                    .child(div().w(px(14.)).h(px(1.)).bg(glyph_color))
                    .child(div().w(px(6.)).h(px(6.)).mt(px(1.5)).bg(glyph_color.opacity(0.65)))
                    .into_any_element()
            } else {
                div()
                    .w(px(30.))
                    .h(px(24.))
                    .font_family("Times New Roman")
                    .line_height(gpui::relative(1.1))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(15.))
                    .child(hint.preview)
                    .into_any_element()
            };
            list_col = list_col.child(
                div()
                    .id(("math-hint", i))
                    .w_full()
                    .px_2()
                    .py_0p5()
                    .rounded(radius)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_size(btn_sz)
                    .cursor_pointer()
                    .when(is_sel, |d| d.bg(accent).text_color(on_accent))
                    .when(!is_sel, |d| {
                        d.text_color(primary).hover(move |s| s.bg(hover_bg).text_color(primary))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .w(px(18.))
                                    .text_size(px(11.))
                                    .text_color(if is_sel { on_accent } else { muted })
                                    .child(num_label),
                            )
                            .child(glyph_box)
                            .child(
                                div()
                                    .font_family(theme.code_font.clone())
                                    .text_size(px(12.))
                                    .child(hint.cmd),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(if is_sel { on_accent } else { muted })
                            .child(hint.desc),
                    )
                    .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let rng = r.clone();
                        ed.update(cx, |editor, cx| editor.apply_math_hint(rng, hint, cx));
                    }),
            );
        }

        Some(
            div()
                .id("math-hint-popup")
                .occlude()
                .cursor_default()
                .absolute()
                .left(left)
                .top(top)
                .w(panel_w)
                .p_1p5()
                .rounded(theme.radius_medium)
                .bg(theme.surface.raised)
                .border_1()
                .border_color(theme.border.control)
                .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                })
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(list_col)
                .into_any_element(),
        )
    }
}

fn is_inside_inline_dollar(text: &str, rel: usize) -> bool {
    let bytes = text.as_bytes();
    let mut dollars_before = 0usize;
    let mut i = 0;
    while i < rel {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'$' {
            dollars_before += 1;
        }
        i += 1;
    }
    dollars_before % 2 == 1
}

fn render_seq(
    nodes: &[MathNode],
    theme: &Theme,
    size: Pixels,
    bold: bool,
    upright: bool,
) -> AnyElement {
    if nodes.iter().any(|n| matches!(n, MathNode::Newline)) {
        let mut col = div().flex().flex_col().items_center().gap_1p5();
        for line in nodes.split(|n| matches!(n, MathNode::Newline)) {
            if !line.is_empty() {
                col = col.child(render_seq(line, theme, size, bold, upright));
            }
        }
        return col.into_any_element();
    }
    let mut row = div().flex().flex_row().items_center().flex_wrap();
    for node in nodes {
        row = row.child(render_node(node, theme, size, bold, upright));
    }
    row.into_any_element()
}

fn node_tallness(nodes: &[MathNode]) -> f32 {
    let mut max = 1.0f32;
    for node in nodes {
        let h = match node {
            MathNode::Frac { .. }
            | MathNode::Binom { .. }
            | MathNode::BigOp { .. }
            | MathNode::Matrix { .. }
            | MathNode::Newline => 1.85,
            MathNode::Sqrt { body, .. }
            | MathNode::Delim { body, .. }
            | MathNode::Accent { body, .. }
            | MathNode::Underline(body)
            | MathNode::Styled { body, .. } => node_tallness(body).max(1.15),
            MathNode::SupSub { .. } | MathNode::ExtArrow { .. } => 1.25,
            _ => 1.0,
        };
        max = max.max(h);
    }
    max
}

/// Renders a tall stretchable mathematical delimiter (`{`, `}`, `(`, `)`, `[`, `]`, `|`, `‖`)
/// using crisp vector borders that stretch cleanly to the exact height of multi-row equations,
/// fractions, and matrices without font-scaling blur or thickness distortion.
fn render_stretch_delim(delim: &str, color: gpui::Hsla, size: Pixels) -> AnyElement {
    match delim {
        "{" => div()
            .w(px(12.))
            .mr(px(4.))
            .my(px(2.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .ml(px(5.))
                            .w(px(6.))
                            .flex_1()
                            .min_h(px(8.))
                            .border_l_1()
                            .border_t_1()
                            .rounded_tl(px(6.))
                            .border_color(color),
                    )
                    .child(
                        div()
                            .w(px(6.))
                            .h(px(7.))
                            .border_r_1()
                            .border_b_1()
                            .rounded_br(px(6.))
                            .border_color(color),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w(px(6.))
                            .h(px(7.))
                            .border_r_1()
                            .border_t_1()
                            .rounded_tr(px(6.))
                            .border_color(color),
                    )
                    .child(
                        div()
                            .ml(px(5.))
                            .w(px(6.))
                            .flex_1()
                            .min_h(px(8.))
                            .border_l_1()
                            .border_b_1()
                            .rounded_bl(px(6.))
                            .border_color(color),
                    ),
            )
            .into_any_element(),
        "}" => div()
            .w(px(12.))
            .ml(px(4.))
            .my(px(2.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w(px(6.))
                            .flex_1()
                            .min_h(px(8.))
                            .border_r_1()
                            .border_t_1()
                            .rounded_tr(px(6.))
                            .border_color(color),
                    )
                    .child(
                        div()
                            .ml(px(5.))
                            .w(px(6.))
                            .h(px(7.))
                            .border_l_1()
                            .border_b_1()
                            .rounded_bl(px(6.))
                            .border_color(color),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .ml(px(5.))
                            .w(px(6.))
                            .h(px(7.))
                            .border_l_1()
                            .border_t_1()
                            .rounded_tl(px(6.))
                            .border_color(color),
                    )
                    .child(
                        div()
                            .w(px(6.))
                            .flex_1()
                            .min_h(px(8.))
                            .border_r_1()
                            .border_b_1()
                            .rounded_br(px(6.))
                            .border_color(color),
                    ),
            )
            .into_any_element(),
        "(" => div()
            .w(px(8.))
            .mr(px(2.))
            .my(px(2.))
            .border_l_2()
            .rounded_tl(px(14.))
            .rounded_bl(px(14.))
            .border_color(color)
            .into_any_element(),
        ")" => div()
            .w(px(8.))
            .ml(px(2.))
            .my(px(2.))
            .border_r_2()
            .rounded_tr(px(14.))
            .rounded_br(px(14.))
            .border_color(color)
            .into_any_element(),
        "[" => div()
            .w(px(6.))
            .mr(px(2.))
            .my(px(2.))
            .border_l_1()
            .border_t_1()
            .border_b_1()
            .border_color(color)
            .into_any_element(),
        "]" => div()
            .w(px(6.))
            .ml(px(2.))
            .my(px(2.))
            .border_r_1()
            .border_t_1()
            .border_b_1()
            .border_color(color)
            .into_any_element(),
        "|" => div().w(px(1.5)).mx(px(3.)).my(px(2.)).bg(color).into_any_element(),
        "\u{2016}" => div()
            .mx(px(3.))
            .my(px(2.))
            .flex()
            .flex_row()
            .gap(px(2.))
            .child(div().w(px(1.5)).h_full().bg(color))
            .child(div().w(px(1.5)).h_full().bg(color))
            .into_any_element(),
        other => div()
            .flex()
            .items_center()
            .text_size(size * 1.65)
            .text_color(color)
            .child(SharedString::from(other.to_owned()))
            .into_any_element(),
    }
}

fn render_node(
    node: &MathNode,
    theme: &Theme,
    size: Pixels,
    bold: bool,
    upright: bool,
) -> AnyElement {
    let color = theme.text.primary;
    let weight = if bold { FontWeight::BOLD } else { FontWeight::NORMAL };
    match node {
        MathNode::Ident(s) => {
            let italic = !upright && s.chars().all(|c| c.is_ascii_alphabetic());
            div()
                .text_size(size)
                .font_weight(weight)
                .when(italic, |d| d.italic())
                .text_color(color)
                .child(SharedString::from(s.clone()))
                .into_any_element()
        }
        MathNode::Number(s) | MathNode::Text(s) => div()
            .text_size(size)
            .font_weight(weight)
            .text_color(color)
            .child(SharedString::from(s.clone()))
            .into_any_element(),
        MathNode::Code(s) => div()
            .font_family(theme.code_font.clone())
            .text_size((size * 0.82).max(px(10.)))
            .px_1()
            .rounded(px(3.))
            .bg(theme.surface.code)
            .text_color(color)
            .child(SharedString::from(s.clone()))
            .into_any_element(),
        MathNode::Op(s) => div()
            .px(size * 0.22)
            .text_size(size)
            .font_weight(weight)
            .text_color(color)
            .child(SharedString::from(s.clone()))
            .into_any_element(),
        MathNode::Space(em) => div().w(size * *em).into_any_element(),
        MathNode::Newline => div().into_any_element(),
        MathNode::Binom { n, k } => {
            let sub_sz = (size * 0.9).max(px(11.));
            let delim_sz = size * 1.95;
            div()
                .mx(size * 0.12)
                .flex()
                .flex_row()
                .items_center()
                .child(div().text_size(delim_sz).line_height(delim_sz).text_color(color).child("("))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .line_height(gpui::relative(1.06))
                        .px_0p5()
                        .child(render_seq(n, theme, sub_sz, bold, upright))
                        .child(render_seq(k, theme, sub_sz, bold, upright)),
                )
                .child(div().text_size(delim_sz).line_height(delim_sz).text_color(color).child(")"))
                .into_any_element()
        }
        MathNode::Underline(body) => div()
            .border_b_1()
            .border_color(color)
            .pb(px(1.))
            .child(render_seq(body, theme, size, bold, upright))
            .into_any_element(),
        MathNode::Frac { num, den } => {
            let sub_sz = (size * 0.94).max(px(12.));
            div()
                .mx(size * 0.14)
                .flex()
                .flex_col()
                .items_center()
                .line_height(gpui::relative(1.06))
                .child(
                    div().px_1().pb(px(1.5)).child(render_seq(num, theme, sub_sz, bold, upright)),
                )
                .child(div().w_full().h(px(1.)).bg(color))
                .child(
                    div().px_1().pt(px(1.5)).child(render_seq(den, theme, sub_sz, bold, upright)),
                )
                .into_any_element()
        }
        MathNode::Sqrt { index, body } => {
            let idx_sz = (size * 0.62).max(px(9.));
            let mut row = div().mx(size * 0.08).flex().flex_row().items_end();
            if let Some(idx) = index {
                row = row.child(
                    div()
                        .mb(size * 0.45)
                        .mr(px(-2.))
                        .child(render_seq(idx, theme, idx_sz, bold, upright)),
                );
            }
            row.child(
                div()
                    .text_size(size * 1.15)
                    .line_height(size * 1.1)
                    .text_color(color)
                    .child("\u{221a}"),
            )
            .child(div().border_t_1().border_color(color).px(px(2.)).pt(px(1.)).child(render_seq(
                body,
                theme,
                size * 0.96,
                bold,
                upright,
            )))
            .into_any_element()
        }
        MathNode::SupSub { base, sup, sub } => {
            let script_sz = (size * 0.68).max(px(10.));
            let base_el = render_node(base, theme, size, bold, upright);
            let scripts = match (sup, sub) {
                (Some(s), Some(b)) => div()
                    .flex()
                    .flex_col()
                    .justify_between()
                    .items_start()
                    .line_height(gpui::relative(1.0))
                    .child(
                        div().mb(size * 0.14).child(render_seq(s, theme, script_sz, bold, upright)),
                    )
                    .child(
                        div().mt(size * 0.08).child(render_seq(b, theme, script_sz, bold, upright)),
                    ),
                (Some(s), None) => div()
                    .mb(size * 0.44)
                    .line_height(gpui::relative(1.0))
                    .child(render_seq(s, theme, script_sz, bold, upright)),
                (None, Some(b)) => div()
                    .mt(size * 0.44)
                    .line_height(gpui::relative(1.0))
                    .child(render_seq(b, theme, script_sz, bold, upright)),
                (None, None) => div(),
            };
            div().flex().flex_row().items_center().child(base_el).child(scripts).into_any_element()
        }
        MathNode::BigOp { sym, sub, sup } => {
            let lim_sz = (size * 0.66).max(px(10.));
            let is_integral = matches!(
                *sym,
                "\u{222b}" | "\u{222c}" | "\u{222d}" | "\u{222e}" | "\u{222f}" | "\u{2230}"
            );
            if is_integral {
                let op_sz = size * 2.05;
                let mut scripts = div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .h(op_sz * 1.0)
                    .line_height(gpui::relative(1.0));
                scripts = match (sup, sub) {
                    (Some(_), Some(_)) => scripts.justify_between(),
                    (Some(_), None) => scripts.justify_start(),
                    (None, Some(_)) => scripts.justify_end(),
                    (None, None) => scripts,
                };
                scripts = scripts
                    .children(sup.as_ref().map(|s| render_seq(s, theme, lim_sz, bold, upright)))
                    .children(sub.as_ref().map(|s| render_seq(s, theme, lim_sz, bold, upright)));
                return div()
                    .mx(size * 0.12)
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .text_size(op_sz)
                            .line_height(op_sz * 1.0)
                            .text_color(color)
                            .child(*sym),
                    )
                    .when(sup.is_some() || sub.is_some(), |d| d.child(scripts))
                    .into_any_element();
            }
            let op_sz = if sym.chars().count() == 1 { size * 1.65 } else { size * 1.1 };
            div()
                .mx(size * 0.16)
                .flex()
                .flex_col()
                .items_center()
                .line_height(gpui::relative(1.0))
                .children(sup.as_ref().map(|s| render_seq(s, theme, lim_sz, bold, upright)))
                .child(
                    div().text_size(op_sz).line_height(op_sz * 1.05).text_color(color).child(*sym),
                )
                .children(sub.as_ref().map(|s| render_seq(s, theme, lim_sz, bold, upright)))
                .into_any_element()
        }
        MathNode::Delim { left, right, body } => {
            let tall = node_tallness(body);
            if tall >= 1.5 {
                let mut row = div().flex().flex_row().items_stretch();
                if !left.is_empty() {
                    row = row.child(render_stretch_delim(left, color, size));
                }
                row = row.child(
                    div().flex().items_center().child(render_seq(body, theme, size, bold, upright)),
                );
                if !right.is_empty() {
                    row = row.child(render_stretch_delim(right, color, size));
                }
                return row.into_any_element();
            }
            let delim_sz = size * (1.15 * tall).min(1.65);
            let mut row = div().flex().flex_row().items_center();
            if !left.is_empty() {
                row = row.child(
                    div()
                        .text_size(delim_sz)
                        .line_height(delim_sz * 0.95)
                        .text_color(color)
                        .child(SharedString::from(left.clone())),
                );
            }
            row = row.child(render_seq(body, theme, size, bold, upright));
            if !right.is_empty() {
                row = row.child(
                    div()
                        .text_size(delim_sz)
                        .line_height(delim_sz * 0.95)
                        .text_color(color)
                        .child(SharedString::from(right.clone())),
                );
            }
            row.into_any_element()
        }
        MathNode::Accent { glyph, overbar, body } => {
            if *overbar {
                div()
                    .border_t_1()
                    .border_color(color)
                    .pt(px(1.))
                    .child(render_seq(body, theme, size, bold, upright))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .text_size(size * 0.72)
                            .line_height(size * 0.55)
                            .text_color(color)
                            .child(*glyph),
                    )
                    .child(render_seq(body, theme, size, bold, upright))
                    .into_any_element()
            }
        }
        MathNode::Matrix { left, right, aligned, rows, col_bars, row_bars } => {
            let cell_sz = (size * 0.95).max(px(11.));
            let grid: AnyElement = if !col_bars.is_empty() && row_bars.is_empty() {
                let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
                let mut cols = div().flex().flex_row().items_stretch().px_1();
                for c in 0..ncols {
                    if col_bars.contains(&c) {
                        cols = cols.child(div().w(px(1.)).bg(color).mx_2());
                    }
                    let mut col_el = div().flex().flex_col().items_center().gap_2().px_2();
                    for row in rows {
                        let cell_el = row.get(c).map_or_else(
                            || div().into_any_element(),
                            |cell| render_seq(cell, theme, cell_sz, bold, upright),
                        );
                        col_el = col_el.child(cell_el);
                    }
                    cols = cols.child(col_el);
                }
                if col_bars.contains(&ncols) {
                    cols = cols.child(div().w(px(1.)).bg(color).mx_2());
                }
                cols.into_any_element()
            } else if !row_bars.is_empty() || !col_bars.is_empty() {
                let mut col = div().flex().flex_col().items_stretch().px_1();
                for (r_idx, row) in rows.iter().enumerate() {
                    if row_bars.contains(&r_idx) {
                        col = col.child(div().w_full().h(px(1.)).bg(color).my_1());
                    }
                    let mut r_el = div().flex().flex_row().items_center().py_0p5();
                    for (c_idx, cell) in row.iter().enumerate() {
                        let mut cell_box = div()
                            .min_w(size * 2.4)
                            .px_2()
                            .flex()
                            .justify_center()
                            .child(render_seq(cell, theme, cell_sz, bold, upright));
                        if col_bars.contains(&c_idx) {
                            cell_box = cell_box.border_l_1().border_color(color).pl_3();
                        }
                        r_el = r_el.child(cell_box);
                    }
                    col = col.child(r_el);
                }
                if row_bars.contains(&rows.len()) {
                    col = col.child(div().w_full().h(px(1.)).bg(color).my_1());
                }
                col.into_any_element()
            } else {
                let mut col = div().flex().flex_col().items_start().gap_2().px_1();
                for row in rows {
                    let mut r_el = div().flex().flex_row().items_center();
                    r_el = if *aligned { r_el.gap_0p5() } else { r_el.gap_3() };
                    for cell in row {
                        r_el = r_el.child(render_seq(cell, theme, cell_sz, bold, upright));
                    }
                    col = col.child(r_el);
                }
                col.into_any_element()
            };
            let mut wrap = div().mx(size * 0.1).flex().flex_row().items_stretch();
            if !left.is_empty() {
                wrap = wrap.child(render_stretch_delim(left, color, size));
            }
            wrap = wrap.child(grid);
            if !right.is_empty() {
                wrap = wrap.child(render_stretch_delim(right, color, size));
            }
            wrap.into_any_element()
        }
        MathNode::Styled { bold: b, upright: u, body } => {
            render_seq(body, theme, size, bold || *b, upright || *u)
        }
        MathNode::Colored(c, body) => {
            let mut tinted = theme.clone();
            tinted.text.primary = *c;
            render_seq(body, &tinted, size, bold, upright)
        }
        MathNode::Boxed(body) => div()
            .px_1()
            .py_0p5()
            .border_1()
            .border_color(color)
            .child(render_seq(body, theme, size, bold, upright))
            .into_any_element(),
        MathNode::Overset { top, base } => {
            let top_sz = (size * 0.65).max(px(9.));
            div()
                .flex()
                .flex_col()
                .items_center()
                .child(render_seq(top, theme, top_sz, bold, upright))
                .child(render_seq(base, theme, size, bold, upright))
                .into_any_element()
        }
        MathNode::ExtArrow { kind, top, bottom } => {
            let kind = *kind;
            let label_sz = (size * 0.64).max(px(10.));
            let has_top = !top.is_empty();
            let has_bottom = bottom.as_ref().is_some_and(|b| !b.is_empty());
            let stroke_color = color;
            let arrow_h = (size * 0.48).max(px(10.));
            let min_w = (size * 1.6).max(px(28.));
            let arrow_bar = div().w_full().min_w(min_w).h(arrow_h).relative().child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        paint_ext_arrow(window, bounds, kind, stroke_color);
                    },
                )
                .absolute()
                .inset_0(),
            );
            let balance_h = label_sz * 0.9;
            let mut col = div().mx(size * 0.28).flex().flex_col().items_center();
            if has_top {
                col = col.child(
                    div()
                        .px(px(7.))
                        .line_height(gpui::relative(1.1))
                        .child(render_seq(top, theme, label_sz, bold, upright)),
                );
            } else if has_bottom {
                col = col.child(div().h(balance_h));
            }
            col = col.child(arrow_bar);
            if let Some(bot) = bottom
                && !bot.is_empty()
            {
                col = col.child(
                    div()
                        .px(px(7.))
                        .line_height(gpui::relative(1.1))
                        .child(render_seq(bot, theme, label_sz, bold, upright)),
                );
            } else if has_top {
                col = col.child(div().h(balance_h));
            }
            col.into_any_element()
        }
        MathNode::Strike { flags, label, body } => {
            let flags = *flags;
            let stroke_color = color;
            let overlay = canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let mut paint_seg = |x0, y0, x1, y1| {
                        let mut pb = PathBuilder::stroke(px(1.2));
                        pb.move_to(point(x0, y0));
                        pb.line_to(point(x1, y1));
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, stroke_color);
                        }
                    };
                    let l = bounds.left();
                    let r = bounds.right();
                    let t = bounds.top();
                    let b = bounds.bottom();
                    if flags.up_diag {
                        paint_seg(l, b, r, t);
                    }
                    if flags.down_diag {
                        paint_seg(l, t, r, b);
                    }
                    if flags.horiz {
                        let mid_y = t + bounds.size.height * 0.5;
                        paint_seg(l, mid_y, r, mid_y);
                    }
                    if flags.vert {
                        let mid_x = l + bounds.size.width * 0.5;
                        paint_seg(mid_x, t, mid_x, b);
                    }
                },
            )
            .absolute()
            .inset_0();
            let struck = div()
                .relative()
                .px(px(2.))
                .child(render_seq(body, theme, size, bold, upright))
                .child(overlay);
            if let Some(lbl) = label {
                let lbl_sz = (size * 0.65).max(px(9.));
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .child(struck)
                    .child(
                        div()
                            .mt(px(-4.))
                            .ml(px(1.))
                            .child(render_seq(lbl, theme, lbl_sz, bold, upright)),
                    )
                    .into_any_element()
            } else {
                struck.into_any_element()
            }
        }
    }
}

fn paint_ext_arrow(
    window: &mut gpui::Window,
    bounds: gpui::Bounds<Pixels>,
    kind: ExtArrowKind,
    color: gpui::Hsla,
) {
    let paint_seg = |window: &mut gpui::Window, x0, y0, x1, y1, w| {
        let mut pb = PathBuilder::stroke(px(w));
        pb.move_to(point(x0, y0));
        pb.line_to(point(x1, y1));
        if let Ok(path) = pb.build() {
            window.paint_path(path, color);
        }
    };
    let paint_right_head = |window: &mut gpui::Window, tip_x: Pixels, mid_y: Pixels, hw, hh| {
        let mut pb = PathBuilder::stroke(px(1.25));
        pb.move_to(point(tip_x - px(hw), mid_y - px(hh)));
        pb.line_to(point(tip_x, mid_y));
        pb.line_to(point(tip_x - px(hw), mid_y + px(hh)));
        if let Ok(path) = pb.build() {
            window.paint_path(path, color);
        }
    };
    let paint_left_head = |window: &mut gpui::Window, tip_x: Pixels, mid_y: Pixels, hw, hh| {
        let mut pb = PathBuilder::stroke(px(1.25));
        pb.move_to(point(tip_x + px(hw), mid_y - px(hh)));
        pb.line_to(point(tip_x, mid_y));
        pb.line_to(point(tip_x + px(hw), mid_y + px(hh)));
        if let Ok(path) = pb.build() {
            window.paint_path(path, color);
        }
    };
    let l = bounds.left() + px(1.5);
    let r = bounds.right() - px(1.5);
    let mid_y = bounds.top() + bounds.size.height * 0.5;
    match kind {
        ExtArrowKind::Right => {
            paint_seg(window, l, mid_y, r - px(1.), mid_y, 1.25);
            paint_right_head(window, r, mid_y, 5., 3.5);
        }
        ExtArrowKind::Left => {
            paint_seg(window, l + px(1.), mid_y, r, mid_y, 1.25);
            paint_left_head(window, l, mid_y, 5., 3.5);
        }
        ExtArrowKind::LeftRight => {
            paint_seg(window, l + px(1.), mid_y, r - px(1.), mid_y, 1.25);
            paint_left_head(window, l, mid_y, 5., 3.5);
            paint_right_head(window, r, mid_y, 5., 3.5);
        }
        ExtArrowKind::DoubleRight => {
            paint_seg(window, l, mid_y - px(1.6), r - px(2.5), mid_y - px(1.6), 1.15);
            paint_seg(window, l, mid_y + px(1.6), r - px(2.5), mid_y + px(1.6), 1.15);
            paint_right_head(window, r, mid_y, 5.5, 4.5);
        }
        ExtArrowKind::DoubleLeft => {
            paint_seg(window, l + px(2.5), mid_y - px(1.6), r, mid_y - px(1.6), 1.15);
            paint_seg(window, l + px(2.5), mid_y + px(1.6), r, mid_y + px(1.6), 1.15);
            paint_left_head(window, l, mid_y, 5.5, 4.5);
        }
        ExtArrowKind::DoubleLeftRight => {
            paint_seg(window, l + px(2.5), mid_y - px(1.6), r - px(2.5), mid_y - px(1.6), 1.15);
            paint_seg(window, l + px(2.5), mid_y + px(1.6), r - px(2.5), mid_y + px(1.6), 1.15);
            paint_left_head(window, l, mid_y, 5.5, 4.5);
            paint_right_head(window, r, mid_y, 5.5, 4.5);
        }
        ExtArrowKind::Mapsto => {
            paint_seg(window, l, mid_y - px(3.5), l, mid_y + px(3.5), 1.25);
            paint_seg(window, l, mid_y, r - px(1.), mid_y, 1.25);
            paint_right_head(window, r, mid_y, 5., 3.5);
        }
        ExtArrowKind::HookRight => {
            paint_seg(window, l + px(2.), mid_y - px(3.), l, mid_y - px(1.5), 1.2);
            paint_seg(window, l, mid_y - px(1.5), l + px(2.), mid_y, 1.2);
            paint_seg(window, l + px(2.), mid_y, r - px(1.), mid_y, 1.25);
            paint_right_head(window, r, mid_y, 5., 3.5);
        }
        ExtArrowKind::HookLeft => {
            paint_seg(window, r - px(2.), mid_y - px(3.), r, mid_y - px(1.5), 1.2);
            paint_seg(window, r, mid_y - px(1.5), r - px(2.), mid_y, 1.2);
            paint_seg(window, l + px(1.), mid_y, r - px(2.), mid_y, 1.25);
            paint_left_head(window, l, mid_y, 5., 3.5);
        }
        ExtArrowKind::TwoHeadRight => {
            paint_seg(window, l, mid_y, r - px(1.), mid_y, 1.25);
            paint_right_head(window, r, mid_y, 5., 3.5);
            paint_right_head(window, r - px(4.), mid_y, 5., 3.5);
        }
        ExtArrowKind::TwoHeadLeft => {
            paint_seg(window, l + px(1.), mid_y, r, mid_y, 1.25);
            paint_left_head(window, l, mid_y, 5., 3.5);
            paint_left_head(window, l + px(4.), mid_y, 5., 3.5);
        }
        ExtArrowKind::Equal => {
            paint_seg(window, l, mid_y - px(1.6), r, mid_y - px(1.6), 1.2);
            paint_seg(window, l, mid_y + px(1.6), r, mid_y + px(1.6), 1.2);
        }
    }
}

fn parse_css_color(spec: &str) -> Option<gpui::Hsla> {
    let s = spec.trim();
    if let Some(hex) = s.strip_prefix('#') {
        let val = match hex.len() {
            3 => {
                let b = hex.as_bytes();
                let r = u32::from_str_radix(std::str::from_utf8(&[b[0], b[0]]).ok()?, 16).ok()?;
                let g = u32::from_str_radix(std::str::from_utf8(&[b[1], b[1]]).ok()?, 16).ok()?;
                let bl = u32::from_str_radix(std::str::from_utf8(&[b[2], b[2]]).ok()?, 16).ok()?;
                (r << 16) | (g << 8) | bl
            }
            6 => u32::from_str_radix(hex, 16).ok()?,
            _ => return None,
        };
        return Some(gpui::rgb(val).into());
    }
    let val = match s.to_ascii_lowercase().as_str() {
        "black" => 0x000000,
        "grey" | "gray" => 0x808080,
        "silver" => 0xC0C0C0,
        "white" => 0xFFFFFF,
        "maroon" => 0x800000,
        "red" => 0xFF0000,
        "yellow" => 0xFFFF00,
        "lime" => 0x00FF00,
        "olive" => 0x808000,
        "green" => 0x008000,
        "teal" => 0x008080,
        "aqua" | "cyan" => 0x00FFFF,
        "blue" => 0x0000FF,
        "navy" => 0x000080,
        "purple" => 0x800080,
        "fuchsia" | "magenta" => 0xFF00FF,
        "orange" => 0xFFA500,
        "brown" => 0xA52A2A,
        "pink" => 0xFFC0CB,
        _ => return None,
    };
    Some(gpui::rgb(val).into())
}

// ---------------------------------------------------------------------------
// Recursive-descent LaTeX math parser
// ---------------------------------------------------------------------------

struct MathParser<'a> {
    chars: Vec<char>,
    pos: usize,
    _marker: std::marker::PhantomData<&'a str>,
}

fn parse_latex(src: &str) -> Vec<MathNode> {
    let mut p =
        MathParser { chars: src.chars().collect(), pos: 0, _marker: std::marker::PhantomData };
    p.parse_until(&[])
}

impl<'a> MathParser<'a> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn skip_ws(&mut self) {
        loop {
            while self.peek().is_some_and(char::is_whitespace) {
                self.pos += 1;
            }
            if self.peek() == Some('%') {
                while let Some(c) = self.peek() {
                    self.pos += 1;
                    if c == '\n' {
                        break;
                    }
                }
                continue;
            }
            break;
        }
    }

    fn starts_with(&self, s: &str) -> bool {
        for (i, c) in (self.pos..).zip(s.chars()) {
            if self.chars.get(i).copied() != Some(c) {
                return false;
            }
        }
        true
    }

    fn parse_until(&mut self, stops: &[&str]) -> Vec<MathNode> {
        let mut out = Vec::new();
        let mut expect_unary = true;
        while self.pos < self.chars.len() {
            self.skip_ws();
            if self.pos >= self.chars.len() {
                break;
            }
            if stops.iter().any(|s| self.starts_with(s)) {
                break;
            }
            if self.peek() == Some('}') {
                break;
            }
            if let Some(node) = self.parse_scripted_atom(expect_unary) {
                expect_unary = matches!(
                    &node,
                    MathNode::Op(_) | MathNode::Newline | MathNode::Space(_)
                ) || matches!(&node, MathNode::Ident(s) if matches!(s.as_str(), "(" | "[" | "{"))
                    || matches!(
                        &node,
                        MathNode::Text(s)
                            if s.ends_with(", ") || s.ends_with("; ") || s.ends_with(": ")
                    );
                out.push(node);
            }
        }
        out
    }

    fn parse_scripted_atom(&mut self, expect_unary: bool) -> Option<MathNode> {
        let mut base = self.parse_atom(expect_unary)?;
        let mut sup: Option<Vec<MathNode>> = None;
        let mut sub: Option<Vec<MathNode>> = None;
        loop {
            self.skip_ws();
            if self.starts_with("\\limits") {
                self.pos += 7;
                continue;
            }
            if self.starts_with("\\nolimits") {
                self.pos += 9;
                continue;
            }
            match self.peek() {
                Some('^') if sup.is_none() => {
                    self.next();
                    sup = Some(self.parse_arg());
                }
                Some('_') if sub.is_none() => {
                    self.next();
                    sub = Some(self.parse_arg());
                }
                _ => break,
            }
        }
        if sup.is_some() || sub.is_some() {
            if let MathNode::BigOp { sym, sub: None, sup: None } = base {
                base = MathNode::BigOp { sym, sub, sup };
            } else {
                base = MathNode::SupSub { base: Box::new(base), sup, sub };
            }
        }
        Some(base)
    }

    fn parse_arg(&mut self) -> Vec<MathNode> {
        self.skip_ws();
        if self.peek() == Some('{') {
            self.next();
            let nodes = self.parse_until(&[]);
            if self.peek() == Some('}') {
                self.next();
            }
            nodes
        } else if let Some(c) = self.peek()
            && c.is_ascii_digit()
        {
            self.next();
            vec![MathNode::Number(c.to_string())]
        } else if let Some(atom) = self.parse_atom(true) {
            vec![atom]
        } else {
            Vec::new()
        }
    }

    fn parse_bracket_arg(&mut self) -> Option<Vec<MathNode>> {
        self.skip_ws();
        if self.peek() != Some('[') {
            return None;
        }
        self.next();
        let nodes = self.parse_until(&["]"]);
        if self.peek() == Some(']') {
            self.next();
        }
        Some(nodes)
    }

    fn parse_raw_braced(&mut self) -> String {
        self.skip_ws();
        if self.peek() != Some('{') {
            return String::new();
        }
        self.next();
        let mut depth = 1usize;
        let mut out = String::new();
        while let Some(c) = self.next() {
            match c {
                '{' => {
                    depth += 1;
                    out.push(c);
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push(c);
                }
                _ => out.push(c),
            }
        }
        out
    }

    fn parse_atom(&mut self, expect_unary: bool) -> Option<MathNode> {
        self.skip_ws();
        let ch = self.next()?;
        match ch {
            '{' => {
                let inner = self.parse_until(&[]);
                if self.peek() == Some('}') {
                    self.next();
                }
                Some(MathNode::Delim { left: String::new(), right: String::new(), body: inner })
            }
            '\\' => self.parse_command(),
            '0'..='9' => {
                let mut num = String::from(ch);
                while let Some(c) = self.peek() {
                    if c.is_ascii_digit() || c == '.' {
                        num.push(c);
                        self.next();
                    } else {
                        break;
                    }
                }
                Some(MathNode::Number(num))
            }
            '+' if expect_unary => Some(MathNode::Text("+".to_owned())),
            '-' if expect_unary => Some(MathNode::Text("\u{2212}".to_owned())),
            '+' | '=' | '<' | '>' => Some(MathNode::Op(ch.to_string())),
            '-' => Some(MathNode::Op("\u{2212}".to_owned())),
            '*' => Some(MathNode::Op("\u{00b7}".to_owned())),
            ',' | ';' | ':' => Some(MathNode::Text(format!("{ch} "))),
            other => Some(MathNode::Ident(other.to_string())),
        }
    }

    fn parse_command(&mut self) -> Option<MathNode> {
        let first = self.peek()?;
        if !first.is_ascii_alphabetic() {
            self.next();
            return Some(match first {
                ',' => MathNode::Space(0.18),
                ';' | ':' | ' ' => MathNode::Space(0.28),
                '!' => MathNode::Space(0.0),
                '{' | '}' | '%' | '$' | '#' | '&' | '_' => MathNode::Text(first.to_string()),
                '|' => MathNode::Text("\u{2016}".to_owned()),
                '\\' => MathNode::Newline,
                _ => MathNode::Text(first.to_string()),
            });
        }
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_alphabetic() {
                name.push(c);
                self.next();
            } else {
                break;
            }
        }
        match name.as_str() {
            "frac" | "dfrac" | "tfrac" => {
                let num = self.parse_arg();
                let den = self.parse_arg();
                Some(MathNode::Frac { num, den })
            }
            "binom" | "dbinom" | "tbinom" => {
                let n = self.parse_arg();
                let k = self.parse_arg();
                Some(MathNode::Binom { n, k })
            }
            "underline" => Some(MathNode::Underline(self.parse_arg())),
            "substack" => {
                let body = self.parse_arg();
                Some(MathNode::Delim { left: String::new(), right: String::new(), body })
            }
            "sqrt" => {
                let index = self.parse_bracket_arg();
                let body = self.parse_arg();
                Some(MathNode::Sqrt { index, body })
            }
            "left" => {
                let left = self.parse_delimiter();
                let body = self.parse_until(&["\\right"]);
                let right = if self.starts_with("\\right") {
                    self.pos += 6;
                    self.parse_delimiter()
                } else {
                    String::new()
                };
                Some(MathNode::Delim { left, right, body })
            }
            "begin" => {
                let env = self.parse_raw_braced();
                Some(self.parse_environment(&env))
            }
            "text" | "textrm" | "mathrm" | "operatorname" => {
                let text = self.parse_raw_braced();
                Some(MathNode::Text(text))
            }
            "mathbf" => {
                let body = self.parse_arg();
                Some(MathNode::Styled { bold: true, upright: true, body })
            }
            "boldsymbol" | "bm" => {
                let body = self.parse_arg();
                Some(MathNode::Styled { bold: true, upright: false, body })
            }
            "mathbb" => {
                let raw = self.parse_raw_braced();
                let mapped: String = raw.chars().map(to_blackboard).collect();
                Some(MathNode::Text(mapped))
            }
            "mathcal" | "mathscr" => {
                let body = self.parse_arg();
                Some(MathNode::Styled { bold: false, upright: false, body })
            }
            "hat" | "widehat" => {
                Some(MathNode::Accent { glyph: "\u{005e}", overbar: false, body: self.parse_arg() })
            }
            "bar" | "overline" => {
                Some(MathNode::Accent { glyph: "", overbar: true, body: self.parse_arg() })
            }
            "vec" => {
                Some(MathNode::Accent { glyph: "\u{2192}", overbar: false, body: self.parse_arg() })
            }
            "tilde" | "widetilde" => {
                Some(MathNode::Accent { glyph: "~", overbar: false, body: self.parse_arg() })
            }
            "dot" => {
                Some(MathNode::Accent { glyph: "\u{02d9}", overbar: false, body: self.parse_arg() })
            }
            "ddot" => {
                Some(MathNode::Accent { glyph: "\u{00a8}", overbar: false, body: self.parse_arg() })
            }
            "eqref" => {
                let lbl = self.parse_raw_braced();
                Some(MathNode::Text(format!("({})", lbl.trim())))
            }
            "ref" => {
                let lbl = self.parse_raw_braced();
                Some(MathNode::Text(lbl.trim().to_owned()))
            }
            "require" => {
                let _ = self.parse_raw_braced();
                Some(MathNode::Space(0.0))
            }
            "verb" => {
                let delim = self.next()?;
                let mut raw = String::new();
                while let Some(c) = self.next() {
                    if c == delim {
                        break;
                    }
                    raw.push(c);
                }
                Some(MathNode::Code(raw))
            }
            "cancel" => Some(MathNode::Strike {
                flags: StrikeFlags { up_diag: true, ..Default::default() },
                label: None,
                body: self.parse_arg(),
            }),
            "bcancel" => Some(MathNode::Strike {
                flags: StrikeFlags { down_diag: true, ..Default::default() },
                label: None,
                body: self.parse_arg(),
            }),
            "xcancel" => Some(MathNode::Strike {
                flags: StrikeFlags { up_diag: true, down_diag: true, ..Default::default() },
                label: None,
                body: self.parse_arg(),
            }),
            "cancelto" => {
                let label = self.parse_arg();
                let body = self.parse_arg();
                Some(MathNode::Strike {
                    flags: StrikeFlags { up_diag: true, ..Default::default() },
                    label: Some(label),
                    body,
                })
            }
            "enclose" => {
                let spec = self.parse_raw_braced();
                let body = self.parse_arg();
                let mut flags = StrikeFlags::default();
                for part in spec.split(',') {
                    match part.trim() {
                        "horizontalstrike" => flags.horiz = true,
                        "verticalstrike" => flags.vert = true,
                        "updiagonalstrike" => flags.up_diag = true,
                        "downdiagonalstrike" => flags.down_diag = true,
                        _ => {}
                    }
                }
                Some(MathNode::Strike { flags, label: None, body })
            }
            "color" | "textcolor" => {
                let spec = self.parse_raw_braced();
                let body = self.parse_arg();
                if let Some(c) = parse_css_color(&spec) {
                    Some(MathNode::Colored(c, body))
                } else {
                    Some(MathNode::Delim { left: String::new(), right: String::new(), body })
                }
            }
            "fbox" | "boxed" => Some(MathNode::Boxed(self.parse_arg())),
            "xrightarrow" => Some(self.parse_ext_arrow(ExtArrowKind::Right)),
            "xleftarrow" => Some(self.parse_ext_arrow(ExtArrowKind::Left)),
            "xleftrightarrow" => Some(self.parse_ext_arrow(ExtArrowKind::LeftRight)),
            "xRightarrow" => Some(self.parse_ext_arrow(ExtArrowKind::DoubleRight)),
            "xLeftarrow" => Some(self.parse_ext_arrow(ExtArrowKind::DoubleLeft)),
            "xLeftrightarrow" => Some(self.parse_ext_arrow(ExtArrowKind::DoubleLeftRight)),
            "xhookrightarrow" => Some(self.parse_ext_arrow(ExtArrowKind::HookRight)),
            "xhookleftarrow" => Some(self.parse_ext_arrow(ExtArrowKind::HookLeft)),
            "xmapsto" => Some(self.parse_ext_arrow(ExtArrowKind::Mapsto)),
            "xtwoheadrightarrow" => Some(self.parse_ext_arrow(ExtArrowKind::TwoHeadRight)),
            "xtwoheadleftarrow" => Some(self.parse_ext_arrow(ExtArrowKind::TwoHeadLeft)),
            "xlongequal" => Some(self.parse_ext_arrow(ExtArrowKind::Equal)),
            "overset" => {
                let top = self.parse_arg();
                let base = self.parse_arg();
                Some(MathNode::Overset { top, base })
            }
            "pmod" => {
                let mut body = vec![MathNode::Text("mod ".to_owned())];
                body.extend(self.parse_arg());
                Some(MathNode::Delim { left: "(".to_owned(), right: ")".to_owned(), body })
            }
            "bmod" => Some(MathNode::Op("mod".to_owned())),
            "middle" | "bigl" | "bigr" | "Bigl" | "Bigr" | "biggl" | "biggr" | "Biggl"
            | "Biggr" => Some(MathNode::Text(self.parse_delimiter())),
            "LaTeX" => Some(MathNode::Text("LaTeX".to_owned())),
            "overparen" => {
                Some(MathNode::Accent { glyph: "\u{2322}", overbar: false, body: self.parse_arg() })
            }
            "check" => {
                Some(MathNode::Accent { glyph: "\u{02c7}", overbar: false, body: self.parse_arg() })
            }
            "breve" => {
                Some(MathNode::Accent { glyph: "\u{02d8}", overbar: false, body: self.parse_arg() })
            }
            "grave" => {
                Some(MathNode::Accent { glyph: "\u{0060}", overbar: false, body: self.parse_arg() })
            }
            "acute" => {
                Some(MathNode::Accent { glyph: "\u{00b4}", overbar: false, body: self.parse_arg() })
            }
            "overbrace" => {
                Some(MathNode::Accent { glyph: "\u{23de}", overbar: false, body: self.parse_arg() })
            }
            "underbrace" => Some(MathNode::Underline(self.parse_arg())),
            "not" => {
                self.skip_ws();
                match self.peek() {
                    Some('>') => {
                        self.next();
                        Some(MathNode::Op("\u{226f}".to_owned()))
                    }
                    Some('<') => {
                        self.next();
                        Some(MathNode::Op("\u{226e}".to_owned()))
                    }
                    Some('=') => {
                        self.next();
                        Some(MathNode::Op("\u{2260}".to_owned()))
                    }
                    _ => Some(MathNode::Text("\u{00ac}".to_owned())),
                }
            }
            "hline" | "notag" | "nonumber" => Some(MathNode::Space(0.0)),
            "bigodot" => Some(MathNode::BigOp { sym: "\u{2a00}", sub: None, sup: None }),
            "bigotimes" => Some(MathNode::BigOp { sym: "\u{2a02}", sub: None, sup: None }),
            "bigoplus" => Some(MathNode::BigOp { sym: "\u{2a01}", sub: None, sup: None }),
            "bigvee" => Some(MathNode::BigOp { sym: "\u{22c1}", sub: None, sup: None }),
            "bigwedge" => Some(MathNode::BigOp { sym: "\u{22c0}", sub: None, sup: None }),
            "LARGE" | "Large" | "large" | "small" | "normalsize" | "tiny" | "scriptsize"
            | "footnotesize" | "huge" | "Huge" => Some(MathNode::Space(0.0)),
            "quad" => Some(MathNode::Space(0.9)),
            "qquad" => Some(MathNode::Space(1.8)),
            "limits" | "nolimits" | "displaystyle" | "textstyle" => Some(MathNode::Space(0.0)),
            "sum" => Some(MathNode::BigOp { sym: "\u{2211}", sub: None, sup: None }),
            "prod" => Some(MathNode::BigOp { sym: "\u{220f}", sub: None, sup: None }),
            "int" => Some(MathNode::BigOp { sym: "\u{222b}", sub: None, sup: None }),
            "iint" => Some(MathNode::BigOp { sym: "\u{222c}", sub: None, sup: None }),
            "iiint" => Some(MathNode::BigOp { sym: "\u{222d}", sub: None, sup: None }),
            "oint" => Some(MathNode::BigOp { sym: "\u{222e}", sub: None, sup: None }),
            "oiint" => Some(MathNode::BigOp { sym: "\u{222f}", sub: None, sup: None }),
            "oiiint" => Some(MathNode::BigOp { sym: "\u{2230}", sub: None, sup: None }),
            "bigcup" => Some(MathNode::BigOp { sym: "\u{22c3}", sub: None, sup: None }),
            "bigcap" => Some(MathNode::BigOp { sym: "\u{22c2}", sub: None, sup: None }),
            "lim" => Some(MathNode::BigOp { sym: "lim", sub: None, sup: None }),
            other => {
                if let Some(op) = lookup_operator(other) {
                    Some(MathNode::Op(op.to_owned()))
                } else if let Some(sym) = lookup_symbol(other) {
                    Some(MathNode::Ident(sym.to_owned()))
                } else if is_std_func(other) {
                    Some(MathNode::Text(other.to_owned()))
                } else {
                    Some(MathNode::Text(format!("\\{other}")))
                }
            }
        }
    }

    fn parse_ext_arrow(&mut self, kind: ExtArrowKind) -> MathNode {
        let bottom = self.parse_bracket_arg();
        let top = self.parse_arg();
        MathNode::ExtArrow { kind, top, bottom }
    }

    fn parse_delimiter(&mut self) -> String {
        self.skip_ws();
        let Some(c) = self.next() else { return String::new() };
        match c {
            '.' => String::new(),
            '\\' => {
                let mut cmd = String::new();
                while let Some(ch) = self.peek() {
                    if ch.is_ascii_alphabetic() {
                        cmd.push(ch);
                        self.next();
                    } else {
                        break;
                    }
                }
                if cmd.is_empty() {
                    match self.next() {
                        Some('{') => "{".to_owned(),
                        Some('}') => "}".to_owned(),
                        Some('|') => "\u{2016}".to_owned(),
                        Some(other) => other.to_string(),
                        None => String::new(),
                    }
                } else {
                    match cmd.as_str() {
                        "langle" => "\u{27e8}".to_owned(),
                        "rangle" => "\u{27e9}".to_owned(),
                        "lfloor" => "\u{230a}".to_owned(),
                        "rfloor" => "\u{230b}".to_owned(),
                        "lceil" => "\u{2308}".to_owned(),
                        "rceil" => "\u{2309}".to_owned(),
                        _ => cmd,
                    }
                }
            }
            other => other.to_string(),
        }
    }

    fn parse_environment(&mut self, env: &str) -> MathNode {
        if env == "CD" {
            return self.parse_cd_environment();
        }
        // Environments like `\begin{array}{l}` take a mandatory column-spec group right after the
        // environment name; consume it so it does not leak into the first cell.
        let mut col_bars = Vec::new();
        let mut row_bars = Vec::new();
        if matches!(env, "array" | "tabular") {
            let spec = self.parse_raw_braced();
            let mut col = 0usize;
            for ch in spec.chars() {
                match ch {
                    '|' => col_bars.push(col),
                    'l' | 'c' | 'r' | 'p' => col += 1,
                    _ => {}
                }
            }
        }
        let end_tag = format!("\\end{{{env}}}");
        let mut rows: Vec<Vec<Vec<MathNode>>> = Vec::new();
        let mut cur_row: Vec<Vec<MathNode>> = Vec::new();
        while self.pos < self.chars.len() && !self.starts_with(&end_tag) {
            self.skip_ws();
            if cur_row.is_empty() && self.starts_with("\\hline") {
                self.pos += 6;
                row_bars.push(rows.len());
                continue;
            }
            let cell = self.parse_until(&["&", "\\\\", &end_tag]);
            cur_row.push(cell);
            if self.starts_with("&") {
                self.pos += 1;
            } else if self.starts_with("\\\\") {
                self.pos += 2;
                rows.push(std::mem::take(&mut cur_row));
            } else {
                break;
            }
        }
        if !cur_row.is_empty() {
            rows.push(cur_row);
        }
        if self.starts_with(&end_tag) {
            self.pos += end_tag.chars().count();
        }
        let (left, right) = match env {
            "pmatrix" => ("(", ")"),
            "bmatrix" => ("[", "]"),
            "Bmatrix" => ("{", "}"),
            "vmatrix" => ("|", "|"),
            "Vmatrix" => ("\u{2016}", "\u{2016}"),
            "cases" => ("{", ""),
            _ => ("", ""),
        };
        let aligned =
            matches!(env, "aligned" | "align" | "align*" | "eqnarray" | "gather" | "gathered");
        MathNode::Matrix { left, right, aligned, rows, col_bars, row_bars }
    }

    fn parse_cd_environment(&mut self) -> MathNode {
        let end_tag = "\\end{CD}";
        let mut raw = String::new();
        while self.pos < self.chars.len() && !self.starts_with(end_tag) {
            if let Some(c) = self.next() {
                raw.push(c);
            }
        }
        if self.starts_with(end_tag) {
            self.pos += end_tag.chars().count();
        }
        let mut rows: Vec<Vec<Vec<MathNode>>> = Vec::new();
        for line in raw.split("\\\\") {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut cells: Vec<Vec<MathNode>> = Vec::new();
            let mut cur = String::new();
            let chars: Vec<char> = line.chars().collect();
            let mut i = 0;
            while i < chars.len() {
                if chars[i] == '@' && i + 1 < chars.len() {
                    if !cur.trim().is_empty() {
                        cells.push(parse_latex(cur.trim()));
                        cur.clear();
                    }
                    let kind = chars[i + 1];
                    i += 2;
                    match kind {
                        '.' => cells.push(vec![MathNode::Space(1.2)]),
                        '=' => cells.push(vec![MathNode::Op("\u{2550}".to_owned())]),
                        '|' => cells.push(vec![MathNode::Op("\u{2551}".to_owned())]),
                        '>' | '<' | 'V' | 'A' => {
                            let mut parts: [String; 2] = [String::new(), String::new()];
                            let mut part_idx = 0usize;
                            while i < chars.len() && part_idx < 2 {
                                if chars[i] == kind {
                                    part_idx += 1;
                                    i += 1;
                                } else {
                                    parts[part_idx].push(chars[i]);
                                    i += 1;
                                }
                            }
                            let arrow = match kind {
                                '>' => "\u{27f6}",
                                '<' => "\u{27f5}",
                                'V' => "\u{2193}",
                                _ => "\u{2191}",
                            };
                            let lbl = if !parts[0].trim().is_empty() {
                                parts[0].trim()
                            } else {
                                parts[1].trim()
                            };
                            if lbl.is_empty() {
                                cells.push(vec![MathNode::Op(arrow.to_owned())]);
                            } else {
                                cells.push(vec![MathNode::Overset {
                                    top: parse_latex(lbl),
                                    base: vec![MathNode::Op(arrow.to_owned())],
                                }]);
                            }
                        }
                        other => cur.push(other),
                    }
                } else {
                    cur.push(chars[i]);
                    i += 1;
                }
            }
            if !cur.trim().is_empty() {
                cells.push(parse_latex(cur.trim()));
            }
            if !cells.is_empty() {
                rows.push(cells);
            }
        }
        MathNode::Matrix {
            left: "",
            right: "",
            aligned: false,
            rows,
            col_bars: Vec::new(),
            row_bars: Vec::new(),
        }
    }
}

fn to_blackboard(c: char) -> char {
    match c {
        'R' => '\u{211d}',
        'N' => '\u{2115}',
        'Z' => '\u{2124}',
        'Q' => '\u{211a}',
        'C' => '\u{2102}',
        'H' => '\u{210d}',
        'P' => '\u{2119}',
        other => other,
    }
}

fn is_std_func(name: &str) -> bool {
    matches!(
        name,
        "sin"
            | "cos"
            | "tan"
            | "cot"
            | "sec"
            | "csc"
            | "arcsin"
            | "arccos"
            | "arctan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "log"
            | "ln"
            | "lg"
            | "exp"
            | "max"
            | "min"
            | "sup"
            | "inf"
            | "det"
            | "dim"
            | "ker"
            | "gcd"
            | "arg"
            | "deg"
            | "Pr"
            | "mod"
            | "bmod"
    )
}

fn lookup_operator(name: &str) -> Option<&'static str> {
    Some(match name {
        "pm" => "\u{00b1}",
        "mp" => "\u{2213}",
        "times" => "\u{00d7}",
        "div" => "\u{00f7}",
        "cdot" => "\u{00b7}",
        "le" | "leq" => "\u{2264}",
        "ge" | "geq" => "\u{2265}",
        "ne" | "neq" => "\u{2260}",
        "approx" => "\u{2248}",
        "equiv" => "\u{2261}",
        "sim" => "\u{223c}",
        "simeq" => "\u{2243}",
        "cong" => "\u{2245}",
        "propto" => "\u{221d}",
        "in" => "\u{2208}",
        "notin" => "\u{2209}",
        "subset" => "\u{2282}",
        "subseteq" => "\u{2286}",
        "supset" => "\u{2283}",
        "supseteq" => "\u{2287}",
        "cup" => "\u{222a}",
        "cap" => "\u{2229}",
        "to" | "rightarrow" => "\u{2192}",
        "leftarrow" => "\u{2190}",
        "leftrightarrow" => "\u{2194}",
        "Rightarrow" | "implies" => "\u{21d2}",
        "Leftarrow" => "\u{21d0}",
        "Leftrightarrow" | "iff" => "\u{21d4}",
        "mapsto" => "\u{21a6}",
        "land" | "wedge" => "\u{2227}",
        "lor" | "vee" => "\u{2228}",
        "oplus" => "\u{2295}",
        "otimes" => "\u{2297}",
        "perp" => "\u{22a5}",
        "parallel" => "\u{2225}",
        "circ" => "\u{2218}",
        "nmid" => "\u{2224}",
        "triangleq" => "\u{225c}",
        "doteq" => "\u{2250}",
        "subsetneq" => "\u{228a}",
        "supsetneq" => "\u{228b}",
        "rightrightarrows" => "\u{21c9}",
        "vDash" => "\u{22a8}",
        "therefore" => "\u{2234}",
        "because" => "\u{2235}",
        "gets" => "\u{2190}",
        "leqslant" => "\u{2a7d}",
        "geqslant" => "\u{2a7e}",
        "ll" => "\u{226a}",
        "gg" => "\u{226b}",
        "prec" => "\u{227a}",
        "succ" => "\u{227b}",
        "mid" => "\u{2223}",
        "setminus" => "\u{2216}",
        "ni" => "\u{220b}",
        "vdash" => "\u{22a2}",
        "ngtr" => "\u{226f}",
        "nless" => "\u{226e}",
        "longleftarrow" => "\u{27f5}",
        "longrightarrow" => "\u{27f6}",
        "longleftrightarrow" => "\u{27f7}",
        "Longleftarrow" => "\u{27f8}",
        "Longrightarrow" => "\u{27f9}",
        "Longleftrightarrow" => "\u{27fa}",
        "uparrow" => "\u{2191}",
        "downarrow" => "\u{2193}",
        "updownarrow" => "\u{2195}",
        "Uparrow" => "\u{21d1}",
        "Downarrow" => "\u{21d3}",
        "Updownarrow" => "\u{21d5}",
        "swarrow" => "\u{2199}",
        "nearrow" => "\u{2197}",
        "searrow" => "\u{2198}",
        "nwarrow" => "\u{2196}",
        _ => return None,
    })
}

fn lookup_symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => "\u{03b1}",
        "beta" => "\u{03b2}",
        "gamma" => "\u{03b3}",
        "delta" => "\u{03b4}",
        "epsilon" | "varepsilon" => "\u{03b5}",
        "zeta" => "\u{03b6}",
        "eta" => "\u{03b7}",
        "theta" | "vartheta" => "\u{03b8}",
        "iota" => "\u{03b9}",
        "kappa" => "\u{03ba}",
        "varkappa" => "\u{03f0}",
        "lambda" => "\u{03bb}",
        "mu" => "\u{03bc}",
        "nu" => "\u{03bd}",
        "xi" => "\u{03be}",
        "omicron" => "\u{03bf}",
        "pi" => "\u{03c0}",
        "varpi" => "\u{03d6}",
        "rho" | "varrho" => "\u{03c1}",
        "sigma" => "\u{03c3}",
        "varsigma" => "\u{03c2}",
        "tau" => "\u{03c4}",
        "upsilon" => "\u{03c5}",
        "phi" | "varphi" => "\u{03c6}",
        "chi" => "\u{03c7}",
        "psi" => "\u{03c8}",
        "omega" => "\u{03c9}",
        "Alpha" => "\u{0391}",
        "Beta" => "\u{0392}",
        "Gamma" | "varGamma" => "\u{0393}",
        "Delta" | "varDelta" => "\u{0394}",
        "Epsilon" => "\u{0395}",
        "Zeta" => "\u{0396}",
        "Eta" => "\u{0397}",
        "Theta" | "varTheta" => "\u{0398}",
        "Iota" => "\u{0399}",
        "Kappa" => "\u{039a}",
        "Lambda" | "varLambda" => "\u{039b}",
        "Mu" => "\u{039c}",
        "Nu" => "\u{039d}",
        "Xi" | "varXi" => "\u{039e}",
        "Omicron" => "\u{039f}",
        "Pi" | "varPi" => "\u{03a0}",
        "Rho" => "\u{03a1}",
        "Sigma" | "varSigma" => "\u{03a3}",
        "Tau" => "\u{03a4}",
        "Upsilon" | "varUpsilon" => "\u{03a5}",
        "Phi" | "varPhi" => "\u{03a6}",
        "Chi" => "\u{03a7}",
        "Psi" | "varPsi" => "\u{03a8}",
        "Omega" | "varOmega" => "\u{03a9}",
        "infty" | "infin" => "\u{221e}",
        "partial" => "\u{2202}",
        "nabla" | "grad" => "\u{2207}",
        "forall" => "\u{2200}",
        "exists" | "exist" => "\u{2203}",
        "bot" => "\u{22a5}",
        "top" => "\u{22a4}",
        "emptyset" | "varnothing" => "\u{2205}",
        "neg" | "lnot" => "\u{00ac}",
        "cdots" => "\u{22ef}",
        "ldots" | "dots" => "\u{2026}",
        "vdots" => "\u{22ee}",
        "ddots" => "\u{22f1}",
        "angle" => "\u{2220}",
        "triangle" => "\u{25b3}",
        "degree" => "\u{00b0}",
        "hbar" | "hslash" => "\u{210f}",
        "ell" => "\u{2113}",
        "eth" => "\u{00f0}",
        "mho" => "\u{2127}",
        "prime" => "\u{2032}",
        "lbrace" => "{",
        "rbrace" => "}",
        "lVert" | "rVert" => "\u{2016}",
        "lvert" | "rvert" => "|",
        "Re" => "\u{211c}",
        "Im" => "\u{2111}",
        "aleph" => "\u{2135}",
        "star" => "\u{22c6}",
        "dagger" => "\u{2020}",
        "langle" => "\u{27e8}",
        "rangle" => "\u{27e9}",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_inline_latex_symbols_and_scripts() {
        assert_eq!(
            format_inline_latex(r"\alpha^2 + \beta_1"),
            "\u{03b1}\u{00b2} + \u{03b2}\u{2081}"
        );
        assert_eq!(format_inline_latex(r"\frac{1}{2} + \sqrt{x}"), "\u{00bd} + \u{221a}x");
    }

    #[test]
    fn extracts_display_math_tags() {
        let (body, tag) = extract_math_tag(r"\int_0^1 x^2 \,\mathrm{d}x = \frac{1}{3} \tag{1}");
        assert_eq!(body.trim(), r"\int_0^1 x^2 \,\mathrm{d}x = \frac{1}{3}");
        assert_eq!(tag.as_deref(), Some("(1)"));

        let (body2, tag2) = extract_math_tag(r"E = mc^2 \tag*{A.1}");
        assert_eq!(body2.trim(), "E = mc^2");
        assert_eq!(tag2.as_deref(), Some("A.1"));
    }

    #[test]
    fn parses_limits_unary_minus_binom_and_multiline() {
        assert_eq!(format_inline_latex(r"x^{-1}"), "x\u{207b}\u{00b9}");
        let nodes = parse_latex(r"\sum\limits_{i=1}^{n} \binom{n}{k}");
        assert!(matches!(nodes[0], MathNode::BigOp { sub: Some(_), sup: Some(_), .. }));
        assert!(matches!(nodes[1], MathNode::Binom { .. }));
        let lines = parse_latex(r"a = 1 \\ b = 2");
        assert!(lines.iter().any(|n| matches!(n, MathNode::Newline)));
        // `\begin{array}{l}` consumes `{l}` column spec; `\oiint` and `\varPhi` resolve cleanly.
        let maxwell = parse_latex(
            r"\left\{\begin{array}{l}\oiint_{\partial\Omega} \varPhi\end{array}\right.",
        );
        assert_eq!(maxwell.len(), 1);
        let inline = format_inline_latex(r"\oiint_{\partial\Omega} \varPhi");
        assert!(inline.contains('\u{222f}') && inline.contains('\u{03a6}'));
        assert_eq!(Editor::inline_math_at_caret("see $x^{y^z}$ here", 8), Some("x^{y^z}"));
        assert_eq!(Editor::inline_math_at_caret("see $x^{y^z}$ here", 2), None);
        assert_eq!(Editor::inline_math_at_caret("see $$x^2$$ here", 7), None);
        let quoted = ">效果:\n>$$\n>x=a_0+\\frac{1}{2}\n>$$";
        let pos_in_math = quoted.find("a_0").expect("a_0");
        assert_eq!(
            Editor::display_math_at_caret(quoted, pos_in_math).as_deref(),
            Some("x=a_0+\\frac{1}{2}")
        );
        assert_eq!(Editor::display_math_at_caret(quoted, 1), None);
        assert_eq!(Editor::display_math_at_caret("code `$$x^2$$` here", 9), None);
    }

    #[test]
    fn parses_extensible_arrows_with_optional_subscripts() {
        let src = concat!(
            r"\text{文件名} \xrightarrow{\text{哈希函数}} \text{哈希值} ",
            r"\xrightarrow[\text{下}]{\text{上}} \text{条目}",
        );
        let nodes = parse_latex(src);
        assert_eq!(nodes.len(), 5);
        let MathNode::ExtArrow { kind, top, bottom } = &nodes[1] else {
            panic!("expected ExtArrow at index 1");
        };
        assert_eq!(*kind, ExtArrowKind::Right);
        assert!(!top.is_empty() && bottom.is_none());
        let MathNode::ExtArrow { kind, top, bottom } = &nodes[3] else {
            panic!("expected ExtArrow at index 3");
        };
        assert_eq!(*kind, ExtArrowKind::Right);
        assert!(!top.is_empty() && bottom.as_ref().is_some_and(|b| !b.is_empty()));
        let inline =
            format_inline_latex(r"A \xrightarrow{f} B \xleftarrow[g]{h} C \xRightarrow{k} D");
        assert!(inline.contains('\u{27f6}') && inline.contains("(f)"), "{inline}");
        assert!(inline.contains('\u{27f5}') && inline.contains("(h)[g]"), "{inline}");
        assert!(inline.contains('\u{27f9}') && inline.contains("(k)"), "{inline}");
    }
}
