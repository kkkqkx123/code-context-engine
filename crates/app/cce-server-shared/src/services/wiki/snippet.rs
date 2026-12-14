//! Source snippet windows.

use super::types::*;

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
