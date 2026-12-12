//! Shared lexical helpers for the built-in extractors.
//!
//! These helpers are deliberately source-text based: the semantic layer must
//! work even when a grammar downgrades or a file is only partially parseable.

use cce_types::{Position, Span};

/// Byte-preserving comment stripper.
///
/// Comment bytes become spaces and newlines are kept, so every offset and line
/// number in the cleaned text still points at the original source.
pub fn strip_comments(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    let mut state = LexState::Code;
    while index < bytes.len() {
        let byte = bytes[index];
        match state {
            LexState::Code => {
                if byte == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
                    out.extend_from_slice(b"  ");
                    index += 2;
                    state = LexState::LineComment;
                } else if byte == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
                    out.extend_from_slice(b"  ");
                    index += 2;
                    state = LexState::BlockComment;
                } else if byte == b'"' {
                    out.push(byte);
                    index += 1;
                    state = LexState::DoubleQuoted;
                } else if byte == b'\'' {
                    out.push(byte);
                    index += 1;
                    state = LexState::SingleQuoted;
                } else {
                    out.push(byte);
                    index += 1;
                }
            }
            LexState::LineComment => {
                if byte == b'\n' {
                    out.push(b'\n');
                    state = LexState::Code;
                } else {
                    out.push(b' ');
                }
                index += 1;
            }
            LexState::BlockComment => {
                if byte == b'*' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
                    out.extend_from_slice(b"  ");
                    index += 2;
                    state = LexState::Code;
                } else if byte == b'\n' {
                    out.push(b'\n');
                    index += 1;
                } else {
                    out.push(b' ');
                    index += 1;
                }
            }
            LexState::DoubleQuoted => {
                if byte == b'\\' && index + 1 < bytes.len() {
                    out.push(byte);
                    out.push(bytes[index + 1]);
                    index += 2;
                } else if byte == b'"' {
                    out.push(byte);
                    index += 1;
                    state = LexState::Code;
                } else {
                    out.push(byte);
                    index += 1;
                }
            }
            LexState::SingleQuoted => {
                if byte == b'\\' && index + 1 < bytes.len() {
                    out.push(byte);
                    out.push(bytes[index + 1]);
                    index += 2;
                } else if byte == b'\'' {
                    out.push(byte);
                    index += 1;
                    state = LexState::Code;
                } else {
                    out.push(byte);
                    index += 1;
                }
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| source.to_string())
}

enum LexState {
    Code,
    LineComment,
    BlockComment,
    DoubleQuoted,
    SingleQuoted,
}

/// Find the byte index of the matching close delimiter.
///
/// String literals and character literals are skipped; offsets refer to the
/// same text the opener index came from.
pub fn find_matching(source: &str, open_index: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = source.as_bytes();
    if open_index >= bytes.len() || bytes[open_index] != open {
        return None;
    }
    let mut depth = 0usize;
    let mut index = open_index;
    let mut state = LexState::Code;
    while index < bytes.len() {
        let byte = bytes[index];
        match state {
            LexState::Code => {
                if byte == open {
                    depth += 1;
                } else if byte == close {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(index);
                    }
                } else if byte == b'"' {
                    state = LexState::DoubleQuoted;
                } else if byte == b'\'' {
                    state = LexState::SingleQuoted;
                }
            }
            LexState::DoubleQuoted => {
                if byte == b'\\' {
                    index += 1;
                } else if byte == b'"' {
                    state = LexState::Code;
                }
            }
            LexState::SingleQuoted => {
                if byte == b'\\' {
                    index += 1;
                } else if byte == b'\'' {
                    state = LexState::Code;
                }
            }
            LexState::LineComment | LexState::BlockComment => {}
        }
        index += 1;
    }
    None
}

/// Annotation occurrence in cleaned source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationSpan {
    pub name: String,
    pub start: usize,
    pub end: usize,
    /// Argument text including the surrounding parentheses, when present.
    pub args: Option<String>,
}

/// Parse `@Name` / `@pkg.Name(...)` occurrences. Comments must already be
/// stripped.
pub fn scan_annotations(clean: &str) -> Vec<AnnotationSpan> {
    let bytes = clean.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'@' {
            index += 1;
            continue;
        }
        let start = index;
        index += 1;
        let name_start = index;
        while index < bytes.len()
            && (bytes[index].is_ascii_alphanumeric()
                || bytes[index] == b'_'
                || bytes[index] == b'.'
                || bytes[index] == b'$')
        {
            index += 1;
        }
        if index == name_start {
            continue;
        }
        let name = clean[name_start..index].to_string();
        let mut cursor = index;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor < bytes.len() && bytes[cursor] == b'(' {
            if let Some(close) = find_matching(clean, cursor, b'(', b')') {
                out.push(AnnotationSpan {
                    name,
                    start,
                    end: close + 1,
                    args: Some(clean[cursor..=close].to_string()),
                });
                index = close + 1;
                continue;
            }
        }
        out.push(AnnotationSpan {
            name,
            start,
            end: index,
            args: None,
        });
    }
    out
}

