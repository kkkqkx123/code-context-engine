//! Utility functions for the code context engine

pub mod encoding;
pub use encoding::{Detector, Encoder, Error};

pub mod file;
pub use file::{
    decode_bytes_to_utf8, format_file_size, has_text_extension, is_text_bytes, is_text_file,
    read_file_to_utf8, read_file_to_utf8_async, read_file_to_utf8_with_encoding_async,
};

pub mod text;
pub use text::{
    ceil_char_boundary, floor_char_boundary, is_blank, normalize_code_fragment,
    normalize_whitespace, normalize_whitespace_preserving_newlines, remove_quotes,
    split_camel_case, truncate_string_to_byte_len, truncate_to_byte_len,
};

pub mod comment_cleaner;
pub use comment_cleaner::{clean_comment_markers, strip_comment_markers};

pub mod hash;
pub use hash::{calculate_hash, calculate_hash_with_limit};

pub mod external_sort;
pub use external_sort::{ExternalSorter, SortedRecords};

pub mod time;
pub use time::{current_timestamp_ms, current_timestamp_secs};

pub mod process;
pub use process::{
    AllocatorTrimAction, MAX_GOVERNOR_SHIFT, PROCESS_PRESSURE_GOVERNOR, PressureGovernor,
    anon_rss_kb, apply_pressure_action, filesystem_available_bytes, mem_available_bytes,
    mem_total_bytes, memory_limit_bytes, peak_rss_kb, pressure_shift_level, rss_file_kb, rss_kb,
    scale_concurrency_by_pressure, trim_allocator_if_rss_above, trim_allocator_pages,
};

pub mod token_estimation;
pub use token_estimation::TokenEstimator;

pub mod glob;
pub use glob::Glob;

pub mod retry;
pub use retry::transient_backoff;
