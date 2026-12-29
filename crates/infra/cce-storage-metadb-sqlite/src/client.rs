//! SQLite client for metadata storage.

use parking_lot::Mutex;
use rusqlite::{Connection, Transaction};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::{debug, error, info, warn};

use crate::metrics::SqliteMetrics;
use crate::repo::ProjectRepository;
use crate::schema;
use cce_config::validation::Validate;
use cce_types::StorageError;

pub use crate::config::SqliteConfig;

#[derive(Debug, Clone)]
pub struct ClientStats {
    pub total_size_bytes: usize,
    pub item_count: usize,
}

#[derive(Debug, Clone)]
pub struct MetadataDiagnostics {
    pub reachable: bool,
    pub version: Option<String>,
    pub size_bytes: u64,
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct SqliteClient {
    write_conn: Arc<Mutex<Connection>>,
    read_conn: Option<Arc<Mutex<Connection>>>,
    config: SqliteConfig,
    metrics: Option<Arc<SqliteMetrics>>,
    project_clients: Arc<Mutex<HashMap<i64, Arc<SqliteClient>>>>,
    project_client_order: Arc<Mutex<VecDeque<i64>>>,
    scoped_project_id: Option<i64>,
}

impl SqliteClient {
    pub fn new(config: SqliteConfig) -> Result<Self, StorageError> {
        debug!(path = %config.path, "Creating SQLite client");

        config.validate_structured().map_err(|error| {
            StorageError::Connection(format!("Invalid SQLite configuration: {error}"))
        })?;

        let write_conn = Self::open_connection(&config, false)?;
        let read_conn = if config.path == ":memory:" {
            None
        } else {
            Some(Self::open_connection(&config, true)?)
        };
        let client = Self {
            write_conn: Arc::new(Mutex::new(write_conn)),
            read_conn: read_conn.map(|conn| Arc::new(Mutex::new(conn))),
            config,
            metrics: None,
            project_clients: Arc::new(Mutex::new(HashMap::new())),
            project_client_order: Arc::new(Mutex::new(VecDeque::new())),
            scoped_project_id: None,
        };

        info!(path = %client.config.path, "SQLite client initialized");
        Ok(client)
    }

