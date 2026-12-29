use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures::future::join_all;

use super::change::compute::compute_entity_changes;
use super::change::{EntityChange, EntityChangeType, FileChangeType, ParseResultWithChanges};
use super::error::{HotUpdateError, Result};
use super::watcher::{FileEvent, FileEventType};
use crate::index::vector_store::MetadataStore;
use cce_parser::parser::ParseCoordinator;
use cce_storage_common::MetadataStorage;
use cce_types::Span;
use cce_types::entity::{Entity, EntityId, EntityKind};
use cce_types::{LanguageInfo, ParsedFile};

/// Entity-ID interval between files parsed in one parallel batch.
///
/// Parallel hot-update parsing seeds file `i` (in input order) at
/// `base + i * STRIDE`, so per-file coordinators never share a counter yet
/// produce globally disjoint IDs. The stride sits far above the parser's
/// per-file node cap (entities are a subset of nodes), and a file that
/// still overflows its interval is re-parsed sequentially with a fresh
/// overflow seed, so the stride is performance-only and can never cause
/// ID collisions.
const PARALLEL_ENTITY_ID_STRIDE: u64 = 1 << 24;
///
/// This is the hot-update parse stage only: it reads file content, routes
/// document-like paths away from tree-sitter and diffs entities against the
/// stored state. Grouping and chunk generation live in the shared index
/// `FileProcessor` (chunk pipelines) and the export processor (render-input
/// groups), so no chunk-pipeline work happens here.
pub struct FileProcessor {
    parser: ParseCoordinator,
    entity_id_seed: u64,
    /// License header filtering configuration, re-applied whenever the
    /// parser is rebuilt for a fresh entity-ID seed.
    license_header: cce_config::LicenseHeaderConfig,
    /// Test-only parse counter. When set, every tree-sitter parse triggered by
    /// this processor increments it, giving recovery tests a durable proof of
    /// whether a file was re-parsed or reused from its checkpoint envelope.
    parse_counter: Option<Arc<AtomicUsize>>,
    /// RSS ceiling arming allocator reclamation between parallel waves;
    /// reaching it also asks for the shared trim helper's governor action.
    rss_ceiling_kb: u64,
    /// RSS threshold arming conditional allocator reclamation between waves.
    arena_trim_rss_threshold_kb: u64,
}

impl FileProcessor {
    pub fn new() -> Self {
        Self::with_entity_id_seed(0)
    }

    /// Create a file processor whose parser seeds the raw entity ID counter at
    /// `entity_id_seed`.
    ///
    /// Hot-update parses reuse the `EntityId` space of the previously indexed
    /// epoch. Seeding the counter above the existing maximum prevents freshly
    /// parsed entities from colliding with unchanged ones cloned into the
    /// candidate epoch.
    pub fn with_entity_id_seed(entity_id_seed: u64) -> Self {
        let batch_defaults = cce_config::BatchConfig::default();
        Self {
            parser: ParseCoordinator::with_entity_id_seed(entity_id_seed),
            entity_id_seed,
            license_header: cce_config::LicenseHeaderConfig::default(),
            parse_counter: None,
            rss_ceiling_kb: batch_defaults.rss_ceiling_kb,
            arena_trim_rss_threshold_kb: batch_defaults.arena_trim_rss_threshold_kb,
        }
    }

    /// Override the RSS reclamation thresholds applied between waves
    /// (0 disables the corresponding tier, mirroring batch config).
    pub fn with_rss_thresholds(mut self, rss_ceiling_kb: u64, arena_trim_kb: u64) -> Self {
        self.rss_ceiling_kb = rss_ceiling_kb;
        self.arena_trim_rss_threshold_kb = arena_trim_kb;
        self
    }

    /// Apply the project's license header filtering configuration to the
    /// parser and remember it for parser rebuilds.
    pub fn with_license_config(mut self, config: cce_config::LicenseHeaderConfig) -> Self {
        self.license_header = config.clone();
        self.parser.set_license_config(config);
        self
    }

    /// Attach a test-only counter that is incremented on every parse.
    pub fn with_parse_counter(mut self, counter: Arc<AtomicUsize>) -> Self {
        self.parse_counter = Some(counter);
        self
    }

