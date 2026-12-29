//! Relation storage contract (backend-neutral).
//!
//! The `MetadataStorage` trait is defined in `cce-storage-common` and shared
//! by the embedded SQLite branch and the remote PostgreSQL branch.

use cce_types::StorageError;
use cce_types::{
    CanonicalRelationSnapshot, CanonicalSnapshotArtifact, ContractGraphSnapshot, GraphEdge,
    GraphNode, RelationAnalysisSnapshot, RelationSnapshotManifest, SnapshotDelta,
    UnresolvedReference,
};
use rusqlite::OptionalExtension;
use rusqlite::params;

use crate::SqliteClient;

pub use cce_storage_common::metadb::{
    AdmissionAuditRecord, BatchCheckpointRecord, CheckpointRecord, CheckpointStatus, ChunkContent,
    ChunkRecord, ContractFactRecord, EntityDetailMapping, EntityFileWrite, EntityRecord,
    EntityWithFile, FileCheckpointRecord, FileEnsureEntry, FileEpochEntry, FileHashEntry,
    FileLightRow, FileRecord, FileSelector, GenerationGcPlan, GenerationOverride,
    IndexStateProjection, MetadataStorage, NewProjectRecord, OverrideDisposition,
    ProjectIndexManifest, ProjectIndexManifestState, ProjectRecord, WorkUnitCheckpointRecord,
    WorkUnitStatus, assert_metadata_storage, validate_checkpoint,
};

pub use crate::repo::{
    AdmissionAuditRepository, CheckpointRepository, ChunkRepository, EntityDetailMappingRepository,
    EntityRepository, FileRepository, GenerationOverrideRepository, ProjectIndexManifestRepository,
    ProjectRepository, RelationSnapshotRepository,
};

pub use crate::types::{DbId, ProjectUpdateRecord};

/// Build the selector WHERE fragment for sqlite file queries.
///
/// Placeholders are numbered continuing from `next`; path lists ride a
/// JSON array through `json_each` so no host-parameter limit applies.
/// The module dimension uses character-counted substr equality instead
/// of LIKE, so `%` and `_` in a prefix stay literal.
fn files_selector_clause(
    selector: &FileSelector,
    next: &mut i64,
) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;
    let mut clause = String::new();
    let mut values = Vec::new();
    if let Some(paths) = selector.paths.as_ref() {
        clause.push_str(&format!(
            " AND path IN (SELECT value FROM json_each(?{next}))"
        ));
        *next += 1;
        let encoded = serde_json::to_string(paths).unwrap_or_else(|_| "[]".to_string());
        values.push(Value::Text(encoded));
    }
    if let Some(prefix) = selector.module_prefix.as_ref() {
        if prefix == "root" {
            clause.push_str(" AND instr(path, '/') = 0");
        } else {
            let with_slash = format!("{prefix}/");
            let slash_len = with_slash.chars().count() as i64;
            clause.push_str(&format!(
                " AND (path = ?{next} OR substr(path, 1, ?{}) = ?{})",
                *next + 1,
                *next + 2
            ));
            *next += 3;
            values.push(Value::Text(prefix.clone()));
            values.push(Value::Integer(slash_len));
            values.push(Value::Text(with_slash));
        }
    }
    (clause, values)
}

/// Materialize the visible hash set of one resolved generation view:
/// ancestors first (oldest to newest), then exclusions, then own rows.
fn visible_hashes_for_view(
    conn: &rusqlite::Connection,
    project_id: i64,
    view: &crate::cache::GenerationView,
) -> Result<Vec<FileHashEntry>, StorageError> {
    let mut stored: std::collections::HashMap<String, Option<String>> =
        std::collections::HashMap::new();
    for epoch in view.ancestors.iter().rev() {
        SqliteClient::load_file_hashes(conn, project_id, *epoch, &mut stored)?;
    }
    for path in &view.excluded_files {
        stored.remove(path);
    }
    SqliteClient::load_file_hashes(conn, project_id, view.own_epoch, &mut stored)?;
    Ok(stored
        .into_iter()
        .map(|(path, content_hash)| FileHashEntry { path, content_hash })
        .collect())
}

/// Fetch one direction of a contract node's edges, in published order.
///
/// Fetches at most `limit + 1` rows so callers can derive truncation.
fn contract_edges_direction(
    conn: &rusqlite::Connection,
    project_id: i64,
    epoch: i64,
    node_id: &str,
    limit: usize,
    outgoing: bool,
) -> Result<Vec<GraphEdge>, StorageError> {
    let column = if outgoing { "from_node" } else { "to_node" };
    let query = format!(
        "SELECT payload_json FROM contract_graph_edges \
         WHERE project_id = ?1 AND relation_epoch = ?2 AND {column} = ?3 \
         ORDER BY edge_seq LIMIT ?4"
    );
    let mut statement = conn
        .prepare(&query)
        .map_err(|error| StorageError::Query(error.to_string()))?;
    let rows = statement
        .query_map(
            params![project_id, epoch, node_id, (limit + 1) as i64],
            |row| row.get::<_, String>(0),
        )
        .map_err(|error| StorageError::Query(error.to_string()))?;
    rows.collect::<Result<Vec<String>, _>>()
        .map_err(|error| StorageError::Query(error.to_string()))?
        .iter()
        .map(|payload| {
            serde_json::from_str(payload).map_err(|error| StorageError::Query(error.to_string()))
        })
        .collect()
}

impl MetadataStorage for SqliteClient {
    async fn ensure_project(&self, project_id: i64, root_path: &str) -> Result<(), StorageError> {
        self.with_transaction(|tx| ProjectRepository::ensure(tx, project_id, root_path))
    }

    async fn project_record(&self, project_id: i64) -> Result<Option<ProjectRecord>, StorageError> {
        let conn = self.read_connection()?;
        ProjectRepository::get_by_id(&conn, project_id)
    }

    async fn projects_all(&self) -> Result<Vec<ProjectRecord>, StorageError> {
        let conn = self.read_connection()?;
        ProjectRepository::get_all(&conn)
    }