    pub fn for_project(&self, project_id: i64) -> Result<Arc<SqliteClient>, StorageError> {
        if self.config.path == ":memory:" || self.scoped_project_id == Some(project_id) {
            return Ok(Arc::new(self.clone()));
        }
        if let Some(client) = self.project_clients.lock().get(&project_id) {
            return Ok(client.clone());
        }

        let path = project_db_path(&self.config.path, project_id)?;
        let mut config = self.config.clone();
        config.path = path.to_string_lossy().to_string();
        let mut client = Self::new(config)?;
        client.scoped_project_id = Some(project_id);
        let client = Arc::new(client);

        let registry_row = self.with_transaction(|tx| ProjectRepository::get_by_id(tx, project_id));
        let registry_row = match registry_row {
            Ok(Some(record)) => Some(record),
            Ok(None) => None,
            Err(e) => {
                warn!(error = %e, project_id, "Failed to read registry project row");
                None
            }
        };
        client.with_transaction(|tx| {
            use rusqlite::params;
            let now = crate::utils::current_timestamp();
            // Seed only the identity columns so the foreign key parent row
            // exists. Scan configuration lives exclusively in the registry
            // profile document and is never copied here.
            let (name, root_path, config_file_path, language) = match registry_row {
                Some(ref record) => (
                    record.name.clone(),
                    record.root_path.clone(),
                    record.config_file_path.clone(),
                    record.language.clone(),
                ),
                None => (
                    format!("project-{project_id}"),
                    format!("/projects/{project_id}"),
                    ".cce/config.json".to_string(),
                    None,
                ),
            };
            tx.execute(
                "INSERT OR IGNORE INTO projects
                    (id, name, root_path, config_file_path, language, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                params![project_id, name, root_path, config_file_path, language, now,],
            )
            .map_err(|e| {
                StorageError::insert("projects", format!("Failed to seed project row: {e}"))
            })?;
            Ok(())
        })?;

        let mut clients = self.project_clients.lock();
        if let Some(existing) = clients.get(&project_id) {
            return Ok(existing.clone());
        }
        let mut order = self.project_client_order.lock();
        clients.insert(project_id, client.clone());
        order.retain(|&id| id != project_id);
        order.push_back(project_id);
        let max = self.config.max_project_clients;
        if max > 0 {
            while clients.len() > max
                && let Some(oldest) = order.pop_front()
            {
                clients.remove(&oldest);
            }
        }
        Ok(client)
    }

    pub fn with_metrics(mut self, metrics: Arc<SqliteMetrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// On-disk size in bytes of the metadata database file.
    ///
    /// Sums the main file plus WAL and shared-memory sidecars when
    /// present; 0 for `:memory:` or when the size cannot be determined.
    /// Used for the disk-growth bound reporting (the bound lives on this
    /// growth, not on heap eviction).
    pub fn db_file_bytes(&self) -> u64 {
        if self.config.path == ":memory:" {
            return 0;
        }
        let path = std::path::Path::new(&self.config.path);
        let mut total = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        // Sidecars share the stem: `<path>-wal`, not `<path>.ext-wal`.
        for suffix in ["-wal", "-shm", "-journal"] {
            let sidecar = std::path::PathBuf::from(format!("{}{suffix}", path.display()));
            total += std::fs::metadata(&sidecar).map(|m| m.len()).unwrap_or(0);
        }
        total
    }

    pub fn metrics(&self) -> Option<&Arc<SqliteMetrics>> {
        self.metrics.as_ref()
    }

    pub fn in_memory() -> Result<Self, StorageError> {
        let config = SqliteConfig::new(":memory:".to_string());
        Self::new(config)
    }

    pub fn with_path(path: impl Into<String>) -> Result<Self, StorageError> {
        let config = SqliteConfig::new(path);
        Self::new(config)
    }

    pub fn new_in_temp() -> Result<Self, StorageError> {
        use uuid::Uuid;
        let temp_dir = std::env::temp_dir();
        let temp_path = temp_dir.join(format!("cce_test_{}.db", Uuid::new_v4()));
        let config = SqliteConfig::new(temp_path.to_string_lossy().to_string());
        Self::new(config)
    }

    fn open_connection(config: &SqliteConfig, read_only: bool) -> Result<Connection, StorageError> {
        let path = Path::new(&config.path);

        let conn = Connection::open(path).map_err(|e| {
            error!(path = %config.path, error = %e, "Failed to open database");
            StorageError::Connection(format!("Failed to open database: {}", e))
        })?;

        if !read_only {
            if config.enable_wal {
                conn.execute_batch("PRAGMA journal_mode = WAL;")
                    .map_err(|e| {
                        error!(path = %config.path, error = %e, "Failed to enable WAL mode");
                        StorageError::Connection(format!("Failed to enable WAL: {}", e))
                    })?;
                debug!(path = %config.path, "WAL mode enabled");
            }

            let synchronous_pragma = format!("PRAGMA synchronous = {};", config.synchronous);
            conn.execute_batch(&synchronous_pragma).map_err(|e| {
                error!(path = %config.path, error = %e, "Failed to set synchronous mode");
                StorageError::Connection(format!("Failed to set synchronous mode: {}", e))
            })?;
        }

        let cache_size = if read_only {
            config.read_cache_size
        } else {
            config.cache_size
        };
        let cache_pragma = format!("PRAGMA cache_size = {};", cache_size);
        conn.execute_batch(&cache_pragma).map_err(|e| {
            error!(path = %config.path, error = %e, "Failed to set cache size");
            StorageError::Connection(format!("Failed to set cache size: {}", e))
        })?;

        let busy_timeout_pragma = format!("PRAGMA busy_timeout = {};", config.busy_timeout_ms);
        conn.execute_batch(&busy_timeout_pragma).map_err(|e| {
            error!(path = %config.path, error = %e, "Failed to set busy timeout");
            StorageError::Connection(format!("Failed to set busy timeout: {}", e))
        })?;

        let temp_pragma = format!("PRAGMA temp_store = {};", config.temp_store);
        conn.execute_batch(&temp_pragma).map_err(|e| {
            error!(path = %config.path, error = %e, "Failed to set temp store");
            StorageError::Connection(format!("Failed to set temp store: {}", e))
        })?;

        let mmap_size = if read_only {
            config.read_mmap_size
        } else {
            config.mmap_size
        };
        let mmap_pragma = format!("PRAGMA mmap_size = {};", mmap_size);
        conn.execute_batch(&mmap_pragma).map_err(|e| {
            error!(path = %config.path, error = %e, "Failed to set mmap size");
            StorageError::Connection(format!("Failed to set mmap size: {}", e))
        })?;

        if read_only {
            conn.execute_batch("PRAGMA query_only = ON;").map_err(|e| {
                error!(path = %config.path, error = %e, "Failed to enable query_only");
                StorageError::Connection(format!("Failed to enable query_only: {}", e))
            })?;
        } else {
            if config.enable_fk {
                conn.execute_batch("PRAGMA foreign_keys = ON;")
                    .map_err(|e| {
                        error!(path = %config.path, error = %e, "Failed to enable foreign keys");
                        StorageError::Connection(format!("Failed to enable foreign keys: {}", e))
                    })?;
            }

            schema::create_all(&conn)?;
            debug!(path = %config.path, "Schema initialized");
        }

        Ok(conn)
    }

    pub fn with_transaction<F, R>(&self, f: F) -> Result<R, StorageError>
    where
        F: FnOnce(&Transaction) -> Result<R, StorageError>,
    {
        let start = std::time::Instant::now();

        let mut conn = self.write_conn.lock();

        // A single begin attempt: the connection already sets busy_timeout,
        // and a busy failure stays transient so the batch stops and a resume
        // retries it. Retrying the begin inline would require holding the
        // transaction borrow across loop iterations.
        let tx = conn.transaction().map_err(map_sqlite_error).map_err(|e| {
            if is_busy_error(&e) {
                warn!(
                    path = %self.config.path,
                    error = %e,
                    "SQLite busy on transaction begin; failing transiently for resume retry"
                );
            } else {
                error!(path = %self.config.path, error = %e, "Failed to start transaction");
            }
            StorageError::Transaction(format!("Failed to start transaction: {e}"))
        })?;

        let result = match f(&tx) {
            Ok(result) => {
                tx.commit().map_err(map_sqlite_error).map_err(|e| {
                    error!(path = %self.config.path, error = %e, "Failed to commit transaction");
                    StorageError::Transaction(format!("Failed to commit transaction: {e}"))
                })?;
                Ok(result)
            }
            Err(e) => {
                warn!(path = %self.config.path, error = %e, "Transaction failed, rolling back");
                tx.rollback().map_err(map_sqlite_error).map_err(|err| {
                    error!(path = %self.config.path, error = %err, "Failed to rollback transaction");
                    StorageError::Transaction(format!("Failed to rollback transaction: {err}"))
                })?;
                Err(e)
            }
        };

        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if let Some(metrics) = &self.metrics {
            metrics.record_transaction(elapsed, true, result.is_ok());
        }

        result
    }

    pub fn config(&self) -> &SqliteConfig {
        &self.config
    }

    pub fn read_connection(&self) -> Result<parking_lot::MutexGuard<'_, Connection>, StorageError> {
        match &self.read_conn {
            Some(conn) => Ok(conn.lock()),
            None => Ok(self.write_conn.lock()),
        }
    }

    pub fn write_connection(
        &self,
    ) -> Result<parking_lot::MutexGuard<'_, Connection>, StorageError> {
        Ok(self.write_conn.lock())
    }

