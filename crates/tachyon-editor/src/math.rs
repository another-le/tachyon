//! Pure-Rust LaTeX math parser and native GPUI 2D formula renderer.
//!
//! - Inline math (`$...$`) is formatted via [`format_inline_latex`] into crisp Unicode mathematical
//!   notation so it flows and wraps naturally inside text lines.
//! - Display math (`$$...$$`) is parsed into a [`MathNode`] AST and rendered via
//!   [`render_display_math`] as a centered 2D GPUI element tree (stacked fractions, square roots
//!   with overbars, stacked big-operator limits, superscripts/subscripts, matrices/cases/aligned).

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent, Pixels,
    SharedString, div, prelude::*, px,
};

use crate::editor::Editor;
use crate::theme::Theme;

#[derive(Clone, Debug)]
enum MathNode {
    Ident(String),
    Number(String),
    Op(String),
    Text(String),
    Space(f32),
    Frac { num: Vec<MathNode>, den: Vec<MathNode> },
    Sqrt { index: Option<Vec<MathNode>>, body: Vec<MathNode> },
    SupSub { base: Box<MathNode>, sup: Option<Vec<MathNode>>, sub: Option<Vec<MathNode>> },
    BigOp { sym: &'static str, sub: Option<Vec<MathNode>>, sup: Option<Vec<MathNode>> },
    Delim { left: String, right: String, body: Vec<MathNode> },
    Accent { glyph: &'static str, overbar: bool, body: Vec<MathNode> },
    Matrix { left: &'static str, right: &'static str, rows: Vec<Vec<Vec<MathNode>>> },
    Styled { bold: bool, upright: bool, body: Vec<MathNode> },
}

/// Formats inline LaTeX (`$...$`) into clean Unicode mathematical text for inline flow.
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
        MathNode::Ident(s) | MathNode::Number(s) | MathNode::Text(s) => out.push_str(s),
        MathNode::Op(s) => {
            if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('(') && !out.ends_with('[') {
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
        MathNode::Matrix { left, right, rows } => {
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
        MathNode::Styled { body, .. } => render_inline_nodes(body, out),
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

/// Renders a display math block (`$$...$$`) as a centered 2D GPUI formula card. Clicking enters
/// raw editing at `offset`.
pub(crate) fn render_display_math(
    latex: &str,
    theme: &Theme,
    offset: usize,
    cx: &mut Context<Editor>,
) -> AnyElement {
    let nodes = parse_latex(latex);
    let base_sz = theme.text_size * 1.15;
    let body = if nodes.is_empty() {
        div().text_color(theme.text.muted).text_size(theme.text_size).child("$$").into_any_element()
    } else {
        render_seq(&nodes, theme, base_sz, false, false)
    };
    let editor = cx.entity();
    div()
        .w_full()
        .my_1p5()
        .py_2p5()
        .px_4()
        .rounded(theme.radius_small)
        .bg(theme.surface.code.opacity(0.45))
        .flex()
        .justify_center()
        .items_center()
        .cursor_pointer()
        .text_color(theme.text.primary)
        .child(body)
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.mouse_down(offset, event.modifiers, event.click_count, window, cx);
            });
            cx.stop_propagation();
        })
        .into_any_element()
}

fn render_seq(
    nodes: &[MathNode],
    theme: &Theme,
    size: Pixels,
    bold: bool,
    upright: bool,
) -> AnyElement {
    let mut row = div().flex().flex_row().items_center().flex_wrap();
    for node in nodes {
        row = row.child(render_node(node, theme, size, bold, upright));
    }
    row.into_any_element()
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
        MathNode::Op(s) => div()
            .px(size * 0.22)
            .text_size(size)
            .font_weight(weight)
            .text_color(color)
            .child(SharedString::from(s.clone()))
            .into_any_element(),
        MathNode::Space(em) => div().w(size * *em).into_any_element(),
        MathNode::Frac { num, den } => {
            let sub_sz = (size * 0.84).max(px(10.));
            div()
                .mx(size * 0.14)
                .flex()
                .flex_col()
                .items_center()
                .child(div().px_1().pb(px(1.)).child(render_seq(num, theme, sub_sz, bold, upright)))
                .child(div().w_full().h(px(1.)).bg(color))
                .child(div().px_1().pt(px(1.)).child(render_seq(den, theme, sub_sz, bold, upright)))
                .into_any_element()
        }
        MathNode::Sqrt { index, body } => {
            let idx_sz = (size * 0.62).max(px(9.));
            let mut row = div().mx(size * 0.08).flex().flex_row().items_end();
            if let Some(idx) = index {
                row = row.child(
                    div().mb(size * 0.45).mr(px(-2.)).child(render_seq(idx, theme, idx_sz, bold, upright)),
                );
            }
            row.child(
                div()
                    .text_size(size * 1.15)
                    .line_height(size * 1.1)
                    .text_color(color)
                    .child("\u{221a}"),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(color)
                    .px(px(2.))
                    .pt(px(1.))
                    .child(render_seq(body, theme, size * 0.96, bold, upright)),
            )
            .into_any_element()
        }
        MathNode::SupSub { base, sup, sub } => {
            let script_sz = (size * 0.68).max(px(9.));
            let base_el = render_node(base, theme, size, bold, upright);
            let scripts = div()
                .flex()
                .flex_col()
                .justify_between()
                .items_start()
                .children(sup.as_ref().map(|s| {
                    div().mb(size * 0.18).child(render_seq(s, theme, script_sz, bold, upright))
                }))
                .children(sub.as_ref().map(|s| {
                    div().mt(size * 0.12).child(render_seq(s, theme, script_sz, bold, upright))
                }));
            div().flex().flex_row().items_center().child(base_el).child(scripts).into_any_element()
        }
        MathNode::BigOp { sym, sub, sup } => {
            let lim_sz = (size * 0.66).max(px(9.));
            let op_sz = if sym.chars().count() == 1 { size * 1.55 } else { size * 1.05 };
            div()
                .mx(size * 0.18)
                .flex()
                .flex_col()
                .items_center()
                .children(sup.as_ref().map(|s| render_seq(s, theme, lim_sz, bold, upright)))
                .child(
                    div()
                        .text_size(op_sz)
                        .line_height(op_sz * 1.05)
                        .text_color(color)
                        .child(*sym),
                )
                .children(sub.as_ref().map(|s| render_seq(s, theme, lim_sz, bold, upright)))
                .into_any_element()
        }
        MathNode::Delim { left, right, body } => {
            let mut row = div().flex().flex_row().items_center();
            if !left.is_empty() {
                row = row.child(
                    div()
                        .text_size(size * 1.15)
                        .text_color(color)
                        .child(SharedString::from(left.clone())),
                );
            }
            row = row.child(render_seq(body, theme, size, bold, upright));
            if !right.is_empty() {
                row = row.child(
                    div()
                        .text_size(size * 1.15)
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
        MathNode::Matrix { left, right, rows } => {
            let cell_sz = (size * 0.92).max(px(10.));
            let mut col = div().flex().flex_col().gap_1().px_1();
            for row in rows {
                let mut r_el = div().flex().flex_row().items_center().gap_3();
                for cell in row {
                    r_el = r_el.child(render_seq(cell, theme, cell_sz, bold, upright));
                }
                col = col.child(r_el);
            }
            let delim_sz = size * (1.2 + (rows.len().min(4) as f32 - 1.0).max(0.0) * 0.45);
            let mut wrap = div().mx(size * 0.12).flex().flex_row().items_center();
            if !left.is_empty() {
                wrap = wrap.child(div().text_size(delim_sz).text_color(color).child(*left));
            }
            wrap = wrap.child(col);
            if !right.is_empty() {
                wrap = wrap.child(div().text_size(delim_sz).text_color(color).child(*right));
            }
            wrap.into_any_element()
        }
        MathNode::Styled { bold: b, upright: u, body } => {
            render_seq(body, theme, size, bold || *b, upright || *u)
        }
    }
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
    let mut p = MathParser { chars: src.chars().collect(), pos: 0, _marker: std::marker::PhantomData };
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
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
    }

    fn starts_with(&self, s: &str) -> bool {
        let mut i = self.pos;
        for c in s.chars() {
            if self.chars.get(i).copied() != Some(c) {
                return false;
            }
            i += 1;
        }
        true
    }

    fn parse_until(&mut self, stops: &[&str]) -> Vec<MathNode> {
        let mut out = Vec::new();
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
            if let Some(node) = self.parse_scripted_atom() {
                out.push(node);
            }
        }
        out
    }

    fn parse_scripted_atom(&mut self) -> Option<MathNode> {
        let mut base = self.parse_atom()?;
        let mut sup: Option<Vec<MathNode>> = None;
        let mut sub: Option<Vec<MathNode>> = None;
        loop {
            self.skip_ws();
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
        } else if let Some(atom) = self.parse_atom() {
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

    fn parse_atom(&mut self) -> Option<MathNode> {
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
            '+' | '=' | '<' | '>' => Some(MathNode::Op(ch.to_string())),
            '-' => Some(MathNode::Op("\u{2212}".to_owned())),
            '*' => Some(MathNode::Op("\u{00b7}".to_owned())),
            ',' | ';' | ':' => Some(MathNode::Text(format!("{ch} "))),
            other => Some(MathNode::Ident(other.to_string())),
        }
    }

    fn parse_command(&mut self) -> Option<MathNode> {
        let Some(first) = self.peek() else {
            return None;
        };
        if !first.is_ascii_alphabetic() {
            self.next();
            return Some(match first {
                ',' => MathNode::Space(0.18),
                ';' | ':' | ' ' => MathNode::Space(0.28),
                '!' => MathNode::Space(0.0),
                '{' | '}' | '%' | '$' | '#' | '&' | '_' => MathNode::Text(first.to_string()),
                '|' => MathNode::Text("\u{2016}".to_owned()),
                '\\' => MathNode::Space(0.6),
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
            "mathbf" | "boldsymbol" | "bm" => {
                let body = self.parse_arg();
                Some(MathNode::Styled { bold: true, upright: true, body })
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
            "hat" | "widehat" => Some(MathNode::Accent {
                glyph: "\u{005e}",
                overbar: false,
                body: self.parse_arg(),
            }),
            "bar" | "overline" => {
                Some(MathNode::Accent { glyph: "", overbar: true, body: self.parse_arg() })
            }
            "vec" => Some(MathNode::Accent {
                glyph: "\u{2192}",
                overbar: false,
                body: self.parse_arg(),
            }),
            "tilde" | "widetilde" => Some(MathNode::Accent {
                glyph: "~",
                overbar: false,
                body: self.parse_arg(),
            }),
            "dot" => Some(MathNode::Accent {
                glyph: "\u{02d9}",
                overbar: false,
                body: self.parse_arg(),
            }),
            "ddot" => Some(MathNode::Accent {
                glyph: "\u{00a8}",
                overbar: false,
                body: self.parse_arg(),
            }),
            "quad" => Some(MathNode::Space(0.9)),
            "qquad" => Some(MathNode::Space(1.8)),
            "limits" | "nolimits" | "displaystyle" | "textstyle" => Some(MathNode::Space(0.0)),
            "sum" => Some(MathNode::BigOp { sym: "\u{2211}", sub: None, sup: None }),
            "prod" => Some(MathNode::BigOp { sym: "\u{220f}", sub: None, sup: None }),
            "int" => Some(MathNode::BigOp { sym: "\u{222b}", sub: None, sup: None }),
            "iint" => Some(MathNode::BigOp { sym: "\u{222c}", sub: None, sup: None }),
            "iiint" => Some(MathNode::BigOp { sym: "\u{222d}", sub: None, sup: None }),
            "oint" => Some(MathNode::BigOp { sym: "\u{222e}", sub: None, sup: None }),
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
        let end_tag = format!("\\end{{{env}}}");
        let mut rows: Vec<Vec<Vec<MathNode>>> = Vec::new();
        let mut cur_row: Vec<Vec<MathNode>> = Vec::new();
        while self.pos < self.chars.len() && !self.starts_with(&end_tag) {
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
        MathNode::Matrix { left, right, rows }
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
        "lambda" => "\u{03bb}",
        "mu" => "\u{03bc}",
        "nu" => "\u{03bd}",
        "xi" => "\u{03be}",
        "pi" => "\u{03c0}",
        "rho" | "varrho" => "\u{03c1}",
        "sigma" => "\u{03c3}",
        "tau" => "\u{03c4}",
        "upsilon" => "\u{03c5}",
        "phi" | "varphi" => "\u{03c6}",
        "chi" => "\u{03c7}",
        "psi" => "\u{03c8}",
        "omega" => "\u{03c9}",
        "Gamma" => "\u{0393}",
        "Delta" => "\u{0394}",
        "Theta" => "\u{0398}",
        "Lambda" => "\u{039b}",
        "Xi" => "\u{039e}",
        "Pi" => "\u{03a0}",
        "Sigma" => "\u{03a3}",
        "Phi" => "\u{03a6}",
        "Psi" => "\u{03a8}",
        "Omega" => "\u{03a9}",
        "infty" => "\u{221e}",
        "partial" => "\u{2202}",
        "nabla" => "\u{2207}",
        "forall" => "\u{2200}",
        "exists" => "\u{2203}",
        "emptyset" | "varnothing" => "\u{2205}",
        "neg" | "lnot" => "\u{00ac}",
        "cdots" => "\u{22ef}",
        "ldots" | "dots" => "\u{2026}",
        "vdots" => "\u{22ee}",
        "ddots" => "\u{22f1}",
        "angle" => "\u{2220}",
        "triangle" => "\u{25b3}",
        "degree" => "\u{00b0}",
        "hbar" => "\u{210f}",
        "ell" => "\u{2113}",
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
        assert_eq!(format_inline_latex(r"\alpha^2 + \beta_1"), "\u{03b1}\u{00b2} + \u{03b2}\u{2081}");
        assert_eq!(format_inline_latex(r"\frac{1}{2} + \sqrt{x}"), "\u{00bd} + \u{221a}x");
    }
}
