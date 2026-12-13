//! Syntax highlighting for fenced code blocks: a small lexer that knows each language's keywords,
//! comments and string quotes, and marks keywords, strings, comments, numbers, function names and
//! type-like names. It runs as part of parsing a block (microseconds for a screenful of code), so
//! it adds no dependency and no second pass.

use std::ops::Range;

use crate::ir::Style;

struct Lang {
    keywords: &'static [&'static str],
    /// Line comment starts.
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    /// String quote characters; `"""` and `'''` also open multi-line strings where `triple`.
    quotes: &'static [u8],
    triple: bool,
    /// Capitalized names are types (not in shells or data formats).
    types: bool,
}

const C_COMMENTS: &[&str] = &["//"];
const HASH: &[&str] = &["#"];

const RUST: Lang = Lang {
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
        "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait",
        "true", "type", "unsafe", "use", "where", "while", "yield",
    ],
    line_comments: C_COMMENTS,
    block_comment: Some(("/*", "*/")),
    quotes: b"\"",
    triple: false,
    types: true,
};

const PYTHON: Lang = Lang {
    keywords: &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
        "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
        "if", "import", "in", "is", "lambda", "match", "case", "nonlocal", "not", "or", "pass",
        "raise", "return", "self", "try", "while", "with", "yield",
    ],
    line_comments: HASH,
    block_comment: None,
    quotes: b"\"'",
    triple: true,
    types: true,
};

const JAVASCRIPT: Lang = Lang {
    keywords: &[
        "abstract",
        "as",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "debugger",
        "declare",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "false",
        "finally",
        "for",
        "from",
        "function",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "keyof",
        "let",
        "new",
        "null",
        "of",
        "private",
        "protected",
        "public",
        "readonly",
        "return",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "type",
        "typeof",
        "undefined",
        "var",
        "void",
        "while",
        "with",
        "yield",
    ],
    line_comments: C_COMMENTS,
    block_comment: Some(("/*", "*/")),
    quotes: b"\"'`",
    triple: false,
    types: true,
};

const C_LIKE: Lang = Lang {
    keywords: &[
        "abstract",
        "auto",
        "bool",
        "break",
        "case",
        "catch",
        "char",
        "class",
        "const",
        "constexpr",
        "continue",
        "default",
        "delete",
        "do",
        "double",
        "else",
        "enum",
        "explicit",
        "extends",
        "extern",
        "false",
        "final",
        "float",
        "for",
        "foreach",
        "func",
        "go",
        "goto",
        "if",
        "implements",
        "import",
        "in",
        "inline",
        "int",
        "interface",
        "internal",
        "long",
        "namespace",
        "new",
        "null",
        "nullptr",
        "override",
        "package",
        "private",
        "protected",
        "public",
        "return",
        "short",
        "signed",
        "sizeof",
        "static",
        "struct",
        "switch",
        "template",
        "this",
        "throw",
        "throws",
        "true",
        "try",
        "typedef",
        "typename",
        "union",
        "unsigned",
        "using",
        "var",
        "virtual",
        "void",
        "volatile",
        "while",
        "defer",
        "chan",
        "select",
        "range",
        "map",
        "fun",
        "val",
        "when",
        "object",
        "let",
        "guard",
        "self",
    ],
    line_comments: C_COMMENTS,
    block_comment: Some(("/*", "*/")),
    quotes: b"\"'",
    triple: false,
    types: true,
};

const SHELL: Lang = Lang {
    keywords: &[
        "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if",
        "in", "local", "return", "then", "until", "while", "echo", "cd", "sudo",
    ],
    line_comments: HASH,
    block_comment: None,
    quotes: b"\"'",
    triple: false,
    types: false,
};

const POWERSHELL: Lang = Lang {
    keywords: &[
        "begin", "break", "catch", "class", "continue", "do", "else", "elseif", "end", "exit",
        "filter", "finally", "for", "foreach", "function", "if", "in", "param", "process",
        "return", "switch", "throw", "trap", "try", "until", "while", "true", "false", "null",
    ],
    line_comments: HASH,
    block_comment: Some(("<#", "#>")),
    quotes: b"\"'",
    triple: false,
    types: false,
};

