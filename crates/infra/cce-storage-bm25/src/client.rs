//! BM25 client implementation using embedded Tantivy index

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cce_types::error::common::ErrorClassify;
use cce_utils::transient_backoff;
use tantivy::collector::DocSetCollector;
use tantivy::query::AllQuery;
use tantivy::schema::Value;
use tokio::sync::RwLock;
use tracing::{debug, info};

use crate::metrics::Bm25Metrics;
use cce_storage_common::{
    FulltextDocument, FulltextHit, FulltextSearchOptions, FulltextWriteMetrics,
};

use crate::batch::{commit_documents, stage_documents};
use crate::{Bm25Config, Bm25Error};
use crate::{
    IndexManager, batch_add_documents, delete_document, delete_documents_by_file_path_and_project,
    delete_documents_by_file_path_project_epoch, delete_documents_by_file_paths_project_epoch,
    delete_documents_by_project, delete_documents_by_project_epoch,
};

/// Total attempts (first try plus retries) for a transiently failing batch write.
const BATCH_MAX_ATTEMPTS: u32 = 3;
/// First retry delay; doubles with each subsequent attempt.
const BATCH_INITIAL_BACKOFF: Duration = Duration::from_millis(50);
/// Upper bound on the total time one batch write may spend retrying.
const BATCH_RETRY_DEADLINE: Duration = Duration::from_millis(500);
/// Random jitter ratio added on top of each computed backoff.
const BATCH_RETRY_JITTER_RATIO: f64 = 0.3;

/// Cumulative timing counters for the embedded writer.
#[derive(Default)]
struct WriteCounters {
    commits: AtomicU64,
    documents: AtomicU64,
    staged_documents: AtomicU64,
    pending_documents: AtomicU64,
    document_nanos: AtomicU64,
    commit_nanos: AtomicU64,
    refresh_nanos: AtomicU64,
    merge_nanos: AtomicU64,
}

impl WriteCounters {
    fn add(&self, counter: &AtomicU64, value: u64) {
        counter.fetch_add(value, Ordering::Relaxed);
    }

    fn snapshot(&self) -> FulltextWriteMetrics {
        FulltextWriteMetrics {
            commits: self.commits.load(Ordering::Relaxed),
            documents: self.documents.load(Ordering::Relaxed),
            document_nanos: self.document_nanos.load(Ordering::Relaxed),
            commit_nanos: self.commit_nanos.load(Ordering::Relaxed),
            refresh_nanos: self.refresh_nanos.load(Ordering::Relaxed),
            merge_nanos: self.merge_nanos.load(Ordering::Relaxed),
            staged_documents: self.staged_documents.load(Ordering::Relaxed),
        }
    }
}

/// BM25 storage client
pub struct Bm25Client {
    config: Bm25Config,
    index_manager: Option<Arc<RwLock<IndexManager>>>,
    metrics: Option<Arc<dyn Bm25Metrics>>,
    write_counters: Arc<WriteCounters>,
}

impl Bm25Client {
    /// Create a new BM25 client
    pub fn new(config: Bm25Config) -> Self {
        Self {
            config,
            index_manager: None,
            metrics: None,
            write_counters: Arc::new(WriteCounters::default()),
        }
    }

    /// Create a new BM25 client with default config
    pub fn default_client() -> Self {
        Self::new(Bm25Config::default())
    }

