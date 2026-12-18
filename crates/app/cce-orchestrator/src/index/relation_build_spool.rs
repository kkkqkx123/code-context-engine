//! Disk-backed input spool for a full relation build.
//!
//! A complete relation graph needs multiple passes over parsed files. Keeping
//! every `ParsedFile` in memory defeats batch processing, so this spool owns
//! the operation-local durable copy used by those passes.
//!
//! Entries persist only the fields relation construction needs
//! ([`RelBuildEntrySnapshot`], serialized with rkyv + zstd) and live under the
//! project data directory at a fixed path, so a crashed run cannot leave orphan
//! directories in the system temp dir. A new full index for the same project
//! supersedes any previous spool.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use cce_codegraph::symbol_table::ProjectSymbolTable;
use cce_types::entity::BlockRelation;
use cce_types::import::ReexportRecord;
use cce_types::serialization::{deserialize_from_cache, serialize_for_cache};
use cce_types::{
    BehaviorStore, ControlFlowStore, EmbeddedBlockSnapshot, EntityId, EntitySnapshot, ImportTable,
    Language, ParsedFile, RawRelationData, Span,
};
use rkyv::{Archive, Deserialize as RkyvDeserialize, Serialize as RkyvSerialize};
use thiserror::Error;

/// A recoverable error while storing or replaying relation build inputs.
#[derive(Debug, Error)]
pub(crate) enum RelationBuildSpoolError {
    #[error("relation build spool I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("relation build spool serialization error: {0}")]
    Serialization(String),
}

/// rkyv-safe snapshot of [`ParsedFile`] for disk spooling.
///
/// `HashMap` fields are replaced by `Vec` tuples to satisfy rkyv 0.8 trait
/// bounds (`ArchivedHashMap` does not implement `Hash`/`Eq`).  Every field
/// consumed by the relation passes is retained, including the behavior and
/// control-flow sidecars: dropping them silently disabled macro-body call
/// recovery and control-flow narrowing on the disk path while the in-memory
/// paths kept both.
#[derive(Debug, Clone, Archive, RkyvSerialize, RkyvDeserialize)]
pub(crate) struct RelBuildEntrySnapshot {
    pub path: String,
    pub language: Language,
    pub entities: Vec<EntitySnapshot>,
    pub local_symbols: Vec<(String, Vec<EntityId>)>,
    pub raw_relations: Vec<RawRelationData>,
    pub import_table: Option<ImportTable>,
    pub reexports: Vec<ReexportRecord>,
    pub file_hash: Option<String>,
    pub behavior: BehaviorStore,
    pub control_flow: ControlFlowStore,
    pub embedded_blocks: Vec<EmbeddedBlockSnapshot>,
    pub block_relations: Vec<BlockRelation>,
    pub file_doc_comment: Option<String>,
    pub file_doc_span: Option<Span>,
}

impl RelBuildEntrySnapshot {
    fn from_parsed(parsed: &ParsedFile) -> Self {
        Self {
            path: parsed.path.clone(),
            language: parsed.language,
            entities: parsed.entities.iter().map(EntitySnapshot::from).collect(),
            local_symbols: parsed
                .local_symbols
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            raw_relations: parsed.raw_relations.clone(),
            import_table: parsed.import_table.clone(),
            reexports: parsed.reexports.clone(),
            file_hash: parsed.file_hash.clone(),
            behavior: (*parsed.behavior).clone(),
            control_flow: (*parsed.control_flow).clone(),
            embedded_blocks: parsed
                .embedded_blocks
                .iter()
                .map(EmbeddedBlockSnapshot::from)
                .collect(),
            block_relations: parsed.block_relations.clone(),
            file_doc_comment: parsed.file_doc_comment.clone(),
            file_doc_span: parsed.file_doc_span,
        }
    }

    fn to_parsed(&self, project_root: &Path) -> ParsedFile {
        ParsedFile {
            language: self.language,
            path: self.path.clone(),
            source: load_spooled_source(project_root, &self.path, self.file_hash.as_deref()).into(),
            entities: self.entities.iter().cloned().map(Into::into).collect(),
            local_symbols: self.local_symbols.iter().cloned().collect(),
            raw_relations: self.raw_relations.clone(),
            import_table: self.import_table.clone(),
            reexports: self.reexports.clone(),
            file_hash: self.file_hash.clone(),
            behavior: std::sync::Arc::new(self.behavior.clone()),
            control_flow: std::sync::Arc::new(self.control_flow.clone()),
            embedded_blocks: self
                .embedded_blocks
                .iter()
                .cloned()
                .map(Into::into)
                .collect(),
            block_relations: self.block_relations.clone(),
            file_doc_comment: self.file_doc_comment.clone(),
            file_doc_span: self.file_doc_span,
        }
    }
}