const SQL: Lang = Lang {
    keywords: &[
        "select", "from", "where", "and", "or", "not", "insert", "into", "values", "update", "set",
        "delete", "create", "table", "drop", "alter", "join", "left", "right", "inner", "outer",
        "on", "group", "by", "order", "having", "limit", "as", "null", "is", "in", "distinct",
        "union", "primary", "key", "index", "SELECT", "FROM", "WHERE", "AND", "OR", "NOT",
        "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE", "CREATE", "TABLE", "DROP", "ALTER",
        "JOIN", "LEFT", "RIGHT", "INNER", "OUTER", "ON", "GROUP", "BY", "ORDER", "HAVING", "LIMIT",
        "AS", "NULL", "IS", "IN", "DISTINCT", "UNION", "PRIMARY", "KEY",
    ],
    line_comments: &["--"],
    block_comment: Some(("/*", "*/")),
    quotes: b"'\"",
    triple: false,
    types: false,
};

const DATA: Lang = Lang {
    keywords: &["true", "false", "null", "yes", "no"],
    line_comments: HASH,
    block_comment: None,
    quotes: b"\"'",
    triple: false,
    types: false,
};

const DOCKERFILE: Lang = Lang {
    keywords: &[
        "FROM",
        "AS",
        "RUN",
        "CMD",
        "LABEL",
        "EXPOSE",
        "ENV",
        "ADD",
        "COPY",
        "ENTRYPOINT",
        "VOLUME",
        "USER",
        "WORKDIR",
        "ARG",
        "ONBUILD",
        "STOPSIGNAL",
        "HEALTHCHECK",
        "SHELL",
        "from",
        "as",
        "run",
        "cmd",
        "label",
        "expose",
        "env",
        "add",
        "copy",
        "entrypoint",
        "volume",
        "user",
        "workdir",
        "arg",
        "onbuild",
        "stopsignal",
        "healthcheck",
        "shell",
    ],
    line_comments: HASH,
    block_comment: None,
    quotes: b"\"'",
    triple: false,
    types: false,
};

const LUA: Lang = Lang {
    keywords: &[
        "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if",
        "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
    ],
    line_comments: &["--"],
    block_comment: Some(("--[[", "]]")),
    quotes: b"\"'",
    triple: false,
    types: true,
};

const RUBY: Lang = Lang {
    keywords: &[
        "alias",
        "and",
        "begin",
        "break",
        "case",
        "class",
        "def",
        "do",
        "else",
        "elsif",
        "end",
        "ensure",
        "false",
        "for",
        "if",
        "in",
        "module",
        "next",
        "nil",
        "not",
        "or",
        "redo",
        "rescue",
        "retry",
        "return",
        "self",
        "super",
        "then",
        "true",
        "undef",
        "unless",
        "until",
        "when",
        "while",
        "yield",
        "require",
        "require_relative",
        "include",
        "extend",
        "attr_reader",
        "attr_writer",
        "attr_accessor",
    ],
    line_comments: HASH,
    block_comment: None,
    quotes: b"\"'",
    triple: false,
    types: true,
};

const JSON: Lang = Lang {
    keywords: &["true", "false", "null"],
    line_comments: C_COMMENTS,
    // JSONC and JSON5 allow `/* */`; plain JSON never has one, so reading it as a comment costs
    // nothing there.
    block_comment: Some(("/*", "*/")),
    quotes: b"\"",
    triple: false,
    types: false,
};

/// JSON5 also writes strings in single quotes (`{'a': 'b // c'}`); JSON and JSONC do not, so they
/// keep [`JSON`], where an apostrophe is never a string.
const JSON5: Lang = Lang { quotes: b"\"'", ..JSON };

fn lang(name: &str) -> Option<&'static Lang> {
    Some(match name.to_ascii_lowercase().as_str() {
        "rust" | "rs" => &RUST,
        "python" | "py" | "python3" => &PYTHON,
        "javascript" | "js" | "jsx" | "mjs" | "cjs" | "typescript" | "ts" | "tsx" => &JAVASCRIPT,
        "c" | "h" | "cpp" | "c++" | "cc" | "cxx" | "hpp" | "java" | "cs" | "csharp" | "c#"
        | "go" | "golang" | "kotlin" | "kt" | "swift" | "scala" | "dart" | "php" => &C_LIKE,
        "sql" => &SQL,
        "dockerfile" | "docker" => &DOCKERFILE,
        "lua" => &LUA,
        "ruby" | "rb" => &RUBY,
        "makefile" | "make" => &DATA,
        "json" | "jsonc" => &JSON,
        "json5" => &JSON5,
        _ => return None,
    })
}

