//! Byte-bounded batch waves.

use cce_scanner::FileEntry;

pub(crate) fn split_byte_waves(batch: &[FileEntry], budget: u64) -> Vec<(usize, usize)> {
    if budget == 0 || batch.is_empty() {
        return if batch.is_empty() {
            Vec::new()
        } else {
            vec![(0, batch.len())]
        };
    }
    let mut waves = Vec::new();
    let mut start = 0;
    let mut bytes = 0u64;
    for (index, entry) in batch.iter().enumerate() {
        if index > start && bytes.saturating_add(entry.size) > budget {
            waves.push((start, index));
            start = index;
            bytes = 0;
        }
        bytes = bytes.saturating_add(entry.size);
    }
    waves.push((start, batch.len()));
    waves
}