    pub fn db_size_sync(&self) -> Result<u64, StorageError> {
        let path = Path::new(&self.config.path);

        let main_size = file_size_or_zero(path)?;
        let wal_size = file_size_or_zero(&sqlite_sidecar_path(path, "-wal"))?;
        let shm_size = file_size_or_zero(&sqlite_sidecar_path(path, "-shm"))?;

        let mut total = main_size
            .checked_add(wal_size)
            .and_then(|size| size.checked_add(shm_size))
            .ok_or_else(|| StorageError::Query("SQLite database size overflow".to_string()))?;

        for client in self.project_clients.lock().values() {
            total = total
                .checked_add(client.db_size_sync()?)
                .ok_or_else(|| StorageError::Query("SQLite database size overflow".to_string()))?;
        }
        Ok(total)
    }

    pub fn project_meta_get_int_sync(
        &self,
        project_id: i64,
        key: &str,
    ) -> Result<i64, StorageError> {
        let project = self.for_project(project_id)?;
        let conn = project.read_connection()?;
        ProjectRepository::meta_get_int(&conn, project_id, key)
    }

    pub fn project_meta_get_int_optional_sync(
        &self,
        project_id: i64,
        key: &str,
    ) -> Result<Option<i64>, StorageError> {
        let project = self.for_project(project_id)?;
        let conn = project.read_connection()?;
        ProjectRepository::meta_get_int_optional(&conn, project_id, key)
    }