/// Token styles for `code` written in `lang` (a fence's info string word, or a file extension
/// such as `json`), as byte ranges into `code` in order. Empty for languages it does not know.
/// One pass over `code`, no allocation beyond the result: cheap enough to run per visible chunk
/// at paint time.
pub fn highlight(lang_name: &str, code: &str) -> Vec<(Range<usize>, Style)> {
    match lang_name.to_ascii_lowercase().as_str() {
        "bash" | "sh" | "shell" | "zsh" | "fish" | "console" => {
            return highlight_shell(&SHELL, code);
        }
        "powershell" | "ps1" | "pwsh" | "ps" => return highlight_shell(&POWERSHELL, code),
        "html" | "htm" | "xml" | "svg" | "vue" | "svelte" | "xhtml" => {
            return highlight_markup(code);
        }
        "css" | "scss" | "sass" | "less" => return highlight_css(code),
        "yaml" | "yml" | "toml" | "ini" | "conf" | "env" | "properties" => {
            return highlight_config(code);
        }
        "diff" | "patch" => return highlight_diff(code),
        _ => {}
    }
    let Some(lang) = lang(lang_name) else { return Vec::new() };
    let bytes = code.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    let starts = |at: usize, token: &str| bytes[at..].starts_with(token.as_bytes());
    while at < bytes.len() {
        let b = bytes[at];
        if lang.line_comments.iter().any(|c| starts(at, c)) {
            let end = code[at..].find('\n').map_or(bytes.len(), |i| at + i);
            tokens.push((at..end, Style::COMMENT));
            at = end;
        } else if let Some((open, close)) = lang.block_comment.filter(|(open, _)| starts(at, open))
        {
            let body = at + open.len();
            let end = code[body..].find(close).map_or(bytes.len(), |i| body + i + close.len());
            tokens.push((at..end, Style::COMMENT));
            at = end;
        } else if lang.quotes.contains(&b) {
            let end = string_end(code, at, lang.triple);
            tokens.push((at..end, Style::STRING));
            at = end;
        } else if b.is_ascii_digit() {
            let end = at
                + bytes[at..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_' || **c == b'.')
                    .count();
            tokens.push((at..end, Style::NUMBER));
            at = end;
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let end = at
                + bytes[at..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
                    .count();
            let word = &code[at..end];
            let next = bytes[end..].iter().find(|c| **c != b' ').copied();
            let style = if lang.keywords.contains(&word) {
                Some(Style::KEYWORD)
            } else if next == Some(b'(') || (next == Some(b'!') && std::ptr::eq(lang, &RUST)) {
                Some(Style::FUNCTION)
            } else if lang.types && word.starts_with(|c: char| c.is_ascii_uppercase()) {
                Some(Style::TYPE)
            } else {
                None
            };
            if let Some(style) = style {
                tokens.push((at..end, style));
            }
            at = end;
        } else {
            // Skip one character (whole UTF-8 sequence).
            at += code[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    tokens
}

/// Dedicated lexer for Bash/Shell/PowerShell: highlights commands at statement start,
/// keywords, `--flags`/`-f`, `$VAR`/`${VAR}`, strings, numbers, and comments.
fn highlight_shell(lang: &Lang, code: &str) -> Vec<(Range<usize>, Style)> {
    let bytes = code.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    let mut expect_cmd = true;
    let starts = |at: usize, token: &str| bytes[at..].starts_with(token.as_bytes());
    while at < bytes.len() {
        let b = bytes[at];
        if b == b'\n' {
            expect_cmd = true;
            at += 1;
        } else if b == b' ' || b == b'\t' || b == b'\r' {
            at += 1;
        } else if matches!(b, b'|' | b';') || starts(at, "&&") {
            expect_cmd = true;
            at += if starts(at, "&&") || starts(at, "||") { 2 } else { 1 };
        } else if lang.line_comments.iter().any(|c| starts(at, c)) {
            let end = code[at..].find('\n').map_or(bytes.len(), |i| at + i);
            tokens.push((at..end, Style::COMMENT));
            at = end;
        } else if let Some((open, close)) = lang.block_comment.filter(|(open, _)| starts(at, open))
        {
            let body = at + open.len();
            let end = code[body..].find(close).map_or(bytes.len(), |i| body + i + close.len());
            tokens.push((at..end, Style::COMMENT));
            at = end;
        } else if lang.quotes.contains(&b) {
            let end = string_end(code, at, false);
            tokens.push((at..end, Style::STRING));
            expect_cmd = false;
            at = end;
        } else if b == b'$' {
            let end = if at + 1 < bytes.len() && bytes[at + 1] == b'{' {
                code[at + 2..].find('}').map_or(bytes.len(), |i| at + 2 + i + 1)
            } else {
                at + 1
                    + bytes[at + 1..]
                        .iter()
                        .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_' || **c == b'?')
                        .count()
            };
            if end > at + 1 {
                tokens.push((at..end, Style::TYPE));
            }
            expect_cmd = false;
            at = end;
        } else if b == b'-'
            && !expect_cmd
            && at + 1 < bytes.len()
            && (bytes[at + 1].is_ascii_alphanumeric() || bytes[at + 1] == b'-')
            && (at == 0 || bytes[at - 1].is_ascii_whitespace())
        {
            let end = at
                + bytes[at..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(**c, b'-' | b'_'))
                    .count();
            tokens.push((at..end, Style::NUMBER));
            at = end;
        } else if b.is_ascii_digit() && (at == 0 || !bytes[at - 1].is_ascii_alphanumeric()) {
            let end = at
                + bytes[at..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == b'.' || **c == b'_')
                    .count();
            tokens.push((at..end, Style::NUMBER));
            expect_cmd = false;
            at = end;
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let end = at
                + bytes[at..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(**c, b'_' | b'-'))
                    .count();
            let word = &code[at..end];
            if lang.keywords.contains(&word) {
                tokens.push((at..end, Style::KEYWORD));
                expect_cmd = matches!(word, "then" | "do" | "else" | "sudo");
            } else if expect_cmd {
                if bytes.get(end) == Some(&b'=') {
                    // `FOO=bar cmd` env assignment keeps `expect_cmd = true` for the command.
                    tokens.push((at..end, Style::TYPE));
                } else {
                    tokens.push((at..end, Style::FUNCTION));
                    expect_cmd = false;
                }
            }
            at = end;
        } else {
            expect_cmd = false;
            at += code[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    tokens
}

/// Dedicated lexer for HTML/XML/SVG/Vue/Svelte: comments, tag names, attribute names, strings.
fn highlight_markup(code: &str) -> Vec<(Range<usize>, Style)> {
    let bytes = code.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at..].starts_with(b"<!--") {
            let end = code[at + 4..].find("-->").map_or(bytes.len(), |i| at + 4 + i + 3);
            tokens.push((at..end, Style::COMMENT));
            at = end;
        } else if bytes[at] == b'<' && at + 1 < bytes.len() {
            let mut i = at + 1;
            if bytes[i] == b'/' || bytes[i] == b'!' || bytes[i] == b'?' {
                i += 1;
            }
            let name_start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':'))
            {
                i += 1;
            }
            if i > name_start {
                tokens.push((name_start..i, Style::KEYWORD));
            }
            // Scan attributes until `>` or EOF.
            while i < bytes.len() && bytes[i] != b'>' {
                let b = bytes[i];
                if b == b'"' || b == b'\'' {
                    let end = string_end(code, i, false);
                    tokens.push((i..end, Style::STRING));
                    i = end;
                } else if b.is_ascii_alphabetic() || matches!(b, b':' | b'@' | b'v' | b'_') {
                    let attr_start = i;
                    while i < bytes.len()
                        && (bytes[i].is_ascii_alphanumeric()
                            || matches!(bytes[i], b'-' | b'_' | b':' | b'@' | b'.'))
                    {
                        i += 1;
                    }
                    tokens.push((attr_start..i, Style::FUNCTION));
                } else {
                    i += code[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            at = (i + 1).min(bytes.len());
        } else {
            at += code[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    tokens
}

/// Dedicated lexer for CSS/SCSS/Less: comments, `@rules`, selectors, property names, hex colors,
/// strings, and numbers with units.
fn highlight_css(code: &str) -> Vec<(Range<usize>, Style)> {
    let bytes = code.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let b = bytes[at];
        if bytes[at..].starts_with(b"/*") {
            let end = code[at + 2..].find("*/").map_or(bytes.len(), |i| at + 2 + i + 2);
            tokens.push((at..end, Style::COMMENT));
            at = end;
        } else if bytes[at..].starts_with(b"//") {
            let end = code[at..].find('\n').map_or(bytes.len(), |i| at + i);
            tokens.push((at..end, Style::COMMENT));
            at = end;
        } else if b == b'"' || b == b'\'' {
            let end = string_end(code, at, false);
            tokens.push((at..end, Style::STRING));
            at = end;
        } else if b == b'@' {
            let end = at
                + 1
                + bytes[at + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == b'-')
                    .count();
            if end > at + 1 {
                tokens.push((at..end, Style::KEYWORD));
            }
            at = end;
        } else if b == b'#' {
            let end = at
                + 1
                + bytes[at + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == b'-' || **c == b'_')
                    .count();
            if end > at + 1 {
                let hex = bytes[at + 1..end].iter().all(u8::is_ascii_hexdigit)
                    && matches!(end - at - 1, 3 | 4 | 6 | 8);
                tokens.push((at..end, if hex { Style::NUMBER } else { Style::TYPE }));
            }
            at = end;
        } else if b == b'.' && at + 1 < bytes.len() && bytes[at + 1].is_ascii_alphabetic() {
            let end = at
                + 1
                + bytes[at + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(**c, b'-' | b'_'))
                    .count();
            tokens.push((at..end, Style::TYPE));
            at = end;
        } else if b.is_ascii_digit() {
            let end = at
                + bytes[at..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == b'.' || **c == b'%')
                    .count();
            tokens.push((at..end, Style::NUMBER));
            at = end;
        } else if b.is_ascii_alphabetic() || b == b'-' {
            let end = at
                + bytes[at..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(**c, b'-' | b'_'))
                    .count();
            let next = bytes[end..].iter().find(|c| **c != b' ').copied();
            if next == Some(b':') && bytes.get(end + 1) != Some(&b':') {
                tokens.push((at..end, Style::FUNCTION));
            } else if next == Some(b'(') {
                tokens.push((at..end, Style::TYPE));
            }
            at = end;
        } else {
            at += code[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    tokens
}

/// Dedicated lexer for YAML/TOML/INI/env: `#` comments, `[section]` headers, `key:` / `key =`
/// keys, strings, booleans/null, and numbers.
fn highlight_config(code: &str) -> Vec<(Range<usize>, Style)> {
    let bytes = code.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    let mut line_start = true;
    while at < bytes.len() {
        let b = bytes[at];
        if b == b'\n' {
            line_start = true;
            at += 1;
        } else if b == b' ' || b == b'\t' || b == b'\r' {
            at += 1;
        } else if b == b'#' {
            let end = code[at..].find('\n').map_or(bytes.len(), |i| at + i);
            tokens.push((at..end, Style::COMMENT));
            at = end;
        } else if line_start && b == b'[' {
            let end = code[at..].find('\n').map_or(bytes.len(), |i| at + i);
            let close = code[at..end].rfind(']').map_or(end, |i| at + i + 1);
            tokens.push((at..close, Style::TYPE));
            line_start = false;
            at = close;
        } else if b == b'"' || b == b'\'' {
            let end = string_end(code, at, false);
            tokens.push((at..end, Style::STRING));
            line_start = false;
            at = end;
        } else if b.is_ascii_digit() {
            let end = at
                + bytes[at..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(**c, b'.' | b'_' | b'-'))
                    .count();
            tokens.push((at..end, Style::NUMBER));
            line_start = false;
            at = end;
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let end = at
                + bytes[at..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(**c, b'_' | b'-' | b'.'))
                    .count();
            let word = &code[at..end];
            let next = bytes[end..].iter().find(|c| **c != b' ').copied();
            if next == Some(b':') || next == Some(b'=') {
                tokens.push((at..end, Style::FUNCTION));
            } else if DATA.keywords.contains(&word) {
                tokens.push((at..end, Style::KEYWORD));
            }
            line_start = false;
            at = end;
        } else {
            line_start = false;
            at += code[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    tokens
}

/// Dedicated lexer for unified diffs (`+` added, `-` removed, `@@` hunk headers, metadata).
fn highlight_diff(code: &str) -> Vec<(Range<usize>, Style)> {
    let mut tokens = Vec::new();
    let mut offset = 0;
    for line in code.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        let end = offset + body.len();
        if body.starts_with("@@") {
            tokens.push((offset..end, Style::FUNCTION));
        } else if body.starts_with("+++")
            || body.starts_with("---")
            || body.starts_with("diff ")
            || body.starts_with("index ")
        {
            tokens.push((offset..end, Style::COMMENT));
        } else if body.starts_with('+') {
            tokens.push((offset..end, Style::STRING));
        } else if body.starts_with('-') {
            tokens.push((offset..end, Style::KEYWORD));
        }
        offset += line.len();
    }
    tokens
}

/// End of the string starting with the quote at `start`: after the closing quote (backslash
/// escapes skip a character), or at the end of the line for an unclosed one. With `triple`, `"""`
/// and `'''` strings may span lines.
fn string_end(code: &str, start: usize, triple: bool) -> usize {
    let bytes = code.as_bytes();
    let quote = bytes[start];
    if triple && bytes[start..].starts_with(&[quote; 3]) {
        let body = start + 3;
        let close = [quote; 3];
        return bytes[body..]
            .windows(3)
            .position(|w| w == close)
            .map_or(bytes.len(), |i| body + i + 3);
    }
    let multiline = quote == b'`';
    let mut at = start + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'\n' if !multiline => return at,
            c if c == quote => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens<'a>(lang: &str, code: &'a str) -> Vec<(&'a str, Style)> {
        highlight(lang, code).into_iter().map(|(r, s)| (&code[r], s)).collect()
    }

    #[test]
    fn rust() {
        assert_eq!(
            tokens("rust", "fn main() { let x = \"a\\\"b\"; // hi\n    println!(\"{x}\", 42u8); }"),
            [
                ("fn", Style::KEYWORD),
                ("main", Style::FUNCTION),
                ("let", Style::KEYWORD),
                ("\"a\\\"b\"", Style::STRING),
                ("// hi", Style::COMMENT),
                ("println", Style::FUNCTION),
                ("\"{x}\"", Style::STRING),
                ("42u8", Style::NUMBER),
            ]
        );
    }

    #[test]
    fn python_triple_strings_span_lines_and_hash_comments() {
        assert_eq!(
            tokens("py", "def f():\n    \"\"\"doc\nmore\"\"\"\n    return None  # done"),
            [
                ("def", Style::KEYWORD),
                ("f", Style::FUNCTION),
                ("\"\"\"doc\nmore\"\"\"", Style::STRING),
                ("return", Style::KEYWORD),
                ("None", Style::KEYWORD),
                ("# done", Style::COMMENT),
            ]
        );
    }

    #[test]
    fn unclosed_strings_and_comments_end_sensibly() {
        assert_eq!(
            tokens("js", "let s = 'open\nlet t"),
            [("let", Style::KEYWORD), ("'open", Style::STRING), ("let", Style::KEYWORD),]
        );
        assert_eq!(tokens("c", "/* never closed"), [("/* never closed", Style::COMMENT)]);
    }

    #[test]
    fn unknown_languages_are_plain() {
        assert!(tokens("brainfuck", "fn main() {}").is_empty());
        assert!(tokens("", "fn main() {}").is_empty());
    }

    #[test]
    fn shell_html_css_yaml_and_diff_highlight_meaningfully() {
        assert_eq!(
            tokens("bash", "pnpm publish --access public # release\n$HOME"),
            [
                ("pnpm", Style::FUNCTION),
                ("--access", Style::NUMBER),
                ("# release", Style::COMMENT),
                ("$HOME", Style::TYPE),
            ]
        );
        assert_eq!(
            tokens("html", "<div class=\"hero\"><!-- ok --></div>"),
            [
                ("div", Style::KEYWORD),
                ("class", Style::FUNCTION),
                ("\"hero\"", Style::STRING),
                ("<!-- ok -->", Style::COMMENT),
                ("div", Style::KEYWORD),
            ]
        );
        assert_eq!(
            tokens("css", ".card { color: #1e90ff; padding: 12px; }"),
            [
                (".card", Style::TYPE),
                ("color", Style::FUNCTION),
                ("#1e90ff", Style::NUMBER),
                ("padding", Style::FUNCTION),
                ("12px", Style::NUMBER),
            ]
        );
        assert_eq!(
            tokens("toml", "[editor]\nauto_pair = true # on"),
            [
                ("[editor]", Style::TYPE),
                ("auto_pair", Style::FUNCTION),
                ("true", Style::KEYWORD),
                ("# on", Style::COMMENT),
            ]
        );
        assert_eq!(
            tokens("diff", "@@ -1 +1 @@\n-old\n+new"),
            [("@@ -1 +1 @@", Style::FUNCTION), ("-old", Style::KEYWORD), ("+new", Style::STRING),]
        );
    }
}

#[cfg(test)]
mod json_tests {
    use super::*;

    fn kinds(code: &str) -> Vec<(&str, Style)> {
        highlight("json", code).into_iter().map(|(r, s)| (&code[r], s)).collect()
    }

    #[test]
    fn json_colours_strings_numbers_keywords_and_both_comment_forms() {
        assert_eq!(
            kinds("{\"a\": [1, -2.5e3, true, null], /* c */ \"b\": \"x\\\"y\"} // t"),
            [
                ("\"a\"", Style::STRING),
                ("1", Style::NUMBER),
                ("2.5e3", Style::NUMBER),
                ("true", Style::KEYWORD),
                ("null", Style::KEYWORD),
                ("/* c */", Style::COMMENT),
                ("\"b\"", Style::STRING),
                ("\"x\\\"y\"", Style::STRING),
                ("// t", Style::COMMENT),
            ]
        );
    }

    #[test]
    fn a_json_string_ends_at_its_line_so_chunks_can_be_coloured_alone() {
        // An unterminated string must not swallow the rest of the chunk.
        assert_eq!(kinds("\"open\n1"), [("\"open", Style::STRING), ("1", Style::NUMBER)],);
    }

    fn kinds5(code: &str) -> Vec<(&str, Style)> {
        highlight("json5", code).into_iter().map(|(r, s)| (&code[r], s)).collect()
    }

    #[test]
    fn json5_single_quoted_strings_keep_their_contents_as_one_string() {
        assert_eq!(
            kinds5("{'enabled': 'true // disabled'}"),
            [("'enabled'", Style::STRING), ("'true // disabled'", Style::STRING)],
            "nothing inside a string is a keyword or a comment"
        );
        assert_eq!(
            kinds5("{'a': 'it\\'s 42', \"b\": \"x\"}"),
            [
                ("'a'", Style::STRING),
                ("'it\\'s 42'", Style::STRING),
                ("\"b\"", Style::STRING),
                ("\"x\"", Style::STRING),
            ],
            "an escaped apostrophe does not end the string; both quote styles work"
        );
        assert_eq!(
            kinds5("{k: 'https://example.test'}"),
            [("'https://example.test'", Style::STRING)],
            "a // inside a single-quoted URL is not a comment"
        );
    }

    #[test]
    fn json_and_jsonc_do_not_treat_an_apostrophe_as_a_string() {
        for name in ["json", "jsonc"] {
            let tokens = highlight(name, "{'a': 1}");
            assert_eq!(tokens.len(), 1, "{name}: only the number: {tokens:?}");
            assert_eq!(tokens[0].1, Style::NUMBER);
        }
    }

    #[test]
    fn the_extension_aliases_resolve_and_unknown_names_colour_nothing() {
        for name in ["json", "JSON", "jsonc", "json5"] {
            assert!(!highlight(name, "{\"a\":1}").is_empty(), "{name}");
        }
        assert!(highlight("nonsense", "{\"a\":1}").is_empty());
    }
}
