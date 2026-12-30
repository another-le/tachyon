//! Pure-Rust HTML-to-Markdown converter for smart clipboard paste (`Ctrl+V` on copied web
//! content). Runs off the UI thread during the clipboard read; zero external dependencies and
//! zero startup cost.

/// Returns `true` when `html` contains semantic rich-text tags worth converting to Markdown.
///
/// Code editors (like VS Code) place syntax-colored `<div>`/`<span>` HTML on the clipboard even
/// when copying plain code; skipping conversion when no semantic Markdown tags appear preserves
/// the exact plain text for those copies.
pub(crate) fn should_convert_html(html: &str) -> bool {
    let lower_hint = html.to_ascii_lowercase();
    if lower_hint.contains("katex")
        || lower_hint.contains("application/x-tex")
        || lower_hint.contains("font-weight:bold")
        || lower_hint.contains("font-weight: bold")
        || lower_hint.contains("font-weight:700")
        || lower_hint.contains("font-weight: 700")
        || lower_hint.contains("font-style:italic")
        || lower_hint.contains("font-style: italic")
        || lower_hint.contains("line-through")
    {
        return true;
    }
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut p_count = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            i += 1;
            if i < bytes.len() && (bytes[i] == b'/' || bytes[i] == b'!') {
                while i < bytes.len() && bytes[i] != b'>' {
                    i += 1;
                }
                i += 1;
                continue;
            }
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let tag = html[start..i].to_ascii_lowercase();
            match tag.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "strong" | "b" | "em" | "i" | "u"
                | "del" | "s" | "strike" | "mark" | "code" | "pre" | "a" | "img" | "ul" | "ol"
                | "li" | "blockquote" | "table" | "tr" | "td" | "th" | "hr" => return true,
                "p" => {
                    p_count += 1;
                    if p_count >= 2 {
                        return true;
                    }
                }
                _ => {}
            }
        } else {
            i += 1;
        }
    }
    false
}

#[derive(Debug)]
enum Node {
    Element { tag: String, attrs: Vec<(String, String)>, children: Vec<Node> },
    Text(String),
}

impl Node {
    fn attr(&self, name: &str) -> Option<&str> {
        let Node::Element { attrs, .. } = self else { return None };
        attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_skipped_tag(tag: &str) -> bool {
    matches!(tag, "script" | "style" | "head" | "noscript" | "svg" | "template" | "button")
}

fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(semi) = input[i + 1..].find(';').filter(|&off| off > 0 && off <= 12)
        {
            let entity = &input[i + 1..i + 1 + semi];
            let decoded = match entity {
                "amp" => Some("&".to_owned()),
                "lt" => Some("<".to_owned()),
                "gt" => Some(">".to_owned()),
                "quot" => Some("\"".to_owned()),
                "apos" | "#39" | "#x27" => Some("'".to_owned()),
                "nbsp" | "#160" | "ensp" | "emsp" => Some(" ".to_owned()),
                "mdash" => Some("\u{2014}".to_owned()),
                "ndash" => Some("\u{2013}".to_owned()),
                "hellip" => Some("\u{2026}".to_owned()),
                "copy" => Some("\u{00a9}".to_owned()),
                "rarr" => Some("\u{2192}".to_owned()),
                "larr" => Some("\u{2190}".to_owned()),
                "times" => Some("\u{00d7}".to_owned()),
                "divide" => Some("\u{00f7}".to_owned()),
                "plusmn" => Some("\u{00b1}".to_owned()),
                "le" => Some("\u{2264}".to_owned()),
                "ge" => Some("\u{2265}".to_owned()),
                "ne" => Some("\u{2260}".to_owned()),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32).map(|c| c.to_string())
                }
                _ => None,
            };
            if let Some(s) = decoded {
                out.push_str(&s);
                i += semi + 2;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_attrs(raw: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let k_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let key = raw[k_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let val = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let v_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let v = decode_entities(&raw[v_start..i]);
                if i < bytes.len() {
                    i += 1;
                }
                v
            } else {
                let v_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                decode_entities(&raw[v_start..i])
            }
        } else {
            String::new()
        };
        if !key.is_empty() {
            attrs.push((key, val));
        }
    }
    attrs
}

struct OpenElement {
    tag: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
}

