//! Bounded patterns and the prefix lookup index of a sorted view.
use super::*;
use regex::{Regex, RegexBuilder};

const MAX_PATTERN_BYTES: usize = 512;
const MAX_REGEX_SIZE: usize = 1024 * 1024;
const REGEX_NEST_LIMIT: u32 = 32;
const MAX_GLOB_EXPANDED_BYTES: usize = 64 * 1024;
const MAX_GLOB_DEPTH: usize = 16;

/// A slash selects the whole path relative to the archive root. Other
/// patterns select the last component. Exclusions apply to ancestors too,
/// so the same filter is safe to use when comparing two directory trees.
#[derive(Clone, Debug, Default)]
pub struct NameFilter {
    include: Vec<(bool, Regex)>,
    exclude: Vec<(bool, Regex)>,
}
impl NameFilter {
    pub fn new(include: &[String], exclude: &[String]) -> Result<Self> {
        if include.len().saturating_add(exclude.len()) > 128
            || include
                .iter()
                .chain(exclude)
                .map(String::len)
                .sum::<usize>()
                > 8192
        {
            return Err(pattern_limit());
        }
        let patterns = |list: &[String]| -> Result<Vec<_>> {
            list.iter()
                .map(|item| Ok((item.contains('/'), compile_glob(item)?)))
                .collect()
        };
        Ok(Self {
            include: patterns(include)?,
            exclude: patterns(exclude)?,
        })
    }
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }
    fn hit(patterns: &[(bool, Regex)], path: &str) -> bool {
        let name = leaf(path);
        patterns
            .iter()
            .any(|(whole, pattern)| pattern.is_match(if *whole { path } else { name }))
    }
    pub fn excluded(&self, mut path: &str) -> bool {
        if self.exclude.is_empty() {
            return false;
        }
        while !path.is_empty() {
            if Self::hit(&self.exclude, path) {
                return true;
            }
            path = parent_entry(path);
        }
        false
    }
    pub fn matches(&self, path: &str) -> bool {
        (self.include.is_empty() || Self::hit(&self.include, path)) && !self.excluded(path)
    }
}

pub(super) enum QueryMatcher {
    Contains(String),
    Pattern(Regex),
}
impl QueryMatcher {
    pub(super) fn new(query: &str) -> Result<Self> {
        if let Some(pattern) = query.strip_prefix("glob:") {
            let regex = compile_glob(pattern)?;
            Ok(Self::Pattern(regex))
        } else if let Some(pattern) = query.strip_prefix("re:") {
            if pattern.is_empty() {
                return Err(invalid_pattern("empty expression"));
            }
            let regex = compile_regex(pattern, pattern.len())?;
            Ok(Self::Pattern(regex))
        } else {
            Ok(Self::Contains(query.to_lowercase()))
        }
    }
    pub(super) fn matches(&self, row: &Row) -> bool {
        match self {
            Self::Contains(query) => row.lower().contains(query),
            Self::Pattern(regex) => regex.is_match(row.name()),
        }
    }
}

fn invalid_pattern(cause: impl ToString) -> Error {
    Error::localized(
        Code::InvalidOption,
        "nav.invalid_pattern",
        [("error", cause.to_string())],
    )
}

fn pattern_limit() -> Error {
    Error::msg(Code::Limit, "nav.pattern_limit")
}

fn compile_regex(expression: &str, source_len: usize) -> Result<Regex> {
    if source_len > MAX_PATTERN_BYTES {
        return Err(pattern_limit());
    }
    RegexBuilder::new(expression)
        .case_insensitive(true)
        .dot_matches_new_line(true)
        .size_limit(MAX_REGEX_SIZE)
        .dfa_size_limit(MAX_REGEX_SIZE)
        .nest_limit(REGEX_NEST_LIMIT)
        .build()
        .map_err(|error| match error {
            regex::Error::CompiledTooBig(_) => pattern_limit(),
            _ => invalid_pattern(error),
        })
}

enum GlobNode {
    Literal(char),
    AnyChar,
    Star,
    Class {
        negated: bool,
        pieces: Vec<ClassPiece>,
    },
    Alt(Vec<Vec<GlobNode>>),
}

#[derive(Clone, Copy)]
enum ClassPiece {
    Char(char),
    Range(char, char),
}

struct GlobParser {
    chars: Vec<char>,
    pos: usize,
}

