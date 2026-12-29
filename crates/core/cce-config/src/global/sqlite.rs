use serde::{Deserialize, Serialize};

use crate::validation::{Validate, ValidationResult};
use cce_types::error::config::ConfigValidationError;

/// SQLite synchronous mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum SqliteSyncMode {
    /// No synchronous calls
    Off,
    /// Normal synchronous mode
    #[default]
    Normal,
    /// Full synchronous mode
    Full,
    /// Extra synchronous mode
    Extra,
}

impl std::fmt::Display for SqliteSyncMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SqliteSyncMode::Off => write!(f, "OFF"),
            SqliteSyncMode::Normal => write!(f, "NORMAL"),
            SqliteSyncMode::Full => write!(f, "FULL"),
            SqliteSyncMode::Extra => write!(f, "EXTRA"),
        }
    }
}

/// SQLite temporary storage location
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum SqliteTempStore {
    /// Let SQLite choose (file-backed in standard builds).
    Default,
    /// Spill temporary tables and sort results to disk.
    #[default]
    File,
    /// Keep temporary tables and sort results in memory.
    Memory,
}

impl std::fmt::Display for SqliteTempStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Default => write!(f, "DEFAULT"),
            Self::File => write!(f, "FILE"),
            Self::Memory => write!(f, "MEMORY"),
        }
    }
}

/// SQLite configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SqliteConfig {
    /// Database file path
    pub path: String,
    /// Enable WAL mode for better concurrency
    pub enable_wal: bool,
    /// Enable foreign key constraints
    pub enable_fk: bool,
    /// Synchronous mode
    /// In WAL mode, NORMAL is recommended for balance of safety and performance
    #[serde(default)]
    pub synchronous: SqliteSyncMode,
    /// Cache size in KB (negative value means KB, positive means pages)
    /// Default: -64000 (64MB)
    pub cache_size: i32,
    /// Busy timeout in milliseconds for lock waiting
    /// Default: 5000 (5 seconds)
    pub busy_timeout_ms: u32,
    /// Memory-mapped I/O size in bytes (0 to disable)
    /// Default: 268435456 (256MB)
    pub mmap_size: u64,
    /// Page cache for the read-only connection, same units as
    /// `cache_size`. The read connection serves queries only, so its
    /// default is a small fixed cache instead of the write budget.
    /// Default: -8192 (8MB)
    pub read_cache_size: i32,
    /// Memory-mapped I/O size for the read-only connection in bytes
    /// (0 to disable). Default: 0, so query file pages enter through
    /// the ordinary page cache instead of a second large mapping.
    pub read_mmap_size: u64,
    /// Where SQLite places temporary tables and sort results.
    /// Default: FILE to avoid unbounded in-memory temporary structures.
    #[serde(default)]
    pub temp_store: SqliteTempStore,
    /// Maximum number of per-project clients cached in memory (0 = unlimited).
    #[serde(default = "default_max_project_clients")]
    pub max_project_clients: usize,
}

fn default_max_project_clients() -> usize {
    8
}

impl Default for SqliteConfig {
    fn default() -> Self {
        Self {
            path: "metadata.db".to_string(),
            enable_wal: true,
            enable_fk: true,
            synchronous: SqliteSyncMode::default(),
            cache_size: -64000,
            busy_timeout_ms: 5000,
            mmap_size: 268435456,
            read_cache_size: -8192,
            read_mmap_size: 0,
            temp_store: SqliteTempStore::default(),
            max_project_clients: default_max_project_clients(),
        }
    }
}

impl Validate for SqliteConfig {
    fn validate_structured(&self) -> ValidationResult {
        if self.cache_size < -1048576 || self.cache_size > 1048576 {
            return Err(ConfigValidationError::out_of_range(
                "cache_size",
                self.cache_size.to_string(),
                "-1048576",
                "1048576",
            ));
        }
        if self.read_cache_size < -1048576 || self.read_cache_size > 1048576 {
            return Err(ConfigValidationError::out_of_range(
                "read_cache_size",
                self.read_cache_size.to_string(),
                "-1048576",
                "1048576",
            ));
        }
        if self.max_project_clients > 256 {
            return Err(ConfigValidationError::out_of_range(
                "max_project_clients",
                self.max_project_clients.to_string(),
                "0",
                "256",
            ));
        }
        Ok(())
    }
}

impl SqliteConfig {
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            ..Default::default()
        }
    }

    pub fn with_path(path: impl Into<String>) -> Self {
        Self::new(path)
    }

    pub fn enable_wal(mut self) -> Self {
        self.enable_wal = true;
        self
    }

    pub fn disable_wal(mut self) -> Self {
        self.enable_wal = false;
        self
    }

    pub fn enable_fk(mut self) -> Self {
        self.enable_fk = true;
        self
    }

    pub fn disable_fk(mut self) -> Self {
        self.enable_fk = false;
        self
    }

    pub fn synchronous(mut self, mode: SqliteSyncMode) -> Self {
        self.synchronous = mode;
        self
    }

    pub fn cache_size(mut self, size: i32) -> Self {
        self.cache_size = size;
        self
    }

    pub fn busy_timeout_ms(mut self, timeout: u32) -> Self {
        self.busy_timeout_ms = timeout;
        self
    }

    pub fn mmap_size(mut self, size: u64) -> Self {
        self.mmap_size = size;
        self
    }

    pub fn read_cache_size(mut self, size: i32) -> Self {
        self.read_cache_size = size;
        self
    }

    pub fn read_mmap_size(mut self, size: u64) -> Self {
        self.read_mmap_size = size;
        self
    }

    pub fn temp_store(mut self, store: SqliteTempStore) -> Self {
        self.temp_store = store;
        self
    }

    pub fn max_project_clients(mut self, max: usize) -> Self {
        self.max_project_clients = max;
        self
    }
}