/// Re-read a spooled file's source from the project tree.
///
/// The spool no longer duplicates the source text (the checkpoint payload
/// already persists the parsed file); relation passes re-read it here and
/// verify it against the recorded content hash. A missing, undecodable,
/// or drifted file yields an empty source with a warning instead of
/// silently pairing stale entities with changed text.
fn load_spooled_source(
    project_root: &Path,
    relative_path: &str,
    expected_hash: Option<&str>,
) -> String {
    let full_path = project_root.join(relative_path);
    let bytes = match fs::read(&full_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::warn!(
                path = %full_path.display(),
                %error,
                "Spooled source re-read failed; relation inputs carry empty source"
            );
            return String::new();
        }
    };
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            tracing::warn!(
                path = %full_path.display(),
                %error,
                "Spooled source is not valid UTF-8; relation inputs carry empty source"
            );
            return String::new();
        }
    };
    if let Some(expected) = expected_hash
        && cce_utils::hash::calculate_hash(text.as_bytes()) != expected
    {
        tracing::warn!(
            path = %full_path.display(),
            "Spooled source content drifted from the recorded hash; relation inputs carry empty source"
        );
        return String::new();
    }
    text
}

/// Operation-local, disk-backed parsed-file storage for relation construction.
///
/// Entries are retained in insertion order so all later passes are
/// deterministic. The directory is removed when the spool is dropped, unless
/// [`Self::retain_as_parse_cache`] converted it into a per-epoch parse input
/// cache for hot-update reuse first.
pub(crate) struct RelationBuildSpool {
    directory: PathBuf,
    project_root: PathBuf,
    entries: Vec<PathBuf>,
    /// Project-relative path of each entry, aligned with `entries` order so
    /// the retained parse-input cache manifest can address them without
    /// decoding every snapshot.
    paths: Vec<String>,
    project_id: i64,
    /// Set once the directory was renamed into the parse-input cache; the
    /// Drop cleanup must then leave it on disk.
    retained: bool,
    project_symbols: ProjectSymbolTable,
}

impl RelationBuildSpool {
    /// Create an empty spool with the already initialized project symbol table.
    ///
    /// The spool lives at `<project_root>/.cce/relation-build-{project_id}`.
    /// A leftover directory from a crashed previous run is removed first
    /// (full indexes are exclusive per project, so a fresh spool supersedes
    /// any earlier in-flight one).
    pub(crate) fn new(
        project_id: i64,
        project_root: &Path,
        project_symbols: ProjectSymbolTable,
    ) -> Result<Self, RelationBuildSpoolError> {
        let directory = project_root
            .join(".cce")
            .join(format!("relation-build-{project_id}"));
        // Clean up an orphaned spool left behind by a crashed run.
        if directory.exists()
            && let Err(error) = fs::remove_dir_all(&directory)
        {
            tracing::warn!(
                path = %directory.display(),
                %error,
                "Failed to remove orphaned relation build spool"
            );
        }
        fs::create_dir_all(&directory)?;

        Ok(Self {
            directory,
            project_root: project_root.to_path_buf(),
            entries: Vec::new(),
            paths: Vec::new(),
            project_id,
            retained: false,
            project_symbols,
        })
    }

    /// Persist one parsed file for later replay.
    pub(crate) fn append(&mut self, parsed: &ParsedFile) -> Result<(), RelationBuildSpoolError> {
        let entry_path = self
            .directory
            .join(format!("{:020}.bin", self.entries.len()));
        let snapshot = RelBuildEntrySnapshot::from_parsed(parsed);
        let (encoded, _original_size, _compressed_size) = serialize_for_cache(&snapshot)
            .map_err(|e| RelationBuildSpoolError::Serialization(e.to_string()))?;
        let file = File::create(&entry_path)?;
        let mut writer = BufWriter::new(file);
        writer.write_all(&encoded)?;
        writer.flush()?;
        self.entries.push(entry_path);
        self.paths.push(parsed.path.clone());
        Ok(())
    }