    fn count_parse(&self) {
        if let Some(counter) = &self.parse_counter {
            counter.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub async fn process_file_from_event(
        &mut self,
        event: &FileEvent,
        metadata_store: &Option<MetadataStore>,
        project_id: i64,
    ) -> Result<ParseResultWithChanges> {
        let change_type = match event.event_type {
            FileEventType::Created => FileChangeType::Added,
            _ => FileChangeType::Modified,
        };
        self.process_file_change_at(
            &event.path,
            &event.path.to_string_lossy(),
            change_type,
            metadata_store,
            project_id,
        )
        .await
    }

    pub async fn process_file_change(
        &mut self,
        path: &Path,
        change_type: FileChangeType,
        metadata_store: &Option<MetadataStore>,
        project_id: i64,
    ) -> Result<ParseResultWithChanges> {
        self.process_file_change_at(
            path,
            &path.to_string_lossy(),
            change_type,
            metadata_store,
            project_id,
        )
        .await
    }

    /// Parse a batch of changed files with bounded parallelism.
    ///
    /// Files run in waves sized by the host parallelism: reads overlap
    /// first, then tree-sitter parsing runs on the blocking pool (as in the
    /// full-index pipeline, so heavy files cannot starve async workers).
    /// Each code file gets a fresh coordinator seeded at its own interval,
    /// keeping entity IDs disjoint without a shared counter. Document-like
    /// files skip parsing exactly like the sequential path. Returned
    /// outcomes align with the input order; failure attribution stays with
    /// the caller, which keeps its own report paths.
    pub async fn process_files_parallel(
        &self,
        files: &[(PathBuf, String, FileChangeType)],
        metadata_store: &Option<MetadataStore>,
        project_id: i64,
    ) -> Vec<Result<ParseResultWithChanges>> {
        let mut outcomes = Vec::with_capacity(files.len());
        if files.is_empty() {
            return outcomes;
        }
        let base = self.entity_id_seed;
        let base_parallelism = cce_config::BatchConfig::default_file_concurrency()
            .clamp(1, cce_config::BatchConfig::PROCESS_CONCURRENCY_CAP);
        // Overflow seeds start past every interval so a fallback re-parse
        // can never collide with the batch's own intervals.
        let mut overflow_next =
            base.saturating_add((files.len() as u64).saturating_mul(PARALLEL_ENTITY_ID_STRIDE));
        let mut processed = 0usize;
        let mut offset = 0usize;
        while offset < files.len() {
            // Effective wave size follows the process-wide pressure governor
            // so heap pressure observed elsewhere throttles hot-update parsing
            // as well.
            let parallelism = cce_utils::scale_concurrency_by_pressure(base_parallelism);
            let end = (offset + parallelism).min(files.len());
            let wave = &files[offset..end];
            offset = end;
            // Overlap the reads first: async IO with no CPU involved.
            let contents: Vec<Result<String>> =
                join_all(wave.iter().map(|(read_path, _, _)| async move {
                    cce_scanner::read_verified_utf8(read_path, None)
                        .await
                        .map_err(|e| {
                            HotUpdateError::file(format!(
                                "Failed to read file {}: {}",
                                read_path.display(),
                                e
                            ))
                        })
                }))
                .await;
            // Parse code files on the blocking pool; document-like files
            // need no parsing and are assembled inline below.
            let mut tasks = Vec::with_capacity(wave.len());
            for (slot, (_, parse_path, _)) in wave.iter().enumerate() {
                let global_idx = processed + slot;
                let seed = base
                    .saturating_add((global_idx as u64).saturating_mul(PARALLEL_ENTITY_ID_STRIDE));
                match &contents[slot] {
                    Err(_) => tasks.push(None),
                    Ok(text) if LanguageInfo::detect_from_path(parse_path).is_document_like() => {
                        tasks.push(None);
                    }
                    Ok(text) => {
                        tasks.push(Some(self.parse_with_seed(
                            seed,
                            parse_path.clone(),
                            text.clone(),
                        )));
                    }
                }
            }
            let parsed: Vec<Option<Result<ParsedFile>>> =
                join_all(tasks.into_iter().map(|task| async move {
                    match task {
                        Some(future) => Some(future.await),
                        None => None,
                    }
                }))
                .await;
            for ((_, parse_path, change_type), content, parsed) in wave
                .iter()
                .zip(contents)
                .zip(parsed)
                .map(|((input, content), parsed)| (input, content, parsed))
            {
                let global_idx = processed;
                processed += 1;
                let seed = base
                    .saturating_add((global_idx as u64).saturating_mul(PARALLEL_ENTITY_ID_STRIDE));
                // The task list above stores `Some` for exactly the
                // successfully-read code files; anything else is a read
                // failure or a document file handled without parsing.
                let outcome = match (content, parsed) {
                    (Err(error), _) => Err(error),
                    (Ok(text), _)
                        if LanguageInfo::detect_from_path(parse_path).is_document_like() =>
                    {
                        Ok(self.process_document_content(parse_path, &text, *change_type))
                    }
                    (Ok(text), Some(Ok(parsed_file))) => {
                        let mut parsed_file = parsed_file;
                        let overflowed = parsed_file
                            .entities
                            .iter()
                            .map(|entity| entity.id.0)
                            .max()
                            .is_some_and(|max| {
                                max >= seed.saturating_add(PARALLEL_ENTITY_ID_STRIDE)
                            });
                        if overflowed {
                            let fallback_seed = overflow_next;
                            overflow_next = overflow_next.saturating_add(PARALLEL_ENTITY_ID_STRIDE);
                            match self
                                .parse_with_seed(fallback_seed, parse_path.clone(), text)
                                .await
                            {
                                Ok(reparsed) => parsed_file = reparsed,
                                Err(error) => {
                                    outcomes.push(Err(error));
                                    continue;
                                }
                            }
                        }
                        let mut result = ParseResultWithChanges::new(
                            parse_path.clone().into(),
                            parsed_file.clone(),
                            *change_type,
                            *change_type == FileChangeType::Added,
                        );
                        result.content_hash = parsed_file.file_hash.clone();
                        populate_entity_changes(
                            &mut result,
                            &parsed_file,
                            metadata_store,
                            parse_path,
                            project_id,
                            *change_type,
                        )
                        .await;
                        Ok(result)
                    }
                    (Ok(_), Some(Err(error))) => Err(error),
                    (Ok(_), None) => Err(HotUpdateError::hot_update(format!(
                        "parse outcome missing for file {parse_path}"
                    ))),
                };
                match outcome {
                    Ok(result) => outcomes.push(Ok(result)),
                    Err(error) => outcomes.push(Err(error)),
                }
            }
            // Wave-gap reclamation, mirroring the full-index batch gap:
            // parse transients stay in arena retention only until here. The
            // action feeds the process-wide governor so subsequent waves and
            // concurrent tasks inherit the reduction.
            let action = cce_utils::trim_allocator_if_rss_above(
                self.rss_ceiling_kb,
                self.arena_trim_rss_threshold_kb,
            );
            if let cce_utils::AllocatorTrimAction::Governor { rss_kb, heap_kb } = action {
                tracing::warn!(
                    rss_kb,
                    heap_kb,
                    ceiling_kb = self.rss_ceiling_kb,
                    "hot-update heap RSS above governor ceiling; reclaimed and reducing concurrency"
                );
            }
            cce_utils::apply_pressure_action(action);
        }
        outcomes
    }

    /// Parse one content string with an explicit entity-ID seed on the
    /// blocking pool. Shared by the parallel batch path and its overflow
    /// fallback; mirrors the sequential parse including the test counter.
    async fn parse_with_seed(
        &self,
        seed: u64,
        parse_path: String,
        content: String,
    ) -> Result<ParsedFile> {
        let license = self.license_header.clone();
        let counter = self.parse_counter.clone();
        tokio::task::spawn_blocking(move || {
            let mut coordinator =
                ParseCoordinator::with_entity_id_seed(seed).with_license_config(license);
            let parsed = coordinator
                .parse(&parse_path, &content)
                .map_err(|e| HotUpdateError::parse(parse_path.clone(), e.to_string()))?;
            if let Some(counter) = counter.as_ref() {
                counter.fetch_add(1, Ordering::Relaxed);
            }
            Ok::<_, HotUpdateError>(parsed)
        })
        .await
        .map_err(|e| HotUpdateError::hot_update(format!("parse worker failed: {e}")))?
    }

    /// Parse a file read from `read_path` while recording `parse_path` (the
    /// project-relative path) in the parse result and storage rows.
    ///
    /// Change detection keys the hash cache on project-relative paths, so the
    /// coordinator reads the file from its absolute on-disk location but must
    /// keep the relative path as the identity used by chunks, summaries and
    /// the `files` table.
    ///
    /// Thin local wrapper over [`Self::process_payload_content`]; gateway
    /// events call the payload form directly with the same routing and
    /// change-recording semantics.
    pub async fn process_file_change_at(
        &mut self,
        read_path: &Path,
        parse_path: &str,
        change_type: FileChangeType,
        metadata_store: &Option<MetadataStore>,
        project_id: i64,
    ) -> Result<ParseResultWithChanges> {
        // Event-driven read: no scan-phase hash baseline exists here, so the
        // verification inside `read_verified_utf8` is skipped by passing
        // `None`; the entry point stays shared with the full-index path.
        let content = cce_scanner::read_verified_utf8(read_path, None)
            .await
            .map_err(|e| {
                HotUpdateError::file(format!(
                    "Failed to read file {}: {}",
                    read_path.display(),
                    e
                ))
            })?;

        self.process_payload_content(
            parse_path,
            &content,
            change_type,
            metadata_store,
            project_id,
        )
        .await
    }

    /// Parse already-supplied content (local event or gateway push).
    ///
    /// Shared consumption core behind [`Self::process_file_change_at`] and
    /// [`Self::reparse_payload`]: routing, tree-sitter parsing and entity
    /// change recording depend only on the relative identity and the decoded
    /// content, never on how the bytes were supplied.
    pub async fn process_payload_content(
        &mut self,
        parse_path: &str,
        content: &str,
        change_type: FileChangeType,
        metadata_store: &Option<MetadataStore>,
        project_id: i64,
    ) -> Result<ParseResultWithChanges> {
        // Route like the full-index path: documentation/config/text files
        // carry no AST semantics and must not enter the tree-sitter pipeline
        // (their language is unsupported for AST parsing and would fail).
        if LanguageInfo::detect_from_path(parse_path).is_document_like() {
            return Ok(self.process_document_content(parse_path, content, change_type));
        }

        let parsed_file = self
            .parser
            .parse(parse_path, content)
            .map_err(|e| HotUpdateError::parse(parse_path.to_string(), e.to_string()))?;
        self.count_parse();

        let mut result = ParseResultWithChanges::new(
            parse_path.into(),
            parsed_file.clone(),
            change_type,
            change_type == FileChangeType::Added,
        );
        result.content_hash = parsed_file.file_hash.clone();

        populate_entity_changes(
            &mut result,
            &parsed_file,
            metadata_store,
            parse_path,
            project_id,
            change_type,
        )
        .await;

        Ok(result)
    }

    /// Parse a payload delivered by a remote gateway event.
    ///
    /// Bytes are verified against the payload hash and decoded through the
    /// shared scanner core before entering [`Self::process_payload_content`],
    /// so gateway pushes and local notifications produce identical results.
    pub async fn process_gateway_payload(
        &mut self,
        payload: &cce_scanner::FileContentPayload,
        change_type: FileChangeType,
        metadata_store: &Option<MetadataStore>,
        project_id: i64,
    ) -> Result<ParseResultWithChanges> {
        let parse_path = payload.identity_key();
        let content = cce_scanner::read_verified_payload(payload, None)
            .await
            .map_err(|e| {
                HotUpdateError::file(format!("Failed to load payload {parse_path}: {e}"))
            })?;
        self.process_payload_content(
            &parse_path,
            &content,
            change_type,
            metadata_store,
            project_id,
        )
        .await
    }

    /// Build a parse result for a non-code file (documentation, config, text).
    ///
    /// No tree-sitter parse is attempted: these files have no entities or
    /// relations. The returned `ParsedFile` keeps path/source/hash so
    /// downstream processors can identify and chunk it; chunk generation
    /// happens in the shared index `FileProcessor`, routed by the explicit
    /// document route marker on the result.
    fn process_document_content(
        &self,
        parse_path: &str,
        content: &str,
        change_type: FileChangeType,
    ) -> ParseResultWithChanges {
        let language_info = LanguageInfo::detect_from_path(parse_path);
        let content_hash = cce_utils::hash::calculate_hash(content.as_bytes());
        let mut parsed_file =
            ParsedFile::new(language_info.language, parse_path.to_string(), content);
        parsed_file.file_hash = Some(content_hash.clone());

        let mut result = ParseResultWithChanges::new(
            parse_path.into(),
            parsed_file,
            change_type,
            change_type == FileChangeType::Added,
        );
        result.content_hash = Some(content_hash);
        result
    }

    /// Re-read a file from disk and parse it, producing a fresh parse result.
    ///
    /// Used by relation rebuilding to refresh dependent files after a
    /// dependency changed. Like [`Self::process_file_change_at`], the on-disk
    /// location (`read_path`) and the storage identity (`parse_path`, the
    /// project-relative path) are supplied separately, so chunks, summaries
    /// and `files` rows always key on the relative form even when the file is
    /// read through an absolute path.
    ///
    /// Document-like files are routed to the same non-AST placeholder path as
    /// `process_file_change_at`, so passing e.g. a `.md` path succeeds with
    /// an empty-entity result instead of failing tree-sitter parsing.
    pub async fn reparse_file(
        &self,
        read_path: &Path,
        parse_path: &str,
    ) -> Result<ParseResultWithChanges> {
        // Event-driven read: no scan-phase hash baseline exists here, so the
        // verification inside `read_verified_utf8` is skipped by passing
        // `None`; the entry point stays shared with the full-index path.
        let content = cce_scanner::read_verified_utf8(read_path, None)
            .await
            .map_err(|e| {
                HotUpdateError::file(format!(
                    "Failed to read file {}: {}",
                    read_path.display(),
                    e
                ))
            })?;

        // Route like `process_file_change_at`: documentation/config/text files
        // carry no AST semantics and must not enter the tree-sitter pipeline
        // (their language is unsupported for AST parsing and would fail).
        if LanguageInfo::detect_from_path(parse_path).is_document_like() {
            return Ok(self.process_document_content(
                parse_path,
                &content,
                FileChangeType::Modified,
            ));
        }

        let mut parser = ParseCoordinator::with_entity_id_seed(self.entity_id_seed)
            .with_license_config(self.license_header.clone());
        let parsed_file = parser
            .parse(parse_path, &content)
            .map_err(|e| HotUpdateError::parse(parse_path.to_string(), e.to_string()))?;
        self.count_parse();

        let mut result = ParseResultWithChanges::new(
            parse_path.into(),
            parsed_file,
            FileChangeType::Modified,
            false,
        );
        result.content_hash = result.parsed_file.file_hash.clone();

        Ok(result)
    }

    /// Re-parse already-supplied content without touching the filesystem.
    ///
    /// Gateway-driven relation rebuilds use this instead of
    /// [`Self::reparse_file`]; change recording is skipped like the disk
    /// form, keeping both paths equivalent.
    pub async fn reparse_payload(
        &self,
        parse_path: &str,
        content: &str,
    ) -> Result<ParseResultWithChanges> {
        if LanguageInfo::detect_from_path(parse_path).is_document_like() {
            return Ok(self.process_document_content(
                parse_path,
                content,
                FileChangeType::Modified,
            ));
        }

        let mut parser = ParseCoordinator::with_entity_id_seed(self.entity_id_seed)
            .with_license_config(self.license_header.clone());
        let parsed_file = parser
            .parse(parse_path, content)
            .map_err(|e| HotUpdateError::parse(parse_path.to_string(), e.to_string()))?;
        self.count_parse();

        let mut result = ParseResultWithChanges::new(
            parse_path.into(),
            parsed_file,
            FileChangeType::Modified,
            false,
        );
        result.content_hash = result.parsed_file.file_hash.clone();

        Ok(result)
    }
}

impl Default for FileProcessor {
    fn default() -> Self {
        Self::new()
    }
}

/// Diff a freshly obtained parse output against the previously stored
/// entities (or mark everything as added) and record the changes on
/// `result`. Shared by the fresh-parse path and the snapshot-cache resume
/// path so both produce identical change records.
pub(crate) async fn populate_entity_changes(
    result: &mut ParseResultWithChanges,
    parsed_file: &cce_types::entity::ParsedFile,
    metadata_store: &Option<MetadataStore>,
    lookup_path: &str,
    project_id: i64,
    change_type: FileChangeType,
) {
    let new_entities = &parsed_file.entities;

    let old_entities = if change_type == FileChangeType::Added {
        None
    } else if let Some(store) = metadata_store {
        match store.file_by_path(project_id, lookup_path).await {
            Ok(Some(file_record)) => {
                match store.entities_by_file(project_id, file_record.id).await {
                    Ok(records) if !records.is_empty() => {
                        Some(entity_records_to_entities(&records))
                    }
                    Ok(_) => None,
                    Err(error) => {
                        tracing::warn!(error = %error, "No metadata store — cannot query old entities for diff");
                        None
                    }
                }
            }
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(error = %error, "No database connection for entity diff");
                None
            }
        }
    } else {
        tracing::trace!("No metadata store — cannot query old entities for diff");
        None
    };

    match old_entities {
        Some(ref old) => {
            let changes = compute_entity_changes(old, new_entities);
            for change in changes {
                result.add_entity_change(change);
            }
        }
        None => {
            // No previous entities (first parse or metadata store unavailable):
            // treat all entities as Added
            for entity in new_entities {
                result.add_entity_change(
                    EntityChange::new(entity.id, entity.name.clone(), EntityChangeType::Added)
                        .with_entity(entity.clone()),
                );
            }
        }
    }
}

fn parse_entity_kind(s: &str) -> EntityKind {
    match s {
        "Unknown" => EntityKind::Unknown,
        "Class" => EntityKind::Class,
        "Struct" => EntityKind::Struct,
        "Enum" => EntityKind::Enum,
        "Interface" => EntityKind::Interface,
        "Trait" => EntityKind::Trait,
        "TraitImpl" => EntityKind::TraitImpl,
        "InherentImpl" => EntityKind::InherentImpl,
        "TypeAlias" => EntityKind::TypeAlias,
        "Union" => EntityKind::Union,
        "EnumVariant" => EntityKind::EnumVariant,
        "Annotation" => EntityKind::Annotation,
        "Macro" => EntityKind::Macro,
        "Function" => EntityKind::Function,
        "Method" => EntityKind::Method,
        "Accessor" => EntityKind::Accessor,
        "Constructor" => EntityKind::Constructor,
        "Destructor" => EntityKind::Destructor,
        "Operator" => EntityKind::Operator,
        "Field" => EntityKind::Field,
        "Property" => EntityKind::Property,
        "Variable" => EntityKind::Variable,
        "Constant" => EntityKind::Constant,
        "Module" => EntityKind::Module,
        "Namespace" => EntityKind::Namespace,
        "Package" => EntityKind::Package,
        "StyleRule" => EntityKind::StyleRule,
        "StyleSelector" => EntityKind::StyleSelector,
        "StyleProperty" => EntityKind::StyleProperty,
        "Keyframe" => EntityKind::Keyframe,
        "Element" => EntityKind::Element,
        "Attribute" => EntityKind::Attribute,
        "Expression" => EntityKind::Expression,
        "Component" => EntityKind::Component,
        "Template" => EntityKind::Template,
        "Directive" => EntityKind::Directive,
        "ControlFlow" => EntityKind::ControlFlow,
        "Animation" => EntityKind::Animation,
        "Binding" => EntityKind::Binding,
        "Action" => EntityKind::Action,
        "AtRule" => EntityKind::AtRule,
        "EventHandler" => EntityKind::EventHandler,
        "ScriptContent" => EntityKind::ScriptContent,
        "StyleContent" => EntityKind::StyleContent,
        "EmbeddedBlock" => EntityKind::EmbeddedBlock,
        "TestSuite" => EntityKind::TestSuite,
        "TestCase" => EntityKind::TestCase,
        "TestHook" => EntityKind::TestHook,
        "Assertion" => EntityKind::Assertion,
        "Mock" => EntityKind::Mock,
        _ => EntityKind::Unknown,
    }
}

fn entity_records_to_entities(records: &[cce_storage_common::metadb::EntityRecord]) -> Vec<Entity> {
    records
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let kind = parse_entity_kind(&r.kind);
            let span = Span::new(
                r.span_start_byte.unwrap_or(0) as usize,
                r.span_end_byte.unwrap_or(0) as usize,
                r.span_start_row.unwrap_or(0) as usize,
                r.span_start_column.unwrap_or(0) as usize,
                r.span_end_row.unwrap_or(0) as usize,
                r.span_end_column.unwrap_or(0) as usize,
            );
            Entity {
                id: EntityId(i as u64),
                kind,
                name: r.name.clone(),
                signature: r.signature.clone().unwrap_or_default(),
                parameters: Vec::new(),
                return_type: r.return_type.clone(),
                span,
                depth: r.depth.unwrap_or(0) as usize,
                parent: None,
                children: Vec::new(),
                doc_comment: r.doc_comment.clone(),
                modifiers: Vec::new(),
                attributes: HashMap::new(),
                metadata: HashMap::new(),
                is_stdlib: false,
                stdlib_category: None,
                subtype: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_file_processor_creation() {
        let processor = FileProcessor::new();
        let _ = processor.parser;
    }

    #[test]
    fn test_file_processor_default() {
        let processor = FileProcessor::default();
        let _ = processor.parser;
    }

    #[tokio::test]
    async fn file_processor_process_file_from_event_sets_content_hash() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let path = dir.path().join("sample.rs");
        std::fs::write(&path, "pub fn f() {}").expect("write file");

        let mut processor = FileProcessor::new();
        let result = processor
            .process_file_from_event(&FileEvent::created(path), &None, 1)
            .await
            .expect("process file event");
        assert_eq!(
            result.content_hash, result.parsed_file.file_hash,
            "process_file_from_event must record the parsed file hash"
        );
    }

    #[test]
    fn is_document_like_classifies_by_extension() {
        let is_document_like = |path: &str| LanguageInfo::detect_from_path(path).is_document_like();
        assert!(is_document_like("docs/README.md"));
        assert!(is_document_like("Cargo.toml"));
        assert!(is_document_like("logs/app.log"));
        assert!(is_document_like("config.yaml"));
        assert!(!is_document_like("src/main.rs"));
        assert!(!is_document_like("lib.py"));
    }

    /// Documentation files must bypass tree-sitter entirely: their language
    /// is unsupported for AST parsing, so the parse would fail. The produced
    /// result keeps source and hash for downstream document-pipeline
    /// processing.
    #[tokio::test]
    async fn document_change_bypasses_tree_sitter() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let path = dir.path().join("README.md");
        let content = "# guide\n\nsome text\n";
        std::fs::write(&path, content).expect("write file");

        let counter = Arc::new(AtomicUsize::new(0));
        let mut processor = FileProcessor::new().with_parse_counter(Arc::clone(&counter));
        let result = processor
            .process_file_change_at(&path, "README.md", FileChangeType::Modified, &None, 1)
            .await
            .expect("document change must not fail");

        assert_eq!(
            counter.load(Ordering::Relaxed),
            0,
            "document files must not trigger a tree-sitter parse"
        );
        assert!(
            result.parsed_file.entities.is_empty(),
            "documents carry no entities"
        );
        assert!(
            result.content_route.is_document(),
            "document placeholders must carry a document marker"
        );
        assert_eq!(
            result.content_route,
            cce_types::ContentRoute::Documentation,
            "README.md should route to Documentation"
        );
        assert_eq!(
            result.content_hash,
            Some(cce_utils::hash::calculate_hash(content.as_bytes()))
        );
        assert_eq!(result.parsed_file.path, "README.md");
        assert_eq!(&*result.parsed_file.source, content);
    }

