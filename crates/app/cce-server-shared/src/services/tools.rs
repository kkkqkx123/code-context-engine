//! Stateless tool application service shared by the HTTP and MCP surfaces.
//!
//! Fold, keyword search, compression, symbol lookup, AST diagnosis and
//! summary generation all live here exactly once. Transports decode their wire
//! payloads into the neutral specs below and map the domain results back onto
//! their response shapes.

mod compress;
mod diagnose;
mod error;
mod file_io;
mod fold;
mod keyword;
mod navigate;
mod parse;
mod summarize;

pub use compress::{BatchCompressSpec, CompressSpec, compress, compress_batch};
pub use diagnose::{
    AstNodeView, DiagnosisSpec, DiagnosisView, DiagnosticView, PositionView, SpanView, diagnose,
};
pub use error::{ToolAnswer, ToolFailure, ToolsServiceError};
pub use file_io::{READ_FILE_DEFAULT_LINES, READ_FILE_MAX_LINES, ReadFileView, read_file};
pub use fold::{FoldBatchItemSpec, FoldBatchSpec, FoldSpec, fold, fold_batch};
pub use keyword::{KeywordOperator, KeywordSpec, keyword_search};
pub use navigate::{
    file_outline, find_references, get_symbols, goto_definition, symbol_info_to_wire,
    symbol_kind_wire_name,
};
pub use parse::{ParsedEntityView, ParsedFileView, ParsedRelationView, parse_file};
pub use summarize::{SummaryItem, SummaryOutcome, SummarySpec, summarize};
