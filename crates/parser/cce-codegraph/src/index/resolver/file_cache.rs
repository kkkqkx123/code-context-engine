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

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Arc;

use crate::symbol::SymbolRef;
use crate::symbol::scope::ScopeContext;
use crate::symbol_table::ProjectSymbolTable;
use crate::symbol_table::local::LocalSymbolTable;
use crate::symbol_table::module::ModuleSymbolTable;
use crate::symbol_table::package::PackageSymbolTable;
use crate::symbol_table::project::OverloadContext;
use crate::type_inference::TypeInferenceContext;
use crate::type_inference::TypeShape;
use cce_types::ParsedFile;
use cce_types::entity::EntityId;
use cce_types::entity::EntityKind;
use cce_types::language::Language;

/// Per-file memo cap for full-miss and receiver-owner tables.
///
/// The tables are dropped with the file, but a file at the per-file
/// relation budget can still accumulate tens of thousands of keys.
/// Beyond the cap new keys are skipped and callers fall back to the
/// layered walk, so the cap only costs recomputation, never correctness.
pub(crate) const FILE_MEMO_CAP: usize = 8192;

/// One evaluated name candidate: best-effort symbol and resolved entity.
pub(crate) type CandidateEvaluation = (Option<SymbolRef>, Option<EntityId>);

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
    /// Caller scope for the file, fetched once instead of once per
    /// candidate (the lookup walks the file-to-package map).
    caller_scope: Option<ScopeContext>,
    /// Owning package and module handles for the file, fetched once.
    ///
    /// Every resolution layer re-runs the same file-to-package-to-module
    /// positioning; sharing the handles keeps one lookup per file.
    /// `None` preserves the per-call fallback scan.
    package: Option<Arc<PackageSymbolTable>>,
    module: Option<Arc<ModuleSymbolTable>>,
    /// Local names bound by relative imports (script languages only).
    ///
    /// Mirrors `is_relative_import_alias` as a set lookup.
    relative_alias_locals: HashSet<String>,
    /// Entity IDs of import declarations, in place of the per-candidate
    /// entity-array scan in local-definition lookup.
    import_entity_ids: HashSet<EntityId>,
    /// Whether any raw relation is a mixin/assign call.
    ///
    /// Mirrors the file scan at the top of mixin-member resolution so
    /// files without mixin usage skip the per-candidate relation scan.
    has_mixin_call: bool,
    /// Full-miss memo: a fully evaluated candidate that produced no
    /// entity records its best-effort symbol here, keyed by every input
    /// the layered walk may depend on (see [`MissMemoKey`]). Repeats
    /// replay the record instead of walking all layers again. The table
    /// is frozen while a file resolves. Dropped with the file.
    miss_memo: RefCell<HashMap<MissMemoKey, Option<SymbolRef>>>,
    /// Local table for this file, built once and handed to the resolver
    /// through the resolution context. Replaces the symbol table's
    /// install/clear single-slot global, which forced serial resolution.
    local_table: Arc<LocalSymbolTable>,
    /// Positive-hit memo: a fully evaluated candidate that produced an
    /// entity, under the same key as the miss memo. Repeated call sites
    /// of the same callee in one file replay instead of re-walking every
    /// resolution layer. The symbol table and entity index are frozen
    /// while a file resolves, so a hit cannot go stale within the file.
    hit_memo: RefCell<HashMap<MissMemoKey, CandidateEvaluation>>,
    /// Scope chains by caller entity: many relations share one caller,
    /// and rebuilding the parent walk per relation was pure repetition.
    scope_chains: RefCell<HashMap<EntityId, Vec<EntityId>>>,
    /// Receiver-owner guesses keyed by method name.
    ///
    /// Mirrors the global type-index scan in receiver inference. The
    /// index is frozen while a file resolves, so the guess is stable
    /// for the file. Dropped with the file.
    receiver_owners: RefCell<HashMap<String, Option<String>>>,
    /// Variable entities carrying a call/constructor target, grouped by
    /// entity name in entity order. Replaces the whole-file variable scan
    /// in cross-file receiver-type lookup; the first resolvable target
    /// still wins because each group keeps entity order.
    receiver_targets: HashMap<String, Vec<String>>,
    /// Variable entity names grouped by the simple callee name of their
    /// call target, in entity order. Replaces the whole-file fallback scan
    /// in expected-return-type inference.
    call_target_variables: HashMap<String, Vec<String>>,
}