fn parse_html(html: &str) -> Vec<Node> {
    let mut stack =
        vec![OpenElement { tag: String::new(), attrs: Vec::new(), children: Vec::new() }];
    let bytes = html.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            // Comment: <!-- ... -->
            if html[i..].starts_with("<!--") {
                if let Some(end) = html[i + 4..].find("-->") {
                    i += 4 + end + 3;
                } else {
                    break;
                }
                continue;
            }
            // Declaration / doctype: <! ... > or <? ... >
            if bytes.get(i + 1).is_some_and(|&b| b == b'!' || b == b'?') {
                if let Some(end) = html[i + 2..].find('>') {
                    i += 2 + end + 1;
                } else {
                    break;
                }
                continue;
            }
            // Find closing `>` respecting quoted attribute values.
            let mut j = i + 1;
            let mut quote: Option<u8> = None;
            while j < bytes.len() {
                let b = bytes[j];
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    break;
                }
                j += 1;
            }
            if j >= bytes.len() {
                let text = decode_entities(&html[i..]);
                if let Some(top) = stack.last_mut() {
                    top.children.push(Node::Text(text));
                }
                break;
            }
            let inner = html[i + 1..j].trim();
            i = j + 1;
            if let Some(rest) = inner.strip_prefix('/') {
                let tag = rest.trim().to_ascii_lowercase();
                if let Some(pos) = stack.iter().rposition(|el| el.tag == tag)
                    && pos > 0
                {
                    while stack.len() > pos {
                        if let Some(el) = stack.pop()
                            && let Some(parent) = stack.last_mut()
                        {
                            parent.children.push(Node::Element {
                                tag: el.tag,
                                attrs: el.attrs,
                                children: el.children,
                            });
                        }
                    }
                }
            } else {
                let self_closing = inner.ends_with('/');
                let trimmed = inner.trim_end_matches('/').trim();
                let name_end =
                    trimmed.find(|c: char| c.is_ascii_whitespace()).unwrap_or(trimmed.len());
                let tag = trimmed[..name_end].to_ascii_lowercase();
                if tag.is_empty() {
                    continue;
                }
                let attrs = parse_attrs(&trimmed[name_end..]);
                if self_closing || is_void_tag(&tag) {
                    if let Some(top) = stack.last_mut() {
                        top.children.push(Node::Element { tag, attrs, children: Vec::new() });
                    }
                } else {
                    stack.push(OpenElement { tag, attrs, children: Vec::new() });
                }
            }
        } else {
            let start = i;
            while i < bytes.len() && bytes[i] != b'<' {
                i += 1;
            }
            let text = decode_entities(&html[start..i]);
            if let Some(top) = stack.last_mut() {
                top.children.push(Node::Text(text));
            }
        }
    }

    while stack.len() > 1 {
        if let Some(el) = stack.pop()
            && let Some(parent) = stack.last_mut()
        {
            parent.children.push(Node::Element {
                tag: el.tag,
                attrs: el.attrs,
                children: el.children,
            });
        }
    }
    stack.pop().map(|el| el.children).unwrap_or_default()
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn collect_raw_text(nodes: &[Node], out: &mut String) {
    for node in nodes {
        match node {
            Node::Text(t) => out.push_str(t),
            Node::Element { tag, children, .. } => {
                if is_skipped_tag(tag) {
                    continue;
                }
                if tag == "br" {
                    out.push('\n');
                } else {
                    collect_raw_text(children, out);
                    if matches!(tag.as_str(), "div" | "p" | "li") && !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
        }
    }
}

fn extract_code_lang(node: &Node) -> Option<String> {
    let from_attrs = |n: &Node| -> Option<String> {
        if let Some(lang) = n.attr("data-language").or_else(|| n.attr("data-lang")) {
            let l = lang.trim();
            if !l.is_empty() {
                return Some(l.to_owned());
            }
        }
        if let Some(cls) = n.attr("class") {
            for token in cls.split_whitespace() {
                if let Some(rest) = token
                    .strip_prefix("language-")
                    .or_else(|| token.strip_prefix("lang-"))
                    .or_else(|| token.strip_prefix("brush:"))
                {
                    let l = rest.trim();
                    if !l.is_empty() {
                        return Some(l.to_owned());
                    }
                }
            }
        }
        None
    };
    if let Some(lang) = from_attrs(node) {
        return Some(lang);
    }
    if let Node::Element { children, .. } = node {
        for child in children {
            if let Some(lang) = extract_code_lang(child) {
                return Some(lang);
            }
        }
    }
    None
}

fn render_inline_children(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        render_node(node, &mut out, 0);
    }
    out
}

fn wrap_inline(marker_open: &str, marker_close: &str, inner: &str, out: &mut String) {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return;
    }
    if inner.starts_with(char::is_whitespace)
        && !out.ends_with(char::is_whitespace)
        && !out.is_empty()
    {
        out.push(' ');
    }
    out.push_str(marker_open);
    out.push_str(trimmed);
    out.push_str(marker_close);
    if inner.ends_with(char::is_whitespace) {
        out.push(' ');
    }
}

