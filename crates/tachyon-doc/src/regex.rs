//! Zero-dependency, linear-time Thompson NFA regular expression matcher for Find/Replace.
//!
//! Supports literals, `.` (any char except `\n`), `^` / `$` (multiline line boundaries),
//! `\b` / `\B` (word boundaries), `*`, `+`, `?`, lazy `*?` / `+?` / `??`, `{m}` / `{m,}` / `{m,n}`,
//! alternation `|`, grouping `(...)`, character classes `[...]` / `[^...]`, and escapes
//! (`\d`, `\D`, `\w`, `\W`, `\s`, `\S`, `\n`, `\r`, `\t`, `\\`, `\.`, etc.).
//!
//! Because simulation deduplicates active NFA states per character position, matching runs in
//! strictly linear `O(text_chars * instructions)` time and is immune to catastrophic backtracking.

use std::ops::Range;

/// Maximum compiled NFA instructions allowed, preventing pathological patterns like `a{100000}`.
const MAX_INSTS: usize = 4096;
/// Maximum repetition count allowed inside `{m,n}`.
const MAX_REPEAT: usize = 256;

#[derive(Clone, Debug)]
enum CharMatcher {
    AnyNonNewline,
    Literal(char),
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
    Class { negated: bool, items: Vec<ClassItem> },
}

#[derive(Clone, Debug)]
enum ClassItem {
    Single(char),
    Range(char, char),
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
}

#[derive(Clone, Copy, Debug)]
enum AssertKind {
    LineStart,
    LineEnd,
    WordBoundary,
    NotWordBoundary,
}

#[derive(Clone, Debug)]
enum Inst {
    Char(CharMatcher),
    Assert(AssertKind),
    Split(usize, usize),
    Jump(usize),
    Match,
}

/// Compiled regular expression backed by a Thompson NFA.
#[derive(Clone, Debug)]
pub(crate) struct Regex {
    insts: Vec<Inst>,
    case_insensitive: bool,
}

impl Regex {
    /// Compiles `pattern`. Returns an error description on invalid syntax or excessive complexity.
    pub(crate) fn compile(pattern: &str, case_insensitive: bool) -> Result<Self, String> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut parser = Parser { chars: &chars, pos: 0, insts: Vec::new() };
        parser.parse_alt()?;
        if parser.pos < parser.chars.len() {
            return Err("unexpected `)` in regex".to_owned());
        }
        parser.push(Inst::Match)?;
        Ok(Regex { insts: parser.insts, case_insensitive })
    }

    /// Finds non-overlapping matches in `text` (optionally enforcing whole-word boundaries and a
    /// maximum match count `limit`).
    pub(crate) fn find_all(
        &self,
        text: &str,
        whole_word: bool,
        limit: Option<usize>,
    ) -> Vec<Range<usize>> {
        let mut positions: Vec<(usize, char)> = text.char_indices().collect();
        let len_bytes = text.len();
        let mut matches = Vec::new();
        let mut start_ci = 0usize;

        while start_ci <= positions.len() {
            if limit.is_some_and(|l| matches.len() >= l) {
                break;
            }
            if let Some(end_ci) = self.match_at(&positions, start_ci) {
                let start_byte = positions.get(start_ci).map_or(len_bytes, |&(b, _)| b);
                let end_byte = positions.get(end_ci).map_or(len_bytes, |&(b, _)| b);
                let word_ok = !whole_word || is_whole_word(&positions, start_ci, end_ci);
                if word_ok {
                    matches.push(start_byte..end_byte);
                    start_ci = if end_ci > start_ci { end_ci } else { start_ci + 1 };
                    continue;
                }
            }
            start_ci += 1;
        }
        // Keep `positions` alive across loop; suppress unused mut warning.
        positions.clear();
        matches
    }

    /// Runs the NFA starting at character index `start_ci`. Returns the end character index of
    /// the matched span (respecting greedy/lazy split priority), or `None`.
    fn match_at(&self, chars: &[(usize, char)], start_ci: usize) -> Option<usize> {
        let n_insts = self.insts.len();
        let mut cur: Vec<usize> = Vec::new();
        let mut next: Vec<usize> = Vec::new();
        let mut seen = vec![0usize; n_insts];
        let mut step = 1usize;
        let mut best: Option<usize> = None;

        self.add_state(&mut cur, 0, chars, start_ci, &mut seen, step);
        let mut ci = start_ci;
        loop {
            if cur.is_empty() {
                break;
            }
            let ch = chars.get(ci).map(|&(_, c)| c);
            step += 1;
            next.clear();
            let mut matched_here = false;
            for &pc in &cur {
                match &self.insts[pc] {
                    Inst::Match => {
                        best = Some(ci);
                        matched_here = true;
                        // Higher-priority branches appear earlier in `cur`: once a Match state is
                        // reached, lower-priority alternatives (e.g. after a lazy quantifier) do
                        // not override it.
                        break;
                    }
                    Inst::Char(matcher) => {
                        if let Some(c) = ch
                            && matcher.matches(c, self.case_insensitive)
                        {
                            self.add_state(&mut next, pc + 1, chars, ci + 1, &mut seen, step);
                        }
                    }
                    Inst::Assert(_) | Inst::Split(_, _) | Inst::Jump(_) => {}
                }
            }
            if matched_here && next.is_empty() {
                break;
            }
            if ch.is_none() {
                break;
            }
            std::mem::swap(&mut cur, &mut next);
            ci += 1;
        }
        best
    }

    fn add_state(
        &self,
        list: &mut Vec<usize>,
        pc: usize,
        chars: &[(usize, char)],
        ci: usize,
        seen: &mut [usize],
        step: usize,
    ) {
        let mut stack = vec![pc];
        while let Some(ip) = stack.pop() {
            if ip >= self.insts.len() || seen[ip] == step {
                continue;
            }
            seen[ip] = step;
            match &self.insts[ip] {
                Inst::Jump(target) => stack.push(*target),
                Inst::Split(first, second) => {
                    // Push `second` first so `first` is explored earlier (preserves priority).
                    stack.push(*second);
                    stack.push(*first);
                }
                Inst::Assert(kind) => {
                    if check_assert(*kind, chars, ci) {
                        stack.push(ip + 1);
                    }
                }
                Inst::Char(_) | Inst::Match => list.push(ip),
            }
        }
    }
}

pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_whole_word(chars: &[(usize, char)], start_ci: usize, end_ci: usize) -> bool {
    let before = start_ci.checked_sub(1).and_then(|i| chars.get(i)).map(|&(_, c)| c);
    let after = chars.get(end_ci).map(|&(_, c)| c);
    !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
}

fn check_assert(kind: AssertKind, chars: &[(usize, char)], ci: usize) -> bool {
    let prev = ci.checked_sub(1).and_then(|i| chars.get(i)).map(|&(_, c)| c);
    let curr = chars.get(ci).map(|&(_, c)| c);
    match kind {
        AssertKind::LineStart => prev.is_none() || prev == Some('\n'),
        AssertKind::LineEnd => curr.is_none() || curr == Some('\n') || curr == Some('\r'),
        AssertKind::WordBoundary => {
            prev.is_some_and(is_word_char) != curr.is_some_and(is_word_char)
        }
        AssertKind::NotWordBoundary => {
            prev.is_some_and(is_word_char) == curr.is_some_and(is_word_char)
        }
    }
}

impl CharMatcher {
    fn matches(&self, c: char, ci: bool) -> bool {
        match self {
            CharMatcher::AnyNonNewline => c != '\n' && c != '\r',
            CharMatcher::Literal(lit) => chars_eq(c, *lit, ci),
            CharMatcher::Digit => c.is_ascii_digit(),
            CharMatcher::NotDigit => !c.is_ascii_digit(),
            CharMatcher::Word => is_word_char(c),
            CharMatcher::NotWord => !is_word_char(c),
            CharMatcher::Space => c.is_whitespace(),
            CharMatcher::NotSpace => !c.is_whitespace(),
            CharMatcher::Class { negated, items } => {
                let hit = items.iter().any(|item| item.matches(c, ci));
                if *negated { !hit } else { hit }
            }
        }
    }
}