    /// Set metrics collector for this client
    pub fn with_metrics(mut self, metrics: Arc<dyn Bm25Metrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Get the metrics collector
    pub fn metrics(&self) -> Option<&Arc<dyn Bm25Metrics>> {
        self.metrics.as_ref()
    }

    /// Cumulative counters for the embedded index writer.
    pub fn write_metrics(&self) -> FulltextWriteMetrics {
        self.write_counters.snapshot()
    }

    /// Initialize the BM25 index
    pub async fn connect(&mut self) -> Result<(), Bm25Error> {
        if !self.config.enabled {
            debug!("BM25 is disabled, skipping connection");
            return Ok(());
        }

        debug!("Connecting to BM25 index");

        let index_root = match &self.config.index_path {
            Some(path) => PathBuf::from(path),
            None => PathBuf::from("./data/bm25"),
        };
        let index_path = IndexManager::versioned_path(&index_root);

        let manager_config = self.config.index_manager.clone();
        let algorithm = self.config.algorithm.clone();

        let is_existing_index = index_path.join("meta.json").exists();
        let is_compatible = is_existing_index && IndexManager::is_compatible(&index_path);

        let manager = if is_compatible {
            debug!(path = ?index_path, "Opening existing BM25 index");
            IndexManager::open_with_config(&index_path, manager_config)?
        } else {
            if is_existing_index {
                info!(
                    path = ?index_path,
                    "BM25 index format version mismatch, rebuilding index"
                );
                std::fs::remove_dir_all(&index_path)?;
            } else {
                debug!(path = ?index_path, "Creating new BM25 index");
            }
            IndexManager::create_with_config(&index_path, manager_config, algorithm)?
        };

        self.index_manager = Some(Arc::new(RwLock::new(manager)));

        info!(
            path = ?index_path,
            config = ?self.config.index_manager,
            "BM25 index initialized"
        );
        Ok(())
    }

    /// Check if BM25 is enabled and connected
    pub fn is_enabled(&self) -> bool {
        self.config.enabled && self.index_manager.is_some()
    }

    /// Check if client is connected
    pub fn is_connected(&self) -> bool {
        self.index_manager.is_some()
    }

    /// Get the config
    pub fn config(&self) -> &Bm25Config {
        &self.config
    }

    /// Configured writer heap budget in bytes (manifest metering).
    ///
    /// The embedded writer flushes segments against this budget as content
    /// grows; recording the value keeps the bound choice visible without
    /// changing write behavior.
    pub fn writer_memory_budget_bytes(&self) -> u64 {
        self.config.index_manager.writer_memory_budget as u64
    }

    /// Get the index manager for retrieval operations
    pub fn index_manager(&self) -> Option<&Arc<RwLock<IndexManager>>> {
        self.index_manager.as_ref()
    }

    /// Validate index name matches configuration
    fn validate_index_name(&self, index_name: &str) -> Result<(), Bm25Error> {
        if index_name != self.config.index_name {
            return Err(Bm25Error::Index(format!(
                "Index name '{}' does not match configured name '{}'",
                index_name, self.config.index_name
            )));
        }
        Ok(())
    }

    /// Batch index documents
    pub async fn batch_index(
        &self,
        index_name: &str,
        documents: &[FulltextDocument],
    ) -> Result<usize, Bm25Error> {
        self.validate_index_name(index_name)?;
        if documents.is_empty() {
            return Ok(0);
        }
        if self.config.max_index_bytes > 0 {
            let size = Self::dir_size(&self.index_dir());
            if size >= self.config.max_index_bytes {
                return Err(Bm25Error::Index(format!(
                    "BM25 index disk usage {size} bytes reached the configured limit of {} bytes: storage full",
                    self.config.max_index_bytes
                )));
            }
        }

        let start_time = Instant::now();
        let result = self.batch_index_inner(index_name, documents).await;
        let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;

        if let Some(metrics) = &self.metrics {
            let count = result.as_ref().map_or(0, |&c| c);
            metrics.record_index(elapsed, count, result.is_ok());
        }

        result
    }

    async fn batch_index_inner(
        &self,
        _index_name: &str,
        documents: &[FulltextDocument],
    ) -> Result<usize, Bm25Error> {
        if documents.is_empty() {
            return Ok(0);
        }

        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;

        let start = Instant::now();
        let mut attempt: u32 = 0;
        loop {
            attempt += 1;
            let result = {
                let manager_guard = manager.read().await;
                let schema = manager_guard.schema();
                let docs: Vec<(String, HashMap<String, String>)> = documents
                    .iter()
                    .map(|d| (d.document_id.clone(), d.fields.clone()))
                    .collect();
                // batch_add_documents is idempotent per document id (delete-term
                // then add), so replaying the whole batch after a transient
                // writer/commit failure is safe.
                match batch_add_documents(&manager_guard, schema, docs) {
                    Ok(stats) => {
                        let refresh_started = Instant::now();
                        manager_guard
                            .reload_reader()
                            .map(|()| (stats, refresh_started.elapsed().as_nanos() as u64))
                    }
                    Err(e) => Err(e),
                }
            };

            match result {
                Ok((stats, refresh_nanos)) => {
                    self.record_write(stats.documents as u64, 0, &stats, refresh_nanos);
                    return Ok(stats.documents);
                }
                Err(error) => {
                    match transient_backoff(
                        start,
                        attempt,
                        BATCH_MAX_ATTEMPTS,
                        BATCH_INITIAL_BACKOFF,
                        BATCH_RETRY_DEADLINE,
                        BATCH_RETRY_JITTER_RATIO,
                    ) {
                        Some(delay) if ErrorClassify::is_retryable(&error) => {
                            tracing::warn!(
                                attempt,
                                error = %error,
                                "BM25 batch index failed with transient error; retrying"
                            );
                            tokio::time::sleep(delay).await;
                        }
                        _ => return Err(error),
                    }
                }
            }
        }
    }

    /// Add documents to the shared writer without committing or refreshing.
    ///
    /// A staged batch becomes visible only after [`commit_staged`](Self::commit_staged).
    pub async fn stage_documents(
        &self,
        index_name: &str,
        documents: &[FulltextDocument],
    ) -> Result<usize, Bm25Error> {
        self.validate_index_name(index_name)?;
        if documents.is_empty() {
            return Ok(0);
        }
        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let started = Instant::now();
        let manager_guard = manager.read().await;
        let docs: Vec<(String, HashMap<String, String>)> = documents
            .iter()
            .map(|d| (d.document_id.clone(), d.fields.clone()))
            .collect();
        let count = stage_documents(&manager_guard, manager_guard.schema(), docs)?;
        let nanos = started.elapsed().as_nanos() as u64;
        self.write_counters
            .add(&self.write_counters.document_nanos, nanos);
        self.write_counters
            .add(&self.write_counters.staged_documents, count as u64);
        self.write_counters
            .add(&self.write_counters.pending_documents, count as u64);
        Ok(count)
    }

    /// Commit and refresh all documents staged since the previous commit.
    pub async fn commit_staged(&self, index_name: &str) -> Result<usize, Bm25Error> {
        self.validate_index_name(index_name)?;
        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let manager_guard = manager.read().await;
        let pending = self
            .write_counters
            .pending_documents
            .load(Ordering::Relaxed);
        if pending == 0 {
            return Ok(0);
        }
        let stats = commit_documents(&manager_guard)?;
        let refresh_started = Instant::now();
        manager_guard.reload_reader()?;
        let refresh_nanos = refresh_started.elapsed().as_nanos() as u64;
        self.record_write(pending, 0, &stats, refresh_nanos);
        self.write_counters
            .pending_documents
            .store(0, Ordering::Relaxed);
        Ok(pending as usize)
    }

    /// Drain background merges at the end of an indexing run.
    pub async fn finish_writes(&self) -> Result<(), Bm25Error> {
        let Some(manager) = self.index_manager.as_ref() else {
            return Ok(());
        };
        let manager_guard = manager.read().await;
        let started = Instant::now();
        // Merges run on the writer's background pool. Sample the visible
        // segment count until it settles instead of consuming the shared
        // writer; the elapsed time is the observable merge drain at the end
        // of an indexing run.
        let mut previous = manager_guard.segment_count()?;
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let current = manager_guard.segment_count()?;
            if current == previous {
                break;
            }
            previous = current;
        }
        let nanos = started.elapsed().as_nanos() as u64;
        self.write_counters
            .add(&self.write_counters.merge_nanos, nanos);
        Ok(())
    }