impl GlobParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }
    fn next(&mut self) -> Option<char> {
        let next = self.peek()?;
        self.pos += 1;
        Some(next)
    }
    fn starts_with_glob_prefix(&self) -> bool {
        self.chars[self.pos..].starts_with(&['g', 'l', 'o', 'b', ':'])
    }
    fn parse(mut self) -> Result<Vec<GlobNode>> {
        let mut alternatives = Vec::new();
        loop {
            if !alternatives.is_empty() {
                while matches!(self.peek(), Some(' ' | '\t')) {
                    self.pos += 1;
                }
                if self.starts_with_glob_prefix() {
                    self.pos += 5;
                }
            }
            let sequence = self.sequence(true, 0)?;
            if sequence.is_empty() && alternatives.is_empty() && self.peek().is_none() {
                return Err(invalid_pattern("empty glob"));
            }
            alternatives.push(sequence);
            match self.peek() {
                None => break,
                Some(',' | '|' | ';') => {
                    self.pos += 1;
                    if self.peek().is_none() {
                        return Err(invalid_pattern("trailing glob separator"));
                    }
                }
                Some('}') => return Err(invalid_pattern("unmatched }")),
                _ => return Err(invalid_pattern("invalid glob")),
            }
        }
        if alternatives.iter().any(Vec::is_empty) {
            return Err(invalid_pattern("empty glob alternative"));
        }
        Ok(vec![GlobNode::Alt(alternatives)])
    }
    fn sequence(&mut self, top: bool, depth: usize) -> Result<Vec<GlobNode>> {
        let mut nodes = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == ',' || (top && matches!(ch, '|' | ';')) {
                break;
            }
            if ch == '}' {
                if top {
                    return Err(invalid_pattern("unmatched }"));
                }
                break;
            }
            match ch {
                '*' => {
                    self.pos += 1;
                    nodes.push(GlobNode::Star);
                }
                '?' => {
                    self.pos += 1;
                    nodes.push(GlobNode::AnyChar);
                }
                '\\' => {
                    self.pos += 1;
                    let literal = self
                        .next()
                        .ok_or_else(|| invalid_pattern("trailing escape"))?;
                    nodes.push(GlobNode::Literal(literal));
                }
                '[' => nodes.push(self.class()?),
                '{' => {
                    if depth >= MAX_GLOB_DEPTH {
                        return Err(pattern_limit());
                    }
                    self.pos += 1;
                    let mut alternatives = Vec::new();
                    loop {
                        alternatives.push(self.sequence(false, depth + 1)?);
                        match self.next() {
                            Some(',') => continue,
                            Some('}') => break,
                            Some(_) => return Err(invalid_pattern("unmatched {")),
                            None => return Err(invalid_pattern("unclosed {")),
                        }
                    }
                    nodes.push(GlobNode::Alt(alternatives));
                }
                _ => {
                    self.pos += 1;
                    nodes.push(GlobNode::Literal(ch));
                }
            }
        }
        Ok(nodes)
    }
    fn class(&mut self) -> Result<GlobNode> {
        self.pos += 1;
        let negated = matches!(self.peek(), Some('!' | '^'));
        if negated {
            self.pos += 1;
        }
        let mut raw = Vec::new();
        loop {
            match self.next() {
                Some(']') => break,
                Some('\\') => {
                    let escaped = self
                        .next()
                        .ok_or_else(|| invalid_pattern("trailing class escape"))?;
                    raw.push((escaped, true));
                }
                Some(ch) => raw.push((ch, false)),
                None => return Err(invalid_pattern("unclosed [")),
            }
        }
        if raw.is_empty() {
            return Err(invalid_pattern("empty character class"));
        }
        let mut pieces = Vec::new();
        let mut index = 0;
        while index < raw.len() {
            if index + 2 < raw.len()
                && raw[index + 1].0 == '-'
                && !raw[index + 1].1
                && raw[index].0 != '-'
            {
                let start = raw[index].0;
                let end = raw[index + 2].0;
                if start > end {
                    return Err(invalid_pattern("reversed character range"));
                }
                pieces.push(ClassPiece::Range(start, end));
                index += 3;
            } else {
                pieces.push(ClassPiece::Char(raw[index].0));
                index += 1;
            }
        }
        Ok(GlobNode::Class { negated, pieces })
    }
}

fn emit_glob_class_char(ch: char, out: &mut String) {
    if matches!(ch, '\\' | ']' | '[' | '-' | '^' | '&' | '~') {
        out.push('\\');
    }
    out.push(ch);
}

fn emit_glob_nodes(nodes: &[GlobNode], out: &mut String) -> Result<()> {
    for node in nodes {
        match node {
            GlobNode::Literal(ch) => out.push_str(&regex::escape(&ch.to_string())),
            GlobNode::AnyChar => out.push('.'),
            GlobNode::Star => out.push_str(".*"),
            GlobNode::Class { negated, pieces } => {
                out.push('[');
                if *negated {
                    out.push('^');
                }
                for piece in pieces {
                    match piece {
                        ClassPiece::Char(ch) => emit_glob_class_char(*ch, out),
                        ClassPiece::Range(start, end) => {
                            emit_glob_class_char(*start, out);
                            out.push('-');
                            emit_glob_class_char(*end, out);
                        }
                    }
                }
                out.push(']');
            }
            GlobNode::Alt(alternatives) => {
                out.push_str("(?:");
                for (index, alternative) in alternatives.iter().enumerate() {
                    if index != 0 {
                        out.push('|');
                    }
                    emit_glob_nodes(alternative, out)?;
                }
                out.push(')');
            }
        }
        if out.len() > MAX_GLOB_EXPANDED_BYTES {
            return Err(pattern_limit());
        }
    }
    Ok(())
}