    pub fn project_meta_set_int_sync(
        &self,
        project_id: i64,
        key: &str,
        value: i64,
    ) -> Result<(), StorageError> {
        let project = self.for_project(project_id)?;
        let conn = project.write_connection()?;
        ProjectRepository::meta_set_int(&conn, project_id, key, value)
    }

    pub fn project_meta_get_string_optional_sync(
        &self,
        project_id: i64,
        key: &str,
    ) -> Result<Option<String>, StorageError> {
        let project = self.for_project(project_id)?;
        let conn = project.read_connection()?;
        ProjectRepository::meta_get_string_optional(&conn, project_id, key)
    }

    pub fn project_meta_set_string_sync(
        &self,
        project_id: i64,
        key: &str,
        value: &str,
    ) -> Result<(), StorageError> {
        let project = self.for_project(project_id)?;
        let conn = project.write_connection()?;
        ProjectRepository::meta_set_string(&conn, project_id, key, value)
    }

    pub fn get_stats(&self) -> Result<ClientStats, StorageError> {
        let total_size_bytes = usize::try_from(self.db_size_sync()?)
            .map_err(|_| StorageError::Query("SQLite database is too large".to_string()))?;
        let conn = self.read_connection()?;
        let item_count: i64 = conn
            .query_row(
                "SELECT
                    (SELECT COUNT(*) FROM projects) +
                    (SELECT COUNT(*) FROM files) +
                    (SELECT COUNT(*) FROM entities) +
                    (SELECT COUNT(*) FROM chunks)",
                [],
                |row| row.get(0),
            )
            .map_err(|error| {
                StorageError::Query(format!("Failed to count SQLite records: {error}"))
            })?;

        let mut total_items = usize::try_from(item_count)
            .map_err(|_| StorageError::Query("SQLite item count overflow".to_string()))?;
        for client in self.project_clients.lock().values() {
            let stats = client.get_stats()?;
            total_items = total_items
                .checked_add(stats.item_count)
                .ok_or_else(|| StorageError::Query("SQLite item count overflow".to_string()))?;
        }

        Ok(ClientStats {
            total_size_bytes,
            item_count: total_items,
        })
    }

    pub fn backend_name(&self) -> &'static str {
        "local"
    }

    pub async fn diagnose_summary(&self) -> MetadataDiagnostics {
        match self.db_size_sync() {
            Ok(size) => MetadataDiagnostics {
                reachable: true,
                version: None,
                size_bytes: size,
                error: None,
            },
            Err(e) => MetadataDiagnostics {
                reachable: false,
                version: None,
                size_bytes: 0,
                error: Some(format!("Diagnostic failed: {e}")),
            },
        }
    }

    pub fn delete_project_db_sync(&self, project_id: i64) -> Result<usize, StorageError> {
        self.project_clients.lock().remove(&project_id);
        self.project_client_order
            .lock()
            .retain(|&id| id != project_id);

        let path = project_db_path(&self.config.path, project_id)?;
        let mut removed = 0;
        for candidate in [
            path.clone(),
            sqlite_sidecar_path(&path, "-wal"),
            sqlite_sidecar_path(&path, "-shm"),
        ] {
            match std::fs::remove_file(&candidate) {
                Ok(()) => removed += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(StorageError::Connection(format!(
                        "Failed to remove project database {}: {e}",
                        candidate.display()
                    )));
                }
            }
        }
        Ok(removed)
    }
}