impl ClassItem {
    fn matches(&self, c: char, ci: bool) -> bool {
        match self {
            ClassItem::Single(lit) => chars_eq(c, *lit, ci),
            ClassItem::Range(lo, hi) => {
                if !ci {
                    (*lo..=*hi).contains(&c)
                } else {
                    let lc = c.to_ascii_lowercase();
                    let llo = lo.to_ascii_lowercase();
                    let lhi = hi.to_ascii_lowercase();
                    (*lo..=*hi).contains(&c) || (llo <= lhi && (llo..=lhi).contains(&lc))
                }
            }
            ClassItem::Digit => c.is_ascii_digit(),
            ClassItem::NotDigit => !c.is_ascii_digit(),
            ClassItem::Word => is_word_char(c),
            ClassItem::NotWord => !is_word_char(c),
            ClassItem::Space => c.is_whitespace(),
            ClassItem::NotSpace => !c.is_whitespace(),
        }
    }
}

fn chars_eq(a: char, b: char, case_insensitive: bool) -> bool {
    if a == b {
        return true;
    }
    if !case_insensitive {
        return false;
    }
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(&b);
    }
    a.to_lowercase().eq(b.to_lowercase())
}

struct Parser<'a> {
    chars: &'a [char],
    pos: usize,
    insts: Vec<Inst>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn push(&mut self, inst: Inst) -> Result<usize, String> {
        if self.insts.len() >= MAX_INSTS {
            return Err("regex pattern is too complex".to_owned());
        }
        let idx = self.insts.len();
        self.insts.push(inst);
        Ok(idx)
    }

    fn parse_alt(&mut self) -> Result<(), String> {
        let mut branch_starts = Vec::new();
        let mut branch_jumps = Vec::new();
        let alt_start = self.insts.len();
        self.parse_concat()?;
        if self.peek() != Some('|') {
            return Ok(());
        }
        // Rewrite first branch with a leading Split placeholder by splicing.
        let first_branch = self.insts.split_off(alt_start);
        branch_starts.push(first_branch);
        while self.peek() == Some('|') {
            self.next();
            let mark = self.insts.len();
            self.parse_concat()?;
            let branch = self.insts.split_off(mark);
            branch_starts.push(branch);
        }
        let n = branch_starts.len();
        for (i, branch) in branch_starts.into_iter().enumerate() {
            let is_last = i + 1 == n;
            let split_idx = if !is_last { Some(self.push(Inst::Split(0, 0))?) } else { None };
            let body_start = self.insts.len();
            let offset = body_start;
            for inst in branch {
                self.push(relocate(inst, offset - alt_start))?;
            }
            if !is_last {
                let jmp = self.push(Inst::Jump(0))?;
                branch_jumps.push(jmp);
            }
            if let Some(si) = split_idx {
                let next_branch = self.insts.len();
                self.insts[si] = Inst::Split(body_start, next_branch);
            }
        }
        let end = self.insts.len();
        for jmp in branch_jumps {
            self.insts[jmp] = Inst::Jump(end);
        }
        Ok(())
    }

    fn parse_concat(&mut self) -> Result<(), String> {
        while let Some(ch) = self.peek() {
            if ch == ')' || ch == '|' {
                break;
            }
            self.parse_quant()?;
        }
        Ok(())
    }

    fn parse_quant(&mut self) -> Result<(), String> {
        let atom_start = self.insts.len();
        self.parse_atom()?;
        if let Some(q) = self.peek() {
            match q {
                '*' | '+' | '?' => {
                    self.next();
                    let lazy = self.peek() == Some('?');
                    if lazy {
                        self.next();
                    }
                    let atom = self.insts.split_off(atom_start);
                    if atom.is_empty() {
                        return Err("nothing to repeat".to_owned());
                    }
                    match q {
                        '*' => self.emit_star(&atom, atom_start, lazy)?,
                        '+' => self.emit_plus(&atom, atom_start, lazy)?,
                        '?' => self.emit_opt(&atom, atom_start, lazy)?,
                        _ => {}
                    }
                }
                '{' => {
                    if let Some((min, max)) = self.try_parse_braces()? {
                        let lazy = self.peek() == Some('?');
                        if lazy {
                            self.next();
                        }
                        let atom = self.insts.split_off(atom_start);
                        if atom.is_empty() {
                            return Err("nothing to repeat".to_owned());
                        }
                        for _ in 0..min {
                            let here = self.insts.len();
                            for inst in &atom {
                                self.push(relocate(inst.clone(), here - atom_start))?;
                            }
                        }
                        match max {
                            None => self.emit_star(&atom, atom_start, lazy)?,
                            Some(max_n) => {
                                for _ in min..max_n {
                                    self.emit_opt(&atom, atom_start, lazy)?;
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn emit_star(&mut self, atom: &[Inst], atom_origin: usize, lazy: bool) -> Result<(), String> {
        let split_idx = self.push(Inst::Split(0, 0))?;
        let body_start = self.insts.len();
        for inst in atom {
            self.push(relocate(inst.clone(), body_start - atom_origin))?;
        }
        self.push(Inst::Jump(split_idx))?;
        let after = self.insts.len();
        self.insts[split_idx] =
            if lazy { Inst::Split(after, body_start) } else { Inst::Split(body_start, after) };
        Ok(())
    }

    fn emit_plus(&mut self, atom: &[Inst], atom_origin: usize, lazy: bool) -> Result<(), String> {
        let body_start = self.insts.len();
        for inst in atom {
            self.push(relocate(inst.clone(), body_start - atom_origin))?;
        }
        let split_idx = self.push(Inst::Split(0, 0))?;
        let after = self.insts.len();
        self.insts[split_idx] =
            if lazy { Inst::Split(after, body_start) } else { Inst::Split(body_start, after) };
        Ok(())
    }

    fn emit_opt(&mut self, atom: &[Inst], atom_origin: usize, lazy: bool) -> Result<(), String> {
        let split_idx = self.push(Inst::Split(0, 0))?;
        let body_start = self.insts.len();
        for inst in atom {
            self.push(relocate(inst.clone(), body_start - atom_origin))?;
        }
        let after = self.insts.len();
        self.insts[split_idx] =
            if lazy { Inst::Split(after, body_start) } else { Inst::Split(body_start, after) };
        Ok(())
    }

    fn try_parse_braces(&mut self) -> Result<Option<(usize, Option<usize>)>, String> {
        let saved = self.pos;
        if self.next() != Some('{') {
            self.pos = saved;
            return Ok(None);
        }
        let Some(min) = self.read_number() else {
            self.pos = saved;
            return Ok(None);
        };
        let max = if self.peek() == Some(',') {
            self.next();
            if self.peek() == Some('}') {
                None
            } else {
                let Some(n) = self.read_number() else {
                    self.pos = saved;
                    return Ok(None);
                };
                Some(n)
            }
        } else {
            Some(min)
        };
        if self.next() != Some('}') {
            self.pos = saved;
            return Ok(None);
        }
        if min > MAX_REPEAT || max.is_some_and(|m| m > MAX_REPEAT || m < min) {
            return Err("invalid repetition range in `{m,n}`".to_owned());
        }
        Ok(Some((min, max)))
    }

    fn read_number(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut val = 0usize;
        while let Some(c) = self.peek() {
            if let Some(d) = c.to_digit(10) {
                val = val.saturating_mul(10).saturating_add(d as usize);
                self.pos += 1;
            } else {
                break;
            }
        }
        (self.pos > start).then_some(val)
    }

    fn parse_atom(&mut self) -> Result<(), String> {
        let Some(ch) = self.next() else {
            return Ok(());
        };
        match ch {
            '.' => {
                self.push(Inst::Char(CharMatcher::AnyNonNewline))?;
            }
            '^' => {
                self.push(Inst::Assert(AssertKind::LineStart))?;
            }
            '$' => {
                self.push(Inst::Assert(AssertKind::LineEnd))?;
            }
            '*' | '+' | '?' => return Err(format!("nothing to repeat before `{ch}`")),
            '(' => {
                // Support non-capturing `(?:...)` cleanly.
                if self.peek() == Some('?') && self.chars.get(self.pos + 1) == Some(&':') {
                    self.pos += 2;
                }
                self.parse_alt()?;
                if self.next() != Some(')') {
                    return Err("unclosed `(` in regex".to_owned());
                }
            }
            '[' => {
                let matcher = self.parse_class()?;
                self.push(Inst::Char(matcher))?;
            }
            '\\' => self.parse_escape()?,
            other => {
                self.push(Inst::Char(CharMatcher::Literal(other)))?;
            }
        }
        Ok(())
    }

    fn parse_escape(&mut self) -> Result<(), String> {
        let Some(ch) = self.next() else {
            return Err("trailing `\\` in regex".to_owned());
        };
        let inst = match ch {
            'd' => Inst::Char(CharMatcher::Digit),
            'D' => Inst::Char(CharMatcher::NotDigit),
            'w' => Inst::Char(CharMatcher::Word),
            'W' => Inst::Char(CharMatcher::NotWord),
            's' => Inst::Char(CharMatcher::Space),
            'S' => Inst::Char(CharMatcher::NotSpace),
            'b' => Inst::Assert(AssertKind::WordBoundary),
            'B' => Inst::Assert(AssertKind::NotWordBoundary),
            'n' => Inst::Char(CharMatcher::Literal('\n')),
            'r' => Inst::Char(CharMatcher::Literal('\r')),
            't' => Inst::Char(CharMatcher::Literal('\t')),
            other => Inst::Char(CharMatcher::Literal(other)),
        };
        self.push(inst)?;
        Ok(())
    }

    fn parse_class(&mut self) -> Result<CharMatcher, String> {
        let negated = self.peek() == Some('^');
        if negated {
            self.next();
        }
        let mut items = Vec::new();
        let mut first = true;
        while let Some(ch) = self.next() {
            if ch == ']' && !first {
                return Ok(CharMatcher::Class { negated, items });
            }
            first = false;
            let item = if ch == '\\' {
                self.parse_class_escape()?
            } else {
                ClassItem::Single(ch)
            };
            if let ClassItem::Single(lo) = item
                && self.peek() == Some('-')
                && self.chars.get(self.pos + 1).is_some_and(|&c| c != ']')
            {
                self.next();
                let Some(hi_ch) = self.next() else {
                    return Err("unclosed `[` in regex".to_owned());
                };
                let hi = if hi_ch == '\\' {
                    match self.parse_class_escape()? {
                        ClassItem::Single(c) => c,
                        _ => return Err("invalid character range in `[...]`".to_owned()),
                    }
                } else {
                    hi_ch
                };
                if hi < lo {
                    return Err("inverted character range in `[...]`".to_owned());
                }
                items.push(ClassItem::Range(lo, hi));
            } else {
                items.push(item);
            }
        }
        Err("unclosed `[` in regex".to_owned())
    }

    fn parse_class_escape(&mut self) -> Result<ClassItem, String> {
        let Some(ch) = self.next() else {
            return Err("trailing `\\` in `[...]`".to_owned());
        };
        Ok(match ch {
            'd' => ClassItem::Digit,
            'D' => ClassItem::NotDigit,
            'w' => ClassItem::Word,
            'W' => ClassItem::NotWord,
            's' => ClassItem::Space,
            'S' => ClassItem::NotSpace,
            'n' => ClassItem::Single('\n'),
            'r' => ClassItem::Single('\r'),
            't' => ClassItem::Single('\t'),
            other => ClassItem::Single(other),
        })
    }
}

fn relocate(inst: Inst, delta: usize) -> Inst {
    match inst {
        Inst::Jump(t) => Inst::Jump(t + delta),
        Inst::Split(a, b) => Inst::Split(a + delta, b + delta),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_regex_features() {
        let re = Regex::compile(r"\d{2,4}-[a-z]+", false).expect("valid");
        let text = "id: 2026-abc and 12-xy and 1-z";
        let got: Vec<&str> =
            re.find_all(text, false, None).into_iter().map(|r| &text[r]).collect();
        assert_eq!(got, vec!["2026-abc", "12-xy"]);
    }

    #[test]
    fn supports_case_insensitive_and_whole_word() {
        let re = Regex::compile("cat|dog", true).expect("valid");
        let text = "Cat catalog DOG dogma";
        let got: Vec<&str> = re.find_all(text, true, None).into_iter().map(|r| &text[r]).collect();
        assert_eq!(got, vec!["Cat", "DOG"]);
    }

    #[test]
    fn rejects_invalid_patterns_without_panicking() {
        assert!(Regex::compile("[unclosed", false).is_err());
        assert!(Regex::compile("(abc", false).is_err());
        assert!(Regex::compile("*bad", false).is_err());
    }
}