fn compile_glob(pattern: &str) -> Result<Regex> {
    if pattern.is_empty() {
        return Err(invalid_pattern("empty glob"));
    }
    if pattern.len() > MAX_PATTERN_BYTES {
        return Err(pattern_limit());
    }
    let parser = GlobParser {
        chars: pattern.chars().collect(),
        pos: 0,
    };
    let nodes = parser.parse()?;
    let mut expression = String::from(r"\A(?:");
    emit_glob_nodes(&nodes, &mut expression)?;
    expression.push_str(r")\z");
    compile_regex(&expression, pattern.len())
}

pub(super) fn prefix_upper_bound(prefix: &str) -> Option<String> {
    let mut chars = prefix.chars().collect::<Vec<_>>();
    while let Some(last) = chars.pop() {
        let Some(mut next) = u32::from(last).checked_add(1) else {
            continue;
        };
        if (0xD800..=0xDFFF).contains(&next) {
            next = 0xE000;
        }
        let Some(next) = char::from_u32(next) else {
            continue;
        };
        let mut upper = chars.into_iter().collect::<String>();
        upper.push(next);
        return Some(upper);
    }
    None
}

pub(super) fn range_min(tree: &[u32], mut left: usize, mut right: usize) -> Option<u32> {
    let count = tree.len() / 2;
    if count == 0 || left >= right || right > count {
        return None;
    }
    left += count;
    right += count;
    let mut result = u32::MAX;
    while left < right {
        if left & 1 == 1 {
            result = result.min(tree[left]);
            left += 1;
        }
        if right & 1 == 1 {
            right -= 1;
            result = result.min(tree[right]);
        }
        left /= 2;
        right /= 2;
    }
    (result != u32::MAX).then_some(result)
}

/// Keep the non-interruptible part of each sort bounded even for a huge
/// archive. The scratch buffer only contains indices, never paths or rows.
pub(super) fn sort_index<T: Copy>(
    order: &mut [T],
    control: &Control,
    compare: impl Fn(&T, &T) -> std::cmp::Ordering,
) -> Result<()> {
    const RUN: usize = 4096;
    for chunk in order.chunks_mut(RUN) {
        control.check()?;
        chunk.sort_unstable_by(&compare);
    }
    control.check()?;
    if order.len() <= RUN {
        return Ok(());
    }
    let mut scratch = Vec::with_capacity(order.len());
    let mut width = RUN;
    while width < order.len() {
        for pair in order.chunks_mut(width * 2) {
            control.check()?;
            if pair.len() <= width || !compare(&pair[width - 1], &pair[width]).is_gt() {
                continue;
            }
            let (mut a, mut b) = pair.split_at(width);
            scratch.clear();
            while !a.is_empty() && !b.is_empty() {
                if scratch.len().is_multiple_of(RUN) {
                    control.check()?;
                }
                let take = if compare(&a[0], &b[0]).is_gt() {
                    &mut b
                } else {
                    &mut a
                };
                scratch.push(take[0]);
                *take = &take[1..];
            }
            scratch.extend_from_slice(a);
            scratch.extend_from_slice(b);
            pair.copy_from_slice(&scratch);
        }
        width *= 2;
    }
    control.check()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn sorting_large_views_checks_cancel_before_sorting_the_next_run() {
        let data = (0..40_023).map(|i| i * 173 % 1011).collect::<Vec<_>>();
        let mut order = data.clone();
        sort_index(&mut order, &Control::default(), Ord::cmp).unwrap();
        let mut expected = data.clone();
        expected.sort_unstable();
        assert_eq!(order, expected);
        let control = Control::default();
        let calls = Cell::new(0usize);
        let mut order = data.clone();
        let error = sort_index(&mut order, &control, |a, b| {
            calls.set(calls.get() + 1);
            if calls.get() == 5 {
                control.cancel();
            }
            a.cmp(b)
        })
        .unwrap_err();
        assert_eq!(error.code, Code::Cancelled);
        assert_eq!(&order[4096..], &data[4096..]);
    }

    #[test]
    fn filters_match_relative_paths_and_prune_excluded_subtrees() {
        let names = NameFilter::new(
            &["*.cat;*.inf".into(), "驱动/doc/*".into()],
            &["cache".into(), "驱动/old*".into()],
        )
        .unwrap();
        assert!(names.matches("驱动/arm64/DRIVER.INF"));
        assert!(names.matches("驱动/doc/安装.txt"));
        assert!(!names.matches("驱动/a.xml"));
        assert!(!names.matches("驱动/old32/x.cat"));
        assert!(!names.matches("驱动/cache/x.cat"));
        assert!(names.excluded("驱动/CACHE/y"));
        assert!(NameFilter::default().matches(".hidden"));
        assert!(NameFilter::new(&["[x".into()], &[]).is_err());
        assert!(NameFilter::new(&[], &["".into()]).is_err());
        assert!(NameFilter::new(&vec!["*".into(); 129], &[]).is_err());
    }
}