fn ensure_blank_line(out: &mut String) {
    let trimmed = out.trim_end_matches([' ', '\t']);
    out.truncate(trimmed.len());
    if out.is_empty() {
        return;
    }
    if out.ends_with("\n\n") {
        return;
    }
    if out.ends_with('\n') {
        out.push('\n');
    } else {
        out.push_str("\n\n");
    }
}

fn ensure_newline(out: &mut String) {
    let trimmed = out.trim_end_matches([' ', '\t']);
    out.truncate(trimmed.len());
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// Finds a KaTeX `<annotation encoding="application/x-tex">` source string inside `nodes`.
fn find_katex_tex(nodes: &[Node]) -> Option<String> {
    for node in nodes {
        if let Node::Element { tag, children, .. } = node {
            if tag == "annotation"
                && node.attr("encoding").is_some_and(|e| e.to_ascii_lowercase().contains("tex"))
            {
                let mut tex = String::new();
                collect_raw_text(children, &mut tex);
                let trimmed = tex.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_owned());
                }
            }
            if let Some(found) = find_katex_tex(children) {
                return Some(found);
            }
        }
    }
    None
}

fn has_class(node: &Node, needle: &str) -> bool {
    node.attr("class").is_some_and(|cls| cls.split_whitespace().any(|c| c == needle))
}

fn style_flags(style: &str) -> (bool, bool, bool, bool) {
    let lower = style.to_ascii_lowercase();
    let mut bold = false;
    let mut italic = false;
    let mut strike = false;
    let mut underline = false;
    for decl in lower.split(';') {
        let Some((k, v)) = decl.split_once(':') else { continue };
        let k = k.trim();
        let v = v.trim();
        match k {
            "font-weight" => {
                if v == "bold" || v == "bolder" || matches!(v, "600" | "700" | "800" | "900") {
                    bold = true;
                }
            }
            "font-style" if v == "italic" || v == "oblique" => italic = true,
            "text-decoration" | "text-decoration-line" => {
                if v.contains("line-through") {
                    strike = true;
                }
                if v.contains("underline") {
                    underline = true;
                }
            }
            _ => {}
        }
    }
    (bold, italic, strike, underline)
}

fn find_code_child(nodes: &[Node]) -> Option<&[Node]> {
    for node in nodes {
        if let Node::Element { tag, children, .. } = node {
            if tag == "code" {
                return Some(children.as_slice());
            }
            if let Some(found) = find_code_child(children) {
                return Some(found);
            }
        }
    }
    None
}

fn collect_table_rows(nodes: &[Node], rows: &mut Vec<Vec<String>>) {
    for node in nodes {
        if let Node::Element { tag, children, .. } = node {
            match tag.as_str() {
                "thead" | "tbody" | "tfoot" => collect_table_rows(children, rows),
                "tr" => {
                    let mut cells = Vec::new();
                    for cell in children {
                        if let Node::Element { tag: ct, children: cc, .. } = cell
                            && (ct == "th" || ct == "td")
                        {
                            let text =
                                render_inline_children(cc).replace('\n', " ").replace('|', "\\|");
                            cells.push(text.trim().to_owned());
                        }
                    }
                    if !cells.is_empty() {
                        rows.push(cells);
                    }
                }
                _ => {}
            }
        }
    }
}