/// Full-miss memo key.
///
/// Covers every input the candidate walk may depend on: the caller
/// (scope chain), the candidate name, the stdlib switch, and the
/// overload inputs (receiver type, argument count and shapes).
/// Same-named calls with different argument shapes stay distinct, so an
/// arity-filtered miss can never shadow a later hit.
#[derive(Hash, PartialEq, Eq)]
pub(crate) struct MissMemoKey {
    caller: EntityId,
    name: String,
    is_stdlib: bool,
    receiver: Option<String>,
    arg_count: Option<usize>,
    arg_types: Vec<Option<TypeShape>>,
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
        let caller_scope = symbol_table.caller_scope(&parsed.path);
        let package = symbol_table.get_package_for_file(&parsed.path);
        let module = package
            .as_ref()
            .and_then(|package| package.get_module(&parsed.path));
        let mut relative_alias_locals = HashSet::new();
        if matches!(
            parsed.language,
            Language::JavaScript | Language::TypeScript | Language::Jsx | Language::Tsx
        ) && let Some(imports) = parsed.import_table.as_ref()
        {
            for import in &imports.standardized_imports {
                if import.is_relative {
                    let local = import.alias.as_deref().unwrap_or(&import.target.local_name);
                    relative_alias_locals.insert(local.to_string());
                }
            }
        }
        let mut import_entity_ids = HashSet::new();
        for entity in &parsed.entities {
            if entity.kind == EntityKind::Import {
                import_entity_ids.insert(entity.id);
            }
        }
        let local_table = Arc::new(LocalSymbolTable::from_parsed_file(parsed));
        let has_mixin_call = parsed.raw_relations.iter().any(|raw| {
            let is_mixin_attach = raw.dst_name == "mixin" || raw.dst_name.ends_with(".assign");
            is_mixin_attach && raw.relation_type.is_call()
        });
        let mut receiver_targets: HashMap<String, Vec<String>> = HashMap::new();
        let mut call_target_variables: HashMap<String, Vec<String>> = HashMap::new();
        for entity in &parsed.entities {
            if entity.kind != EntityKind::Variable {
                continue;
            }
            if let Some(target) = entity
                .metadata
                .get("call_target")
                .or_else(|| entity.metadata.get("constructor_type"))
            {
                receiver_targets
                    .entry(entity.name.clone())
                    .or_default()
                    .push(target.clone());
                let stripped = crate::type_inference::cross_file::split_call_target(target).0;
                let simple = stripped
                    .rsplit(['.', ':', '/'])
                    .next()
                    .unwrap_or(&stripped)
                    .trim();
                if !simple.is_empty() {
                    call_target_variables
                        .entry(simple.to_string())
                        .or_default()
                        .push(entity.name.clone());
                }
            }
        }
        Self {
            import_aliases,
            entity_return_types,
            inference,
            caller_scope,
            package,
            module,
            relative_alias_locals,
            import_entity_ids,
            has_mixin_call,
            miss_memo: RefCell::new(HashMap::new()),
            hit_memo: RefCell::new(HashMap::new()),
            scope_chains: RefCell::new(HashMap::new()),
            local_table,
            receiver_owners: RefCell::new(HashMap::new()),
            receiver_targets,
            call_target_variables,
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

    /// Call targets of the named variable entity, in entity order. Replaces
    /// the whole-file variable scan in cross-file receiver-type lookup.
    pub(crate) fn receiver_targets_for(&self, name: &str) -> Option<&Vec<String>> {
        self.receiver_targets.get(name)
    }

    /// Variable entity names whose call target's simple callee name
    /// matches, in entity order. Replaces the whole-file fallback scan in
    /// expected-return-type inference.
    pub(crate) fn call_target_variables(&self, simple_callee: &str) -> Option<&Vec<String>> {
        self.call_target_variables.get(simple_callee)
    }

    /// Shared reference to the prefetched inference context.
    pub(crate) fn inference(&self) -> Option<&TypeInferenceContext> {
        self.inference.as_ref()
    }

    /// Prefetched caller scope for the file.
    pub(crate) fn caller_scope(&self) -> Option<&ScopeContext> {
        self.caller_scope.as_ref()
    }

    /// Prefetched owning package and module handles for the file.
    pub(crate) fn module_pair(
        &self,
    ) -> Option<(&Arc<PackageSymbolTable>, &Arc<ModuleSymbolTable>)> {
        Some((self.package.as_ref()?, self.module.as_ref()?))
    }

    /// Whether `name` is bound by a relative import in this file.
    pub(crate) fn is_relative_alias(&self, name: &str) -> bool {
        self.relative_alias_locals.contains(name)
    }

    /// Import-declaration entity IDs for local-definition filtering.
    pub(crate) fn import_entity_ids(&self) -> &HashSet<EntityId> {
        &self.import_entity_ids
    }

    /// Whether the file contains any mixin/assign call.
    pub(crate) fn has_mixin_call(&self) -> bool {
        self.has_mixin_call
    }

    /// Replay a recorded full miss for one candidate evaluation.
    ///
    /// The outer `None` means never evaluated; the inner value is the
    /// best-effort symbol the evaluation produced.
    pub(crate) fn miss_memo_get(&self, key: &MissMemoKey) -> Option<Option<SymbolRef>> {
        self.miss_memo.borrow().get(key).cloned()
    }

    /// Build the memo key for one candidate evaluation.
    pub(crate) fn miss_memo_key(
        caller: EntityId,
        name: &str,
        is_stdlib: bool,
        overload: Option<&OverloadContext>,
    ) -> MissMemoKey {
        MissMemoKey {
            caller,
            name: name.to_string(),
            is_stdlib,
            receiver: overload.and_then(|ctx| ctx.receiver_type.clone()),
            arg_count: overload.and_then(|ctx| ctx.arg_count),
            arg_types: overload
                .and_then(|ctx| ctx.arg_types.clone())
                .unwrap_or_default(),
        }
    }

    /// Record a fully evaluated candidate that produced no entity.
    pub(crate) fn miss_memo_insert(&self, key: MissMemoKey, best_effort: Option<SymbolRef>) {
        if self.miss_memo.borrow().len() >= FILE_MEMO_CAP {
            return;
        }
        self.miss_memo.borrow_mut().insert(key, best_effort);
    }

    /// The per-file local table built at prepare time.
    pub(crate) fn local_table(&self) -> &Arc<LocalSymbolTable> {
        &self.local_table
    }

    /// Replay a recorded positive candidate evaluation.
    pub(crate) fn hit_memo_get(&self, key: &MissMemoKey) -> Option<CandidateEvaluation> {
        self.hit_memo.borrow().get(key).cloned()
    }

    /// Record a fully evaluated candidate that produced an entity.
    pub(crate) fn hit_memo_insert(&self, key: MissMemoKey, value: CandidateEvaluation) {
        if self.hit_memo.borrow().len() >= FILE_MEMO_CAP {
            return;
        }
        self.hit_memo.borrow_mut().insert(key, value);
    }

    /// Replay a recorded scope chain for one caller.
    pub(crate) fn scope_chain_get(&self, caller: EntityId) -> Option<Vec<EntityId>> {
        self.scope_chains.borrow().get(&caller).cloned()
    }

    /// Record a caller's scope chain for its remaining relations.
    pub(crate) fn scope_chain_insert(&self, caller: EntityId, chain: Vec<EntityId>) {
        if self.scope_chains.borrow().len() >= FILE_MEMO_CAP {
            return;
        }
        self.scope_chains.borrow_mut().insert(caller, chain);
    }

    /// Replay a recorded receiver-owner guess for one method name.
    pub(crate) fn receiver_owner(&self, method: &str) -> Option<Option<String>> {
        self.receiver_owners.borrow().get(method).cloned()
    }

    /// Record a receiver-owner guess for one method name.
    pub(crate) fn set_receiver_owner(&self, method: &str, owner: Option<String>) {
        if self.receiver_owners.borrow().len() >= FILE_MEMO_CAP {
            return;
        }
        self.receiver_owners
            .borrow_mut()
            .insert(method.to_string(), owner);
    }

    /// Number of recorded full misses (test engagement probe).
    #[cfg(test)]
    pub(crate) fn miss_memo_len(&self) -> usize {
        self.miss_memo.borrow().len()
    }

    /// Number of recorded receiver-owner guesses (test engagement probe).
    #[cfg(test)]
    pub(crate) fn receiver_owner_count(&self) -> usize {
        self.receiver_owners.borrow().len()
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

#[cfg(test)]
mod memo_bound_tests {
    use super::*;
    use cce_types::language::Language;

    fn test_cache() -> FileResolutionCache {
        let table = ProjectSymbolTable::new(std::path::PathBuf::from("/project"));
        let parsed = ParsedFile::new(Language::Rust, "file.rs".to_string(), "fn main() {}");
        FileResolutionCache::prepare(&parsed, &table)
    }

    #[test]
    fn miss_memo_stops_at_cap() {
        let cache = test_cache();
        for index in 0..FILE_MEMO_CAP + 100 {
            let key = FileResolutionCache::miss_memo_key(
                cce_types::EntityId(index as u64),
                &format!("callee{index}"),
                false,
                None,
            );
            cache.miss_memo_insert(key, None);
        }
        assert_eq!(cache.miss_memo_len(), FILE_MEMO_CAP);
    }

    #[test]
    fn receiver_owner_stops_at_cap() {
        let cache = test_cache();
        for index in 0..FILE_MEMO_CAP + 100 {
            cache.set_receiver_owner(&format!("method{index}"), None);
        }
        assert_eq!(cache.receiver_owner_count(), FILE_MEMO_CAP);
    }
}