    /// Replay every parsed file without retaining the complete input set.
    pub(crate) fn for_each(
        &self,
        mut visit: impl FnMut(&ParsedFile),
    ) -> Result<usize, RelationBuildSpoolError> {
        for entry_path in &self.entries {
            let encoded = fs::read(entry_path)?;
            let snapshot: RelBuildEntrySnapshot = deserialize_from_cache(&encoded)
                .map_err(|e| RelationBuildSpoolError::Serialization(e.to_string()))?;
            let parsed = snapshot.to_parsed(&self.project_root);
            visit(&parsed);
        }
        Ok(self.entries.len())
    }

    pub(crate) fn decode_entry(&self, index: usize) -> Result<ParsedFile, RelationBuildSpoolError> {
        let encoded = fs::read(&self.entries[index])?;
        let snapshot: RelBuildEntrySnapshot = deserialize_from_cache(&encoded)
            .map_err(|e| RelationBuildSpoolError::Serialization(e.to_string()))?;
        Ok(snapshot.to_parsed(&self.project_root))
    }

    /// Decode and prepare entries on worker threads, apply them on the
    /// calling thread in insertion order.
    ///
    /// The prepare step must share no mutable state (pure computation per
    /// file) so workers can run it concurrently; the caller applies the
    /// ordered results on its own thread so store writes and global counters
    /// stay sequential and bit-identical to the sequential path. The
    /// reordering buffer is bounded by the channel capacity plus the worker
    /// count, so a large spool never materializes every prepared file at
    /// once.
    pub(crate) fn for_each_parallel_prepare<T: Send>(
        &self,
        workers: usize,
        prepare: &(dyn Fn(&ParsedFile) -> T + Sync),
        mut apply: impl FnMut(T, &ParsedFile),
    ) -> Result<usize, RelationBuildSpoolError> {
        if workers <= 1 || self.entries.len() < 2 {
            let mut visited = 0usize;
            self.for_each(|parsed| {
                let prepared = prepare(parsed);
                apply(prepared, parsed);
                visited += 1;
            })?;
            return Ok(visited);
        }
        use std::collections::BTreeMap;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc::sync_channel;
        let workers = workers.min(self.entries.len());
        let (sender, receiver) = sync_channel::<(
            usize,
            Result<(T, ParsedFile), RelationBuildSpoolError>,
        )>(workers.saturating_mul(2));
        let next = AtomicUsize::new(0);
        let entries = &self.entries;
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let sender = sender.clone();
                let next = &next;
                scope.spawn(move || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= entries.len() {
                            break;
                        }
                        let outcome = self.decode_entry(index).map(|parsed| {
                            let prepared = prepare(&parsed);
                            (prepared, parsed)
                        });
                        if sender.send((index, outcome)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(sender);
            let mut pending: BTreeMap<usize, Result<(T, ParsedFile), RelationBuildSpoolError>> =
                BTreeMap::new();
            let mut expected = 0usize;
            while expected < entries.len() {
                if let Some(result) = pending.remove(&expected) {
                    let (prepared, parsed) = result?;
                    apply(prepared, &parsed);
                    expected += 1;
                    continue;
                }
                match receiver.recv() {
                    Ok((index, result)) => {
                        pending.insert(index, result);
                    }
                    Err(_) => {
                        return Err(RelationBuildSpoolError::Serialization(
                            "spool prepare workers terminated early".to_string(),
                        ));
                    }
                }
            }
            Ok(entries.len())
        })
    }