    async fn project_update(
        &self,
        project_id: i64,
        updates: &ProjectUpdateRecord,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| ProjectRepository::update(tx, project_id, updates))
    }

    async fn project_insert(&self, record: &NewProjectRecord) -> Result<i64, StorageError> {
        self.with_transaction(|tx| ProjectRepository::insert(tx, record))
    }

    async fn project_path_exists(&self, root_path: &str) -> Result<bool, StorageError> {
        let conn = self.read_connection()?;
        ProjectRepository::path_exists(&conn, root_path)
    }

    async fn project_delete_with_cascade(&self, project_id: i64) -> Result<(), StorageError> {
        self.with_transaction(|tx| ProjectRepository::delete_with_cascade(tx, project_id))
    }

    async fn project_delete_db(&self, project_id: i64) -> Result<usize, StorageError> {
        self.delete_project_db_sync(project_id)
    }

    async fn project_clear_index(&self, project_id: i64) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            use rusqlite::params;
            for table in [
                "files",
                "entities",
                "chunks",
                "entity_detail_mappings",
                "project_meta",
                "checkpoint",
            ] {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE project_id = ?1"),
                    params![project_id],
                )
                .map_err(|error| StorageError::delete(table, error.to_string()))?;
            }
            Ok(())
        })?;
        self.snapshot_delete_project(project_id).await?;
        Ok(())
    }

    async fn project_meta_get_int(&self, project_id: i64, key: &str) -> Result<i64, StorageError> {
        SqliteClient::project_meta_get_int_sync(self, project_id, key)
    }

    async fn project_meta_set_int(
        &self,
        project_id: i64,
        key: &str,
        value: i64,
    ) -> Result<(), StorageError> {
        SqliteClient::project_meta_set_int_sync(self, project_id, key, value)
    }

    async fn manifest_begin_building(
        &self,
        project_id: i64,
        data_epoch: i64,
        operation_id: &str,
        input_fingerprint: Option<&str>,
    ) -> Result<ProjectIndexManifest, StorageError> {
        self.with_transaction(|tx| {
            ProjectIndexManifestRepository::begin_building(
                tx,
                project_id,
                data_epoch,
                operation_id,
                input_fingerprint,
            )
        })
    }

    async fn manifest_mark_candidate_ready(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            ProjectIndexManifestRepository::mark_candidate_ready(tx, project_id, operation_id)
        })
    }

    async fn manifest_activate(
        &self,
        project_id: i64,
        data_epoch: i64,
        relation_epoch: i64,
        operation_id: &str,
        input_fingerprint: Option<&str>,
    ) -> Result<ProjectIndexManifest, StorageError> {
        self.with_transaction(|tx| {
            ProjectIndexManifestRepository::activate(
                tx,
                project_id,
                data_epoch,
                relation_epoch,
                operation_id,
                input_fingerprint,
            )
        })
    }

    async fn manifest_mark_failed(
        &self,
        project_id: i64,
        operation_id: &str,
        reason: &str,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            ProjectIndexManifestRepository::mark_failed(tx, project_id, operation_id, reason)
        })
    }

    async fn manifest_active(
        &self,
        project_id: i64,
    ) -> Result<Option<ProjectIndexManifest>, StorageError> {
        let conn = self.read_connection()?;
        ProjectIndexManifestRepository::get_active(&conn, project_id)
    }

    async fn manifest_recycle_epoch(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            let mut removed = 0usize;
            removed += tx
                .execute(
                    "DELETE FROM files WHERE project_id = ?1 AND epoch = ?2",
                    rusqlite::params![project_id, epoch],
                )
                .map_err(|error| StorageError::delete("files", error.to_string()))?;
            removed += tx
                .execute(
                    "DELETE FROM entities WHERE project_id = ?1 AND epoch = ?2",
                    rusqlite::params![project_id, epoch],
                )
                .map_err(|error| StorageError::delete("entities", error.to_string()))?;
            removed += tx
                .execute(
                    "DELETE FROM chunks WHERE project_id = ?1 AND epoch = ?2",
                    rusqlite::params![project_id, epoch],
                )
                .map_err(|error| StorageError::delete("chunks", error.to_string()))?;
            tx.execute(
                "DELETE FROM chunk_groups WHERE project_id = ?1 AND epoch = ?2",
                rusqlite::params![project_id, epoch],
            )
            .map_err(|error| StorageError::delete("chunk_groups", error.to_string()))?;
            removed += tx
                .execute(
                    "DELETE FROM entity_detail_mappings WHERE project_id = ?1 AND epoch = ?2",
                    rusqlite::params![project_id, epoch],
                )
                .map_err(|error| {
                    StorageError::delete("entity_detail_mappings", error.to_string())
                })?;
            GenerationOverrideRepository::clear_generation(tx, project_id, epoch)?;
            removed += Self::snapshot_delete_epoch_in(tx, project_id, epoch)?;
            removed += tx
                .execute(
                    "DELETE FROM project_index_manifests WHERE project_id = ?1 AND data_epoch = ?2",
                    rusqlite::params![project_id, epoch],
                )
                .map_err(|error| {
                    StorageError::delete("project_index_manifests", error.to_string())
                })?;
            Ok(removed)
        })
    }

    async fn overrides_replace(
        &self,
        project_id: i64,
        epoch: i64,
        overrides: &[GenerationOverride],
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            GenerationOverrideRepository::clear_generation(tx, project_id, epoch)?;
            for entry in overrides {
                GenerationOverrideRepository::upsert(
                    tx,
                    project_id,
                    epoch,
                    &entry.file_path,
                    entry.disposition,
                )?;
            }
            Ok(())
        })
    }

    async fn overrides_for_generation(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Vec<GenerationOverride>, StorageError> {
        let conn = self.read_connection()?;
        GenerationOverrideRepository::list_for_generation(&conn, project_id, epoch)
    }

    async fn files_upsert(
        &self,
        project_id: i64,
        epoch: i64,
        files: &[FileRecord],
    ) -> Result<usize, StorageError> {
        if files.is_empty() {
            return Ok(0);
        }
        self.with_transaction(|tx| {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO files (path, language, category, last_modified, created_at, \
                     project_id, content_hash, epoch, batch_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)
                     ON CONFLICT(project_id, epoch, path) DO UPDATE SET
                        language = excluded.language, category = excluded.category,
                        last_modified = excluded.last_modified,
                        content_hash = excluded.content_hash",
                )
                .map_err(|error| StorageError::insert("files", error.to_string()))?;
            let mut count = 0usize;
            for file in files {
                stmt.execute(rusqlite::params![
                    file.path,
                    file.language,
                    file.category,
                    file.last_modified,
                    file.created_at,
                    project_id,
                    file.content_hash,
                    epoch,
                ])
                .map_err(|error| StorageError::insert("files", error.to_string()))?;
                count += 1;
            }
            Ok(count)
        })
    }

    async fn files_delete_by_project_epoch(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "DELETE FROM files WHERE project_id = ?1 AND epoch = ?2",
                rusqlite::params![project_id, epoch],
            )
            .map_err(|error| StorageError::delete("files", error.to_string()))
        })
    }

    async fn files_delete_by_project(&self, project_id: i64) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "DELETE FROM files WHERE project_id = ?1",
                rusqlite::params![project_id],
            )
            .map_err(|error| StorageError::delete("files", error.to_string()))
        })
    }

    async fn entities_upsert(&self, entities: &[EntityRecord]) -> Result<usize, StorageError> {
        if entities.is_empty() {
            return Ok(0);
        }
        self.with_transaction(|tx| {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO entities (name, kind, file_id, signature, span_start_row, \
                     span_end_row, span_start_column, span_end_column, span_start_byte, \
                     span_end_byte, scoped_name, overload_discriminator, depth, parent_id, metadata, parameters_json, \
                     return_type, doc_comment, modifiers_json, project_id, epoch, batch_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, \
                     ?16, ?17, ?18, ?19, ?20, ?21, ?22)
                     ON CONFLICT(project_id, epoch, file_id, scoped_name, kind, overload_discriminator) DO UPDATE SET
                        name = excluded.name, signature = excluded.signature,
                        span_start_row = excluded.span_start_row, span_end_row = excluded.span_end_row,
                        span_start_column = excluded.span_start_column,
                        span_end_column = excluded.span_end_column,
                        span_start_byte = excluded.span_start_byte, span_end_byte = excluded.span_end_byte,
                        depth = excluded.depth, parent_id = excluded.parent_id,
                        metadata = excluded.metadata, parameters_json = excluded.parameters_json,
                        return_type = excluded.return_type, doc_comment = excluded.doc_comment,
                        modifiers_json = excluded.modifiers_json, batch_id = excluded.batch_id",
                )
                .map_err(|error| StorageError::insert("entities", error.to_string()))?;
            let mut count = 0usize;
            for entity in entities {
                stmt.execute(
                    rusqlite::params![
                        entity.name,
                        entity.kind,
                        entity.file_id,
                        entity.signature,
                        entity.span_start_row,
                        entity.span_end_row,
                        entity.span_start_column,
                        entity.span_end_column,
                        entity.span_start_byte,
                        entity.span_end_byte,
                        entity.scoped_name,
                        entity.overload_discriminator,
                        entity.depth,
                        entity.parent_id,
                        entity.metadata,
                        entity.parameters_json,
                        entity.return_type,
                        entity.doc_comment,
                        entity.modifiers_json,
                        entity.project_id,
                        entity.epoch,
                        entity.batch_id,
                    ],
                )
                .map_err(|error| StorageError::insert("entities", error.to_string()))?;
                count += 1;
            }
            Ok(count)
        })
    }

    async fn entities_delete_by_project_epoch(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "DELETE FROM entities WHERE project_id = ?1 AND epoch = ?2",
                rusqlite::params![project_id, epoch],
            )
            .map_err(|error| StorageError::delete("entities", error.to_string()))
        })
    }

    async fn entities_delete_by_project(&self, project_id: i64) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "DELETE FROM entities WHERE project_id = ?1",
                rusqlite::params![project_id],
            )
            .map_err(|error| StorageError::delete("entities", error.to_string()))
        })
    }

    async fn entity_ids_by_file_epoch(
        &self,
        project_id: i64,
        epoch: i64,
        path: &str,
    ) -> Result<Vec<i64>, StorageError> {
        let conn = self.read_connection()?;
        let mut stmt = conn
            .prepare(
                "SELECT e.id FROM entities e JOIN files f ON e.file_id = f.id
                 WHERE e.project_id = ?1 AND e.epoch = ?2 AND f.path = ?3
                 ORDER BY e.id",
            )
            .map_err(|e| StorageError::query(format!("entity_ids_by_file_epoch prepare: {e}")))?;
        stmt.query_map(rusqlite::params![project_id, epoch, path], |row| row.get(0))
            .map_err(|e| StorageError::query(format!("entity_ids_by_file_epoch query: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| StorageError::query(format!("entity_ids_by_file_epoch collect: {e}")))
    }

    async fn entities_count(&self, project_id: i64, epoch: i64) -> Result<i64, StorageError> {
        let conn = self.read_connection()?;
        EntityRepository::count_by_project_and_epoch(&conn, project_id, epoch)
    }

    async fn entities_search_fts(
        &self,
        project_id: i64,
        query: &str,
        limit: i64,
        epoch: i64,
        excluded_files: &[String],
        kinds: &[String],
    ) -> Result<Vec<EntityRecord>, StorageError> {
        // FTS5 rejects `MATCH ''` with a syntax error, while the contract (and
        // the remote branch's empty-token path) promise an empty result.
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.read_connection()?;
        let excluded: Vec<&str> = excluded_files.iter().map(String::as_str).collect();
        EntityRepository::search_fts_at_epoch_excluding(
            &conn, query, project_id, limit, epoch, &excluded, kinds,
        )
    }

    async fn files_list(
        &self,
        project_id: i64,
        epochs: &[i64],
    ) -> Result<Vec<FileRecord>, StorageError> {
        let conn = self.read_connection()?;
        let mut out = Vec::new();
        for epoch in epochs {
            let mut offset = 0i64;
            loop {
                let page = FileRepository::get_by_project_and_epoch_paged(
                    &conn, project_id, *epoch, 1000, offset,
                )?;
                if page.is_empty() {
                    break;
                }
                offset += page.len() as i64;
                out.extend(page);
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    async fn chunks_upsert(&self, chunks: &[ChunkRecord]) -> Result<usize, StorageError> {
        if chunks.is_empty() {
            return Ok(0);
        }
        self.with_transaction(|tx| {
            crate::repo::ChunkRepository::insert_batch(tx, chunks)?;
            Ok(chunks.len())
        })
    }

    async fn chunks_by_ids(
        &self,
        project_id: i64,
        chunk_ids: &[String],
        epochs: &[i64],
    ) -> Result<Vec<ChunkRecord>, StorageError> {
        use crate::repo::ChunkRepository;
        if chunk_ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.read_connection()?;
        if epochs.is_empty() {
            return ChunkRepository::get_by_chunk_ids(&conn, chunk_ids, project_id, None);
        }
        let mut out = Vec::new();
        for epoch in epochs {
            out.extend(ChunkRepository::get_by_chunk_ids(
                &conn,
                chunk_ids,
                project_id,
                Some(*epoch),
            )?);
        }
        Ok(out)
    }

    async fn chunks_delete_by_project_epoch(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            let removed = tx
                .execute(
                    "DELETE FROM chunks WHERE project_id = ?1 AND epoch = ?2",
                    rusqlite::params![project_id, epoch],
                )
                .map_err(|error| StorageError::delete("chunks", error.to_string()))?;
            tx.execute(
                "DELETE FROM chunk_groups WHERE project_id = ?1 AND epoch = ?2",
                rusqlite::params![project_id, epoch],
            )
            .map_err(|error| StorageError::delete("chunk_groups", error.to_string()))?;
            Ok(removed)
        })
    }

    async fn chunks_delete_by_project(&self, project_id: i64) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            let removed = tx
                .execute(
                    "DELETE FROM chunks WHERE project_id = ?1",
                    rusqlite::params![project_id],
                )
                .map_err(|error| StorageError::delete("chunks", error.to_string()))?;
            tx.execute(
                "DELETE FROM chunk_groups WHERE project_id = ?1",
                rusqlite::params![project_id],
            )
            .map_err(|error| StorageError::delete("chunk_groups", error.to_string()))?;
            Ok(removed)
        })
    }

    async fn chunks_count_by_path(
        &self,
        project_id: i64,
        file_path: &str,
    ) -> Result<i64, StorageError> {
        let conn = self.read_connection()?;
        conn.query_row(
            "SELECT COUNT(*) FROM chunks c JOIN chunk_groups g ON g.project_id = c.project_id AND g.epoch = c.epoch AND g.segment_key = c.segment_key WHERE c.project_id = ?1 AND g.file_path = ?2",
            rusqlite::params![project_id, file_path],
            |row| row.get(0),
        )
        .map_err(|e| StorageError::query(format!("chunks_count_by_path: {e}")))
    }

    async fn chunks_count(&self, project_id: i64, epoch: i64) -> Result<i64, StorageError> {
        let conn = self.read_connection()?;
        conn.query_row(
            "SELECT COUNT(*) FROM chunks WHERE project_id = ?1 AND epoch = ?2",
            rusqlite::params![project_id, epoch],
            |row| row.get(0),
        )
        .map_err(|error| StorageError::query(error.to_string()))
    }

    async fn mappings_upsert(
        &self,
        mappings: &[EntityDetailMapping],
    ) -> Result<usize, StorageError> {
        if mappings.is_empty() {
            return Ok(0);
        }
        self.with_transaction(|tx| {
            let mut count = 0usize;
            for mapping in mappings {
                EntityDetailMappingRepository::upsert(tx, mapping)?;
                count += 1;
            }
            Ok(count)
        })
    }

    async fn mappings_delete_by_project_epoch(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "DELETE FROM entity_detail_mappings WHERE project_id = ?1 AND epoch = ?2",
                rusqlite::params![project_id, epoch],
            )
            .map_err(|error| StorageError::delete("entity_detail_mappings", error.to_string()))
        })
    }

    async fn mappings_delete_by_project(&self, project_id: i64) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "DELETE FROM entity_detail_mappings WHERE project_id = ?1",
                rusqlite::params![project_id],
            )
            .map_err(|error| StorageError::delete("entity_detail_mappings", error.to_string()))
        })
    }

    async fn checkpoint_create(
        &self,
        project_id: i64,
        checkpoint: &CheckpointRecord,
    ) -> Result<i64, StorageError> {
        self.with_transaction(|tx| {
            CheckpointRepository::create_checkpoint(tx, project_id, checkpoint)
        })
    }

    async fn checkpoint_get(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<Option<CheckpointRecord>, StorageError> {
        let conn = self.read_connection()?;
        CheckpointRepository::get_checkpoint(&conn, project_id, operation_id)
    }

    async fn checkpoint_set_status(
        &self,
        project_id: i64,
        operation_id: &str,
        status: CheckpointStatus,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            CheckpointRepository::update_checkpoint_status(tx, project_id, operation_id, status)
        })
    }

    async fn checkpoint_update(
        &self,
        project_id: i64,
        checkpoint: &CheckpointRecord,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            CheckpointRepository::update_checkpoint(tx, project_id, checkpoint)
        })
    }

    async fn file_checkpoint_upsert(
        &self,
        project_id: i64,
        file: &FileCheckpointRecord,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            CheckpointRepository::upsert_file_checkpoint(tx, project_id, file)
        })
    }

    async fn file_checkpoint_get(
        &self,
        project_id: i64,
        operation_id: &str,
        file_path: &str,
    ) -> Result<Option<FileCheckpointRecord>, StorageError> {
        let conn = self.read_connection()?;
        CheckpointRepository::get_file_checkpoint(&conn, project_id, operation_id, file_path)
    }

    async fn checkpoint_files_delete_by_operation(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<usize, StorageError> {
        let conn = self.read_connection()?;
        CheckpointRepository::delete_checkpoint_files_by_operation_id(
            &conn,
            project_id,
            operation_id,
        )
    }

    async fn work_unit_insert(
        &self,
        record: &WorkUnitCheckpointRecord,
    ) -> Result<i64, StorageError> {
        self.with_transaction(|tx| CheckpointRepository::insert_work_unit(tx, record))
    }

    async fn work_unit_set_status(
        &self,
        project_id: i64,
        operation_id: &str,
        stage: &str,
        work_unit_hash: &str,
        status: WorkUnitStatus,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            CheckpointRepository::update_work_unit_status(
                tx,
                project_id,
                operation_id,
                stage,
                work_unit_hash,
                status,
            )
        })
    }

    async fn work_units_list(
        &self,
        project_id: i64,
        operation_id: &str,
        stage: &str,
    ) -> Result<Vec<WorkUnitCheckpointRecord>, StorageError> {
        let conn = self.read_connection()?;
        CheckpointRepository::get_work_units(&conn, project_id, operation_id, stage)
    }

    async fn work_unit_by_hash(
        &self,
        project_id: i64,
        operation_id: &str,
        stage: &str,
        work_unit_hash: &str,
    ) -> Result<Option<WorkUnitCheckpointRecord>, StorageError> {
        let conn = self.read_connection()?;
        CheckpointRepository::get_work_unit_by_hash(
            &conn,
            project_id,
            operation_id,
            stage,
            work_unit_hash,
        )
    }

    async fn snapshot_allocate(
        &self,
        project_id: i64,
        operation_id: &str,
        config_fingerprint: &str,
    ) -> Result<i64, StorageError> {
        self.with_transaction(|tx| {
            RelationSnapshotRepository::allocate_building(
                tx,
                project_id,
                operation_id,
                config_fingerprint,
            )
        })
    }

    async fn snapshot_write_artifact(
        &self,
        project_id: i64,
        epoch: i64,
        artifact: &CanonicalSnapshotArtifact,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            RelationSnapshotRepository::write_snapshot_and_mark_ready(
                tx, project_id, epoch, artifact,
            )
        })
    }

    async fn snapshot_read(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<CanonicalRelationSnapshot, StorageError> {
        let conn = self.read_connection()?;
        let manifest = RelationSnapshotRepository::get_manifest(&conn, project_id, epoch)?
            .ok_or_else(|| StorageError::not_found(format!("relation snapshot {epoch}")))?;
        RelationSnapshotRepository::read_snapshot(&conn, &manifest)
    }

    async fn snapshot_manifest(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Option<RelationSnapshotManifest>, StorageError> {
        let conn = self.read_connection()?;
        RelationSnapshotRepository::get_manifest(&conn, project_id, epoch)
    }

    async fn snapshot_write_delta(
        &self,
        project_id: i64,
        epoch: i64,
        delta: &SnapshotDelta,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            RelationSnapshotRepository::write_delta(tx, project_id, epoch, delta)
        })
    }

    async fn snapshot_write_analysis(
        &self,
        project_id: i64,
        epoch: i64,
        analysis: &RelationAnalysisSnapshot,
    ) -> Result<(), StorageError> {
        let payload = serde_json::to_string(analysis)
            .map_err(|error| StorageError::Validation(format!("serialize analysis: {error}")))?;
        let conn = self.write_connection()?;
        RelationSnapshotRepository::write_analysis_snapshot(&conn, project_id, epoch, &payload)
    }

    async fn snapshot_read_analysis(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Option<RelationAnalysisSnapshot>, StorageError> {
        let conn = self.read_connection()?;
        let payload = RelationSnapshotRepository::read_analysis_snapshot(&conn, project_id, epoch)?;
        payload
            .map(|payload| {
                serde_json::from_str::<RelationAnalysisSnapshot>(&payload).map_err(|error| {
                    StorageError::Query(format!("decode analysis snapshot: {error}"))
                })
            })
            .transpose()
    }

    async fn snapshot_delta_chain(
        &self,
        project_id: i64,
        after_epoch: i64,
        up_to_epoch: i64,
    ) -> Result<Vec<SnapshotDelta>, StorageError> {
        let conn = self.read_connection()?;
        RelationSnapshotRepository::get_delta_chain(&conn, project_id, after_epoch, up_to_epoch)
    }

    async fn snapshot_find_base(
        &self,
        project_id: i64,
        delta_epoch: i64,
    ) -> Result<Option<i64>, StorageError> {
        let conn = self.read_connection()?;
        RelationSnapshotRepository::find_base_epoch(&conn, project_id, delta_epoch)
    }

    async fn snapshot_mark_failed(
        &self,
        project_id: i64,
        epoch: i64,
        reason: &str,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            RelationSnapshotRepository::mark_failed(tx, project_id, epoch, reason)
        })
    }

    async fn snapshot_delete_manifests_except(
        &self,
        project_id: i64,
        keep_epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            RelationSnapshotRepository::delete_manifests_except(tx, project_id, keep_epoch)
        })
    }

    async fn snapshot_delta_chain_info(
        &self,
        project_id: i64,
        active_epoch: i64,
    ) -> Result<(usize, i64, i64), StorageError> {
        let conn = self.read_connection()?;
        RelationSnapshotRepository::get_delta_chain_info(&conn, project_id, active_epoch)
    }

    async fn snapshot_delete_epoch(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| Self::snapshot_delete_epoch_in(tx, project_id, epoch))
    }

    async fn snapshot_delete_project(&self, project_id: i64) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            let mut removed = 0usize;
            for table in [
                "relation_snapshot_deltas",
                "relation_snapshot_dependencies",
                "relation_snapshot_exports",
                "relation_snapshot_relations",
                "relation_snapshot_entities",
                "relation_snapshot_files",
            ] {
                removed += tx
                    .execute(
                        &format!("DELETE FROM {table} WHERE project_id = ?1"),
                        rusqlite::params![project_id],
                    )
                    .map_err(|error| StorageError::delete(table, error.to_string()))?;
            }
            removed += tx
                .execute(
                    "DELETE FROM relation_snapshot_manifest WHERE project_id = ?1",
                    rusqlite::params![project_id],
                )
                .map_err(|error| {
                    StorageError::delete("relation_snapshot_manifest", error.to_string())
                })?;
            Ok(removed)
        })
    }

    async fn admission_record_admitted(
        &self,
        fingerprint: &str,
        projects: &[i64],
        quota_bytes: Option<u64>,
        bytes: u64,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            AdmissionAuditRepository::record_admitted(tx, fingerprint, projects, quota_bytes, bytes)
        })
    }

    async fn admission_record_rejection(
        &self,
        fingerprint: &str,
        projects: &[i64],
        quota_bytes: Option<u64>,
        reason: &str,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            AdmissionAuditRepository::record_rejection(
                tx,
                fingerprint,
                projects,
                quota_bytes,
                reason,
            )
        })
    }

    async fn admission_get(
        &self,
        fingerprint: &str,
    ) -> Result<Option<AdmissionAuditRecord>, StorageError> {
        let conn = self.read_connection()?;
        AdmissionAuditRepository::get(&conn, fingerprint)
    }

    async fn admission_list(&self) -> Result<Vec<AdmissionAuditRecord>, StorageError> {
        let conn = self.read_connection()?;
        AdmissionAuditRepository::list_all(&conn)
    }

    async fn db_size(&self) -> Result<u64, StorageError> {
        SqliteClient::db_size_sync(self)
    }

    async fn contract_replace_facts(
        &self,
        project_id: i64,
        epoch: i64,
        facts: &[ContractFactRecord],
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            for record in facts {
                if record.is_empty() {
                    tx.execute(
                        "DELETE FROM contract_facts \
                         WHERE project_id = ?1 AND relation_epoch = ?2 AND file = ?3",
                        params![project_id, epoch, record.file],
                    )
                    .map_err(|error| StorageError::delete("contract_facts", error.to_string()))?;
                    continue;
                }
                tx.execute(
                    "INSERT OR REPLACE INTO contract_facts \
                     (project_id, relation_epoch, file, facts_json, fact_count) \
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        project_id,
                        epoch,
                        record.file,
                        record.facts_json,
                        i64::from(record.fact_count)
                    ],
                )
                .map_err(|error| StorageError::insert("contract_facts", error.to_string()))?;
            }
            Ok(())
        })
    }

    async fn contract_copy_facts(
        &self,
        project_id: i64,
        source_epoch: i64,
        target_epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO contract_facts \
                 (project_id, relation_epoch, file, facts_json, fact_count) \
                 SELECT project_id, ?2, file, facts_json, fact_count FROM contract_facts \
                 WHERE project_id = ?1 AND relation_epoch = ?3",
                params![project_id, target_epoch, source_epoch],
            )
            .map_err(|error| StorageError::insert("contract_facts", error.to_string()))
        })
    }

    async fn contract_facts(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Vec<ContractFactRecord>, StorageError> {
        let conn = self.read_connection()?;
        let mut statement = conn
            .prepare(
                "SELECT file, facts_json, fact_count FROM contract_facts \
                 WHERE project_id = ?1 AND relation_epoch = ?2 ORDER BY file",
            )
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let rows = statement
            .query_map(params![project_id, epoch], |row| {
                Ok(ContractFactRecord {
                    file: row.get(0)?,
                    facts_json: row.get(1)?,
                    fact_count: row.get::<_, i64>(2)?.max(0) as u32,
                })
            })
            .map_err(|error| StorageError::Query(error.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| StorageError::Query(error.to_string()))
    }

    async fn contract_write_graph(
        &self,
        project_id: i64,
        epoch: i64,
        graph: &ContractGraphSnapshot,
    ) -> Result<(), StorageError> {
        fn encode(value: &impl serde::Serialize) -> Result<String, StorageError> {
            serde_json::to_string(value).map_err(|error| StorageError::Query(error.to_string()))
        }
        let node_rows = graph
            .nodes
            .iter()
            .map(|node| {
                Ok((
                    node.id.0.clone(),
                    node.kind.0.clone(),
                    i64::from(graph.schema_version),
                    encode(node)?,
                ))
            })
            .collect::<Result<Vec<_>, StorageError>>()?;
        let edge_rows = graph
            .edges
            .iter()
            .enumerate()
            .map(|(seq, edge)| {
                Ok((
                    seq as i64,
                    edge.from.0.clone(),
                    edge.to.0.clone(),
                    edge.kind.0.clone(),
                    encode(edge)?,
                ))
            })
            .collect::<Result<Vec<_>, StorageError>>()?;
        let unresolved_rows = graph
            .unresolved
            .iter()
            .enumerate()
            .map(|(seq, entry)| {
                Ok((
                    seq as i64,
                    entry.kind.clone(),
                    entry.subject.clone(),
                    entry.file.clone(),
                    encode(entry)?,
                ))
            })
            .collect::<Result<Vec<_>, StorageError>>()?;

        self.with_transaction(|tx| {
            for table in [
                "contract_graph_nodes",
                "contract_graph_edges",
                "contract_graph_unresolved",
            ] {
                tx.execute(
                    &format!(
                        "DELETE FROM {table} WHERE project_id = ?1 AND relation_epoch = ?2"
                    ),
                    params![project_id, epoch],
                )
                .map_err(|error| StorageError::delete(table, error.to_string()))?;
            }
            for (node_id, kind, schema_version, payload) in &node_rows {
                tx.execute(
                    "INSERT INTO contract_graph_nodes \
                     (project_id, relation_epoch, node_id, kind, schema_version, payload_json) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![project_id, epoch, node_id, kind, schema_version, payload],
                )
                .map_err(|error| {
                    StorageError::insert("contract_graph_nodes", error.to_string())
                })?;
            }
            for (edge_seq, from, to, kind, payload) in &edge_rows {
                tx.execute(
                    "INSERT INTO contract_graph_edges \
                     (project_id, relation_epoch, edge_seq, from_node, to_node, kind, payload_json) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![project_id, epoch, edge_seq, from, to, kind, payload],
                )
                .map_err(|error| {
                    StorageError::insert("contract_graph_edges", error.to_string())
                })?;
            }
            for (seq, kind, subject, file, payload) in &unresolved_rows {
                tx.execute(
                    "INSERT INTO contract_graph_unresolved \
                     (project_id, relation_epoch, seq, kind, subject, file, payload_json) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![project_id, epoch, seq, kind, subject, file, payload],
                )
                .map_err(|error| {
                    StorageError::insert("contract_graph_unresolved", error.to_string())
                })?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO contract_graph_meta \
                 (project_id, relation_epoch, schema_version, created_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    project_id,
                    epoch,
                    i64::from(graph.schema_version),
                    chrono::Utc::now().timestamp_millis()
                ],
            )
            .map_err(|error| StorageError::insert("contract_graph_meta", error.to_string()))?;
            Ok(())
        })
    }

    async fn contract_copy_graph(
        &self,
        project_id: i64,
        source_epoch: i64,
        target_epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            let mut copied = 0usize;
            for (table, columns) in [
                (
                    "contract_graph_meta",
                    "project_id, relation_epoch, schema_version, created_at",
                ),
                (
                    "contract_graph_nodes",
                    "project_id, relation_epoch, node_id, kind, schema_version, payload_json",
                ),
                (
                    "contract_graph_edges",
                    "project_id, relation_epoch, edge_seq, from_node, to_node, kind, payload_json",
                ),
                (
                    "contract_graph_unresolved",
                    "project_id, relation_epoch, seq, kind, subject, file, payload_json",
                ),
            ] {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE project_id = ?1 AND relation_epoch = ?2"),
                    params![project_id, target_epoch],
                )
                .map_err(|error| StorageError::delete(table, error.to_string()))?;
                // The epoch dimension is rewritten to the target while every
                // other column is carried over verbatim.
                let select_columns = columns.split(", ").skip(2).collect::<Vec<_>>().join(", ");
                copied += tx
                    .execute(
                        &format!(
                            "INSERT INTO {table} ({columns}) \
                             SELECT project_id, ?2, {select_columns} FROM {table} \
                             WHERE project_id = ?1 AND relation_epoch = ?3"
                        ),
                        params![project_id, target_epoch, source_epoch],
                    )
                    .map_err(|error| StorageError::insert(table, error.to_string()))?;
            }
            Ok(copied)
        })
    }

    async fn contract_graph(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Option<ContractGraphSnapshot>, StorageError> {
        let conn = self.read_connection()?;
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let mut unresolved = Vec::new();
        let mut statement = conn
            .prepare(
                "SELECT payload_json, schema_version FROM contract_graph_nodes \
                 WHERE project_id = ?1 AND relation_epoch = ?2 ORDER BY node_id",
            )
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let mut rows = statement
            .query(params![project_id, epoch])
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let mut schema_version: Option<i64> = None;
        while let Some(row) = rows
            .next()
            .map_err(|error| StorageError::Query(error.to_string()))?
        {
            let payload: String = row
                .get(0)
                .map_err(|error| StorageError::Query(error.to_string()))?;
            let node: GraphNode = serde_json::from_str(&payload)
                .map_err(|error| StorageError::Query(error.to_string()))?;
            if schema_version.is_none() {
                let version: i64 = row
                    .get(1)
                    .map_err(|error| StorageError::Query(error.to_string()))?;
                schema_version = Some(version);
            }
            nodes.push(node);
        }
        let Some(schema_version) = schema_version else {
            return Ok(None);
        };
        let mut statement = conn
            .prepare(
                "SELECT payload_json FROM contract_graph_edges \
                 WHERE project_id = ?1 AND relation_epoch = ?2 ORDER BY edge_seq",
            )
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let mut rows = statement
            .query(params![project_id, epoch])
            .map_err(|error| StorageError::Query(error.to_string()))?;
        while let Some(row) = rows
            .next()
            .map_err(|error| StorageError::Query(error.to_string()))?
        {
            let payload: String = row
                .get(0)
                .map_err(|error| StorageError::Query(error.to_string()))?;
            edges.push(
                serde_json::from_str(&payload)
                    .map_err(|error| StorageError::Query(error.to_string()))?,
            );
        }
        let mut statement = conn
            .prepare(
                "SELECT payload_json FROM contract_graph_unresolved \
                 WHERE project_id = ?1 AND relation_epoch = ?2 ORDER BY seq",
            )
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let mut rows = statement
            .query(params![project_id, epoch])
            .map_err(|error| StorageError::Query(error.to_string()))?;
        while let Some(row) = rows
            .next()
            .map_err(|error| StorageError::Query(error.to_string()))?
        {
            let payload: String = row
                .get(0)
                .map_err(|error| StorageError::Query(error.to_string()))?;
            unresolved.push(
                serde_json::from_str(&payload)
                    .map_err(|error| StorageError::Query(error.to_string()))?,
            );
        }
        Ok(Some(ContractGraphSnapshot {
            schema_version: schema_version.max(0) as u32,
            nodes,
            edges,
            unresolved,
        }))
    }

    async fn contract_graph_published(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<bool, StorageError> {
        let conn = self.read_connection()?;
        let published: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM contract_graph_meta \
                 WHERE project_id = ?1 AND relation_epoch = ?2",
                params![project_id, epoch],
                |row| row.get(0),
            )
            .map_err(|error| StorageError::Query(error.to_string()))?;
        Ok(published > 0)
    }

    async fn contract_nodes_page(
        &self,
        project_id: i64,
        epoch: i64,
        kind: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<GraphNode>, usize), StorageError> {
        let conn = self.read_connection()?;
        let total: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM contract_graph_nodes \
                 WHERE project_id = ?1 AND relation_epoch = ?2 AND (?3 IS NULL OR kind = ?3)",
                params![project_id, epoch, kind],
                |row| row.get(0),
            )
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let mut statement = conn
            .prepare(
                "SELECT payload_json FROM contract_graph_nodes \
                 WHERE project_id = ?1 AND relation_epoch = ?2 AND (?3 IS NULL OR kind = ?3) \
                 ORDER BY node_id LIMIT ?4 OFFSET ?5",
            )
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let rows = statement
            .query_map(
                params![project_id, epoch, kind, limit as i64, offset as i64],
                |row| row.get::<_, String>(0),
            )
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let nodes = rows
            .collect::<Result<Vec<String>, _>>()
            .map_err(|error| StorageError::Query(error.to_string()))?
            .iter()
            .map(|payload| {
                serde_json::from_str(payload)
                    .map_err(|error| StorageError::Query(error.to_string()))
            })
            .collect::<Result<Vec<GraphNode>, StorageError>>()?;
        Ok((nodes, total as usize))
    }

    async fn contract_node(
        &self,
        project_id: i64,
        epoch: i64,
        node_id: &str,
    ) -> Result<Option<GraphNode>, StorageError> {
        let conn = self.read_connection()?;
        let payload: Option<String> = conn
            .query_row(
                "SELECT payload_json FROM contract_graph_nodes \
                 WHERE project_id = ?1 AND relation_epoch = ?2 AND node_id = ?3",
                params![project_id, epoch, node_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| StorageError::Query(error.to_string()))?;
        payload
            .map(|payload| {
                serde_json::from_str(&payload)
                    .map_err(|error| StorageError::Query(error.to_string()))
            })
            .transpose()
    }

    async fn contract_edges_from(
        &self,
        project_id: i64,
        epoch: i64,
        node_id: &str,
        limit: usize,
    ) -> Result<Vec<GraphEdge>, StorageError> {
        let conn = self.read_connection()?;
        contract_edges_direction(&conn, project_id, epoch, node_id, limit, true)
    }

    async fn contract_edges_to(
        &self,
        project_id: i64,
        epoch: i64,
        node_id: &str,
        limit: usize,
    ) -> Result<Vec<GraphEdge>, StorageError> {
        let conn = self.read_connection()?;
        contract_edges_direction(&conn, project_id, epoch, node_id, limit, false)
    }

    async fn contract_unresolved_page(
        &self,
        project_id: i64,
        epoch: i64,
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<UnresolvedReference>, usize), StorageError> {
        let conn = self.read_connection()?;
        let total: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM contract_graph_unresolved \
                 WHERE project_id = ?1 AND relation_epoch = ?2",
                params![project_id, epoch],
                |row| row.get(0),
            )
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let mut statement = conn
            .prepare(
                "SELECT payload_json FROM contract_graph_unresolved \
                 WHERE project_id = ?1 AND relation_epoch = ?2 \
                 ORDER BY seq LIMIT ?3 OFFSET ?4",
            )
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let rows = statement
            .query_map(
                params![project_id, epoch, limit as i64, offset as i64],
                |row| row.get::<_, String>(0),
            )
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let entries = rows
            .collect::<Result<Vec<String>, _>>()
            .map_err(|error| StorageError::Query(error.to_string()))?
            .iter()
            .map(|payload| {
                serde_json::from_str(payload)
                    .map_err(|error| StorageError::Query(error.to_string()))
            })
            .collect::<Result<Vec<UnresolvedReference>, StorageError>>()?;
        Ok((entries, total as usize))
    }

    async fn contract_delete_epoch(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            let mut removed = 0usize;
            for table in [
                "contract_facts",
                "contract_graph_meta",
                "contract_graph_nodes",
                "contract_graph_edges",
                "contract_graph_unresolved",
            ] {
                removed += tx
                    .execute(
                        &format!(
                            "DELETE FROM {table} WHERE project_id = ?1 AND relation_epoch = ?2"
                        ),
                        params![project_id, epoch],
                    )
                    .map_err(|error| StorageError::delete(table, error.to_string()))?;
            }
            Ok(removed)
        })
    }

    async fn project_meta_get_int_optional(
        &self,
        project_id: i64,
        key: &str,
    ) -> Result<Option<i64>, StorageError> {
        let conn = self.read_connection()?;
        ProjectRepository::meta_get_int_optional(&conn, project_id, key)
    }

    async fn project_meta_get_string_optional(
        &self,
        project_id: i64,
        key: &str,
    ) -> Result<Option<String>, StorageError> {
        SqliteClient::project_meta_get_string_optional_sync(self, project_id, key)
    }

    async fn project_meta_set_string(
        &self,
        project_id: i64,
        key: &str,
        value: &str,
    ) -> Result<(), StorageError> {
        SqliteClient::project_meta_set_string_sync(self, project_id, key, value)
    }

    async fn chunks_page_with_category(
        &self,
        project_id: i64,
        epoch: i64,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<(ChunkRecord, u8)>, StorageError> {
        let conn = self.read_connection()?;
        ChunkRepository::get_by_project_and_epoch_with_category_paged(
            &conn, project_id, epoch, limit, offset,
        )
    }

    async fn files_epoch_entries(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Vec<FileEpochEntry>, StorageError> {
        let conn = self.read_connection()?;
        let mut stmt = conn
            .prepare(
                "SELECT path, batch_id, content_hash FROM files
                 WHERE project_id = ?1 AND epoch = ?2 ORDER BY path",
            )
            .map_err(|e| StorageError::query(format!("files_epoch_entries prepare: {e}")))?;
        let rows = stmt
            .query_map(rusqlite::params![project_id, epoch], |row| {
                Ok(FileEpochEntry {
                    path: row.get(0)?,
                    batch_id: row.get(1)?,
                    content_hash: row.get(2)?,
                })
            })
            .map_err(|e| StorageError::query(format!("files_epoch_entries query: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| StorageError::query(format!("files_epoch_entries collect: {e}")))?;
        Ok(rows)
    }

    async fn files_set_epoch(
        &self,
        project_id: i64,
        path: &str,
        epoch: i64,
    ) -> Result<bool, StorageError> {
        let conn = self.write_connection()?;
        let updated = conn
            .execute(
                "UPDATE files SET epoch = ?1 WHERE project_id = ?2 AND path = ?3",
                rusqlite::params![epoch, project_id, path],
            )
            .map_err(|e| StorageError::query(format!("files_set_epoch: {e}")))?;
        Ok(updated > 0)
    }

    async fn checkpoint_cached_parsed_data(
        &self,
        project_id: i64,
        file_path: &str,
        content_hash: &str,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        let conn = self.read_connection()?;
        let result: Option<Vec<u8>> = conn
            .query_row(
                "SELECT cf.parsed_data
                 FROM checkpoint_file cf
                 JOIN checkpoint c ON cf.operation_id = c.operation_id
                   AND c.project_id = cf.project_id
                 WHERE cf.project_id = ?1
                   AND cf.file_path = ?2
                   AND cf.content_hash = ?3
                   AND cf.parsed_data IS NOT NULL
                   AND c.status = 'in_progress'
                 ORDER BY cf.id DESC
                 LIMIT 1",
                rusqlite::params![project_id, file_path, content_hash],
                |row| row.get(0),
            )
            .ok();
        Ok(result)
    }

    async fn chunks_by_file_epoch(
        &self,
        project_id: i64,
        file_path: &str,
        epoch: i64,
    ) -> Result<Vec<ChunkRecord>, StorageError> {
        let conn = self.read_connection()?;
        let mut stmt = conn
            .prepare(
                "SELECT c.chunk_id, g.file_path, c.content,
                        c.start_line, c.end_line, g.entity_ids, g.entity_names, g.entity_kinds, g.group_title,
                        g.chunk_type, c.test_status, c.test_source,
                        c.created_at, c.updated_at, c.project_id, c.epoch, c.batch_id, c.path,
                        g.bm25_keywords, g.segment_id, c.truncated
                 FROM chunks c
                 JOIN chunk_groups g ON g.project_id = c.project_id AND g.epoch = c.epoch
                   AND g.segment_key = c.segment_key
                 WHERE c.project_id = ?1 AND g.file_path = ?2 AND c.epoch = ?3
                 ORDER BY c.chunk_id",
            )
            .map_err(|e| StorageError::query(format!("chunks_by_file_epoch prepare: {e}")))?;
        stmt.query_map(rusqlite::params![project_id, file_path, epoch], |row| {
            Ok(ChunkRecord {
                chunk_id: row.get(0)?,
                file_path: row.get(1)?,
                content: row.get(2)?,
                start_line: row.get(3)?,
                end_line: row.get(4)?,
                entity_ids: row.get(5)?,
                entity_names: row.get(6)?,
                entity_kinds: row.get(7)?,
                group_title: row.get(8)?,
                chunk_type: row.get(9)?,
                test_status: row.get(10)?,
                test_source: row.get(11)?,
                created_at: row.get(12)?,
                updated_at: row.get(13)?,
                project_id: row.get(14)?,
                epoch: row.get(15)?,
                batch_id: row.get(16)?,
                path: row.get(17)?,
                bm25_keywords: row.get(18)?,
                segment_id: row.get(19)?,
                truncated: row.get(20)?,
            })
        })
        .map_err(|e| StorageError::query(format!("chunks_by_file_epoch query: {e}")))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| StorageError::query(format!("chunks_by_file_epoch collect: {e}")))
    }

    async fn chunks_by_file(
        &self,
        project_id: i64,
        file_path: &str,
        epoch: i64,
    ) -> Result<Vec<String>, StorageError> {
        let conn = self.read_connection()?;
        let mut stmt = conn
            .prepare(
                "SELECT c.chunk_id FROM chunks c
                 JOIN chunk_groups g ON g.project_id = c.project_id AND g.epoch = c.epoch
                   AND g.segment_key = c.segment_key
                 WHERE c.project_id = ?1 AND g.file_path = ?2 AND c.epoch = ?3
                 ORDER BY c.chunk_id",
            )
            .map_err(|e| StorageError::query(format!("chunks_by_file prepare: {e}")))?;
        let rows = stmt
            .query_map(rusqlite::params![project_id, file_path, epoch], |row| {
                row.get(0)
            })
            .map_err(|e| StorageError::query(format!("chunks_by_file query: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| StorageError::query(format!("chunks_by_file collect: {e}")))?;
        Ok(rows)
    }

    async fn manifest_parent_epoch(
        &self,
        project_id: i64,
        data_epoch: i64,
    ) -> Result<Option<i64>, StorageError> {
        let conn = self.read_connection()?;
        ProjectIndexManifestRepository::parent_data_epoch_of(&conn, project_id, data_epoch)
    }

    async fn files_count(&self, project_id: i64, epoch: i64) -> Result<i64, StorageError> {
        let conn = self.read_connection()?;
        conn.query_row(
            "SELECT COUNT(*) FROM files WHERE project_id = ?1 AND epoch = ?2",
            rusqlite::params![project_id, epoch],
            |row| row.get(0),
        )
        .map_err(|e| StorageError::query(format!("files_count: {e}")))
    }

    async fn files_exists_at_epoch(
        &self,
        project_id: i64,
        epoch: i64,
        path: &str,
    ) -> Result<bool, StorageError> {
        let conn = self.read_connection()?;
        let exists: i64 = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE project_id = ?1 AND epoch = ?2 AND path = ?3)",
                rusqlite::params![project_id, epoch, path],
                |row| row.get(0),
            )
            .map_err(|e| StorageError::query(format!("files_exists_at_epoch: {e}")))?;
        Ok(exists != 0)
    }

    async fn files_page(
        &self,
        project_id: i64,
        epoch: i64,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<FileRecord>, StorageError> {
        let conn = self.read_connection()?;
        FileRepository::get_by_project_and_epoch_paged(&conn, project_id, epoch, limit, offset)
    }

    async fn files_page_selected(
        &self,
        project_id: i64,
        epoch: i64,
        selector: &FileSelector,
        limit: i64,
        offset: i64,
    ) -> Result<(Vec<FileRecord>, i64), StorageError> {
        let conn = self.read_connection()?;
        let mut values = vec![
            rusqlite::types::Value::Integer(project_id),
            rusqlite::types::Value::Integer(epoch),
        ];
        let (clause, selector_values) = files_selector_clause(selector, &mut 3);
        values.extend(selector_values);
        let total_sql =
            format!("SELECT COUNT(*) FROM files WHERE project_id = ?1 AND epoch = ?2{clause}");
        let total_refs: Vec<&dyn rusqlite::ToSql> = values
            .iter()
            .map(|value| value as &dyn rusqlite::ToSql)
            .collect();
        let total: i64 = conn
            .query_row(&total_sql, total_refs.as_slice(), |row| row.get(0))
            .map_err(|error| StorageError::query(format!("files_page_selected count: {error}")))?;
        let limit_index = values.len() as i64 + 1;
        values.push(rusqlite::types::Value::Integer(if limit < 0 {
            i64::MAX
        } else {
            limit
        }));
        values.push(rusqlite::types::Value::Integer(offset.max(0)));
        let page_sql = format!(
            "SELECT id, path, language, category, last_modified, created_at, project_id, content_hash \
             FROM files WHERE project_id = ?1 AND epoch = ?2{clause} ORDER BY path \
             LIMIT ?{limit_index} OFFSET ?{}",
            limit_index + 1
        );
        let page_refs: Vec<&dyn rusqlite::ToSql> = values
            .iter()
            .map(|value| value as &dyn rusqlite::ToSql)
            .collect();
        let rows = crate::helpers::execute_query(&conn, &page_sql, page_refs.as_slice(), |row| {
            Ok(FileRecord {
                id: row.get(0)?,
                path: row.get(1)?,
                language: row.get(2)?,
                category: row.get(3)?,
                last_modified: row.get(4)?,
                created_at: row.get(5)?,
                project_id: row.get(6)?,
                content_hash: row.get(7)?,
            })
        })?;
        Ok((rows, total))
    }

    async fn files_selected_light(
        &self,
        project_id: i64,
        epoch: i64,
        selector: &FileSelector,
    ) -> Result<Vec<FileLightRow>, StorageError> {
        let conn = self.read_connection()?;
        let mut values = vec![
            rusqlite::types::Value::Integer(project_id),
            rusqlite::types::Value::Integer(epoch),
        ];
        let (clause, selector_values) = files_selector_clause(selector, &mut 3);
        values.extend(selector_values);
        let sql = format!(
            "SELECT path, language, content_hash FROM files \
             WHERE project_id = ?1 AND epoch = ?2{clause} ORDER BY path"
        );
        let refs: Vec<&dyn rusqlite::ToSql> = values
            .iter()
            .map(|value| value as &dyn rusqlite::ToSql)
            .collect();
        crate::helpers::execute_query(&conn, &sql, refs.as_slice(), |row| {
            Ok(FileLightRow {
                path: row.get(0)?,
                language: row.get(1)?,
                content_hash: row.get(2)?,
            })
        })
    }

    async fn files_visible_hashes(
        &self,
        project_id: i64,
    ) -> Result<Vec<FileHashEntry>, StorageError> {
        let conn = self.read_connection()?;
        let view = crate::cache::GenerationView::resolve(&conn, project_id)?;
        visible_hashes_for_view(&conn, project_id, &view)
    }

    async fn files_visible_hashes_at(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Vec<FileHashEntry>, StorageError> {
        let conn = self.read_connection()?;
        let view = crate::cache::GenerationView::resolve_at(&conn, project_id, epoch)?;
        visible_hashes_for_view(&conn, project_id, &view)
    }

    async fn files_record_hashes(
        &self,
        project_id: i64,
        epoch: i64,
        entries: &[(String, String)],
    ) -> Result<usize, StorageError> {
        if entries.is_empty() {
            return Ok(0);
        }
        self.with_transaction(|tx| {
            for (path, hash) in entries {
                FileRepository::insert_hash_for_epoch(
                    tx,
                    std::path::Path::new(path),
                    hash,
                    project_id,
                    epoch,
                )?;
            }
            Ok(entries.len())
        })
    }

    async fn files_remove_hashes(
        &self,
        project_id: i64,
        epoch: i64,
        paths: &[String],
    ) -> Result<usize, StorageError> {
        if paths.is_empty() {
            return Ok(0);
        }
        self.with_transaction(|tx| {
            let mut removed = 0usize;
            for path in paths {
                removed += tx
                    .execute(
                        "DELETE FROM files WHERE path = ?1 AND project_id = ?2 AND epoch = ?3",
                        rusqlite::params![path, project_id, epoch],
                    )
                    .map_err(|error| StorageError::delete("files", error.to_string()))?;
            }
            Ok(removed)
        })
    }

    async fn files_ensure(
        &self,
        project_id: i64,
        epoch: i64,
        batch_id: i64,
        entries: &[FileEnsureEntry],
    ) -> Result<usize, StorageError> {
        if entries.is_empty() {
            return Ok(0);
        }
        self.with_transaction(|tx| {
            let mut count = 0usize;
            for entry in entries {
                tx.execute(
                    "INSERT INTO files
                        (path, language, category, last_modified, created_at, project_id, content_hash, epoch, batch_id)
                     VALUES (?1, ?2, ?3, ?4, ?4, ?5, NULL, ?6, ?7)
                     ON CONFLICT(project_id, epoch, path) DO UPDATE SET
                        language = excluded.language,
                        category = excluded.category,
                        last_modified = excluded.last_modified,
                        batch_id = excluded.batch_id",
                    rusqlite::params![
                        entry.path,
                        entry.language,
                        entry.category,
                        entry.last_modified,
                        project_id,
                        epoch,
                        batch_id,
                    ],
                )
                .map_err(|error| {
                    StorageError::insert("files", format!("failed to ensure file record: {error}"))
                })?;
                count += 1;
            }
            Ok(count)
        })
    }

    async fn files_delete_by_path(
        &self,
        project_id: i64,
        path: &str,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "DELETE FROM files WHERE path = ?1 AND project_id = ?2",
                rusqlite::params![path, project_id],
            )
            .map_err(|error| StorageError::delete("files", error.to_string()))
        })
    }

    async fn files_by_ids(
        &self,
        project_id: i64,
        ids: &[i64],
    ) -> Result<Vec<FileRecord>, StorageError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.read_connection()?;
        let placeholders = std::iter::repeat_n("?", ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let mut stmt = conn
            .prepare(&format!(
                "SELECT id, path, language, category, last_modified, created_at, project_id, content_hash FROM files WHERE project_id = ? AND id IN ({placeholders})"
            ))
            .map_err(|e| StorageError::query(format!("files_by_ids prepare: {e}")))?;
        let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(ids.len() + 1);
        params.push(&project_id);
        for id in ids {
            params.push(id);
        }
        let rows = stmt
            .query_map(params.as_slice(), |row| {
                Ok(FileRecord {
                    id: row.get(0)?,
                    path: row.get(1)?,
                    language: row.get(2)?,
                    category: row.get(3)?,
                    last_modified: row.get(4)?,
                    created_at: row.get(5)?,
                    project_id: row.get(6)?,
                    content_hash: row.get(7)?,
                })
            })
            .map_err(|e| StorageError::query(format!("files_by_ids query: {e}")))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| StorageError::query(format!("files_by_ids collect: {e}")))
    }

    async fn file_by_path(
        &self,
        project_id: i64,
        path: &str,
    ) -> Result<Option<FileRecord>, StorageError> {
        let conn = self.read_connection()?;
        FileRepository::get_by_path_and_project(&conn, path, project_id)
    }

    async fn entities_insert_returning_ids(
        &self,
        entities: &[EntityRecord],
    ) -> Result<Vec<i64>, StorageError> {
        if entities.is_empty() {
            return Ok(Vec::new());
        }
        self.with_transaction(|tx| EntityRepository::insert_batch(tx, entities))
    }

    async fn entities_replace_files(
        &self,
        project_id: i64,
        epoch: i64,
        batch_id: i64,
        files: &[EntityFileWrite],
    ) -> Result<(), StorageError> {
        if files.is_empty() {
            return Ok(());
        }
        self.with_transaction(|tx| {
            let mut ensure_file = tx.prepare(
                "INSERT INTO files
                    (path, language, category, last_modified, created_at, project_id, content_hash, epoch, batch_id)
                 VALUES (?1, ?2, ?3, ?4, ?4, ?5, NULL, ?6, ?7)
                 ON CONFLICT(project_id, epoch, path) DO UPDATE SET
                    language = excluded.language,
                    category = excluded.category,
                    last_modified = excluded.last_modified,
                    batch_id = excluded.batch_id",
            ).map_err(|error| StorageError::insert("files", format!("prepare ensure: {error}")))?;
            let mut file_id = tx.prepare(
                "SELECT id FROM files WHERE project_id = ?1 AND epoch = ?2 AND path = ?3",
            ).map_err(|error| StorageError::query(format!("prepare file id lookup: {error}")))?;
            let mut link_parent = tx.prepare(
                "UPDATE entities SET parent_id = ?1 WHERE id = ?2 AND project_id = ?3 AND epoch = ?4",
            ).map_err(|error| StorageError::update("entities", format!("prepare parent link: {error}")))?;

            for entry in files {
                if entry.parent_indices.len() != entry.entities.len() {
                    return Err(StorageError::validation(format!(
                        "parent index count {} does not match entity count {} for {}",
                        entry.parent_indices.len(),
                        entry.entities.len(),
                        entry.file.path
                    )));
                }
                ensure_file.execute(rusqlite::params![
                    entry.file.path,
                    entry.file.language,
                    entry.file.category,
                    entry.file.last_modified,
                    project_id,
                    epoch,
                    batch_id,
                ]).map_err(|error| {
                    StorageError::insert("files", format!("failed to ensure file record: {error}"))
                })?;
                let id: i64 = file_id.query_row(
                    rusqlite::params![project_id, epoch, entry.file.path],
                    |row| row.get(0),
                ).map_err(|error| {
                    StorageError::query(format!("failed to resolve file id for {}: {error}", entry.file.path))
                })?;
                tx.execute(
                    "DELETE FROM entities WHERE file_id = ?1 AND epoch = ?2",
                    rusqlite::params![id, epoch],
                ).map_err(|error| StorageError::delete("entities", error.to_string()))?;

                let mut records = Vec::with_capacity(entry.entities.len());
                for record in &entry.entities {
                    let mut record = record.clone();
                    record.file_id = id;
                    records.push(record);
                }
                let ids = EntityRepository::insert_batch(tx, &records)?;
                for (child_index, parent) in entry.parent_indices.iter().enumerate() {
                    let Some(parent_index) = parent else { continue };
                    let parent_id = *ids.get(*parent_index).ok_or_else(|| {
                        StorageError::insert(
                            "entities",
                            format!("parent index {parent_index} is outside the file batch"),
                        )
                    })?;
                    let child_id = ids[child_index];
                    link_parent.execute(rusqlite::params![parent_id, child_id, project_id, epoch])
                        .map_err(|error| StorageError::update("entities", error.to_string()))?;
                }
            }
            Ok(())
        })
    }

    async fn entities_with_files(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Vec<EntityWithFile>, StorageError> {
        let conn = self.read_connection()?;
        let rows =
            EntityRepository::get_by_project_and_epoch_with_file_path(&conn, project_id, epoch)?;
        Ok(rows
            .into_iter()
            .map(|(entity, file_path)| EntityWithFile { entity, file_path })
            .collect())
    }

    async fn entities_with_files_in_paths(
        &self,
        project_id: i64,
        epoch: i64,
        paths: &[String],
    ) -> Result<Vec<EntityWithFile>, StorageError> {
        let conn = self.read_connection()?;
        let rows =
            EntityRepository::get_by_project_epoch_with_paths(&conn, project_id, epoch, paths)?;
        Ok(rows
            .into_iter()
            .map(|(entity, file_path)| EntityWithFile { entity, file_path })
            .collect())
    }

    async fn entities_with_files_after(
        &self,
        project_id: i64,
        epoch: i64,
        after_id: i64,
    ) -> Result<Vec<EntityWithFile>, StorageError> {
        let conn = self.read_connection()?;
        let rows = EntityRepository::get_by_project_epoch_with_file_path_after_id(
            &conn, project_id, epoch, after_id,
        )?;
        Ok(rows
            .into_iter()
            .map(|(entity, file_path)| EntityWithFile { entity, file_path })
            .collect())
    }

    async fn entities_by_ids(
        &self,
        project_id: i64,
        ids: &[i64],
    ) -> Result<Vec<EntityRecord>, StorageError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.read_connection()?;
        EntityRepository::get_by_ids(&conn, project_id, ids)
    }

    async fn entities_by_file(
        &self,
        project_id: i64,
        file_id: i64,
    ) -> Result<Vec<EntityRecord>, StorageError> {
        let conn = self.read_connection()?;
        EntityRepository::get_by_file_and_project(&conn, file_id, project_id)
    }

    async fn entities_delete_by_id(
        &self,
        project_id: i64,
        entity_id: i64,
    ) -> Result<bool, StorageError> {
        let conn = self.write_connection()?;
        let removed = conn
            .execute(
                "DELETE FROM entities WHERE id = ?1 AND project_id = ?2",
                rusqlite::params![entity_id, project_id],
            )
            .map_err(|e| StorageError::delete("entities", e.to_string()))?;
        Ok(removed > 0)
    }

    async fn entities_delete_by_file(
        &self,
        file_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            EntityRepository::delete_by_file_id_at_epoch(tx, file_id, epoch)?;
            Ok(tx.changes().try_into().unwrap_or(0usize))
        })
    }

    async fn entities_set_parent(
        &self,
        project_id: i64,
        epoch: i64,
        child_id: i64,
        parent_id: i64,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "UPDATE entities SET parent_id = ?1
                 WHERE id = ?2 AND project_id = ?3 AND epoch = ?4",
                rusqlite::params![parent_id, child_id, project_id, epoch],
            )
            .map_err(|error| StorageError::update("entities", error.to_string()))?;
            Ok(())
        })
    }

    async fn chunks_content_by_epoch(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Vec<ChunkContent>, StorageError> {
        let conn = self.read_connection()?;
        let mut stmt = conn
            .prepare(
                "SELECT c.chunk_id, c.content, g.bm25_keywords FROM chunks c
                 JOIN chunk_groups g ON g.project_id = c.project_id AND g.epoch = c.epoch
                   AND g.segment_key = c.segment_key
                 WHERE c.project_id = ?1 AND c.epoch = ?2",
            )
            .map_err(|error| StorageError::query(error.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params![project_id, epoch], |row| {
                Ok(ChunkContent {
                    chunk_id: row.get(0)?,
                    content: row.get(1)?,
                    bm25_keywords: row.get(2)?,
                })
            })
            .map_err(|error| StorageError::query(error.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| StorageError::query(error.to_string()))
    }

    async fn chunks_stats(
        &self,
        project_id: i64,
        epoch: i64,
        channel: &str,
    ) -> Result<(i64, i64), StorageError> {
        let conn = self.read_connection()?;
        conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(truncated), 0) FROM chunks
             WHERE project_id = ?1 AND epoch = ?2 AND path = ?3",
            rusqlite::params![project_id, epoch, channel],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| StorageError::query(error.to_string()))
    }

    async fn chunks_max_entity_id(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Option<u64>, StorageError> {
        let conn = self.read_connection()?;
        ChunkRepository::max_entity_id_for_epoch(&conn, project_id, epoch)
    }

    async fn chunks_delete_by_file(
        &self,
        project_id: i64,
        path: &str,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| ChunkRepository::delete_by_file_path(tx, path, project_id))
    }

    async fn chunks_and_mappings_upsert(
        &self,
        chunks: &[ChunkRecord],
        mappings: &[EntityDetailMapping],
    ) -> Result<(usize, usize), StorageError> {
        if chunks.is_empty() && mappings.is_empty() {
            return Ok((0, 0));
        }
        self.with_transaction(|tx| {
            let mut chunk_count = 0usize;
            if !chunks.is_empty() {
                ChunkRepository::insert_batch(tx, chunks)?;
                chunk_count = chunks.len();
            }
            let mut mapping_count = 0usize;
            for mapping in mappings {
                EntityDetailMappingRepository::upsert(tx, mapping)?;
                mapping_count += 1;
            }
            Ok((chunk_count, mapping_count))
        })
    }

    async fn mappings_by_entity(
        &self,
        project_id: i64,
        entity_id: i64,
        epoch: i64,
    ) -> Result<Option<EntityDetailMapping>, StorageError> {
        let conn = self.read_connection()?;
        EntityDetailMappingRepository::get_by_entity_id_at_epoch(
            &conn, entity_id, project_id, epoch,
        )
    }

    async fn manifest_by_operation(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<Option<ProjectIndexManifest>, StorageError> {
        let conn = self.read_connection()?;
        ProjectIndexManifestRepository::get_building_by_operation(&conn, project_id, operation_id)
    }

    async fn manifest_building_max_epoch(
        &self,
        project_id: i64,
    ) -> Result<Option<i64>, StorageError> {
        let conn = self.read_connection()?;
        ProjectIndexManifestRepository::get_building_max_epoch(&conn, project_id)
    }

    async fn manifest_set_parent(
        &self,
        project_id: i64,
        operation_id: &str,
        parent_data_epoch: Option<i64>,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            ProjectIndexManifestRepository::set_parent_data_epoch(
                tx,
                project_id,
                operation_id,
                parent_data_epoch,
            )
        })
    }

    async fn manifest_has_incomplete(
        &self,
        project_id: i64,
        operation_type: &str,
    ) -> Result<bool, StorageError> {
        let conn = self.read_connection()?;
        conn.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM checkpoint
                 WHERE project_id = ?1 AND operation_type = ?2
                   AND status = 'in_progress'
             )",
            rusqlite::params![project_id, operation_type],
            |row| row.get::<_, i64>(0),
        )
        .map(|value| value != 0)
        .map_err(|error| StorageError::query(error.to_string()))
    }

    async fn overrides_upsert_batch(
        &self,
        project_id: i64,
        epoch: i64,
        entries: &[(String, OverrideDisposition)],
    ) -> Result<(), StorageError> {
        if entries.is_empty() {
            return Ok(());
        }
        self.with_transaction(|tx| {
            for (path, disposition) in entries {
                GenerationOverrideRepository::upsert(tx, project_id, epoch, path, *disposition)?;
            }
            Ok(())
        })
    }

    async fn overrides_clear(&self, project_id: i64, epoch: i64) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            GenerationOverrideRepository::clear_generation(tx, project_id, epoch)?;
            Ok(tx.changes().try_into().unwrap_or(0usize))
        })
    }

    async fn generation_copy_file(
        &self,
        project_id: i64,
        source_epoch: i64,
        target_epoch: i64,
        path: &str,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            let target_exists: Option<i64> = tx
                .query_row(
                    "SELECT id FROM files
                     WHERE project_id = ?1 AND epoch = ?2 AND path = ?3",
                    rusqlite::params![project_id, target_epoch, path],
                    |row| row.get(0),
                )
                .ok();
            if target_exists.is_some() {
                return Ok(0);
            }
            let source_file = tx
                .query_row(
                    "SELECT language, category, last_modified, created_at, content_hash, batch_id
                     FROM files
                     WHERE project_id = ?1 AND epoch = ?2 AND path = ?3",
                    rusqlite::params![project_id, source_epoch, path],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, u8>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, i64>(3)?,
                            row.get::<_, Option<String>>(4)?,
                            row.get::<_, i64>(5)?,
                        ))
                    },
                )
                .ok();
            let Some((language, category, last_modified, created_at, content_hash, batch_id)) =
                source_file
            else {
                return Ok(0);
            };
            tx.execute(
                "INSERT INTO files
                    (path, language, category, last_modified, created_at, project_id, content_hash, epoch, batch_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                rusqlite::params![
                    path,
                    language,
                    category,
                    last_modified,
                    created_at,
                    project_id,
                    content_hash,
                    target_epoch,
                    batch_id,
                ],
            )
            .map_err(|error| StorageError::insert("files", error.to_string()))?;
            let new_file_id = tx.last_insert_rowid();
            let entities = Self::load_entity_copies(tx, project_id, source_epoch, path)?;
            let entity_ids = Self::insert_entity_copies(tx, project_id, target_epoch, entities, |_| {
                Some(new_file_id)
            })?;
            Ok(entity_ids.len())
        })
    }

    async fn generation_materialize(
        &self,
        project_id: i64,
        source_epoch: i64,
        target_epoch: i64,
        excluded_paths: &[String],
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            Self::materialize_generation_in(
                tx,
                project_id,
                source_epoch,
                target_epoch,
                excluded_paths,
            )
        })
    }

    async fn generation_gc_plan(
        &self,
        project_id: i64,
        keep_active_generations: usize,
        stale_before: i64,
    ) -> Result<GenerationGcPlan, StorageError> {
        let conn = self.read_connection()?;
        ProjectIndexManifestRepository::generation_gc_plan(
            &conn,
            project_id,
            keep_active_generations,
            stale_before,
        )
    }

    async fn generation_gc_apply(
        &self,
        project_id: i64,
        plan: &GenerationGcPlan,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            ProjectIndexManifestRepository::apply_generation_gc(tx, project_id, plan)
        })
    }

    async fn candidate_begin(
        &self,
        project_id: i64,
        candidate_epoch: i64,
        operation_id: &str,
        parent_data_epoch: Option<i64>,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            ProjectIndexManifestRepository::begin_building(
                tx,
                project_id,
                candidate_epoch,
                operation_id,
                None,
            )
            .map(|_| ())?;
            ProjectIndexManifestRepository::set_parent_data_epoch(
                tx,
                project_id,
                operation_id,
                parent_data_epoch,
            )?;
            Self::clear_candidate_rows_in(tx, project_id, candidate_epoch)?;
            GenerationOverrideRepository::clear_generation(tx, project_id, candidate_epoch)?;
            ProjectIndexManifestRepository::mark_candidate_ready(tx, project_id, operation_id)
        })
    }

    async fn candidate_clear_epoch(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            let mut removed = Self::clear_candidate_rows_in(tx, project_id, epoch)?;
            GenerationOverrideRepository::clear_generation(tx, project_id, epoch)?;
            removed += usize::try_from(tx.changes()).unwrap_or(0);
            Ok(removed)
        })
    }

    async fn candidate_delete_file_rows(
        &self,
        project_id: i64,
        epoch: i64,
        paths: &[String],
    ) -> Result<usize, StorageError> {
        if paths.is_empty() {
            return Ok(0);
        }
        self.with_transaction(|tx| {
            let mut removed = 0usize;
            for path in paths {
                removed += tx
                    .execute(
                        "DELETE FROM chunks WHERE project_id = ?1 AND epoch = ?2 AND segment_key IN (SELECT segment_key FROM chunk_groups WHERE project_id = ?1 AND epoch = ?2 AND file_path = ?3)",
                        rusqlite::params![project_id, epoch, path],
                    )
                    .map_err(|error| StorageError::delete("chunks", error.to_string()))?;
                tx.execute(
                    "DELETE FROM chunk_groups WHERE project_id = ?1 AND epoch = ?2 AND file_path = ?3 AND NOT EXISTS (SELECT 1 FROM chunks c WHERE c.project_id = chunk_groups.project_id AND c.epoch = chunk_groups.epoch AND c.segment_key = chunk_groups.segment_key)",
                    rusqlite::params![project_id, epoch, path],
                )
                .map_err(|error| StorageError::delete("chunk_groups", error.to_string()))?;
                removed += tx
                    .execute(
                        "DELETE FROM entities WHERE project_id = ?1 AND epoch = ?2 AND file_id IN
                         (SELECT id FROM files WHERE path = ?3 AND project_id = ?1 AND epoch = ?2)",
                        rusqlite::params![project_id, epoch, path],
                    )
                    .map_err(|error| StorageError::delete("entities", error.to_string()))?;
            }
            Ok(removed)
        })
    }

    async fn candidate_prepare_channel(
        &self,
        project_id: i64,
        epoch: i64,
        paths: &[String],
        channel: &str,
    ) -> Result<(), StorageError> {
        if paths.is_empty() {
            return Ok(());
        }
        self.with_transaction(|tx| {
            for path in paths {
                tx.execute(
                    "DELETE FROM chunks WHERE project_id = ?1 AND epoch = ?2 AND path = ?4 AND segment_key IN (SELECT segment_key FROM chunk_groups WHERE project_id = ?1 AND epoch = ?2 AND file_path = ?3)",
                    rusqlite::params![project_id, epoch, path, channel],
                )
                .map_err(|error| StorageError::delete("chunks", error.to_string()))?;
                tx.execute(
                    "DELETE FROM chunk_groups WHERE project_id = ?1 AND epoch = ?2 AND file_path = ?3 AND NOT EXISTS (SELECT 1 FROM chunks c WHERE c.project_id = chunk_groups.project_id AND c.epoch = chunk_groups.epoch AND c.segment_key = chunk_groups.segment_key)",
                    rusqlite::params![project_id, epoch, path],
                )
                .map_err(|error| StorageError::delete("chunk_groups", error.to_string()))?;
                GenerationOverrideRepository::upsert(
                    tx,
                    project_id,
                    epoch,
                    path,
                    OverrideDisposition::Replaced,
                )?;
            }
            Ok(())
        })
    }

    async fn projection_load(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<Vec<IndexStateProjection>, StorageError> {
        let conn = self.read_connection()?;
        let mut stmt = conn
            .prepare(
                "SELECT project_id, operation_id, file_path, version, state_json, updated_at
                 FROM index_state_projection
                 WHERE project_id = ?1 AND operation_id = ?2",
            )
            .map_err(|error| StorageError::query(error.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params![project_id, operation_id], |row| {
                Ok(IndexStateProjection {
                    project_id: row.get(0)?,
                    operation_id: row.get(1)?,
                    file_path: row.get(2)?,
                    version: row.get(3)?,
                    state_json: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            })
            .map_err(|error| StorageError::query(error.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| StorageError::query(error.to_string()))
    }

    async fn projection_get(
        &self,
        project_id: i64,
        operation_id: &str,
        file_path: &str,
    ) -> Result<Option<IndexStateProjection>, StorageError> {
        let conn = self.read_connection()?;
        conn.query_row(
            "SELECT project_id, operation_id, file_path, version, state_json, updated_at
             FROM index_state_projection
             WHERE project_id = ?1 AND operation_id = ?2 AND file_path = ?3",
            rusqlite::params![project_id, operation_id, file_path],
            |row| {
                Ok(IndexStateProjection {
                    project_id: row.get(0)?,
                    operation_id: row.get(1)?,
                    file_path: row.get(2)?,
                    version: row.get(3)?,
                    state_json: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            },
        )
        .optional()
        .map_err(|error| StorageError::query(error.to_string()))
    }

    async fn projection_stats(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<(i64, i64), StorageError> {
        let conn = self.read_connection()?;
        conn.query_row(
            "SELECT COALESCE(MAX(version), 0), COUNT(*) FROM index_state_projection
             WHERE project_id = ?1 AND operation_id = ?2",
            rusqlite::params![project_id, operation_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| StorageError::query(error.to_string()))
    }

    async fn projection_upsert(&self, row: &IndexStateProjection) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "INSERT INTO index_state_projection
                    (project_id, operation_id, file_path, version, state_json, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(project_id, operation_id, file_path) DO UPDATE SET
                    version = excluded.version, state_json = excluded.state_json,
                    updated_at = excluded.updated_at
                 WHERE excluded.version >= index_state_projection.version",
                rusqlite::params![
                    row.project_id,
                    row.operation_id,
                    row.file_path,
                    row.version,
                    row.state_json,
                    row.updated_at,
                ],
            )
            .map_err(|error| StorageError::insert("index_state_projection", error.to_string()))?;
            Ok(())
        })
    }

    async fn projection_upsert_batch(
        &self,
        rows: &[IndexStateProjection],
    ) -> Result<(), StorageError> {
        if rows.is_empty() {
            return Ok(());
        }
        self.with_transaction(|tx| {
            for row in rows {
                tx.execute(
                    "INSERT INTO index_state_projection
                        (project_id, operation_id, file_path, version, state_json, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(project_id, operation_id, file_path) DO UPDATE SET
                        version = excluded.version, state_json = excluded.state_json,
                        updated_at = excluded.updated_at
                     WHERE excluded.version >= index_state_projection.version",
                    rusqlite::params![
                        row.project_id,
                        row.operation_id,
                        row.file_path,
                        row.version,
                        row.state_json,
                        row.updated_at,
                    ],
                )
                .map_err(|error| {
                    StorageError::insert("index_state_projection", error.to_string())
                })?;
            }
            Ok(())
        })
    }

    async fn projection_delete(
        &self,
        project_id: i64,
        operation_id: &str,
        file_path: &str,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "DELETE FROM index_state_projection
                 WHERE project_id = ?1 AND operation_id = ?2 AND file_path = ?3",
                rusqlite::params![project_id, operation_id, file_path],
            )
            .map_err(|error| StorageError::delete("index_state_projection", error.to_string()))
        })
    }

    async fn projection_delete_by_operation(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "DELETE FROM index_state_projection
                 WHERE project_id = ?1 AND operation_id = ?2",
                rusqlite::params![project_id, operation_id],
            )
            .map_err(|error| StorageError::delete("index_state_projection", error.to_string()))
        })
    }

    async fn projection_delete_by_project(&self, project_id: i64) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            tx.execute(
                "DELETE FROM index_state_projection WHERE project_id = ?1",
                rusqlite::params![project_id],
            )
            .map_err(|error| StorageError::delete("index_state_projection", error.to_string()))
        })
    }

    async fn checkpoint_active(
        &self,
        project_id: i64,
    ) -> Result<Option<CheckpointRecord>, StorageError> {
        let conn = self.read_connection()?;
        CheckpointRepository::get_active_checkpoint(&conn, project_id)
    }

    async fn checkpoint_set_active(
        &self,
        project_id: i64,
        operation_id: &str,
        priority: i32,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            CheckpointRepository::set_active_flag(tx, project_id, operation_id, priority)
        })
    }

    async fn checkpoint_clear_active(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            CheckpointRepository::clear_active_flag(tx, project_id, operation_id)?;
            Ok(usize::try_from(tx.changes()).unwrap_or(0))
        })
    }

    async fn checkpoint_heartbeat(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<(), StorageError> {
        let conn = self.write_connection()?;
        CheckpointRepository::update_heartbeat(&conn, project_id, operation_id)
    }

    async fn checkpoints_cleanup_stale(
        &self,
        project_id: i64,
        stale_threshold_secs: i64,
    ) -> Result<usize, StorageError> {
        let conn = self.write_connection()?;
        CheckpointRepository::cleanup_stale_active(&conn, project_id, stale_threshold_secs)
    }

    async fn checkpoints_delete_expired(
        &self,
        project_id: i64,
        ttl_seconds: u64,
    ) -> Result<usize, StorageError> {
        let conn = self.write_connection()?;
        CheckpointRepository::delete_expired_checkpoints(&conn, project_id, ttl_seconds)
    }

    async fn checkpoints_unfinished(
        &self,
        project_id: i64,
    ) -> Result<Vec<CheckpointRecord>, StorageError> {
        let conn = self.read_connection()?;
        CheckpointRepository::get_unfinished_operations(&conn, project_id)
    }

    async fn checkpoint_latest_incomplete(
        &self,
        project_id: i64,
        operation_type: &str,
        root_dir: &str,
    ) -> Result<Option<CheckpointRecord>, StorageError> {
        let conn = self.read_connection()?;
        CheckpointRepository::get_latest_incomplete_by_type(
            &conn,
            project_id,
            operation_type,
            root_dir,
        )
    }

    async fn checkpoint_set_batch_index(
        &self,
        project_id: i64,
        operation_id: &str,
        batch_index: u32,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            CheckpointRepository::update_current_batch_index(
                tx,
                project_id,
                operation_id,
                batch_index,
            )
        })
    }

    async fn checkpoint_batch_create(
        &self,
        project_id: i64,
        batch: &BatchCheckpointRecord,
    ) -> Result<(), StorageError> {
        self.with_transaction(|tx| {
            CheckpointRepository::insert_batch_checkpoint(tx, project_id, batch)?;
            Ok(())
        })
    }

    async fn checkpoint_batch_get(
        &self,
        project_id: i64,
        operation_id: &str,
        batch_index: u32,
    ) -> Result<Option<BatchCheckpointRecord>, StorageError> {
        let conn = self.read_connection()?;
        CheckpointRepository::get_batch_checkpoint(&conn, project_id, operation_id, batch_index)
    }

    async fn checkpoint_batch_files(
        &self,
        project_id: i64,
        operation_id: &str,
        batch_index: u32,
    ) -> Result<Vec<FileCheckpointRecord>, StorageError> {
        let conn = self.read_connection()?;
        CheckpointRepository::get_batch_files(&conn, project_id, operation_id, batch_index)
    }

    async fn checkpoint_failed_files(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<Vec<(String, String)>, StorageError> {
        let conn = self.read_connection()?;
        CheckpointRepository::get_failed_files(&conn, project_id, operation_id)
    }

    async fn checkpoint_batches_delete_by_operation(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<usize, StorageError> {
        let conn = self.write_connection()?;
        CheckpointRepository::delete_checkpoint_batches_by_operation_id(
            &conn,
            project_id,
            operation_id,
        )
    }

    async fn checkpoint_file_set_parsed_data(
        &self,
        project_id: i64,
        operation_id: &str,
        file_path: &str,
        data: &[u8],
    ) -> Result<bool, StorageError> {
        let conn = self.write_connection()?;
        let updated = conn
            .execute(
                "UPDATE checkpoint_file SET parsed_data = ?1
                 WHERE project_id = ?2 AND operation_id = ?3 AND file_path = ?4",
                rusqlite::params![data, project_id, operation_id, file_path],
            )
            .map_err(|e| StorageError::query(format!("checkpoint_file_set_parsed_data: {e}")))?;
        Ok(updated > 0)
    }

    async fn mappings_point_ids_by_file_epoch(
        &self,
        project_id: i64,
        epoch: i64,
        path: &str,
    ) -> Result<Vec<(i64, String)>, StorageError> {
        let conn = self.read_connection()?;
        let mut stmt = conn
            .prepare(
                "SELECT m.entity_id, m.qdrant_point_ids FROM entity_detail_mappings m
                 JOIN entities e ON e.id = m.entity_id
                 JOIN files f ON f.id = e.file_id
                 WHERE m.project_id = ?1 AND m.epoch = ?2 AND f.path = ?3
                 ORDER BY m.entity_id",
            )
            .map_err(|e| StorageError::query(format!("mappings_point_ids prepare: {e}")))?;
        stmt.query_map(rusqlite::params![project_id, epoch, path], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| StorageError::query(format!("mappings_point_ids query: {e}")))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| StorageError::query(format!("mappings_point_ids collect: {e}")))
    }

    async fn mappings_delete_by_file_id(
        &self,
        project_id: i64,
        file_id: i64,
    ) -> Result<usize, StorageError> {
        let conn = self.write_connection()?;
        conn.execute(
            "DELETE FROM entity_detail_mappings
             WHERE project_id = ?1 AND entity_id IN (SELECT id FROM entities WHERE file_id = ?2)",
            rusqlite::params![project_id, file_id],
        )
        .map_err(|e| StorageError::delete("entity_detail_mappings", e.to_string()))
    }

    async fn mappings_delete_by_entity_id(
        &self,
        project_id: i64,
        entity_id: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            EntityDetailMappingRepository::delete_by_entity_id(tx, entity_id, project_id)
        })
    }

    async fn file_checkpoints_clear_module_progress(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<usize, StorageError> {
        let conn = self.write_connection()?;
        CheckpointRepository::clear_module_progress(&conn, project_id, operation_id)
    }

    async fn work_units_insert_batch(
        &self,
        records: &[WorkUnitCheckpointRecord],
    ) -> Result<Vec<i64>, StorageError> {
        if records.is_empty() {
            return Ok(Vec::new());
        }
        self.with_transaction(|tx| {
            let mut ids = Vec::with_capacity(records.len());
            for record in records {
                ids.push(CheckpointRepository::insert_work_unit(tx, record)?);
            }
            Ok(ids)
        })
    }

    async fn work_units_delete_by_operation(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<usize, StorageError> {
        let conn = self.write_connection()?;
        CheckpointRepository::delete_work_units_by_operation_id(&conn, project_id, operation_id)
    }

    async fn snapshot_manifest_by_operation(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<Option<RelationSnapshotManifest>, StorageError> {
        let conn = self.read_connection()?;
        RelationSnapshotRepository::get_manifest_by_operation(&conn, project_id, operation_id)
    }

    async fn snapshot_activate(&self, project_id: i64, epoch: i64) -> Result<(), StorageError> {
        self.with_transaction(|tx| RelationSnapshotRepository::activate(tx, project_id, epoch))
    }

    async fn snapshot_retry_failed(&self, project_id: i64, epoch: i64) -> Result<(), StorageError> {
        self.with_transaction(|tx| RelationSnapshotRepository::retry_failed(tx, project_id, epoch))
    }

    async fn snapshot_collect_garbage(
        &self,
        project_id: i64,
        stale_before: i64,
    ) -> Result<usize, StorageError> {
        self.with_transaction(|tx| {
            RelationSnapshotRepository::collect_garbage(tx, project_id, stale_before)
        })
    }

    async fn snapshot_entities_count(
        &self,
        project_id: i64,
        relation_epoch: i64,
    ) -> Result<i64, StorageError> {
        let conn = self.read_connection()?;
        conn.query_row(
            "SELECT COUNT(*) FROM relation_snapshot_entities
             WHERE project_id = ?1 AND relation_epoch = ?2",
            rusqlite::params![project_id, relation_epoch],
            |row| row.get(0),
        )
        .map_err(|error| StorageError::query(error.to_string()))
    }
}

/// One entity row staged for cross-generation copying.
struct EntityCopyRow {
    old_id: i64,
    old_file_id: i64,
    name: String,
    kind: String,
    signature: Option<String>,
    span_start_row: Option<i64>,
    span_end_row: Option<i64>,
    span_start_column: Option<i64>,
    span_end_column: Option<i64>,
    span_start_byte: Option<i64>,
    span_end_byte: Option<i64>,
    scoped_name: Option<String>,
    depth: Option<i64>,
    old_parent_id: Option<i64>,
    metadata: Option<String>,
    parameters_json: Option<String>,
    return_type: Option<String>,
    doc_comment: Option<String>,
    modifiers_json: Option<String>,
    batch_id: i64,
}

impl EntityCopyRow {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            old_id: row.get(0)?,
            name: row.get(1)?,
            kind: row.get(2)?,
            old_file_id: row.get(3)?,
            signature: row.get(4)?,
            span_start_row: row.get(5)?,
            span_end_row: row.get(6)?,
            span_start_column: row.get(7)?,
            span_end_column: row.get(8)?,
            span_start_byte: row.get(9)?,
            span_end_byte: row.get(10)?,
            scoped_name: row.get(11)?,
            depth: row.get(12)?,
            old_parent_id: row.get(13)?,
            metadata: row.get(14)?,
            parameters_json: row.get(15)?,
            return_type: row.get(16)?,
            doc_comment: row.get(17)?,
            modifiers_json: row.get(18)?,
            batch_id: row.get(19)?,
        })
    }
}

