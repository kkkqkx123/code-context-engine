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
    pub source: String,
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
            source: parsed.source.to_string(),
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
            behavior: parsed.behavior.clone(),
            control_flow: parsed.control_flow.clone(),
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

    fn to_parsed(&self) -> ParsedFile {
        ParsedFile {
            language: self.language,
            path: self.path.clone(),
            source: self.source.clone().into(),
            entities: self.entities.iter().cloned().map(Into::into).collect(),
            local_symbols: self.local_symbols.iter().cloned().collect(),
            raw_relations: self.raw_relations.clone(),
            import_table: self.import_table.clone(),
            reexports: self.reexports.clone(),
            file_hash: self.file_hash.clone(),
            behavior: self.behavior.clone(),
            control_flow: self.control_flow.clone(),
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

/// Operation-local, disk-backed parsed-file storage for relation construction.
///
/// Entries are retained in insertion order so all later passes are
/// deterministic. The directory is removed when the spool is dropped.
pub(crate) struct RelationBuildSpool {
    directory: PathBuf,
    entries: Vec<PathBuf>,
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
            entries: Vec::new(),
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
            let parsed = snapshot.to_parsed();
            visit(&parsed);
        }
        Ok(self.entries.len())
    }

    pub(crate) fn decode_entry(
        &self,
        index: usize,
    ) -> Result<ParsedFile, RelationBuildSpoolError> {
        let encoded = fs::read(&self.entries[index])?;
        let snapshot: RelBuildEntrySnapshot = deserialize_from_cache(&encoded)
            .map_err(|e| RelationBuildSpoolError::Serialization(e.to_string()))?;
        Ok(snapshot.to_parsed())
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
                                        .map(|snapshot| snapshot.to_parsed())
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

    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    fn cleanup(&mut self) {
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
            source: "fn alpha() {} pub fn beta() {}".to_string(),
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
        assert_eq!(decoded.source, snapshot.source);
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
        let parsed = decoded.to_parsed();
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

        let mut first = sample_snapshot().to_parsed();
        first.path = "first.rs".to_string();
        let mut second = sample_snapshot().to_parsed();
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
            let mut parsed = sample_snapshot().to_parsed();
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
            let mut parsed = sample_snapshot().to_parsed();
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
}