    /// Config/text files follow the same non-AST route as documentation.
    #[tokio::test]
    async fn config_and_text_changes_bypass_tree_sitter() {
        for name in ["settings.toml", "notes.log"] {
            let dir = tempfile::TempDir::new().expect("temp dir");
            let path = dir.path().join(name);
            std::fs::write(&path, "key = value\n").expect("write file");

            let counter = Arc::new(AtomicUsize::new(0));
            let mut processor = FileProcessor::new().with_parse_counter(Arc::clone(&counter));
            let result = processor
                .process_file_change_at(&path, name, FileChangeType::Added, &None, 1)
                .await
                .expect("non-code change must not fail");
            assert_eq!(
                counter.load(Ordering::Relaxed),
                0,
                "{name} must not trigger a tree-sitter parse"
            );
            assert!(result.parsed_file.entities.is_empty());
            assert!(result.is_new_file, "added files must be flagged new");
        }
    }

    /// Code files keep going through tree-sitter with entity diffing.
    #[tokio::test]
    async fn code_change_still_uses_tree_sitter() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let path = dir.path().join("sample.rs");
        // Single-char names and empty bodies are filtered as low-value
        // entities, so use a realistic function.
        std::fs::write(&path, "fn sample_main() {\n    println!(\"hi\");\n}\n")
            .expect("write file");