    fn record_write(
        &self,
        documents: u64,
        staged: u64,
        stats: &crate::batch::BatchWriteStats,
        refresh_nanos: u64,
    ) {
        let counters = &self.write_counters;
        counters.add(&counters.commits, 1);
        counters.add(&counters.documents, documents);
        counters.add(&counters.staged_documents, staged);
        counters.add(&counters.document_nanos, stats.document_nanos);
        counters.add(&counters.commit_nanos, stats.commit_nanos);
        counters.add(&counters.refresh_nanos, refresh_nanos);
    }

    /// Delete a document by ID
    pub async fn delete(&self, index_name: &str, document_id: &str) -> Result<(), Bm25Error> {
        self.validate_index_name(index_name)?;
        let start_time = Instant::now();
        let result = self.delete_inner(index_name, document_id).await;
        let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;

        if let Some(metrics) = &self.metrics {
            metrics.record_delete(elapsed, 1, result.is_ok());
        }

        result
    }

    async fn delete_inner(&self, _index_name: &str, document_id: &str) -> Result<(), Bm25Error> {
        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;

        let manager_guard = manager.read().await;
        let schema = manager_guard.schema();

        delete_document(&manager_guard, schema, document_id)?;

        Ok(())
    }

    /// Delete documents matching both a file path AND a project ID from the index.
    pub async fn delete_by_file_path_scoped(
        &self,
        index_name: &str,
        file_path: &str,
        project_id: i64,
    ) -> Result<usize, Bm25Error> {
        self.validate_index_name(index_name)?;
        let start_time = Instant::now();

        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let manager_guard = manager.read().await;
        let schema = manager_guard.schema();
        let count = delete_documents_by_file_path_and_project(
            &manager_guard,
            schema,
            file_path,
            project_id,
        )?;

        let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;
        if let Some(metrics) = &self.metrics {
            metrics.record_delete(elapsed, count, true);
        }

        Ok(count)
    }