impl SqliteClient {
    /// Delete every snapshot row of one epoch inside an existing transaction.
    ///
    /// Shared by the contract delete and the epoch recycle so both stay in
    /// one atomic unit.
    fn snapshot_delete_epoch_in(
        tx: &rusqlite::Transaction<'_>,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        let mut removed = 0usize;
        for table in [
            "relation_snapshot_dependencies",
            "relation_snapshot_exports",
            "relation_snapshot_relations",
            "relation_snapshot_entities",
            "relation_snapshot_files",
        ] {
            removed += tx
                .execute(
                    &format!("DELETE FROM {table} WHERE project_id = ?1 AND relation_epoch = ?2"),
                    rusqlite::params![project_id, epoch],
                )
                .map_err(|error| StorageError::delete(table, error.to_string()))?;
        }
        // Deltas keyed by base or delta epoch must go before the manifest row.
        removed += tx
            .execute(
                "DELETE FROM relation_snapshot_deltas WHERE project_id = ?1 AND \
                 (base_epoch = ?2 OR delta_epoch = ?2)",
                rusqlite::params![project_id, epoch],
            )
            .map_err(|error| StorageError::delete("relation_snapshot_deltas", error.to_string()))?;
        removed += tx
            .execute(
                "DELETE FROM relation_snapshot_manifest WHERE project_id = ?1 AND relation_epoch = ?2",
                rusqlite::params![project_id, epoch],
            )
            .map_err(|error| {
                StorageError::delete("relation_snapshot_manifest", error.to_string())
            })?;
        Ok(removed)
    }