    /// Replay entries with parallel decode but strictly ordered visit.
    ///
    /// Worker threads decode disjoint entries (read, decompress,
    /// deserialize, rebuild) while the calling thread visits them in
    /// insertion order, so passes that must stay deterministic —
    /// symbol registration and entity registration, which allocate
    /// global IDs in visit order — keep bit-identical outcomes to the
    /// sequential replay. The reordering buffer is bounded by the
    /// channel capacity plus the worker count.
    pub(crate) fn for_each_parallel_decode(
        &self,
        workers: usize,
        mut visit: impl FnMut(&ParsedFile),
    ) -> Result<usize, RelationBuildSpoolError> {
        if workers <= 1 || self.entries.len() < 2 {
            return self.for_each(&mut visit);
        }
        use std::collections::BTreeMap;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc::sync_channel;
        let workers = workers.min(self.entries.len());
        let (sender, receiver) = sync_channel::<(usize, Result<ParsedFile, RelationBuildSpoolError>)>(
            workers.saturating_mul(2),
        );
        let next = AtomicUsize::new(0);
        let entries = &self.entries;
        let project_root = &self.project_root;
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let sender = sender.clone();
                let next = &next;
                scope.spawn(move || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= entries.len() {
                            break;
                        }
                        let decoded = {
                            let encoded = fs::read(&entries[index]);
                            match encoded {
                                Ok(encoded) => {
                                    deserialize_from_cache::<RelBuildEntrySnapshot>(&encoded)
                                        .map(|snapshot| snapshot.to_parsed(project_root))
                                        .map_err(|e| {
                                            RelationBuildSpoolError::Serialization(e.to_string())
                                        })
                                }
                                Err(error) => Err(error.into()),
                            }
                        };
                        if sender.send((index, decoded)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(sender);
            let mut pending: BTreeMap<usize, Result<ParsedFile, RelationBuildSpoolError>> =
                BTreeMap::new();
            let mut expected = 0usize;
            while expected < entries.len() {
                if let Some(result) = pending.remove(&expected) {
                    result.map(|parsed| visit(&parsed))?;
                    expected += 1;
                    continue;
                }
                match receiver.recv() {
                    Ok((index, result)) => {
                        pending.insert(index, result);
                    }
                    Err(_) => {
                        return Err(RelationBuildSpoolError::Serialization(
                            "spool decode workers terminated early".to_string(),
                        ));
                    }
                }
            }
            Ok(entries.len())
        })
    }

    /// Replay entries with parallel decode and parallel visit.
    ///
    /// For passes whose per-file work is independent once registration
    /// is complete (relation resolution): files are decoded and
    /// visited on worker threads in arbitrary order. The visitor must
    /// synchronize any shared state it mutates; edge writes go
    /// through the build store's own locking. Returns after every
    /// entry is visited or the first decode error is observed.
    pub(crate) fn for_each_parallel(
        &self,
        workers: usize,
        visit: &(dyn Fn(&ParsedFile) + Sync),
    ) -> Result<usize, RelationBuildSpoolError> {
        if workers <= 1 || self.entries.len() < 2 {
            return self.for_each(|parsed| visit(parsed));
        }
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let workers = workers.min(self.entries.len());
        let next = AtomicUsize::new(0);
        let first_error: Mutex<Option<RelationBuildSpoolError>> = Mutex::new(None);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        if first_error.lock().map(|g| g.is_some()).unwrap_or(true) {
                            break;
                        }
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= self.entries.len() {
                            break;
                        }
                        match self.decode_entry(index) {
                            Ok(parsed) => visit(&parsed),
                            Err(error) => {
                                if let Ok(mut slot) = first_error.lock()
                                    && slot.is_none()
                                {
                                    *slot = Some(error);
                                }
                                break;
                            }
                        }
                    }
                });
            }
        });
        match first_error.into_inner() {
            Ok(Some(error)) => Err(error),
            _ => Ok(self.entries.len()),
        }
    }

    /// Number of spooled entries.
    pub(crate) fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// Total on-disk encoded bytes (for spool replay observability).
    pub(crate) fn total_encoded_bytes(&self) -> u64 {
        self.entries
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
            .sum()
    }

    /// Access the project-wide symbols accumulated while inputs were spooled.
    pub(crate) fn project_symbols(&self) -> &ProjectSymbolTable {
        &self.project_symbols
    }

    /// Convert the spool into a per-epoch parse input cache for hot updates.
    ///
    /// The operation-local directory is renamed to
    /// `.cce/parse-input-cache-{project_id}-{epoch}` and a manifest mapping
    /// project-relative paths to entry indexes is written alongside, so a
    /// later hot update can load unchanged dependents without reparsing
    /// them. Older generations are pruned (the newest two are kept). The
    /// Drop cleanup skips the renamed directory.
    pub(crate) fn retain_as_parse_cache(
        &mut self,
        epoch: i64,
    ) -> Result<(), RelationBuildSpoolError> {
        let Some(parent) = self.directory.parent() else {
            return Err(RelationBuildSpoolError::Serialization(
                "spool directory has no parent".to_string(),
            ));
        };
        let cache_dir = parent.join(format!("parse-input-cache-{}-{}", self.project_id, epoch));
        if cache_dir.exists() {
            // A cache for this epoch already exists (a re-published full
            // build): drop the previous one before the rename.
            fs::remove_dir_all(&cache_dir)?;
        }
        fs::rename(&self.directory, &cache_dir)?;
        let manifest = ParseInputCacheManifest {
            epoch,
            entries: self
                .paths
                .iter()
                .enumerate()
                .map(|(index, path)| (path.clone(), index))
                .collect(),
        };
        let manifest_path = cache_dir.join("manifest.json");
        let file = File::create(&manifest_path)?;
        serde_json::to_writer(std::io::BufWriter::new(file), &manifest)
            .map_err(|e| RelationBuildSpoolError::Serialization(e.to_string()))?;
        self.retained = true;
        let cache_root = self.directory.clone();
        Self::prune_parse_input_caches(&cache_root, self.project_id);
        self.directory = cache_dir;
        Ok(())
    }

    /// Delete all but the newest two parse-input cache generations.
    fn prune_parse_input_caches(parent: &Path, project_id: i64) {
        let prefix = format!("parse-input-cache-{project_id}-");
        let Ok(entries) = fs::read_dir(parent) else {
            return;
        };
        let mut generations: Vec<(i64, PathBuf)> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter_map(|path| {
                let name = path.file_name()?.to_str()?;
                let epoch = name.strip_prefix(&prefix)?.parse::<i64>().ok()?;
                Some((epoch, path))
            })
            .collect();
        if generations.len() <= 2 {
            return;
        }
        generations.sort_by_key(|(epoch, _)| *epoch);
        let outdated = generations.len().saturating_sub(2);
        for (_, path) in generations.into_iter().take(outdated) {
            if let Err(error) = fs::remove_dir_all(&path) {
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "Failed to prune outdated parse input cache generation"
                );
            }
        }
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    fn cleanup(&mut self) {
        if self.retained {
            // The directory was converted into a parse input cache and must
            // survive this spool.
            return;
        }
        if self.directory.exists()
            && let Err(error) = fs::remove_dir_all(&self.directory)
        {
            tracing::warn!(
                path = %self.directory.display(),
                %error,
                "Failed to remove relation build spool"
            );
        }
        self.entries.clear();
    }
}