fn render_table(children: &[Node], out: &mut String) {
    let mut rows: Vec<Vec<String>> = Vec::new();
    collect_table_rows(children, &mut rows);
    if rows.is_empty() {
        return;
    }
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return;
    }
    ensure_blank_line(out);
    for (r_idx, row) in rows.iter().enumerate() {
        out.push('|');
        for c in 0..cols {
            let cell = row.get(c).map(String::as_str).unwrap_or("");
            out.push(' ');
            out.push_str(cell);
            out.push_str(" |");
        }
        out.push('\n');
        if r_idx == 0 {
            out.push('|');
            for _ in 0..cols {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out.push('\n');
}

fn render_list(children: &[Node], ordered: bool, indent_cols: usize, out: &mut String) {
    if indent_cols == 0 {
        ensure_blank_line(out);
    } else {
        ensure_newline(out);
    }
    let indent = " ".repeat(indent_cols);
    let mut num = 1usize;
    for node in children {
        let Node::Element { tag, children: li_children, .. } = node else { continue };
        if tag != "li" {
            continue;
        }
        // Check for a task list `<input type="checkbox">` at the start of `<li>`.
        let mut checkbox: Option<bool> = None;
        let mut body_nodes = Vec::new();
        for child in li_children {
            if checkbox.is_none()
                && let Node::Element { tag: ct, .. } = child
                && ct == "input"
                && child.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox"))
            {
                checkbox = Some(child.attr("checked").is_some());
                continue;
            }
            body_nodes.push(child);
        }
        let (prefix, marker_cols) = if let Some(checked) = checkbox {
            (if checked { "- [x] ".to_owned() } else { "- [ ] ".to_owned() }, 2)
        } else if ordered {
            let p = format!("{num}. ");
            let w = p.len();
            num += 1;
            (p, w)
        } else {
            ("- ".to_owned(), 2)
        };
        let child_indent_cols = indent_cols + marker_cols;
        let child_indent = " ".repeat(child_indent_cols);
        let mut item_buf = String::new();
        for child in body_nodes {
            render_node(child, &mut item_buf, child_indent_cols);
        }
        let item_text = item_buf.trim();
        let mut lines = item_text.lines();
        if let Some(first) = lines.next() {
            out.push_str(&indent);
            out.push_str(&prefix);
            out.push_str(first.trim_start());
            out.push('\n');
            for rest in lines {
                if rest.trim().is_empty() {
                    continue;
                }
                if rest.starts_with(&child_indent) {
                    out.push_str(rest);
                } else {
                    out.push_str(&child_indent);
                    out.push_str(rest);
                }
                out.push('\n');
            }
        }
    }
    if indent_cols == 0 {
        out.push('\n');
    }
}

fn render_node(node: &Node, out: &mut String, list_indent: usize) {
    match node {
        Node::Text(t) => {
            let collapsed = collapse_ws(t);
            if collapsed == " " && (out.is_empty() || out.ends_with('\n') || out.ends_with(' ')) {
                return;
            }
            out.push_str(&collapsed);
        }
        Node::Element { tag, children, .. } => {
            if is_skipped_tag(tag) {
                return;
            }
            // KaTeX math containers (`<span class="katex">` / `<span class="katex-display">`)
            // hold both MathML `<annotation encoding="application/x-tex">` and visual HTML spans;
            // extract the clean LaTeX source so pasted formulas don't duplicate or garble.
            if (has_class(node, "katex-display") || has_class(node, "katex"))
                && let Some(tex) = find_katex_tex(children)
            {
                if has_class(node, "katex-display") {
                    ensure_blank_line(out);
                    out.push_str("$$\n");
                    out.push_str(&tex);
                    out.push_str("\n$$\n\n");
                } else {
                    out.push('$');
                    out.push_str(&tex);
                    out.push('$');
                }
                return;
            }
            match tag.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let level = (tag.as_bytes()[1] - b'0') as usize;
                    let text = render_inline_children(children);
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        ensure_blank_line(out);
                        for _ in 0..level {
                            out.push('#');
                        }
                        out.push(' ');
                        out.push_str(trimmed);
                        out.push_str("\n\n");
                    }
                }
                "p" => {
                    let text = render_inline_children(children);
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        if list_indent == 0 {
                            ensure_blank_line(out);
                            out.push_str(trimmed);
                            out.push_str("\n\n");
                        } else {
                            ensure_newline(out);
                            out.push_str(trimmed);
                            out.push('\n');
                        }
                    }
                }
                "br" => {
                    let trimmed = out.trim_end_matches(' ');
                    out.truncate(trimmed.len());
                    out.push('\n');
                }
                "hr" => {
                    ensure_blank_line(out);
                    out.push_str("---\n\n");
                }
                "strong" | "b" => {
                    let inner = render_inline_children(children);
                    wrap_inline("**", "**", &inner, out);
                }
                "em" | "i" => {
                    let inner = render_inline_children(children);
                    wrap_inline("*", "*", &inner, out);
                }
                "del" | "s" | "strike" => {
                    let inner = render_inline_children(children);
                    wrap_inline("~~", "~~", &inner, out);
                }
                "u" => {
                    let inner = render_inline_children(children);
                    wrap_inline("<u>", "</u>", &inner, out);
                }
                "mark" => {
                    let inner = render_inline_children(children);
                    wrap_inline("==", "==", &inner, out);
                }
                "code" => {
                    let mut raw = String::new();
                    collect_raw_text(children, &mut raw);
                    let code = raw.trim_matches('\n');
                    if !code.is_empty() {
                        if code.contains('`') {
                            out.push_str("`` ");
                            out.push_str(code);
                            out.push_str(" ``");
                        } else {
                            out.push('`');
                            out.push_str(code);
                            out.push('`');
                        }
                    }
                }
                "pre" => {
                    let mut raw = String::new();
                    let code_nodes = find_code_child(children).unwrap_or(children.as_slice());
                    collect_raw_text(code_nodes, &mut raw);
                    let code = raw.trim_matches('\n');
                    let lang = extract_code_lang(node).unwrap_or_default();
                    let fence = if code.contains("```") { "````" } else { "```" };
                    ensure_blank_line(out);
                    out.push_str(fence);
                    out.push_str(&lang);
                    out.push('\n');
                    out.push_str(code);
                    out.push('\n');
                    out.push_str(fence);
                    out.push_str("\n\n");
                }
                "a" => {
                    let inner = render_inline_children(children);
                    let label = inner.trim();
                    let href = node.attr("href").unwrap_or("").trim();
                    if href.is_empty() || href.to_ascii_lowercase().starts_with("javascript:") {
                        out.push_str(label);
                    } else if label.is_empty() {
                        out.push_str(href);
                    } else {
                        out.push('[');
                        out.push_str(label);
                        out.push_str("](");
                        out.push_str(href);
                        out.push(')');
                    }
                }
                "img" => {
                    let src = node.attr("src").unwrap_or("").trim();
                    let alt = node.attr("alt").unwrap_or("").trim();
                    if !src.is_empty() && !src.starts_with("data:") {
                        out.push_str("![");
                        out.push_str(alt);
                        out.push_str("](");
                        out.push_str(src);
                        out.push(')');
                    }
                }
                "blockquote" => {
                    let mut inner = String::new();
                    for child in children {
                        render_node(child, &mut inner, 0);
                    }
                    let trimmed = inner.trim();
                    if !trimmed.is_empty() {
                        ensure_blank_line(out);
                        for line in trimmed.lines() {
                            if line.trim().is_empty() {
                                out.push_str(">\n");
                            } else {
                                out.push_str("> ");
                                out.push_str(line);
                                out.push('\n');
                            }
                        }
                        out.push('\n');
                    }
                }
                "ul" => render_list(children, false, list_indent, out),
                "ol" => render_list(children, true, list_indent, out),
                "li" => {
                    // Bare `<li>` copied without its enclosing `<ul>`/`<ol>` wrapper (common when
                    // selecting a subset of list items in Chromium/Electron). Keep consecutive
                    // bare items tight (`- A\n- B`).
                    ensure_newline(out);
                    render_list(std::slice::from_ref(node), false, list_indent, out);
                }
                "table" => render_table(children, out),
                "tr" | "thead" | "tbody" | "tfoot" => {
                    render_table(std::slice::from_ref(node), out);
                }
                "span" => {
                    let (bold, italic, strike, underline) =
                        node.attr("style").map_or((false, false, false, false), style_flags);
                    if bold || italic || strike || underline {
                        let mut inner = render_inline_children(children);
                        if underline {
                            let mut buf = String::new();
                            wrap_inline("<u>", "</u>", &inner, &mut buf);
                            inner = buf;
                        }
                        if strike {
                            let mut buf = String::new();
                            wrap_inline("~~", "~~", &inner, &mut buf);
                            inner = buf;
                        }
                        if italic {
                            let mut buf = String::new();
                            wrap_inline("*", "*", &inner, &mut buf);
                            inner = buf;
                        }
                        if bold {
                            let mut buf = String::new();
                            wrap_inline("**", "**", &inner, &mut buf);
                            inner = buf;
                        }
                        out.push_str(&inner);
                    } else {
                        for child in children {
                            render_node(child, out, list_indent);
                        }
                    }
                }
                "div" | "section" | "article" | "main" | "header" | "footer" => {
                    let before = out.len();
                    for child in children {
                        render_node(child, out, list_indent);
                    }
                    if out.len() > before && !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                _ => {
                    for child in children {
                        render_node(child, out, list_indent);
                    }
                }
            }
        }
    }
}