fn sqlite_sidecar_path(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut sidecar = path.as_os_str().to_os_string();
    sidecar.push(suffix);
    sidecar.into()
}

fn project_db_path(main_path: &str, project_id: i64) -> Result<PathBuf, StorageError> {
    if project_id <= 0 {
        return Err(StorageError::query(format!(
            "Invalid project id for per-project database: {project_id}"
        )));
    }
    let main = Path::new(main_path);
    let dir = main.with_extension("projects");
    std::fs::create_dir_all(&dir).map_err(|e| {
        StorageError::Connection(format!(
            "Failed to create per-project database directory {}: {e}",
            dir.display()
        ))
    })?;
    Ok(dir.join(format!("project_{project_id}.db")))
}

fn file_size_or_zero(path: &Path) -> Result<u64, StorageError> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(StorageError::from(error)),
    }
}

fn sqlite_primary_code(error: &rusqlite::Error) -> Option<std::os::raw::c_int> {
    if let rusqlite::Error::SqliteFailure(err, _) = error {
        Some(err.extended_code & 0xFF)
    } else {
        None
    }
}

fn map_sqlite_error(error: rusqlite::Error) -> StorageError {
    // Prefer the structured SQLite result code over message text: disk-full
    // has primary code 13 (SQLITE_FULL) in the low byte of the extended
    // code, which survives message rewording across SQLite versions.
    if sqlite_primary_code(&error) == Some(13) {
        return StorageError::storage_full(error.to_string());
    }
    let message = error.to_string();
    if message.to_lowercase().contains("no space")
        || message.to_lowercase().contains("disk full")
        || message.to_lowercase().contains("enospc")
    {
        return StorageError::storage_full(message);
    }
    StorageError::Sqlite(message)
}

fn is_busy_error(error: &StorageError) -> bool {
    match error {
        StorageError::Sqlite(message) | StorageError::Transaction(message) => {
            let lowered = message.to_lowercase();
            lowered.contains("busy")
                || lowered.contains("locked")
                || lowered.contains("database is locked")
                || lowered.contains("database table is locked")
        }
        _ => false,
    }
}

impl std::fmt::Debug for SqliteClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteClient")
            .field("config", &self.config)
            .field("has_connection", &true)
            .finish()
    }
}

impl cce_metrics::SqliteStore for SqliteClient {
    type Error = StorageError;

    fn execute_write(
        &self,
        sql: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> Result<usize, StorageError> {
        let conn = self.write_connection()?;
        conn.execute(sql, params)
            .map_err(|e| StorageError::Sqlite(e.to_string()))
    }

    fn execute_write_batch(
        &self,
        sql: &str,
        batch: &[Vec<Box<dyn rusqlite::ToSql>>],
    ) -> Result<usize, StorageError> {
        if batch.is_empty() {
            return Ok(0);
        }
        let mut conn = self.write_connection()?;
        let tx = conn
            .transaction()
            .map_err(|e| StorageError::Transaction(format!("Failed to start batch: {e}")))?;
        let mut inserted = 0;
        {
            let mut stmt = tx
                .prepare(sql)
                .map_err(|e| StorageError::Sqlite(e.to_string()))?;
            // A failing row aborts the whole batch: skipping rows here would
            // report nominal success while silently losing metrics data that
            // no replay mechanism can recover.
            for params in batch {
                let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
                stmt.execute(refs.as_slice())
                    .map_err(|e| StorageError::Sqlite(format!("Failed batch row: {e}")))?;
                inserted += 1;
            }
        }
        tx.commit()
            .map_err(|e| StorageError::Transaction(format!("Failed to commit batch: {e}")))?;
        Ok(inserted)
    }

    fn query_rows(
        &self,
        sql: &str,
        params: &[&dyn rusqlite::ToSql],
        f: &mut dyn FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<cce_metrics::AggregatedMetric>,
    ) -> Result<Vec<cce_metrics::AggregatedMetric>, StorageError> {
        let conn = self.read_connection()?;
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params, f)
            .map_err(|e| StorageError::Sqlite(e.to_string()))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| StorageError::Sqlite(e.to_string()))
    }
}