impl Drop for RelationBuildSpool {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// Manifest of a retained parse input cache generation.
#[derive(serde::Serialize, serde::Deserialize)]
struct ParseInputCacheManifest {
    epoch: i64,
    entries: std::collections::HashMap<String, usize>,
}

/// Read-only accessor for a retained parse input cache.
///
/// A full build leaves its spooled parsed inputs behind (per project and
/// relation epoch); a hot update loads unchanged dependents from here instead
/// of reparsing them. The caller stays responsible for content-hash drift
/// validation against the active baseline before using a cached file.
pub(crate) struct ParseInputCache {
    epoch: i64,
    entries: std::collections::HashMap<String, usize>,
    directory: PathBuf,
    project_root: PathBuf,
}

impl ParseInputCache {
    /// Open the newest cache generation for the project, if any.
    ///
    /// Read-only: pruning is owned by [`RelationBuildSpool::retain_as_parse_cache`]
    /// (a mutually exclusive full-build operation), so a concurrent hot update
    /// never deletes a generation another operation may still be reading.
    pub(crate) fn open_newest(project_root: &Path, project_id: i64) -> Option<Self> {
        let base = project_root.join(".cce");
        let prefix = format!("parse-input-cache-{project_id}-");
        let mut generations: Vec<(i64, PathBuf)> = fs::read_dir(&base)
            .ok()?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter_map(|path| {
                let name = path.file_name()?.to_str()?;
                let epoch = name.strip_prefix(&prefix)?.parse::<i64>().ok()?;
                Some((epoch, path))
            })
            .collect();
        generations.sort_by_key(|(epoch, _)| *epoch);
        let newest = generations.pop()?.1;
        let manifest_path = newest.join("manifest.json");
        let manifest: ParseInputCacheManifest =
            serde_json::from_reader(File::open(&manifest_path).ok()?).ok()?;
        Some(Self {
            epoch: manifest.epoch,
            entries: manifest.entries,
            directory: newest,
            project_root: project_root.to_path_buf(),
        })
    }