    /// Load `(path, content_hash)` rows of one epoch into the view map.
    ///
    /// Rows without a stored hash record a `None` entry: the path stays
    /// visible while carrying no hash for comparison.
    fn load_file_hashes(
        conn: &rusqlite::Connection,
        project_id: i64,
        epoch: i64,
        stored: &mut std::collections::HashMap<String, Option<String>>,
    ) -> Result<(), StorageError> {
        let mut offset = 0i64;
        loop {
            let page = FileRepository::get_by_project_and_epoch_paged(
                conn, project_id, epoch, 1000, offset,
            )?;
            if page.is_empty() {
                break;
            }
            offset += page.len() as i64;
            for file in page {
                stored.insert(file.path, file.content_hash);
            }
        }
        Ok(())
    }

    /// Drop every candidate-generation row from the data tables.
    fn clear_candidate_rows_in(
        tx: &rusqlite::Transaction<'_>,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        let mut removed = 0usize;
        for (table, sql) in [
            (
                "entity_detail_mappings",
                "DELETE FROM entity_detail_mappings WHERE project_id = ?1 AND epoch = ?2",
            ),
            (
                "chunks",
                "DELETE FROM chunks WHERE project_id = ?1 AND epoch = ?2",
            ),
            (
                "chunk_groups",
                "DELETE FROM chunk_groups WHERE project_id = ?1 AND epoch = ?2",
            ),
            (
                "entities",
                "DELETE FROM entities WHERE project_id = ?1 AND epoch = ?2",
            ),
            (
                "files",
                "DELETE FROM files WHERE project_id = ?1 AND epoch = ?2",
            ),
        ] {
            let deleted = tx
                .execute(sql, rusqlite::params![project_id, epoch])
                .map_err(|error| {
                    StorageError::delete(
                        table,
                        format!("failed to clear candidate generation: {error}"),
                    )
                })?;
            // Group rows are storage-internal; the reported removal count
            // stays defined over the data tables.
            if table != "chunk_groups" {
                removed += deleted;
            }
        }
        Ok(removed)
    }