impl cce_storage_common::metadb::MetadataProjectScope for SqliteClient {
    fn scope_to_project(&self, project_id: i64) -> Result<Self, StorageError> {
        Ok(Self::for_project(self, project_id)?.as_ref().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migration;
    use tempfile::NamedTempFile;

    #[test]
    fn test_sqlite_client_new() {
        let temp = NamedTempFile::new().expect("Failed to create temp file");
        let path = temp.path().to_string_lossy().to_string();
        let config = SqliteConfig::new(path);
        let client = SqliteClient::new(config).expect("Failed to create client");
        assert_eq!(
            client.config.path,
            temp.path().to_string_lossy().to_string()
        );
        let conn = client.write_connection().expect("Failed to get connection");
        let schema_version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("Failed to read schema version");
        assert_eq!(schema_version, migration::LATEST_SCHEMA_VERSION);
    }

    #[test]
    fn test_temp_store_pragma_follows_config() {
        let file_client = SqliteClient::new(SqliteConfig::new(":memory:".to_string()))
            .expect("Failed to create client");
        let conn = file_client
            .write_connection()
            .expect("Failed to get connection");
        let file_value: i64 = conn
            .query_row("PRAGMA temp_store", [], |row| row.get(0))
            .expect("Failed to read temp_store");
        assert_eq!(file_value, 1);

        let mem_client = SqliteClient::new(
            SqliteConfig::new(":memory:".to_string())
                .temp_store(cce_config::global::SqliteTempStore::Memory),
        )
        .expect("Failed to create client");
        let conn = mem_client
            .write_connection()
            .expect("Failed to get connection");
        let mem_value: i64 = conn
            .query_row("PRAGMA temp_store", [], |row| row.get(0))
            .expect("Failed to read temp_store");
        assert_eq!(mem_value, 2);
    }

    #[test]
    fn test_read_connection_uses_read_quota() {
        let temp = NamedTempFile::new().expect("Failed to create temp file");
        let path = temp.path().to_string_lossy().to_string();
        let config = SqliteConfig::new(path).read_mmap_size(4096);
        let client = SqliteClient::new(config).expect("Failed to create client");
        let write_conn = client.write_connection().expect("Failed to get connection");
        let write_mmap: i64 = write_conn
            .query_row("PRAGMA mmap_size", [], |row| row.get(0))
            .expect("Failed to read write mmap_size");
        assert_eq!(write_mmap, 268435456);
        let read_conn = client
            .read_conn
            .as_ref()
            .expect("file-backed client has a read connection")
            .lock();
        let read_mmap: i64 = read_conn
            .query_row("PRAGMA mmap_size", [], |row| row.get(0))
            .expect("Failed to read read mmap_size");
        assert_eq!(read_mmap, 4096);
    }

    #[test]
    fn test_project_client_cache_evicts_oldest() {
        let temp = NamedTempFile::new().expect("Failed to create temp file");
        let path = temp.path().to_string_lossy().to_string();
        let config = SqliteConfig::new(path).max_project_clients(1);
        let client = SqliteClient::new(config).expect("Failed to create client");

        let first = client.for_project(1).expect("Failed to open project 1");
        assert_eq!(client.project_clients.lock().len(), 1);
        let _second = client.for_project(2).expect("Failed to open project 2");
        assert_eq!(client.project_clients.lock().len(), 1);
        assert!(!client.project_clients.lock().contains_key(&1));
        assert!(client.project_clients.lock().contains_key(&2));
        assert_eq!(first.scoped_project_id, Some(1));
    }

    #[test]
    fn test_execute_write_batch_inserts_atomically() {
        use cce_metrics::SqliteStore;

        let client = SqliteClient::in_memory().expect("Failed to create client");
        const SQL: &str = "INSERT INTO metrics_aggregated
             (timestamp, metric_name, metric_type, labels_json, count, avg, median, max, p90, p99, project_id, operation_type)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";
        let batch: Vec<Vec<Box<dyn rusqlite::ToSql>>> = (0..5)
            .map(|i| {
                let row: Vec<Box<dyn rusqlite::ToSql>> = vec![
                    Box::new("2026-01-01T00:00:00Z".to_string()),
                    Box::new(format!("metric_{i}")),
                    Box::new("counter".to_string()),
                    Box::new(None::<String>),
                    Box::new(1i64),
                    Box::new(None::<f64>),
                    Box::new(None::<f64>),
                    Box::new(None::<f64>),
                    Box::new(None::<f64>),
                    Box::new(None::<f64>),
                    Box::new(None::<i64>),
                    Box::new(None::<String>),
                ];
                row
            })
            .collect();

        let inserted = client
            .execute_write_batch(SQL, &batch)
            .expect("batch insert must succeed");
        assert_eq!(inserted, 5);

        let count: i64 = client
            .read_connection()
            .expect("read connection")
            .query_row("SELECT COUNT(*) FROM metrics_aggregated", [], |row| {
                row.get(0)
            })
            .expect("count rows");
        assert_eq!(count, 5);

        let empty: Vec<Vec<Box<dyn rusqlite::ToSql>>> = Vec::new();
        assert_eq!(
            client
                .execute_write_batch(SQL, &empty)
                .expect("empty batch must succeed"),
            0
        );
    }

    #[test]
    fn test_sqlite_client_transaction() {
        let temp = NamedTempFile::new().expect("Failed to create temp file");
        let path = temp.path().to_string_lossy().to_string();
        let config = SqliteConfig::new(path);
        let client = SqliteClient::new(config).expect("Failed to create client");

        let result = client.with_transaction(|tx| {
            tx.execute(
                "CREATE TABLE IF NOT EXISTS test_table (id INTEGER PRIMARY KEY)",
                [],
            )
            .map_err(|e| StorageError::Query(e.to_string()))?;
            Ok(42)
        });

        assert_eq!(result.expect("Transaction failed"), 42);
    }

    #[test]
    fn test_sqlite_client_get_stats() {
        let temp = NamedTempFile::new().expect("Failed to create temp file");
        let path = temp.path().to_string_lossy().to_string();
        let config = SqliteConfig::new(path);
        let client = SqliteClient::new(config).expect("Failed to create client");

        let stats = client.get_stats().expect("Failed to get stats");
        assert!(stats.total_size_bytes > 0);
        assert_eq!(stats.item_count, 0);
    }

    #[test]
    fn test_sqlite_client_counts_domain_records() {
        let client = SqliteClient::in_memory().expect("Failed to create client");
        client
            .with_transaction(|tx| {
                tx.execute(
                    "INSERT INTO projects (name, root_path, created_at, updated_at)
                     VALUES ('test', '/tmp/test', 1, 1)",
                    [],
                )
                .map_err(|error| StorageError::insert("projects", error.to_string()))?;
                Ok(())
            })
            .expect("Failed to insert test project");

        let stats = client.get_stats().expect("Failed to get stats");
        assert_eq!(stats.item_count, 1);
    }

    #[test]
    fn for_project_keeps_registry_and_isolates_project_metadata() {
        let temp = NamedTempFile::new().expect("Failed to create temp file");
        let path = temp.path().to_string_lossy().to_string();
        let client = SqliteClient::with_path(path).expect("Failed to create client");
        let p1 = client
            .with_transaction(|tx| {
                ProjectRepository::insert(
                    tx,
                    &crate::types::NewProjectRecord::new(
                        "alpha".to_string(),
                        "/tmp/alpha".to_string(),
                    ),
                )
            })
            .expect("insert project");

        client
            .project_meta_set_int_sync(p1, "sample_key", 7)
            .expect("write project meta");

        let project = client.for_project(p1).expect("open project db");
        assert_eq!(
            project
                .project_meta_get_int_sync(p1, "sample_key")
                .expect("read project meta"),
            7
        );

        let registry_count: i64 = client
            .read_connection()
            .expect("registry connection")
            .query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))
            .expect("count registry rows");
        assert_eq!(registry_count, 1);

        let stats = client.get_stats().expect("aggregated stats");
        assert!(stats.total_size_bytes > 0);
    }

