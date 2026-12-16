//! Source snippet windows.

use super::types::*;

/// Snippet window over already-split lines; same bounds as the text form.
pub fn snippet_window_lines(
    lines: &[String],
    start_row: usize,
    end_row: usize,
) -> Option<String> {
    if start_row == usize::MAX || start_row >= lines.len() {
        return None;
    }
    let end = if end_row == usize::MAX || end_row < start_row {
        start_row
    } else {
        end_row
    };
    let take = (end - start_row + 1).min(MAX_SNIPPET_LINES);
    let slice = &lines[start_row..(start_row + take).min(lines.len())];
    if slice.is_empty() {
        return None;
    }
    let joined = slice.join("\n");
    if joined.chars().count() > MAX_SNIPPET_CHARS {
        let trimmed: String = joined.chars().take(MAX_SNIPPET_CHARS).collect();
        Some(format!("{trimmed}..."))
    } else {
        Some(joined)
    }
}

/// Snippet over a raw byte span of a verified file.
///
/// Bounds are clamped to the file; the slice is decoded lossily so a
/// span boundary inside a multi-byte scalar cannot fail the export.
/// Line and character caps match the row-window form.
pub fn snippet_from_span(bytes: &[u8], start_byte: usize, end_byte: usize) -> Option<String> {
    if start_byte == usize::MAX || start_byte >= bytes.len() {
        return None;
    }
    let end = end_byte.min(bytes.len());
    if end_byte != usize::MAX && end <= start_byte {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes[start_byte..end]);
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    if lines.is_empty() {
        return None;
    }
    snippet_window_lines(&lines, 0, lines.len() - 1)
}

pub fn snippet_window(content: &str, start_row: usize, end_row: usize) -> Option<String> {
    if start_row == usize::MAX {
        return None;
    }
    let end = if end_row == usize::MAX || end_row < start_row {
        start_row
    } else {
        end_row
    };
    let mut lines: Vec<&str> = Vec::new();
    for line in content
        .lines()
        .skip(start_row)
        .take((end - start_row + 1).min(MAX_SNIPPET_LINES))
    {
        lines.push(line);
    }
    if lines.is_empty() {
        return None;
    }
    let joined = lines.join("\n");
    if joined.chars().count() > MAX_SNIPPET_CHARS {
        let trimmed: String = joined.chars().take(MAX_SNIPPET_CHARS).collect();
        Some(format!("{trimmed}..."))
    } else {
        Some(joined)
    }
}