/// Converts an HTML fragment copied from a browser into clean Markdown.
pub(crate) fn html_to_markdown(html: &str) -> String {
    let nodes = parse_html(html);
    let mut out = String::with_capacity(html.len());
    for node in &nodes {
        render_node(node, &mut out, 0);
    }
    // Normalize runs of 3+ blank lines down to a single blank line.
    let mut normalized = String::with_capacity(out.len());
    let mut newlines = 0usize;
    for ch in out.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines <= 2 {
                normalized.push('\n');
            }
        } else {
            newlines = 0;
            normalized.push(ch);
        }
    }
    normalized.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_plain_editor_divs_and_converts_semantic_html() {
        assert!(!should_convert_html("<div style=\"color:#fff\"><span>let x = 1;</span></div>"));
        assert!(should_convert_html("<h1>Title</h1><p>Hello <strong>world</strong></p>"));
    }

    #[test]
    fn converts_headings_inline_lists_code_quotes_and_tables() {
        let html = r#"
            <h2>Summary</h2>
            <p>Use <strong>Tachyon</strong> with <em>Markdown</em>, <code>inline()</code>, and <a href="https://example.com">docs</a>.</p>
            <ul>
                <li>First item</li>
                <li><input type="checkbox" checked> Done task</li>
            </ul>
            <blockquote><p>A wise quote</p></blockquote>
            <pre><button>Copy</button><code class="language-rust">fn main() {
    println!("hi");
}</code></pre>
            <table>
                <thead><tr><th>A</th><th>B</th></tr></thead>
                <tbody><tr><td>1</td><td>2</td></tr></tbody>
            </table>
        "#;
        let md = html_to_markdown(html);
        assert!(md.contains("## Summary"), "{md}");
        let expected =
            "Use **Tachyon** with *Markdown*, `inline()`, and [docs](https://example.com).";
        assert!(md.contains(expected), "{md}");
        assert!(md.contains("- First item\n- [x] Done task"), "{md}");
        assert!(md.contains("> A wise quote"), "{md}");
        assert!(md.contains("```rust\nfn main() {\n    println!(\"hi\");\n}\n```"), "{md}");
        assert!(!md.contains("Copy"), "button text stripped: {md}");
        assert!(md.contains("| A | B |\n| --- | --- |\n| 1 | 2 |"), "{md}");
    }

    #[test]
    fn converts_bare_list_items_without_ul_wrapper() {
        let html = "<li><strong>初值 = N</strong>，先 <code>wait</code> 后 <code>signal</code></li>\
                    <li><strong>初值 = 0</strong>，管同步</li>";
        assert!(should_convert_html(html));
        let md = html_to_markdown(html);
        assert!(md.contains("- **初值 = N**，先 `wait` 后 `signal`"), "{md}");
        assert!(md.contains("- **初值 = 0**，管同步"), "{md}");
    }

    #[test]
    fn extracts_katex_latex_and_inline_css_bold_italic() {
        let html = concat!(
            "<p><span style=\"font-weight: 700\">公式</span>：",
            "<span class=\"katex\"><span class=\"katex-mathml\"><math><semantics>",
            "<annotation encoding=\"application/x-tex\">E = mc^2</annotation>",
            "</semantics></math></span><span class=\"katex-html\">E=mc2</span></span></p>",
        );
        assert!(should_convert_html(html));
        let md = html_to_markdown(html);
        assert_eq!(md, "**公式**：$E = mc^2$");
    }

    #[test]
    fn indents_nested_bullets_under_ordered_list_items_to_commonmark_column() {
        let html = concat!(
            "<ul><li>三大缺点：<ol>",
            "<li>不支持随机访问</li>",
            "<li>指针占额外空间：<ul><li>改进——簇</li></ul></li>",
            "<li>可靠性差：<ul><li>不完全补救</li></ul></li>",
            "</ol></li></ul>",
        );
        let md = html_to_markdown(html);
        let expected = concat!(
            "- 三大缺点：\n",
            "  1. 不支持随机访问\n",
            "  2. 指针占额外空间：\n",
            "     - 改进——簇\n",
            "  3. 可靠性差：\n",
            "     - 不完全补救",
        );
        assert_eq!(md, expected);
    }
}