/// All double-quoted string literals inside an annotation argument list.
pub fn quoted_literals(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = args.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'"' {
            index += 1;
            continue;
        }
        index += 1;
        let start = index;
        while index < bytes.len() && bytes[index] != b'"' {
            if bytes[index] == b'\\' {
                index += 1;
            }
            index += 1;
        }
        if index <= bytes.len() && start <= index {
            out.push(args[start..index.min(args.len())].to_string());
        }
        index += 1;
    }
    out
}

/// Remove optional identifier quotes from a SQL identifier.
pub fn strip_identifier_quotes(raw: &str) -> String {
    raw.trim()
        .trim_matches('`')
        .trim_matches('"')
        .trim_matches('[')
        .trim_matches(']')
        .to_string()
}

/// Split `Base<A, B<C>>` into the base name and top-level generic arguments.
pub fn split_generics(raw: &str) -> (String, Vec<String>) {
    let trimmed = raw.trim();
    let Some(open) = trimmed.find('<') else {
        return (trimmed.to_string(), Vec::new());
    };
    if !trimmed.ends_with('>') {
        return (trimmed.to_string(), Vec::new());
    }
    let base = trimmed[..open].trim().trim_end_matches('?').to_string();
    let inner = &trimmed[open + 1..trimmed.len() - 1];
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (offset, ch) in inner.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                args.push(inner[start..offset].trim().to_string());
                start = offset + 1;
            }
            _ => {}
        }
    }
    if start <= inner.len() {
        let tail = inner[start..].trim();
        if !tail.is_empty() {
            args.push(tail.to_string());
        }
    }
    (base, args)
}

/// Last segment of a dotted or `::` qualified name.
pub fn simple_name(raw: &str) -> &str {
    raw.rsplit("::")
        .next()
        .unwrap_or(raw)
        .rsplit('.')
        .next()
        .unwrap_or(raw)
}

/// Byte offset to line/column mapping for spans.
#[derive(Debug, Clone)]
pub struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(source: &str) -> Self {
        let mut starts = vec![0usize];
        for (offset, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                starts.push(offset + 1);
            }
        }
        Self { starts }
    }

    pub fn span(&self, start: usize, end: usize) -> Span {
        Span {
            start_byte: start,
            end_byte: end,
            start_position: self.position(start),
            end_position: self.position(end),
        }
    }

    fn position(&self, offset: usize) -> Position {
        let line = match self.starts.binary_search(&offset) {
            Ok(line) => line,
            Err(next) => next.saturating_sub(1),
        };
        let column = offset.saturating_sub(self.starts.get(line).copied().unwrap_or(0));
        Position { row: line, column }
    }
}

/// Collect the annotations immediately preceding a declaration.
///
/// The window is bounded so a distant annotation on an earlier member is never
/// attributed to the current declaration.
pub fn annotations_before(
    annotations: &[AnnotationSpan],
    decl_start: usize,
    window: usize,
) -> Vec<AnnotationSpan> {
    let lower = decl_start.saturating_sub(window);
    annotations
        .iter()
        .filter(|annotation| annotation.end <= decl_start && annotation.end >= lower)
        .cloned()
        .collect()
}

/// Whether the text between an annotation and a declaration contains only
/// modifiers and whitespace.
pub fn annotations_are_adjacent(
    clean: &str,
    annotations: &[AnnotationSpan],
    decl_start: usize,
) -> bool {
    let Some(last) = annotations.last() else {
        return true;
    };
    if last.end > decl_start {
        return false;
    }
    let gap = &clean[last.end..decl_start];
    !gap.contains(';') && !gap.contains('{') && !gap.contains('}')
}

/// Simple brace-nesting walker used for class and method bodies.
pub fn enclosing_brace_depth(clean: &str, offset: usize) -> usize {
    let bytes = clean.as_bytes();
    let mut depth = 0usize;
    let mut index = 0;
    while index < offset.min(bytes.len()) {
        match bytes[index] {
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        index += 1;
    }
    depth
}