    /// Delete documents for one file in one data epoch.
    pub async fn delete_by_file_path_scoped_epoch(
        &self,
        index_name: &str,
        file_path: &str,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, Bm25Error> {
        self.validate_index_name(index_name)?;
        let start_time = Instant::now();
        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let manager_guard = manager.read().await;
        let schema = manager_guard.schema();
        let result = delete_documents_by_file_path_project_epoch(
            &manager_guard,
            schema,
            file_path,
            project_id,
            epoch,
        );
        let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;
        if let Some(metrics) = &self.metrics {
            let count = result.as_ref().map_or(0, |&c| c);
            metrics.record_delete(elapsed, count, result.is_ok());
        }
        result
    }

    /// Delete documents for several files in one data epoch, sharing a
    /// single index search and commit instead of one per file.
    pub async fn delete_by_file_paths_scoped_epoch(
        &self,
        index_name: &str,
        file_paths: &[&str],
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, Bm25Error> {
        self.validate_index_name(index_name)?;
        if file_paths.is_empty() {
            return Ok(0);
        }
        let start_time = Instant::now();
        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let manager_guard = manager.read().await;
        let schema = manager_guard.schema();
        let owned: Vec<String> = file_paths.iter().map(|path| (*path).to_string()).collect();
        let result = delete_documents_by_file_paths_project_epoch(
            &manager_guard,
            schema,
            &owned,
            project_id,
            epoch,
        );
        let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;
        if let Some(metrics) = &self.metrics {
            let count = result.as_ref().map_or(0, |&c| c);
            metrics.record_delete(elapsed, count, result.is_ok());
        }
        result
    }

    /// Delete all documents for one project and data epoch.
    pub async fn delete_by_project_epoch(
        &self,
        index_name: &str,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, Bm25Error> {
        self.validate_index_name(index_name)?;
        let start_time = Instant::now();
        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let manager_guard = manager.read().await;
        let schema = manager_guard.schema();
        let result = delete_documents_by_project_epoch(&manager_guard, schema, project_id, epoch);
        let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;
        if let Some(metrics) = &self.metrics {
            let count = result.as_ref().map_or(0, |&c| c);
            metrics.record_delete(elapsed, count, result.is_ok());
        }
        result
    }

    /// Run a keyword retrieval against the local index.
    ///
    /// This is the contract read path: the retrieval handler owns the query
    /// construction so remote branches can reproduce the same filter
    /// semantics (project, generations, excluded files, test/category).
    pub async fn search(
        &self,
        query: &str,
        options: &FulltextSearchOptions,
    ) -> Result<Vec<FulltextHit>, Bm25Error> {
        use crate::Bm25Retrieval;
        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let manager_guard = manager.read().await;
        let schema = manager_guard.schema();
        Bm25Retrieval::new().search(&manager_guard, schema, query, options)
    }

    /// Read the stored fields needed to copy a published epoch into a
    /// candidate generation.
    pub async fn snapshot_documents(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Vec<FulltextDocument>, Bm25Error> {
        let start_time = Instant::now();
        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let manager_guard = manager.read().await;
        let schema = manager_guard.schema();
        let reader = manager_guard.reader()?;
        let searcher = reader.searcher();
        let query = tantivy::query::BooleanQuery::new(vec![
            (tantivy::query::Occur::Must, Box::new(AllQuery)),
            (
                tantivy::query::Occur::Must,
                Box::new(tantivy::query::TermQuery::new(
                    tantivy::Term::from_field_text(schema.project_id, &project_id.to_string()),
                    tantivy::schema::IndexRecordOption::Basic,
                )),
            ),
            (
                tantivy::query::Occur::Must,
                Box::new(tantivy::query::TermQuery::new(
                    tantivy::Term::from_field_i64(schema.epoch, epoch),
                    tantivy::schema::IndexRecordOption::Basic,
                )),
            ),
        ]);
        let addresses = searcher.search(&query, &DocSetCollector)?;
        let mut documents = Vec::with_capacity(addresses.len());
        for address in addresses {
            let document: tantivy::schema::TantivyDocument = searcher.doc(address)?;
            let Some(document_id) = document
                .get_first(schema.document_id)
                .and_then(|value| value.as_str().map(ToString::to_string))
            else {
                continue;
            };
            let mut result = FulltextDocument::new(document_id.to_string());
            for (field, target) in [
                (schema.title, "title"),
                (schema.chunk_id, "chunk_id"),
                (schema.file_path, "file_path"),
                (schema.segment_id, "segment_id"),
            ] {
                if let Some(value) = document
                    .get_first(field)
                    .and_then(|value| value.as_str().map(ToString::to_string))
                {
                    result = result.with_field(target, value);
                }
            }
            for (field, target) in [
                (schema.test, "test"),
                (schema.generated, "generated"),
                (schema.dependency, "dependency"),
                (schema.category, "category"),
            ] {
                if let Some(value) = document.get_first(field).and_then(|value| {
                    value
                        .as_str()
                        .map(ToString::to_string)
                        .or_else(|| value.as_u64().map(|v| v.to_string()))
                }) {
                    result = result.with_field(target, value);
                }
            }
            let entity_ids: Vec<String> = document
                .get_all(schema.entity_id)
                .filter_map(|value| value.as_str().map(ToString::to_string))
                .collect();
            if !entity_ids.is_empty() {
                result = result.with_field("entity_id", entity_ids.join(","));
            }
            result = result
                .with_field("project_id", project_id.to_string())
                .with_field("epoch", epoch.to_string());
            documents.push(result);
        }
        let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;
        if let Some(metrics) = &self.metrics {
            metrics.record_index(elapsed, documents.len(), true);
        }
        Ok(documents)
    }

    /// Delete all documents for a project from the index.
    pub async fn delete_all_project_docs(
        &self,
        index_name: &str,
        project_id: i64,
    ) -> Result<usize, Bm25Error> {
        self.validate_index_name(index_name)?;
        let start_time = Instant::now();

        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let manager_guard = manager.read().await;
        let schema = manager_guard.schema();
        let count = delete_documents_by_project(&manager_guard, schema, project_id)?;

        let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;
        if let Some(metrics) = &self.metrics {
            metrics.record_delete(elapsed, count, true);
        }

        tracing::debug!(project_id, count, "Deleted all BM25 documents for project");
        Ok(count)
    }

    /// Get the number of documents in the index
    pub async fn document_count(&self) -> Result<usize, Bm25Error> {
        let start_time = Instant::now();
        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let manager_guard = manager.read().await;
        let reader = manager_guard.reader()?;
        let searcher = reader.searcher();
        let count = searcher.num_docs() as usize;
        let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;
        if let Some(metrics) = &self.metrics {
            metrics.record_index(elapsed, count, true);
        }
        Ok(count)
    }

    /// Get the number of documents belonging to a specific project
    pub async fn document_count_by_project(&self, project_id: i64) -> Result<usize, Bm25Error> {
        use tantivy::collector::Count;
        use tantivy::query::TermQuery;
        use tantivy::schema::IndexRecordOption;

        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let manager_guard = manager.read().await;
        let schema = manager_guard.schema();
        let reader = manager_guard.reader()?;
        let searcher = reader.searcher();

        let term = tantivy::Term::from_field_text(schema.project_id, &project_id.to_string());
        let query = TermQuery::new(term, IndexRecordOption::Basic);
        let count = searcher.search(&query, &Count)?;
        Ok(count)
    }

    /// Return all data epochs currently present for a project.
    pub async fn epochs_by_project(&self, project_id: i64) -> Result<Vec<i64>, Bm25Error> {
        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;
        let manager_guard = manager.read().await;
        let schema = manager_guard.schema();
        let reader = manager_guard.reader()?;
        let searcher = reader.searcher();
        let query = tantivy::query::TermQuery::new(
            tantivy::Term::from_field_text(schema.project_id, &project_id.to_string()),
            tantivy::schema::IndexRecordOption::Basic,
        );
        let addresses = searcher.search(&query, &DocSetCollector)?;
        let mut epochs = std::collections::BTreeSet::new();
        for address in addresses {
            let document: tantivy::schema::TantivyDocument = searcher.doc(address)?;
            if let Some(epoch) = document
                .get_first(schema.epoch)
                .and_then(|value| value.as_i64())
            {
                epochs.insert(epoch);
            }
        }
        Ok(epochs.into_iter().collect())
    }

    /// Clear an index by recreating it from scratch
    pub async fn clear_index(&self, index_name: &str) -> Result<usize, Bm25Error> {
        self.validate_index_name(index_name)?;
        let removed = self.document_count().await.unwrap_or(0);
        let start_time = Instant::now();
        let manager = self.index_manager.as_ref().ok_or(Bm25Error::Disabled)?;

        let index_root = match &self.config.index_path {
            Some(path) => PathBuf::from(path),
            None => PathBuf::from("./data/bm25"),
        };
        let index_path = IndexManager::versioned_path(&index_root);

        if index_path.exists() {
            std::fs::remove_dir_all(&index_path)?;
        }

        let new_manager = IndexManager::create_with_config(
            &index_path,
            self.config.index_manager.clone(),
            self.config.algorithm.clone(),
        )?;

        let mut manager_guard = manager.write().await;
        *manager_guard = new_manager;

        let elapsed = start_time.elapsed().as_secs_f64() * 1000.0;
        if let Some(metrics) = &self.metrics {
            metrics.record_delete(elapsed, removed, true);
        }

        tracing::info!("Cleared BM25 index");
        Ok(removed)
    }

    /// Get the BM25 index directory path
    fn index_dir(&self) -> PathBuf {
        self.config
            .index_path
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("./data/bm25"))
    }

    /// Start a background task that periodically samples BM25 index disk usage.
    pub fn start_disk_sampling(&self, interval_secs: u64) -> Option<tokio::task::JoinHandle<()>> {
        let metrics = self.metrics.clone()?;
        if !self.config.enabled {
            return None;
        }
        let index_dir = self.index_dir();
        Some(tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(interval_secs));
            loop {
                interval.tick().await;
                let size = Self::dir_size(&index_dir);
                metrics.record_disk_usage(size);
            }
        }))
    }

    fn dir_size(path: &std::path::Path) -> u64 {
        let mut total = 0u64;
        if let Ok(entries) = std::fs::read_dir(path) {
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        total += meta.len();
                    } else if meta.is_dir() {
                        total += Self::dir_size(&entry.path());
                    }
                }
            }
        }
        total
    }
}

impl Clone for Bm25Client {
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            index_manager: self.index_manager.clone(),
            metrics: self.metrics.clone(),
            write_counters: Arc::clone(&self.write_counters),
        }
    }
}

impl Drop for Bm25Client {
    fn drop(&mut self) {
        if self.index_manager.is_some() {
            tracing::debug!("Bm25Client is being dropped with active index");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_client_creation() {
        let config = Bm25Config::default();
        let client = Bm25Client::new(config);
        assert!(!client.is_enabled());
    }

    #[test]
    fn test_client_clone() {
        let config = Bm25Config::default().enabled();
        let client = Bm25Client::new(config);
        let cloned = client.clone();

        assert!(cloned.config().enabled);
    }
}
