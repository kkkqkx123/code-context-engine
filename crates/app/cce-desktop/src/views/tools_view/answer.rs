//! Tool answer families.

use super::*;

#[derive(Debug)]
pub(crate) enum ToolAnswer {
    Fold(FoldResponse),
    Compress(CompressResult),
    FoldBatch(BatchFoldResponse),
    CompressBatch(BatchCompressResponse),
    Diagnose(DiagnoseResult),
    Keyword(KeywordSearchResult),
    Symbols(GetSymbolsResponse),
    References(FindReferencesResponse),
    Definition(GotoDefinitionResponse),
}
