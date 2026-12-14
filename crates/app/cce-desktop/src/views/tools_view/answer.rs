//! Tool answer families.

use super::*;

#[derive(Debug)]
pub(crate) enum ToolAnswer {
    Fold(FoldResponse),
    Compress(CompressApiResponse),
    FoldBatch(BatchFoldResponse),
    CompressBatch(BatchCompressResponse),
    Diagnose(DiagnoseApiResponse),
    Keyword(KeywordSearchApiResponse),
    Symbols(GetSymbolsResponse),
    References(FindReferencesResponse),
    Definition(GotoDefinitionResponse),
}