    #[test]
    fn test_sqlite_sidecar_path_preserves_database_extension() {
        let path = Path::new("metadata.sqlite");
        assert_eq!(
            sqlite_sidecar_path(path, "-wal"),
            Path::new("metadata.sqlite-wal")
        );
    }

    #[test]
    fn test_sqlite_client_rejects_invalid_configuration() {
        let config = SqliteConfig::new(":memory:").cache_size(-1_048_577);
        let result = SqliteClient::new(config);
        assert!(matches!(result, Err(StorageError::Connection(_))));
    }

    #[test]
    fn for_project_creates_isolated_databases() {
        let temp = NamedTempFile::new().expect("Failed to create temp file");
        let path = temp.path().to_string_lossy().to_string();
        let client = SqliteClient::with_path(path).expect("Failed to create client");

        let p1 = client
            .with_transaction(|tx| {
                ProjectRepository::insert(
                    tx,
                    &crate::types::NewProjectRecord::new(
                        "alpha".to_string(),
                        "/tmp/alpha".to_string(),
                    ),
                )
            })
            .expect("insert project 1");
        let p2 = client
            .with_transaction(|tx| {
                ProjectRepository::insert(
                    tx,
                    &crate::types::NewProjectRecord::new(
                        "beta".to_string(),
                        "/tmp/beta".to_string(),
                    ),
                )
            })
            .expect("insert project 2");

        let db1 = client.for_project(p1).expect("open project 1 db");
        let db2 = client.for_project(p2).expect("open project 2 db");
        assert_ne!(db1.config().path, db2.config().path);
        assert_ne!(db1.config().path, client.config().path);

        db1.with_transaction(|tx| {
            use crate::repo::ChunkRepository;
            use crate::types::ChunkRecord;
            let chunk = ChunkRecord::new(
                "c1".to_string(),
                "src/a.rs".to_string(),
                "nl".to_string(),
                1,
                2,
            )
            .with_project_id(p1);
            ChunkRepository::insert(tx, &chunk)
        })
        .expect("write chunk to project 1");

        let conn1 = db1.read_connection().expect("read project 1");
        let conn2 = db2.read_connection().expect("read project 2");
        let count1: i64 = conn1
            .query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))
            .expect("count chunks project 1");
        let count2: i64 = conn2
            .query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))
            .expect("count chunks project 2");
        assert_eq!(count1, 1);
        assert_eq!(count2, 0, "project databases must be isolated");

        let db1_again = client.for_project(p1).expect("re-open project 1 db");
        assert!(Arc::ptr_eq(&db1, &db1_again));

        let memory = SqliteClient::in_memory().expect("in-memory client");
        let memory_project = memory.for_project(p1).expect("memory project");
        assert_eq!(
            memory_project.config().path,
            memory.config().path,
            "in-memory clients must not open separate project databases"
        );
    }

    #[test]
    fn delete_project_db_removes_project_file() {
        let temp = NamedTempFile::new().expect("Failed to create temp file");
        let path = temp.path().to_string_lossy().to_string();
        let client = SqliteClient::with_path(path).expect("Failed to create client");
        let p1 = client
            .with_transaction(|tx| {
                ProjectRepository::insert(
                    tx,
                    &crate::types::NewProjectRecord::new(
                        "alpha".to_string(),
                        "/tmp/alpha".to_string(),
                    ),
                )
            })
            .expect("insert project");

        let project = client.for_project(p1).expect("open project db");
        let project_path = project.config().path.clone();
        assert!(std::path::Path::new(&project_path).exists());

        let removed = client
            .delete_project_db_sync(p1)
            .expect("delete project database");
        assert!(removed >= 1);
        assert!(
            !std::path::Path::new(&project_path).exists(),
            "project database file must be removed"
        );

        // The evicted handle must not serve stale rows: reopening the
        // project yields a fresh database that reads back empty.
        let reopened = client.for_project(p1).expect("reopen project db");
        let count: i64 = reopened
            .read_connection()
            .expect("reopened connection")
            .query_row("SELECT COUNT(*) FROM chunks", [], |row| row.get(0))
            .unwrap_or(0);
        assert_eq!(count, 0);
    }
}