        let counter = Arc::new(AtomicUsize::new(0));
        let mut processor = FileProcessor::new().with_parse_counter(Arc::clone(&counter));
        let result = processor
            .process_file_change_at(&path, "sample.rs", FileChangeType::Modified, &None, 1)
            .await
            .expect("code change must parse");

        assert_eq!(
            counter.load(Ordering::Relaxed),
            1,
            "code files must be parsed by tree-sitter"
        );
        assert!(
            !result.parsed_file.entities.is_empty(),
            "rust function must yield an entity"
        );
    }

    /// `reparse_file` must route document-like files through the non-AST
    /// placeholder path instead of failing with "Language not supported".
    #[tokio::test]
    async fn reparse_file_handles_document_paths() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let content = "# guide\n\nreparse me\n";
        let path = dir.path().join("README.md");
        std::fs::write(&path, content).expect("write file");

        let counter = Arc::new(AtomicUsize::new(0));
        let processor = FileProcessor::new().with_parse_counter(Arc::clone(&counter));
        let result = processor
            .reparse_file(&path, "README.md")
            .await
            .expect("document paths must not fail in reparse_file");

        assert_eq!(
            counter.load(Ordering::Relaxed),
            0,
            "document files must not trigger a tree-sitter parse"
        );
        assert!(
            result.parsed_file.entities.is_empty(),
            "documents carry no entities"
        );
        assert!(
            result.content_route.is_document(),
            "reparse of a document must carry a document marker"
        );
        assert_eq!(result.content_route, cce_types::ContentRoute::Documentation);
        assert_eq!(
            result.content_hash,
            Some(cce_utils::hash::calculate_hash(content.as_bytes()))
        );
        assert!(result.parsed_file.source.contains("reparse me"));
    }

    /// `ParseResultWithChanges::new` derives the content route from the path
    /// once, so every construction site produces an explicit marker.
    #[test]
    fn parse_result_derives_content_route_from_path() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let code_path = dir.path().join("sample.rs");
        std::fs::write(&code_path, "pub fn f() {}").expect("write file");

        let doc_parsed = ParsedFile::new(
            cce_types::Language::Unknown,
            "docs/README.md".to_string(),
            "# guide",
        );
        let doc_result = ParseResultWithChanges::new(
            "docs/README.md".into(),
            doc_parsed,
            FileChangeType::Added,
            true,
        );
        assert_eq!(
            doc_result.content_route,
            cce_types::ContentRoute::Documentation
        );

        let mut coordinator = ParseCoordinator::new();
        let code_parsed = coordinator
            .parse("sample.rs", "pub fn sample_main() {}\n")
            .expect("rust should parse");
        let code_result = ParseResultWithChanges::new(
            code_path.clone(),
            code_parsed,
            FileChangeType::Modified,
            false,
        );
        assert_eq!(code_result.content_route, cce_types::ContentRoute::Ast);
    }

    /// The parallel batch path must produce the same entities per file as
    /// the sequential path, with globally disjoint IDs and document files
    /// bypassing parsing in both.
    #[tokio::test]
    async fn parallel_parse_matches_sequential_entities() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let sources = [
            ("src/alpha.rs", "pub fn alpha() -> u64 { 1 }\n"),
            ("src/beta.rs", "pub fn beta(x: u64) -> u64 { x + 2 }\n"),
            ("docs/guide.md", "# guide\n\nSome text.\n"),
        ];
        for (name, content) in &sources {
            let path = dir.path().join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create parent");
            }
            std::fs::write(&path, content).expect("write file");
        }

        let mut sequential = FileProcessor::new();
        let mut expected = Vec::new();
        for (name, _) in &sources {
            let path = dir.path().join(name);
            let parsed = sequential
                .process_file_change_at(&path, name, FileChangeType::Modified, &None, 1)
                .await
                .expect("sequential parse");
            expected.push(parsed);
        }

        let parallel = FileProcessor::new();
        let inputs: Vec<(PathBuf, String, FileChangeType)> = sources
            .iter()
            .map(|(name, _)| {
                (
                    dir.path().join(name),
                    (*name).to_string(),
                    FileChangeType::Modified,
                )
            })
            .collect();
        let outcomes = parallel.process_files_parallel(&inputs, &None, 1).await;
        assert_eq!(outcomes.len(), sources.len());
        let mut seen_ids = std::collections::HashSet::new();
        for (parsed, outcome) in expected.iter().zip(outcomes) {
            let parallel = outcome.expect("parallel parse");
            let sequential_ids: Vec<u64> =
                parsed.parsed_file.entities.iter().map(|e| e.id.0).collect();
            let parallel_ids: Vec<u64> = parallel
                .parsed_file
                .entities
                .iter()
                .map(|e| e.id.0)
                .collect();
            assert_eq!(
                sequential_ids.len(),
                parallel_ids.len(),
                "parallel and sequential parses must yield the same entity count"
            );
            for id in &parallel_ids {
                assert!(
                    seen_ids.insert(*id),
                    "parallel parse entity IDs must be globally disjoint"
                );
            }
        }
    }
}