    /// One staged entity row for cross-generation copying.
    #[allow(clippy::too_many_arguments)]
    fn load_entity_copies(
        tx: &rusqlite::Transaction<'_>,
        project_id: i64,
        source_epoch: i64,
        path: &str,
    ) -> Result<Vec<EntityCopyRow>, StorageError> {
        let mut statement = tx
            .prepare(
                "SELECT e.id, e.name, e.kind, e.file_id, e.signature,
                        e.span_start_row, e.span_end_row, e.span_start_column,
                        e.span_end_column, e.span_start_byte, e.span_end_byte,
                        e.scoped_name, e.depth, e.parent_id, e.metadata,
                        e.parameters_json, e.return_type, e.doc_comment,
                        e.modifiers_json, e.batch_id
                 FROM entities e
                 JOIN files f ON f.id = e.file_id
                 WHERE e.project_id = ?1 AND e.epoch = ?2 AND f.path = ?3
                    AND f.epoch = ?2 AND f.project_id = e.project_id",
            )
            .map_err(|error| StorageError::query(error.to_string()))?;
        let rows = statement
            .query_map(rusqlite::params![project_id, source_epoch, path], |row| {
                EntityCopyRow::from_row(row)
            })
            .map_err(|error| StorageError::query(error.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| StorageError::query(error.to_string()))
    }

    /// Copy staged entity rows into `target_epoch`, remapping parents.
    fn insert_entity_copies(
        tx: &rusqlite::Transaction<'_>,
        project_id: i64,
        target_epoch: i64,
        entities: Vec<EntityCopyRow>,
        target_file_id: impl Fn(i64) -> Option<i64>,
    ) -> Result<std::collections::HashMap<i64, i64>, StorageError> {
        let mut entity_ids = std::collections::HashMap::new();
        let mut parent_updates = Vec::new();
        for entity in entities {
            let Some(new_file_id) = target_file_id(entity.old_file_id) else {
                continue;
            };
            tx.execute(
                "INSERT INTO entities
                    (name, kind, file_id, signature, span_start_row, span_end_row,
                     span_start_column, span_end_column, span_start_byte, span_end_byte,
                     scoped_name, depth, parent_id, metadata, parameters_json, return_type,
                     doc_comment, modifiers_json, project_id, epoch, batch_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, NULL,
                         ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
                rusqlite::params![
                    entity.name,
                    entity.kind,
                    new_file_id,
                    entity.signature,
                    entity.span_start_row,
                    entity.span_end_row,
                    entity.span_start_column,
                    entity.span_end_column,
                    entity.span_start_byte,
                    entity.span_end_byte,
                    entity.scoped_name,
                    entity.depth,
                    entity.metadata,
                    entity.parameters_json,
                    entity.return_type,
                    entity.doc_comment,
                    entity.modifiers_json,
                    project_id,
                    target_epoch,
                    entity.batch_id,
                ],
            )
            .map_err(|error| StorageError::insert("entities", error.to_string()))?;
            let new_id = tx.last_insert_rowid();
            entity_ids.insert(entity.old_id, new_id);
            parent_updates.push((new_id, entity.old_parent_id));
        }
        for (new_id, old_parent_id) in parent_updates {
            if let Some(old_parent_id) = old_parent_id
                && let Some(parent_new_id) = entity_ids.get(&old_parent_id)
            {
                tx.execute(
                    "UPDATE entities SET parent_id = ?1 WHERE id = ?2",
                    rusqlite::params![parent_new_id, new_id],
                )
                .map_err(|error| StorageError::update("entities", error.to_string()))?;
            }
        }
        Ok(entity_ids)
    }

    /// Materialize an inherited generation into a full one (compaction).
    ///
    /// Copies every non-overridden source row into the target, merging with
    /// rows the target already owns. Crash-retry safe: target rows of the
    /// copied source paths are dropped first inside the same transaction.
    fn materialize_generation_in(
        tx: &rusqlite::Transaction<'_>,
        project_id: i64,
        source_epoch: i64,
        target_epoch: i64,
        excluded_paths: &[String],
    ) -> Result<(), StorageError> {
        let exclusion_sql = if excluded_paths.is_empty() {
            String::new()
        } else {
            let placeholders = excluded_paths
                .iter()
                .map(|_| "?")
                .collect::<Vec<_>>()
                .join(",");
            format!(" AND path NOT IN ({placeholders})")
        };
        let source_paths: Vec<String> = {
            let sql = format!(
                "SELECT path FROM files
                 WHERE project_id = ?1 AND epoch = ?2{exclusion_sql}"
            );
            let mut statement = tx
                .prepare(&sql)
                .map_err(|error| StorageError::query(error.to_string()))?;
            let mut params: Vec<&dyn rusqlite::ToSql> = vec![&project_id, &source_epoch];
            for path in excluded_paths {
                params.push(path);
            }
            let rows = statement
                .query_map(params.as_slice(), |row| row.get::<_, String>(0))
                .map_err(|error| StorageError::query(error.to_string()))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| StorageError::query(error.to_string()))?
        };
        Self::clear_target_rows_for_paths_in(tx, project_id, target_epoch, &source_paths)?;
        let files_sql = format!(
            "SELECT id, path, language, category, last_modified, created_at, content_hash, batch_id
             FROM files WHERE project_id = ?1 AND epoch = ?2{exclusion_sql}"
        );
        let files = {
            let mut statement = tx
                .prepare(&files_sql)
                .map_err(|error| StorageError::query(error.to_string()))?;
            let mut params: Vec<&dyn rusqlite::ToSql> = vec![&project_id, &source_epoch];
            for path in excluded_paths {
                params.push(path);
            }
            let rows = statement
                .query_map(params.as_slice(), |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, u8>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, i64>(7)?,
                    ))
                })
                .map_err(|error| StorageError::query(error.to_string()))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| StorageError::query(error.to_string()))?
        };
        let mut file_ids = std::collections::HashMap::new();
        for (old_id, path, language, category, last_modified, created_at, hash, batch_id) in files {
            tx.execute(
                "INSERT INTO files
                    (path, language, category, last_modified, created_at, project_id, content_hash, epoch, batch_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                rusqlite::params![
                    path,
                    language,
                    category,
                    last_modified,
                    created_at,
                    project_id,
                    hash,
                    target_epoch,
                    batch_id,
                ],
            )
            .map_err(|error| StorageError::insert("files", error.to_string()))?;
            file_ids.insert(old_id, tx.last_insert_rowid());
        }
        let entities = {
            let mut statement = tx
                .prepare(
                    "SELECT e.id, e.name, e.kind, e.file_id, e.signature,
                            e.span_start_row, e.span_end_row, e.span_start_column,
                            e.span_end_column, e.span_start_byte, e.span_end_byte,
                            e.scoped_name, e.depth, e.parent_id, e.metadata,
                            e.parameters_json, e.return_type, e.doc_comment,
                            e.modifiers_json, e.batch_id
                     FROM entities e
                     WHERE e.project_id = ?1 AND e.epoch = ?2",
                )
                .map_err(|error| StorageError::query(error.to_string()))?;
            let rows = statement
                .query_map(rusqlite::params![project_id, source_epoch], |row| {
                    EntityCopyRow::from_row(row)
                })
                .map_err(|error| StorageError::query(error.to_string()))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| StorageError::query(error.to_string()))?
        };
        let entity_ids =
            Self::insert_entity_copies(tx, project_id, target_epoch, entities, |old_file_id| {
                file_ids.get(&old_file_id).copied()
            })?;
        let mappings = {
            let mut statement = tx
                .prepare(
                    "SELECT entity_id, qdrant_point_ids, bm25_doc_ids, chunk_count,
                            created_at, updated_at
                     FROM entity_detail_mappings
                     WHERE project_id = ?1 AND epoch = ?2",
                )
                .map_err(|error| StorageError::query(error.to_string()))?;
            let rows = statement
                .query_map(rusqlite::params![project_id, source_epoch], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                })
                .map_err(|error| StorageError::query(error.to_string()))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| StorageError::query(error.to_string()))?
        };
        for (old_entity_id, qdrant_point_ids, bm25_doc_ids, chunk_count, created_at, updated_at) in
            mappings
        {
            let Some(new_entity_id) = entity_ids.get(&old_entity_id) else {
                continue;
            };
            tx.execute(
                "INSERT INTO entity_detail_mappings
                    (entity_id, project_id, epoch, qdrant_point_ids, bm25_doc_ids,
                     chunk_count, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    new_entity_id,
                    project_id,
                    target_epoch,
                    Self::replace_epoch_in_id_list(&qdrant_point_ids, source_epoch, target_epoch),
                    Self::replace_epoch_in_id_list(&bm25_doc_ids, source_epoch, target_epoch),
                    chunk_count,
                    created_at,
                    updated_at,
                ],
            )
            .map_err(|error| StorageError::insert("entity_detail_mappings", error.to_string()))?;
        }
        let groups_exclusion_sql = if excluded_paths.is_empty() {
            " AND epoch = ?3".to_string()
        } else {
            let placeholders = excluded_paths
                .iter()
                .map(|_| "?")
                .collect::<Vec<_>>()
                .join(",");
            format!(" AND epoch = ?3 AND file_path NOT IN ({placeholders})")
        };
        let mut params: Vec<&dyn rusqlite::ToSql> = vec![&project_id, &target_epoch, &source_epoch];
        for path in excluded_paths {
            params.push(path);
        }
        // Group rows clone first so cloned chunk rows join them in the
        // target epoch; keywords ride along on the group row.
        let groups_sql = format!(
            "INSERT INTO chunk_groups
                (project_id, epoch, segment_key, file_path, segment_id,
                 entity_ids, entity_names, entity_kinds, group_title, chunk_type,
                 bm25_keywords)
             SELECT project_id, ?2, segment_key, file_path, segment_id,
                    entity_ids, entity_names, entity_kinds, group_title, chunk_type,
                    bm25_keywords
             FROM chunk_groups WHERE project_id = ?1{groups_exclusion_sql}"
        );
        tx.execute(&groups_sql, params.as_slice())
            .map_err(|error| StorageError::insert("chunk_groups", error.to_string()))?;
        let placeholders = if excluded_paths.is_empty() {
            String::new()
        } else {
            let marks = excluded_paths
                .iter()
                .map(|_| "?")
                .collect::<Vec<_>>()
                .join(",");
            format!(" AND g.file_path NOT IN ({marks})")
        };
        let chunks_sql = format!(
            "INSERT INTO chunks
                (chunk_id, segment_key, content, start_line, end_line,
                 test_status, test_source, created_at, updated_at,
                 project_id, epoch, batch_id, path, truncated)
             SELECT c.chunk_id, c.segment_key, c.content, c.start_line, c.end_line,
                    c.test_status, c.test_source, c.created_at, c.updated_at,
                    c.project_id, ?2, c.batch_id, c.path, c.truncated
             FROM chunks c
             JOIN chunk_groups g ON g.project_id = c.project_id AND g.epoch = c.epoch
               AND g.segment_key = c.segment_key
             WHERE c.project_id = ?1 AND c.epoch = ?3{placeholders}"
        );
        tx.execute(&chunks_sql, params.as_slice())
            .map_err(|error| StorageError::insert("chunks", error.to_string()))?;
        Ok(())
    }

    /// Delete the target-generation rows of an explicit path set.
    fn clear_target_rows_for_paths_in(
        tx: &rusqlite::Transaction<'_>,
        project_id: i64,
        target_epoch: i64,
        paths: &[String],
    ) -> Result<(), StorageError> {
        if paths.is_empty() {
            return Ok(());
        }
        let placeholders = paths.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let scope = format!(" AND path IN ({placeholders})");
        let chunk_scope = format!(
            " AND segment_key IN (SELECT segment_key FROM chunk_groups WHERE project_id = ?1 AND epoch = ?2 AND file_path IN ({placeholders}))"
        );
        for (table, sql) in [
            (
                "entity_detail_mappings",
                format!(
                    "DELETE FROM entity_detail_mappings WHERE project_id = ?1 AND epoch = ?2 AND entity_id IN
                     (SELECT id FROM entities WHERE project_id = ?1 AND epoch = ?2 AND file_id IN
                     (SELECT id FROM files WHERE project_id = ?1 AND epoch = ?2{scope}))"
                ),
            ),
            (
                "chunks",
                format!("DELETE FROM chunks WHERE project_id = ?1 AND epoch = ?2{chunk_scope}"),
            ),
            (
                "entities",
                format!(
                    "DELETE FROM entities WHERE project_id = ?1 AND epoch = ?2 AND file_id IN
                     (SELECT id FROM files WHERE project_id = ?1 AND epoch = ?2{scope})"
                ),
            ),
            (
                "files",
                format!("DELETE FROM files WHERE project_id = ?1 AND epoch = ?2{scope}"),
            ),
        ] {
            let mut params: Vec<&dyn rusqlite::ToSql> = vec![&project_id, &target_epoch];
            for path in paths {
                params.push(path);
            }
            tx.execute(&sql, params.as_slice()).map_err(|error| {
                StorageError::delete(
                    table,
                    format!("failed to clear materialization residue: {error}"),
                )
            })?;
        }
        let mut params: Vec<&dyn rusqlite::ToSql> = vec![&project_id, &target_epoch];
        for path in paths {
            params.push(path);
        }
        tx.execute(
            &format!(
                "DELETE FROM chunk_groups WHERE project_id = ?1 AND epoch = ?2 AND file_path IN ({placeholders}) \
                 AND NOT EXISTS (SELECT 1 FROM chunks c WHERE c.project_id = chunk_groups.project_id \
                     AND c.epoch = chunk_groups.epoch AND c.segment_key = chunk_groups.segment_key)"
            ),
            params.as_slice(),
        )
        .map_err(|error| StorageError::delete("chunk_groups", error.to_string()))?;
        Ok(())
    }

    /// Replace the epoch field in a JSON array of `{prefix}::{epoch}::{suffix}` ids.
    fn replace_epoch_in_id_list(list: &str, old_epoch: i64, new_epoch: i64) -> String {
        cce_storage_common::ids::replace_epoch_in_id_list(list, old_epoch, new_epoch)
    }
}