    /// Relation epoch the cache generation was retained for.
    #[allow(dead_code)]
    pub(crate) fn epoch(&self) -> i64 {
        self.epoch
    }

    /// Decode the cached parsed file for a project-relative path, if cached.
    pub(crate) fn lookup(&self, path: &str) -> Option<ParsedFile> {
        let index = self.entries.get(path)?;
        let encoded = fs::read(self.directory.join(format!("{:020}.bin", index))).ok()?;
        let snapshot: RelBuildEntrySnapshot = deserialize_from_cache(&encoded).ok()?;
        Some(snapshot.to_parsed(&self.project_root))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::entity::{BlockRelation, BlockRelationType};
    use cce_types::{
        BehaviorFact, BehaviorFactKind, ControlFlowFactKind, EntityKind, RelationType,
    };
    use std::path::PathBuf;

    fn sample_snapshot() -> RelBuildEntrySnapshot {
        let entity = cce_types::Entity::new(
            EntityId(0),
            EntityKind::Function,
            "alpha".to_string(),
            Span::default(),
        );
        RelBuildEntrySnapshot {
            path: "src/lib.rs".to_string(),
            language: Language::Rust,
            entities: vec![EntitySnapshot::from(&entity)],
            local_symbols: vec![("alpha".to_string(), vec![EntityId(0)])],
            raw_relations: vec![RawRelationData {
                src: EntityId(0),
                level: cce_types::RelationLevel::Entity,
                dst_name: "beta".to_string(),
                relation_type: RelationType::DirectCall,
                span: Span::default(),
                stdlib_category: None,

                argument_count: None,
                receiver: None,
                argument_texts: None,
            }],
            import_table: None,
            reexports: vec![ReexportRecord::new("beta", "alpha", "beta")],
            file_hash: None,
            behavior: {
                let mut store = BehaviorStore::default();
                store.push_fact(
                    EntityId(0),
                    BehaviorFact::new(BehaviorFactKind::MacroBody, "beta();", 16, 22),
                );
                store
            },
            control_flow: {
                let mut store = ControlFlowStore::default();
                store.push_fact(
                    EntityId(0),
                    cce_types::ControlFlowFact::new(ControlFlowFactKind::If, "if x {}", 10, 30),
                );
                store
            },
            embedded_blocks: Vec::new(),
            block_relations: vec![BlockRelation {
                source_id: EntityId(0),
                target_id: EntityId(0),
                relation_type: BlockRelationType::TemplateToScript,
                description: "binds".to_string(),
            }],
            file_doc_comment: Some("module docs".to_string()),
            file_doc_span: Some(Span::default()),
        }
    }

    #[test]
    fn entry_round_trips_through_cache_format() {
        let snapshot = sample_snapshot();
        let (encoded, _, _) = serialize_for_cache(&snapshot).expect("entry should serialize");
        let decoded: RelBuildEntrySnapshot =
            deserialize_from_cache(&encoded).expect("entry should deserialize");
        assert_eq!(decoded.path, snapshot.path);
        assert_eq!(decoded.entities.len(), 1);
        assert_eq!(decoded.raw_relations.len(), 1);
        assert_eq!(decoded.local_symbols[0].1, vec![EntityId(0)]);
        // Sidecars must survive the round trip: the disk full-build path
        // consumes behavior (macro-body calls) and control flow (narrowing)
        // exactly like the in-memory paths.
        assert!(!decoded.behavior.is_empty());
        assert_eq!(
            decoded
                .behavior
                .get(EntityId(0))
                .expect("behavior fact survives")
                .facts[0]
                .kind,
            BehaviorFactKind::MacroBody
        );
        assert!(!decoded.control_flow.is_empty());
        assert_eq!(decoded.block_relations.len(), 1);
        assert_eq!(decoded.file_doc_comment.as_deref(), Some("module docs"));
        let parsed = decoded.to_parsed(std::path::Path::new(""));
        assert!(!parsed.behavior.is_empty());
        assert!(!parsed.control_flow.is_empty());
        // Span positions round-trip through the archive's narrower
        // position type; assert presence and byte offsets, not the
        // in-memory default sentinel.
        assert_eq!(
            parsed.file_doc_span.map(|span| span.start_byte),
            Some(Span::default().start_byte)
        );
    }

    #[test]
    fn replays_inputs_in_insertion_order_and_cleans_up() {
        let root = tempfile::tempdir().expect("temp dir");
        let project_root = root.path().join("project");
        let project_symbols = ProjectSymbolTable::new(PathBuf::from("."));
        let mut spool = RelationBuildSpool::new(1, &project_root, project_symbols)
            .expect("relation build spool should be created");
        let directory = spool.directory().to_path_buf();

        let mut first = sample_snapshot().to_parsed(std::path::Path::new(""));
        first.path = "first.rs".to_string();
        let mut second = sample_snapshot().to_parsed(std::path::Path::new(""));
        second.path = "second.rs".to_string();
        spool
            .append(&first)
            .expect("first parsed file should be stored");
        spool
            .append(&second)
            .expect("second parsed file should be stored");

        let mut paths = Vec::new();
        let count = spool
            .for_each(|parsed| paths.push(parsed.path.clone()))
            .expect("spool should replay stored parsed files");

        assert_eq!(count, 2);
        assert_eq!(paths, ["first.rs", "second.rs"]);
        drop(spool);
        assert!(!directory.exists());
    }

    #[test]
    fn parallel_decode_visits_in_insertion_order_and_parallel_visit_covers_all() {
        let root = tempfile::tempdir().expect("temp dir");
        let project_root = root.path().join("project");
        let project_symbols = ProjectSymbolTable::new(PathBuf::from("."));
        let mut spool = RelationBuildSpool::new(7, &project_root, project_symbols)
            .expect("relation build spool should be created");
        for name in [
            "one.rs", "two.rs", "three.rs", "four.rs", "five.rs", "six.rs",
        ] {
            let mut parsed = sample_snapshot().to_parsed(std::path::Path::new(""));
            parsed.path = name.to_string();
            spool.append(&parsed).expect("parsed file should spool");
        }

        let mut ordered = Vec::new();
        let count = spool
            .for_each_parallel_decode(4, |parsed| ordered.push(parsed.path.clone()))
            .expect("parallel decode replay should succeed");
        assert_eq!(count, 6);
        assert_eq!(
            ordered,
            [
                "one.rs", "two.rs", "three.rs", "four.rs", "five.rs", "six.rs"
            ]
        );

        let seen = std::sync::Mutex::new(Vec::new());
        let count = spool
            .for_each_parallel(4, &|parsed| {
                seen.lock().expect("seen lock").push(parsed.path.clone());
            })
            .expect("parallel visit replay should succeed");
        assert_eq!(count, 6);
        let mut seen = seen.into_inner().expect("seen lock");
        seen.sort();
        assert_eq!(
            seen,
            [
                "five.rs", "four.rs", "one.rs", "six.rs", "three.rs", "two.rs"
            ]
        );
    }

    #[test]
    fn parallel_prepare_applies_in_insertion_order() {
        let root = tempfile::tempdir().expect("temp dir");
        let project_root = root.path().join("project");
        let project_symbols = ProjectSymbolTable::new(PathBuf::from("."));
        let mut spool = RelationBuildSpool::new(7, &project_root, project_symbols)
            .expect("relation build spool should be created");
        let names = [
            "one.rs", "two.rs", "three.rs", "four.rs", "five.rs", "six.rs",
        ];
        for name in names {
            let mut parsed = sample_snapshot().to_parsed(std::path::Path::new(""));
            parsed.path = name.to_string();
            spool.append(&parsed).expect("parsed file should spool");
        }

        let prepared_paths = std::sync::Mutex::new(Vec::new());
        let applied = std::sync::Mutex::new(Vec::new());
        let count = spool
            .for_each_parallel_prepare(
                4,
                &|parsed| {
                    prepared_paths
                        .lock()
                        .expect("prepared lock")
                        .push(parsed.path.clone());
                    parsed.path.to_uppercase()
                },
                |prepared, parsed| {
                    applied
                        .lock()
                        .expect("applied lock")
                        .push((prepared, parsed.path.clone()));
                },
            )
            .expect("parallel prepare replay should succeed");

        assert_eq!(count, names.len());
        let applied = applied.into_inner().expect("applied lock");
        let applied_paths: Vec<&str> = applied.iter().map(|(_, path)| path.as_str()).collect();
        assert_eq!(applied_paths, names);
        for (prepared, path) in &applied {
            assert_eq!(prepared, &path.to_uppercase());
        }
        let mut prepared_paths = prepared_paths.into_inner().expect("prepared lock");
        prepared_paths.sort();
        let mut expected: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        expected.sort();
        assert_eq!(prepared_paths, expected);
    }

    #[test]
    fn new_spool_removes_orphaned_directory_from_crashed_run() {
        let root = tempfile::tempdir().expect("temp dir");
        let project_root = root.path().join("project");
        let orphan = project_root.join(".cce").join("relation-build-1");
        fs::create_dir_all(&orphan).expect("orphan dir should be created");
        fs::write(orphan.join("00000000000000000000.bin"), b"stale")
            .expect("orphan entry should be written");

        let project_symbols = ProjectSymbolTable::new(PathBuf::from("."));
        let spool = RelationBuildSpool::new(1, &project_root, project_symbols)
            .expect("new spool should clean the orphan");
        let directory = spool.directory();
        assert!(directory.exists());
        let remaining = fs::read_dir(directory)
            .expect("spool dir should be readable")
            .count();
        assert_eq!(remaining, 0, "orphaned entries must be cleaned up");
    }

    #[test]
    fn retained_parse_cache_survives_drop_and_serves_lookups() {
        let root = tempfile::tempdir().expect("temp dir");
        let project_root = root.path().join("project");
        let mut spool = {
            let project_symbols = ProjectSymbolTable::new(PathBuf::from("."));
            RelationBuildSpool::new(1, &project_root, project_symbols)
                .expect("spool should be created")
        };
        std::fs::create_dir_all(project_root.join("src")).expect("source dir");
        std::fs::write(
            project_root.join("src/lib.rs"),
            "fn alpha() {} pub fn beta() {}",
        )
        .expect("source file");
        let parsed = sample_snapshot().to_parsed(&project_root);
        spool.append(&parsed).expect("append should succeed");
        spool
            .retain_as_parse_cache(7)
            .expect("retain should succeed");

        // Drop must not remove the retained cache directory.
        drop(spool);
        let cache =
            ParseInputCache::open_newest(&project_root, 1).expect("cache should be openable");
        let loaded = cache
            .lookup("src/lib.rs")
            .expect("cached entry should be found");
        assert_eq!(loaded.path, "src/lib.rs");
        assert_eq!(
            loaded.source.as_ref(),
            "fn alpha() {} pub fn beta() {}",
            "the cached parse must round-trip the spooled source"
        );
        assert!(cache.lookup("src/missing.rs").is_none());
    }

    #[test]
    fn open_newest_selects_latest_generation_without_deleting_others() {
        let root = tempfile::tempdir().expect("temp dir");
        let project_root = root.path().join("project");
        let base = project_root.join(".cce");
        fs::create_dir_all(base.join("parse-input-cache-1-3")).expect("gen 3");
        fs::create_dir_all(base.join("parse-input-cache-1-5")).expect("gen 5");
        fs::create_dir_all(base.join("parse-input-cache-1-9")).expect("gen 9");
        fs::create_dir_all(base.join("parse-input-cache-2-9")).expect("other project");
        // Only the newest generation carries a manifest.
        let manifest = ParseInputCacheManifest {
            epoch: 9,
            entries: std::collections::HashMap::new(),
        };
        serde_json::to_writer(
            std::io::BufWriter::new(
                File::create(base.join("parse-input-cache-1-9").join("manifest.json"))
                    .expect("manifest file"),
            ),
            &manifest,
        )
        .expect("manifest write");

        let cache =
            ParseInputCache::open_newest(&project_root, 1).expect("newest generation should open");
        assert_eq!(cache.epoch(), 9);
        // Selection is read-only: older generations stay on disk for pruning
        // at the next full-build retention point.
        assert!(base.join("parse-input-cache-1-3").exists());
        assert!(base.join("parse-input-cache-1-5").exists());
        assert!(base.join("parse-input-cache-1-9").exists());
        assert!(
            base.join("parse-input-cache-2-9").exists(),
            "other projects' caches must be left alone"
        );
    }
}
