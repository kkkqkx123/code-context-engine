/**
 * Tools API
 * Handles code analysis utilities.
 * Wire types come from the generated OpenAPI contract (schema.d.ts).
 * Tool endpoints answer with their business payload directly; transport and
 * backend failures surface as ApiError through the shared `call` helper.
 */

import { call, client } from '#api/client';
import type { components } from './schema';

export type CompressRequest = components['schemas']['CompressRequest'];
export type CompressResult = components['schemas']['CompressResult'];
export type BatchCompressRequest =
	components['schemas']['BatchCompressRequest'];
export type BatchCompressResponse =
	components['schemas']['BatchCompressResponse'];
export type BatchCompressSuccess =
	components['schemas']['BatchCompressSuccess'];
export type BatchCompressFailure =
	components['schemas']['BatchCompressFailure'];
export type DiagnoseRequest = components['schemas']['DiagnoseRequest'];
export type DiagnoseResult = components['schemas']['DiagnoseResult'];
export type Diagnostic = components['schemas']['DiagnosticEntry'];
export type AstNodeInfo = components['schemas']['AstNodeInfo'];
export type FoldRequest = components['schemas']['FoldRequest'];
export type FoldResponse = components['schemas']['FoldResponse'];
export type FoldMode = components['schemas']['FoldMode'];
export type BatchFoldItem = components['schemas']['BatchFoldItem'];
export type BatchFoldRequest = components['schemas']['BatchFoldRequest'];
export type BatchFoldResponse = components['schemas']['BatchFoldResponse'];
export type SymbolInfo = components['schemas']['SymbolInfo'];
export type GetSymsRequest = components['schemas']['GetSymbolsRequest'];
export type FileSymbolResult = components['schemas']['FileSymbolResult'];
export type GetSymbolsResponse = components['schemas']['GetSymbolsResponse'];
export type FindRefsRequest = components['schemas']['FindReferencesRequest'];
export type FindReferencesResponse =
	components['schemas']['FindReferencesResponse'];
export type GotoDefRequest = components['schemas']['GotoDefinitionRequest'];
export type GotoDefinitionResponse =
	components['schemas']['GotoDefinitionResponse'];
export type KeywordSearchRequest =
	components['schemas']['KeywordSearchRequest'];
export type KeywordSearchItem = components['schemas']['KeywordSearchItem'];
export type KeywordSearchResult = components['schemas']['KeywordSearchResult'];

export const toolsApi = {
	// Compress code file
	compress: (data: CompressRequest): Promise<CompressResult> =>
		call(client.POST('/api/tools/compress', { body: data })),

	// Batch compress
	batchCompress: (
		data: BatchCompressRequest,
	): Promise<BatchCompressResponse> =>
		call(client.POST('/api/tools/compress/batch', { body: data })),

	// Diagnose code
	diagnose: (data: DiagnoseRequest): Promise<DiagnoseResult> =>
		call(client.POST('/api/tools/diagnose', { body: data })),

	// Fold raw text into a symbol skeleton (stateless)
	fold: (data: FoldRequest): Promise<FoldResponse> =>
		call(client.POST('/api/tools/fold', { body: data })),

	// Fold multiple raw texts in one batch (stateless)
	foldBatch: (data: BatchFoldRequest): Promise<BatchFoldResponse> =>
		call(client.POST('/api/tools/fold/batch', { body: data })),

	// Extract symbols from files (project-scoped)
	getSymbols: (data: GetSymsRequest): Promise<GetSymbolsResponse> =>
		call(client.POST('/api/tools/symbols', { body: data })),

	// Find symbol references (project-scoped, position-based)
	findReferences: (
		data: FindRefsRequest,
	): Promise<FindReferencesResponse> =>
		call(client.POST('/api/tools/references', { body: data })),

	// Go to definition (project-scoped, position-based)
	getDefinition: (data: GotoDefRequest): Promise<GotoDefinitionResponse> =>
		call(client.POST('/api/tools/definition', { body: data })),

	// Keyword search (BM25-based)
	keywordSearch: (data: KeywordSearchRequest): Promise<KeywordSearchResult> =>
		call(client.POST('/api/search/keyword', { body: data })),
};