/// File-hash cache view port.
///
/// Exposes the generation-scoped hash view without leaking the underlying
/// three-table join used by the local implementation.
pub trait FileHashCachePort: Send + Sync + 'static {
    /// Resolve the active epoch for a project.
    fn active_epoch(&self) -> Result<Option<i64>, StorageError>;
}

impl FileHashCachePort for crate::cache::FileHashCache {
    fn active_epoch(&self) -> Result<Option<i64>, StorageError> {
        crate::cache::FileHashCache::active_epoch(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_client_satisfies_relation_contract() {
        assert_metadata_storage::<SqliteClient>();
        let client = SqliteClient::in_memory().expect("in-memory client");
        assert_eq!(MetadataStorage::backend_name(&client), "local");
        assert!(MetadataStorage::is_per_project_db(&client));
    }

    #[test]
    fn backend_combination_presets_hold() {
        use cce_config::global::DatabaseConfig;
        let local = DatabaseConfig::default();
        assert!(local.validate_backend_combination().is_ok());
        assert!(local.is_local_metadata());
        assert!(local.is_local_fulltext());
        // A remote relation branch without parameters is rejected.
        let remote = DatabaseConfig {
            metadata_backend: cce_config::modules::MetadataBackend::Remote,
            ..DatabaseConfig::default()
        };
        assert!(remote.validate_backend_combination().is_err());
        // Remote metadata with local fulltext is an official preset; the
        // full-remote combination needs the advanced switch.
        let mut preset = DatabaseConfig {
            vector_backend: cce_config::modules::VectorBackend::Qdrant,
            metadata_backend: cce_config::modules::MetadataBackend::Remote,
            fulltext_backend: cce_config::modules::FulltextBackend::Remote,
            metadata_remote: cce_config::modules::MetadataRemoteConfig {
                url: Some("postgres://localhost:5432/cce".to_string()),
                ..Default::default()
            },
            fulltext_remote: cce_config::modules::FulltextRemoteConfig {
                url: Some("http://localhost:9200".to_string()),
                index_name: Some("code_index".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(preset.validate_backend_combination().is_err());
        preset.allow_nonstandard_backends = true;
        assert!(preset.validate_backend_combination().is_ok());
        // Remote metadata with local fulltext validates without the switch.
        let remote_metadata = DatabaseConfig {
            metadata_backend: cce_config::modules::MetadataBackend::Remote,
            metadata_remote: cce_config::modules::MetadataRemoteConfig {
                url: Some("postgres://localhost:5432/cce".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(remote_metadata.validate_backend_combination().is_ok());
        let partial = DatabaseConfig {
            fulltext_backend: cce_config::modules::FulltextBackend::Remote,
            fulltext_remote: cce_config::modules::FulltextRemoteConfig {
                url: Some("http://localhost:9200".to_string()),
                index_name: Some("code_index".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(partial.validate_backend_combination().is_ok());
    }

    #[tokio::test]
    async fn named_operations_round_trip_on_local_branch() {
        let client = SqliteClient::in_memory().expect("in-memory client");
        MetadataStorage::ensure_project(&client, 1, "/repo")
            .await
            .expect("ensure project");
        assert!(
            MetadataStorage::project_record(&client, 1)
                .await
                .expect("read project")
                .is_some()
        );
        MetadataStorage::project_meta_set_int(&client, 1, "sample_key", 3)
            .await
            .expect("set meta");
        assert_eq!(
            MetadataStorage::project_meta_get_int(&client, 1, "sample_key")
                .await
                .expect("get meta"),
            3
        );

        let manifest = MetadataStorage::manifest_begin_building(&client, 1, 3, "op-1", None)
            .await
            .expect("begin building");
        assert_eq!(manifest.data_epoch, 3);
        MetadataStorage::manifest_mark_candidate_ready(&client, 1, "op-1")
            .await
            .expect("mark ready");
        let active = MetadataStorage::manifest_activate(&client, 1, 3, 0, "op-1", None)
            .await
            .expect("activate");
        assert_eq!(active.state, ProjectIndexManifestState::Active);
        assert!(
            MetadataStorage::manifest_active(&client, 1)
                .await
                .expect("active")
                .is_some()
        );

        MetadataStorage::overrides_replace(
            &client,
            1,
            3,
            &[GenerationOverride {
                file_path: "a.rs".to_string(),
                disposition: OverrideDisposition::Replaced,
            }],
        )
        .await
        .expect("replace overrides");
        let overrides = MetadataStorage::overrides_for_generation(&client, 1, 3)
            .await
            .expect("list overrides");
        assert_eq!(overrides.len(), 1);

        let file = FileRecord {
            id: 0,
            path: "a.rs".to_string(),
            language: "rust".to_string(),
            category: 4,
            last_modified: 1,
            created_at: 1,
            project_id: 1,
            content_hash: Some("hash".to_string()),
        };
        assert_eq!(
            MetadataStorage::files_upsert(&client, 1, 3, &[file])
                .await
                .expect("upsert files"),
            1
        );
        assert_eq!(
            MetadataStorage::files_upsert(
                &client,
                1,
                3,
                &[FileRecord {
                    id: 0,
                    path: "a.rs".to_string(),
                    language: "rust".to_string(),
                    category: 4,
                    last_modified: 2,
                    created_at: 1,
                    project_id: 1,
                    content_hash: Some("hash2".to_string()),
                }]
            )
            .await
            .expect("replay is idempotent"),
            1
        );

        let chunk = ChunkRecord {
            chunk_id: "c1".to_string(),
            file_path: "a.rs".to_string(),
            content: "fn a() {}".to_string(),
            start_line: 1,
            end_line: 1,
            entity_ids: "[]".to_string(),
            entity_names: "[]".to_string(),
            entity_kinds: "[]".to_string(),
            group_title: String::new(),
            chunk_type: "code".to_string(),
            test_status: 0,
            test_source: 0,
            created_at: 1,
            updated_at: 1,
            project_id: Some(1),
            epoch: 3,
            batch_id: 0,
            path: "emb".to_string(),
            bm25_keywords: String::new(),
            segment_id: String::new(),
            truncated: 0,
        };
        assert_eq!(
            MetadataStorage::chunks_upsert(&client, &[chunk])
                .await
                .expect("upsert chunks"),
            1
        );
        assert_eq!(
            MetadataStorage::chunks_count(&client, 1, 3)
                .await
                .expect("count"),
            1
        );
        let readback = MetadataStorage::chunks_by_ids(&client, 1, &["c1".to_string()], &[3])
            .await
            .expect("readback");
        assert_eq!(readback.len(), 1);
        assert_eq!(readback[0].content, "fn a() {}");

        MetadataStorage::admission_record_admitted(&client, "fp", &[1], None, 10)
            .await
            .expect("admit");
        assert!(
            MetadataStorage::admission_get(&client, "fp")
                .await
                .expect("get audit")
                .is_some()
        );

        let removed = MetadataStorage::manifest_recycle_epoch(&client, 1, 3)
            .await
            .expect("recycle");
        assert!(removed > 0);
        assert_eq!(
            MetadataStorage::chunks_count(&client, 1, 3)
                .await
                .expect("count"),
            0
        );
    }

    /// The prepared-statement batch upserts must behave exactly like the
    /// row-by-row form they replaced: empty input writes nothing, a batch
    /// writes every row once, and a conflicting replay updates the row in
    /// place instead of duplicating it.
    #[tokio::test]
    async fn batch_upserts_handle_empty_input_and_conflicts() {
        use crate::repo::{EntityRepository, FileRepository};

        let client = SqliteClient::in_memory().expect("in-memory client");
        MetadataStorage::ensure_project(&client, 1, "/repo")
            .await
            .expect("ensure project");

        // Empty input: zero count, no rows, no error.
        assert_eq!(
            MetadataStorage::files_upsert(&client, 1, 3, &[])
                .await
                .expect("empty files batch"),
            0
        );
        assert_eq!(
            MetadataStorage::entities_upsert(&client, &[])
                .await
                .expect("empty entities batch"),
            0
        );
        assert_eq!(
            MetadataStorage::chunks_upsert(&client, &[])
                .await
                .expect("empty chunks batch"),
            0
        );

        let file_v1 = FileRecord {
            id: 0,
            path: "a.rs".to_string(),
            language: "rust".to_string(),
            category: 4,
            last_modified: 1,
            created_at: 1,
            project_id: 1,
            content_hash: Some("hash-1".to_string()),
        };
        assert_eq!(
            MetadataStorage::files_upsert(&client, 1, 3, std::slice::from_ref(&file_v1))
                .await
                .expect("insert file"),
            1
        );
        // Conflict replay with changed payload: one row, updated content.
        let file_v2 = FileRecord {
            language: "rust-2024".to_string(),
            content_hash: Some("hash-2".to_string()),
            ..file_v1.clone()
        };
        assert_eq!(
            MetadataStorage::files_upsert(&client, 1, 3, &[file_v2])
                .await
                .expect("update file"),
            1
        );

        // Read connections are scoped per read: the in-memory client cannot
        // serve a write while a read connection is held.
        let stored_file = {
            let conn = client.read_connection().expect("read connection");
            let stored = FileRepository::get_by_path_and_project_at_epoch(&conn, "a.rs", 1, 3)
                .expect("file read")
                .expect("file row present");
            assert_eq!(stored.language, "rust-2024");
            assert_eq!(stored.content_hash.as_deref(), Some("hash-2"));
            stored
        };

        let entity_v1 = EntityRecord {
            id: 0,
            name: "fn_a".to_string(),
            kind: "function".to_string(),
            file_id: stored_file.id,
            signature: Some("fn a() {}".to_string()),
            span_start_row: Some(0),
            span_end_row: Some(1),
            span_start_column: Some(0),
            span_end_column: Some(0),
            span_start_byte: Some(0),
            span_end_byte: Some(1),
            scoped_name: Some("fn_a".to_string()),
            overload_discriminator: String::new(),
            depth: Some(0),
            parent_id: None,
            metadata: None,
            parameters_json: None,
            return_type: None,
            doc_comment: None,
            modifiers_json: None,
            project_id: 1,
            epoch: 3,
            batch_id: 0,
            rank: 0.0,
        };
        assert_eq!(
            MetadataStorage::entities_upsert(&client, std::slice::from_ref(&entity_v1))
                .await
                .expect("insert entity"),
            1
        );
        // Same natural key (project, epoch, file, scoped_name, kind,
        // discriminator) with a changed payload updates in place.
        let entity_v2 = EntityRecord {
            signature: Some("fn a(x: u32) {}".to_string()),
            ..entity_v1.clone()
        };
        assert_eq!(
            MetadataStorage::entities_upsert(&client, &[entity_v2])
                .await
                .expect("update entity"),
            1
        );
        assert_eq!(
            MetadataStorage::entities_count(&client, 1, 3)
                .await
                .expect("entity count"),
            1,
            "a conflicting replay must not duplicate the row"
        );
        let stored_entities = {
            let conn = client.read_connection().expect("read connection");
            EntityRepository::get_by_project_and_epoch_with_file_path(&conn, 1, 3)
                .expect("entity read")
        };
        assert_eq!(stored_entities.len(), 1);
        assert_eq!(stored_entities[0].1, "a.rs");
        assert_eq!(
            stored_entities[0].0.signature.as_deref(),
            Some("fn a(x: u32) {}")
        );

        let chunk_v1 = ChunkRecord {
            chunk_id: "c1".to_string(),
            file_path: "a.rs".to_string(),
            content: "fn a() {}".to_string(),
            start_line: 1,
            end_line: 1,
            entity_ids: "[]".to_string(),
            entity_names: "[]".to_string(),
            entity_kinds: "[]".to_string(),
            group_title: String::new(),
            chunk_type: "code".to_string(),
            test_status: 0,
            test_source: 0,
            created_at: 1,
            updated_at: 1,
            project_id: Some(1),
            epoch: 3,
            batch_id: 0,
            path: "emb".to_string(),
            bm25_keywords: String::new(),
            segment_id: String::new(),
            truncated: 0,
        };
        assert_eq!(
            MetadataStorage::chunks_upsert(&client, std::slice::from_ref(&chunk_v1))
                .await
                .expect("insert chunk"),
            1
        );
        let chunk_v2 = ChunkRecord {
            content: "fn a(x: u32) {}".to_string(),
            ..chunk_v1.clone()
        };
        assert_eq!(
            MetadataStorage::chunks_upsert(&client, &[chunk_v2])
                .await
                .expect("update chunk"),
            1
        );
        assert_eq!(
            MetadataStorage::chunks_count(&client, 1, 3)
                .await
                .expect("chunk count"),
            1,
            "a conflicting replay must not duplicate the row"
        );
        let readback = MetadataStorage::chunks_by_ids(&client, 1, &["c1".to_string()], &[3])
            .await
            .expect("readback");
        assert_eq!(readback.len(), 1);
        assert_eq!(readback[0].content, "fn a(x: u32) {}");
    }
    fn entity_batch_record(name: &str, epoch: i64) -> EntityRecord {
        EntityRecord {
            id: 0,
            name: name.to_string(),
            kind: "function".to_string(),
            file_id: 0,
            signature: None,
            span_start_row: None,
            span_end_row: None,
            span_start_column: None,
            span_end_column: None,
            span_start_byte: None,
            span_end_byte: None,
            scoped_name: Some(name.to_string()),
            overload_discriminator: String::new(),
            depth: None,
            parent_id: None,
            metadata: None,
            parameters_json: None,
            return_type: None,
            doc_comment: None,
            modifiers_json: None,
            project_id: 1,
            epoch,
            batch_id: 7,
            rank: 0.0,
        }
    }

    fn entity_batch_file(path: &str, name: &str, epoch: i64) -> EntityFileWrite {
        EntityFileWrite {
            file: FileEnsureEntry {
                path: path.to_string(),
                language: "rust".to_string(),
                category: 1,
                last_modified: 1,
            },
            entities: vec![entity_batch_record(name, epoch)],
            parent_indices: vec![None],
        }
    }

    #[tokio::test]
    async fn entity_rows_can_be_read_by_file_paths_only() {
        let client = SqliteClient::in_memory().expect("in-memory client");
        MetadataStorage::ensure_project(&client, 1, "/tmp/paths")
            .await
            .expect("project");
        let epoch = 19;
        let files = vec![
            entity_batch_file("a.rs", "in_a", epoch),
            entity_batch_file("b.rs", "in_b", epoch),
        ];
        MetadataStorage::entities_replace_files(&client, 1, epoch, 3, &files)
            .await
            .expect("entity batch");

        let scoped =
            MetadataStorage::entities_with_files_in_paths(&client, 1, epoch, &["a.rs".to_string()])
                .await
                .expect("scoped entity rows");
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].file_path, "a.rs");
        assert_eq!(scoped[0].entity.name, "in_a");
    }

    #[tokio::test]
    async fn entity_file_batch_commits_once_and_rolls_back_on_failure() {
        let client = SqliteClient::in_memory().expect("in-memory client");
        MetadataStorage::ensure_project(&client, 1, "/tmp/batch")
            .await
            .expect("project");
        let epoch = 11;
        let mut parent = entity_batch_file("a.rs", "parent", epoch);
        parent.entities.push(entity_batch_record("child", epoch));
        parent.parent_indices = vec![None, Some(0)];

        MetadataStorage::entities_replace_files(&client, 1, epoch, 7, &[parent])
            .await
            .expect("batch write");

        let stored = MetadataStorage::entities_with_files(&client, 1, epoch)
            .await
            .expect("stored entities");
        assert_eq!(stored.len(), 2);
        let child = stored
            .iter()
            .find(|entry| entry.entity.name == "child")
            .expect("child entity");
        let parent = stored
            .iter()
            .find(|entry| entry.entity.name == "parent")
            .expect("parent entity");
        assert_eq!(child.entity.parent_id, Some(parent.entity.id));

        let mut invalid = entity_batch_file("b.rs", "replacement", epoch);
        invalid.parent_indices.push(None);
        assert!(
            MetadataStorage::entities_replace_files(&client, 1, epoch, 7, &[invalid])
                .await
                .is_err()
        );
        assert_eq!(
            MetadataStorage::entities_count(&client, 1, epoch)
                .await
                .expect("count after rollback"),
            2,
            "a failed batch must not commit an earlier file"
        );
    }

    #[tokio::test]
    async fn contract_facts_are_replaced_copied_and_patched() {
        let client = SqliteClient::in_memory().expect("in-memory client");
        MetadataStorage::ensure_project(&client, 1, "/tmp/contract")
            .await
            .expect("project");
        let base_epoch = MetadataStorage::snapshot_allocate(&client, 1, "op-base", "cfg")
            .await
            .expect("base epoch");
        MetadataStorage::contract_replace_facts(
            &client,
            1,
            base_epoch,
            &[
                ContractFactRecord::new("b.java", r#"[{"kind":"route"}]"#, 1),
                ContractFactRecord::new("a.java", r#"[{"kind":"type"},{"kind":"field"}]"#, 2),
            ],
        )
        .await
        .expect("facts written");

        let facts = MetadataStorage::contract_facts(&client, 1, base_epoch)
            .await
            .expect("facts read");
        assert_eq!(
            facts
                .iter()
                .map(|record| record.file.as_str())
                .collect::<Vec<_>>(),
            vec!["a.java", "b.java"],
            "facts are read in file order"
        );
        assert_eq!(facts[0].fact_count, 2);

        // An empty record deletes the file's row instead of storing an empty
        // payload, so a rebuilt file never keeps stale facts.
        MetadataStorage::contract_replace_facts(
            &client,
            1,
            base_epoch,
            &[ContractFactRecord::new("b.java", "[]", 0)],
        )
        .await
        .expect("empty record written");
        let facts = MetadataStorage::contract_facts(&client, 1, base_epoch)
            .await
            .expect("facts read");
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].file, "a.java");

        // A delta epoch copies the base facts forward and patches one file.
        let delta_epoch = MetadataStorage::snapshot_allocate(&client, 1, "op-delta", "cfg")
            .await
            .expect("delta epoch");
        let copied = MetadataStorage::contract_copy_facts(&client, 1, base_epoch, delta_epoch)
            .await
            .expect("facts copied");
        assert_eq!(copied, 1);
        MetadataStorage::contract_replace_facts(
            &client,
            1,
            delta_epoch,
            &[ContractFactRecord::new(
                "c.java",
                r#"[{"kind":"route"}]"#,
                1,
            )],
        )
        .await
        .expect("patch written");
        let facts = MetadataStorage::contract_facts(&client, 1, delta_epoch)
            .await
            .expect("delta facts read");
        assert_eq!(
            facts
                .iter()
                .map(|record| record.file.as_str())
                .collect::<Vec<_>>(),
            vec!["a.java", "c.java"]
        );
    }

    #[tokio::test]
    async fn contract_graph_round_trips_and_is_deleted_with_the_epoch() {
        let client = SqliteClient::in_memory().expect("in-memory client");
        MetadataStorage::ensure_project(&client, 1, "/tmp/contract-graph")
            .await
            .expect("project");
        let epoch = MetadataStorage::snapshot_allocate(&client, 1, "op-graph", "cfg")
            .await
            .expect("epoch");

        assert!(
            MetadataStorage::contract_graph(&client, 1, epoch)
                .await
                .expect("missing graph is not an error")
                .is_none()
        );

        let mut endpoint = cce_types::GraphNode::new(
            cce_types::NodeId::http("get", "/order/{id}"),
            cce_types::NodeKind(cce_types::NodeKind::HTTP_ENDPOINT.to_string()),
            "GET /order/{id}",
        );
        endpoint.stable_id = "http:GET:/order/{id}".to_string();
        let graph = ContractGraphSnapshot {
            schema_version: cce_types::CONTRACT_GRAPH_SCHEMA_VERSION,
            nodes: vec![endpoint],
            edges: vec![cce_types::GraphEdge::new(
                cce_types::NodeId::http("get", "/order/{id}"),
                cce_types::NodeId::dto("OrderRespVO"),
                cce_types::EdgeKind::new("dto.returns").expect("valid kind"),
                cce_types::Confidence::Extracted,
            )],
            unresolved: vec![cce_types::UnresolvedReference {
                subject: "OrderRespVO".to_string(),
                kind: "dto.returns".to_string(),
                reason: "type is not present".to_string(),
                file: "OrderController.java".to_string(),
            }],
        };
        MetadataStorage::contract_write_graph(&client, 1, epoch, &graph)
            .await
            .expect("graph written");

        let stored = MetadataStorage::contract_graph(&client, 1, epoch)
            .await
            .expect("graph read")
            .expect("graph payload");
        assert_eq!(stored, graph);

        let removed = MetadataStorage::contract_delete_epoch(&client, 1, epoch)
            .await
            .expect("epoch delete");
        assert_eq!(
            removed,
            graph.nodes.len() + graph.edges.len() + graph.unresolved.len() + 1
        );
        assert!(
            MetadataStorage::contract_graph(&client, 1, epoch)
                .await
                .expect("graph read after delete")
                .is_none()
        );
    }
}
