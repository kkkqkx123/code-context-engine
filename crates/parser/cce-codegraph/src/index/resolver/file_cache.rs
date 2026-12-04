//! Per-file resolution inputs, computed once and shared read-only.
//!
//! The relation-match pass resolves every raw relation of a file through
//! the same file-level inputs: the import alias table, the file entity
//! list, and the file type-inference context. Looking those up per
//! relation repeats linear scans and clones a whole context per call.
//! `FileResolutionCache` builds the three lookups once per file in
//! `process_relations`; the resolver prefers the snapshot and falls back
//! to its current per-call logic when no cache is supplied, so test and
//! single-shot callers behave exactly as before.

use std::collections::HashMap;

use crate::symbol_table::ProjectSymbolTable;
use crate::type_inference::TypeInferenceContext;
use cce_types::ParsedFile;

/// File-level resolution inputs shared by every relation of one file.
pub struct FileResolutionCache {
    /// Import alias (`local name`) to original symbol name, first wins.
    ///
    /// Mirrors `import_alias_redirect`: only imports carrying an original
    /// name participate, and the first matching import wins.
    import_aliases: HashMap<String, String>,
    /// First recorded return type per entity name, in entity order.
    ///
    /// Mirrors the linear scan in receiver-type extraction: the first
    /// entity carrying both the name and a return type wins.
    entity_return_types: HashMap<String, String>,
    /// File type-inference context, fetched once instead of cloned per
    /// relation and per argument.
    inference: Option<TypeInferenceContext>,
}

impl FileResolutionCache {
    /// Build the per-file snapshot. One clone of the inference context
    /// per file replaces one clone per relation (and per argument).
    pub(crate) fn prepare(parsed: &ParsedFile, symbol_table: &ProjectSymbolTable) -> Self {
        let mut import_aliases = HashMap::new();
        if let Some(imports) = parsed.import_table.as_ref() {
            for import in &imports.standardized_imports {
                let local = import.alias.as_deref().unwrap_or(&import.target.local_name);
                if !import_aliases.contains_key(local)
                    && let Some(original) = import.target.original_name.as_deref()
                {
                    import_aliases.insert(local.to_string(), original.to_string());
                }
            }
        }
        let mut entity_return_types = HashMap::new();
        for entity in &parsed.entities {
            if entity_return_types.contains_key(&entity.name) {
                continue;
            }
            if let Some(return_type) = &entity.return_type {
                entity_return_types.insert(entity.name.clone(), return_type.clone());
            }
        }
        let inference = symbol_table.get_type_inference_context(&parsed.path);
        Self {
            import_aliases,
            entity_return_types,
            inference,
        }
    }

    /// Alias redirect for one callee name, mirroring the scan order.
    pub(crate) fn import_alias(&self, name: &str) -> Option<&str> {
        self.import_aliases.get(name).map(String::as_str)
    }

    /// First recorded return type for one entity name.
    pub(crate) fn entity_return_type(&self, name: &str) -> Option<&str> {
        self.entity_return_types.get(name).map(String::as_str)
    }

    /// Shared reference to the prefetched inference context.
    pub(crate) fn inference(&self) -> Option<&TypeInferenceContext> {
        self.inference.as_ref()
    }

    /// Resolve the inference context, preferring the file snapshot.
    ///
    /// Callers without a prepared cache keep today's behavior through the
    /// `slot` fallback fetch. The slot must outlive the returned reference;
    /// keep it as a local next to the use site.
    pub(crate) fn inference_or_fetch<'a>(
        cache: Option<&'a Self>,
        symbol_table: &ProjectSymbolTable,
        path: &str,
        slot: &'a mut Option<TypeInferenceContext>,
    ) -> Option<&'a TypeInferenceContext> {
        if let Some(cached) = cache.and_then(|cache| cache.inference()) {
            return Some(cached);
        }
        *slot = symbol_table.get_type_inference_context(path);
        slot.as_ref()
    }
}
