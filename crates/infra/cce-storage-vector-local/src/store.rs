//! Local vector store backed by simvec.

use std::collections::HashMap;
use std::sync::Arc;

use cce_config::modules::{
    DistanceMetric as CceDistance, LocalVectorConfig, MemoryPlacement,
    QuantizationConfig as CceQuantization,
};
use cce_storage_common::{
    DenseSearchQuery, Payload, ScoredPoint, SearchFilter, VectorPoint, VectorStorage,
    VectorWriteMetrics, internal_fetch_limit, payload_matches_filter, vector_collection_name,
};
use cce_types::{PointKind, StorageError};
use simvec::{
    CollectionConfig, CompressionRatio as SimCompression, DEFAULT_VECTOR_NAME,
    DistanceMetric as SimDistance, FilterCondition, HnswConfig as SimHnsw, LocalVectorEngine,
    Memory as SimMemory, PointId, QuantizationConfig as SimQuantization,
    QuantizationSearchParams as SimQuantizationSearchParams,
    QuantizationType as SimQuantizationType, SearchQuery as SimQuery,
    StorageConfig as SimStorageConfig, VectorFilter as SimFilter, VectorPoint as SimPoint,
    VectorSpaceConfig as SimVectorSpaceConfig, error::VectorSearchError,
};

/// Embedded local vector store (single collection, group-isolated).
///
/// Resilience note: unlike the Qdrant branch this store performs in-process
/// calls with no network hop, so it carries no circuit breaker, retry loop,
/// or remote metrics. Validation failures (dimension, non-finite elements)
/// fail fast; I/O errors surface directly through `StorageError`.
#[derive(Clone)]
pub struct LocalVectorStore {
    engine: Arc<LocalVectorEngine>,
    collection: String,
    vector_size: usize,
    distance: SimDistance,
    // The collection-creation config derived from LocalVectorConfig.
    // ensure_collection recreates from this exact config so a collection
    // deleted out-of-band comes back with its placement, quotas and
    // quantization tier intact instead of silently degrading to defaults.
    collection_config: CollectionConfig,
    quantization_oversampling: Option<f64>,
}

impl std::fmt::Debug for LocalVectorStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalVectorStore")
            .field("collection", &self.collection)
            .field("vector_size", &self.vector_size)
            .field("distance", &self.distance)
            .field("quantization_oversampling", &self.quantization_oversampling)
            .finish()
    }
}

impl LocalVectorStore {
    /// Open (or create) the engine rooted at the resolved data dir and ensure
    /// the shared collection exists with the configured dimension and metric.
    pub fn open(config: &LocalVectorConfig, sqlite_path: &str) -> Result<Self, StorageError> {
        let data_dir = config.resolved_data_dir(sqlite_path);
        Self::open_inner(std::path::PathBuf::from(data_dir), config)
    }

    /// Open with an explicit data dir (tests and tooling).
    pub fn open_at(
        data_dir: impl AsRef<std::path::Path>,
        config: &LocalVectorConfig,
    ) -> Result<Self, StorageError> {
        Self::open_inner(data_dir.as_ref().to_path_buf(), config)
    }

    fn open_inner(
        data_dir: std::path::PathBuf,
        config: &LocalVectorConfig,
    ) -> Result<Self, StorageError> {
        let storage = SimStorageConfig {
            build_memory_budget_bytes: (config.storage_build_memory_budget_bytes > 0)
                .then_some(config.storage_build_memory_budget_bytes),
            ..SimStorageConfig::default()
        };
        let engine =
            LocalVectorEngine::open_with_storage(&data_dir, storage).map_err(map_simvec_error)?;
        let collection = vector_collection_name();
        let distance = map_distance(config.distance_metric);
        let desired = build_collection_config(config, distance)?;
        if !engine.collection_exists(&collection) {
            engine
                .create_collection(&collection, &desired)
                .map_err(map_simvec_error)?;
        } else {
            match engine.collection_config(&collection) {
                Ok(Some(existing)) => {
                    check_collection_compatible(&existing, &desired)?;
                }
                Ok(None) => {
                    return Err(StorageError::not_found(format!("collection {collection}")));
                }
                Err(VectorSearchError::CorruptData(reason)) => {
                    tracing::warn!(
                        reason = %reason,
                        "local collection metadata incompatible with current simvec format; rebuilding"
                    );
                    engine
                        .delete_collection(&collection)
                        .map_err(map_simvec_error)?;
                    engine
                        .create_collection(&collection, &desired)
                        .map_err(map_simvec_error)?;
                }
                Err(other) => return Err(map_simvec_error(other)),
            }
        }
        let store = Self {
            engine: Arc::new(engine),
            collection: collection.clone(),
            vector_size: config.vector_size,
            distance,
            collection_config: desired,
            quantization_oversampling: config.quantization_oversampling,
        };
        store.log_footprint(config);
        Ok(store)
    }

    /// Report the collection footprint at open using the engine's own
    /// admission estimate (vector column capacity, payload pages, graph
    /// nodes, quantization codes, WAL). The estimate is the same figure
    /// the byte quotas judge against, so both numbers stay consistent.
    /// Crossing the soft quota or half of effective memory warns at startup
    /// and points at the only two remedies: a larger budget, or the remote
    /// backend behind a full reindex. Nothing is migrated automatically.
    fn log_footprint(&self, config: &LocalVectorConfig) {
        let info = match self.engine.collection_info(&self.collection) {
            Ok(info) => info,
            Err(e) => {
                tracing::warn!(error = %e, "local vector collection info unavailable at open");
                return;
            }
        };
        let over_memory_half =
            cce_utils::mem_total_bytes().is_some_and(|total| info.memory_bytes > total / 2);
        if info.quota_soft_exceeded || over_memory_half {
            tracing::warn!(
                points = info.vector_count,
                estimated_bytes = info.memory_bytes,
                soft_bytes = ?info.quota_soft_bytes,
                hard_bytes = ?info.quota_hard_bytes,
                placement = %config.memory_placement.as_str(),
                "local vector collection exceeds its memory budget; raise memory_budget_bytes or switch vector_backend to qdrant (full reindex required)"
            );
        } else if config.memory_budget_bytes == 0 {
            tracing::warn!(
                points = info.vector_count,
                estimated_bytes = info.memory_bytes,
                placement = %config.memory_placement.as_str(),
                "local vector collection has no memory_budget_bytes quota; growth is bounded only by the deployment memory limit; set memory_budget_bytes or switch vector_backend to qdrant (full reindex required)"
            );
        } else {
            tracing::info!(
                points = info.vector_count,
                estimated_bytes = info.memory_bytes,
                soft_bytes = ?info.quota_soft_bytes,
                hard_bytes = ?info.quota_hard_bytes,
                placement = %config.memory_placement.as_str(),
                "local vector collection ready"
            );
        }
    }

    /// Underlying engine root (diagnostics and tests).
    pub fn data_dir(&self) -> std::path::PathBuf {
        self.engine.root_dir().to_path_buf()
    }

    /// Collection name served by this store.
    pub fn collection_name(&self) -> &str {
        &self.collection
    }

    fn simvec_filter(filter: &SearchFilter) -> Option<SimFilter> {
        // `raw_filter` is a Qdrant-only escape hatch with no local meaning.
        // Queries that set it are rejected in `search_dense` before reaching
        // here; the debug log below is a second line of defense for any
        // future caller that bypasses that check.
        if filter.raw_filter.is_some() {
            tracing::debug!("local vector backend ignores raw_filter");
        }
        let mut sim = SimFilter::new();
        let mut has = false;
        if let Some(ref group_id) = filter.group_id {
            sim = sim.must(FilterCondition::match_value("group_id", group_id.as_str()));
            has = true;
        }
        if let Some(ref file_path) = filter.file_path {
            let normalized = cce_types::normalize_project_path(file_path);
            sim = sim.must(FilterCondition::match_value("file_path", normalized));
            has = true;
        }
        if let Some(point_type) = filter.point_type {
            sim = sim.must(FilterCondition::match_value(
                "type",
                point_type.as_u8().to_string(),
            ));
            has = true;
        }
        if !filter.epochs.is_empty() {
            if filter.epochs.len() == 1 {
                sim = sim.must(FilterCondition::match_value(
                    "epoch",
                    filter.epochs[0].to_string(),
                ));
            } else {
                for epoch in &filter.epochs {
                    sim = sim.should(FilterCondition::match_value("epoch", epoch.to_string()));
                }
            }
            has = true;
        }
        if let Some(ref categories) = filter.include_categories
            && !categories.is_empty()
        {
            for cat in categories {
                sim = sim.should(FilterCondition::match_value(
                    "category",
                    cat.as_u8().to_string(),
                ));
            }
            has = true;
        }
        if let Some(ref categories) = filter.exclude_categories {
            for cat in categories {
                sim = sim.must_not(FilterCondition::match_value(
                    "category",
                    cat.as_u8().to_string(),
                ));
                has = true;
            }
        }
        if filter.exclude_test {
            sim = sim.must_not(FilterCondition::match_value("test", "true"));
            has = true;
        }
        if filter.exclude_generated {
            sim = sim.must_not(FilterCondition::match_value("generated", "true"));
            has = true;
        }
        if filter.exclude_dependency {
            sim = sim.must_not(FilterCondition::match_value("dependency", "true"));
            has = true;
        }
        if has { Some(sim) } else { None }
    }

    fn delete_with_filter(&self, filter: &SimFilter) -> Result<usize, StorageError> {
        let deleted = self
            .engine
            .delete_by_filter(&self.collection, filter)
            .map_err(map_simvec_error)?;
        Ok(deleted as usize)
    }
}

/// Map cce distance metric to simvec metric.
fn map_distance(metric: CceDistance) -> SimDistance {
    match metric {
        CceDistance::Cosine => SimDistance::Cosine,
        CceDistance::Euclid => SimDistance::Euclid,
        CceDistance::Dot => SimDistance::Dot,
    }
}

fn build_hnsw_config(config: &LocalVectorConfig) -> Option<SimHnsw> {
    let m = config.hnsw_m.map(|v| v as usize);
    let ef_construct = config.hnsw_ef_construct.map(|v| v as usize);
    let ef_search = config.hnsw_ef_search;
    let threshold = config.full_scan_threshold;
    let threads = config.hnsw_max_indexing_threads;
    if m.is_none()
        && ef_construct.is_none()
        && ef_search.is_none()
        && threshold.is_none()
        && threads.is_none()
    {
        return None;
    }
    let mut hnsw = SimHnsw::default();
    if let Some(m) = m {
        hnsw.m = m;
    }
    if let Some(ef) = ef_construct {
        hnsw.ef_construct = ef;
    }
    if let Some(ef) = ef_search {
        hnsw.ef_search = ef;
    }
    if let Some(threshold) = threshold {
        hnsw.full_scan_threshold = Some(threshold);
    }
    if let Some(threads) = threads {
        hnsw.max_indexing_threads = Some(threads);
    }
    if let Err(e) = hnsw.validate() {
        tracing::warn!(error = %e, "invalid local hnsw config, using engine default");
        return None;
    }
    Some(hnsw)
}

/// Map the configured placement onto the engine placement. Only cold and
/// cached are exposed: pinned dense storage is rejected by the engine and
/// would defeat the mmap design.
fn map_memory(placement: MemoryPlacement) -> SimMemory {
    match placement {
        MemoryPlacement::Cold => SimMemory::Cold,
        MemoryPlacement::Cached => SimMemory::Cached,
    }
}

/// Map the shared quantization tier onto the engine tier. The local
/// mapping is deliberately narrower than the shared config: scalar int8
/// only, product compression x8..x64, binary direct. Anything else is a
/// validation error here, never a silent downgrade at creation time.
/// Quantization codes follow the vector column placement, so a cold
/// column also keeps code pages out of idle residency; the authoritative
/// f32 vectors stay stored for exact rescoring either way.
fn map_quantization(
    quantization: &CceQuantization,
    placement: SimMemory,
) -> Result<Option<SimQuantization>, StorageError> {
    let mapped = match quantization {
        CceQuantization::Disabled => None,
        CceQuantization::Binary => Some(SimQuantization::binary()),
        CceQuantization::Scalar(config) => {
            if config.quant_type != "int8" {
                return Err(StorageError::validation(format!(
                    "local vector scalar quantization supports int8 only, got '{}'",
                    config.quant_type
                )));
            }
            if !config.quantile.is_finite() || !(0.5..=1.0).contains(&config.quantile) {
                return Err(StorageError::validation(format!(
                    "local scalar quantization quantile must be in [0.5, 1.0], got {}",
                    config.quantile
                )));
            }
            Some(SimQuantization::scalar(config.quantile))
        }
        CceQuantization::Product(config) => {
            let compression = match config.compression.as_str() {
                "x8" => SimCompression::X8,
                "x16" => SimCompression::X16,
                "x32" => SimCompression::X32,
                "x64" => SimCompression::X64,
                other => {
                    return Err(StorageError::validation(format!(
                        "local product quantization compression must be one of x8/x16/x32/x64, got '{other}'"
                    )));
                }
            };
            Some(SimQuantization::product(compression))
        }
    };
    Ok(mapped.map(|quant| quant.with_memory(placement)))
}

/// Assemble the collection-creation config: placement on the dense space,
/// the byte budget mapped to the engine soft (80%) and hard (100%) quotas,
/// and the quantization tier. The budget judges the engine admission
/// estimate (a high-water mark including churn slots), so it must be
/// sized above the steady-state footprint plus overwrite headroom.
fn build_collection_config(
    config: &LocalVectorConfig,
    distance: SimDistance,
) -> Result<CollectionConfig, StorageError> {
    let mut collection_config = CollectionConfig::new(config.vector_size, distance);
    if let Some(hnsw) = build_hnsw_config(config) {
        collection_config = collection_config.with_hnsw(hnsw);
    }
    let placement = map_memory(config.memory_placement);
    if let Some(space) = collection_config.vectors.get_mut(DEFAULT_VECTOR_NAME) {
        let owned = std::mem::replace(
            space,
            SimVectorSpaceConfig::dense(config.vector_size, distance),
        );
        *space = owned.with_memory(placement);
    }
    if config.memory_budget_bytes > 0 {
        let budget = config.memory_budget_bytes;
        collection_config = collection_config
            .with_soft_bytes(budget - budget / 5)
            .with_max_bytes(budget);
    }
    if let Some(quantization) = map_quantization(&config.quantization, placement)? {
        collection_config = collection_config.with_quantization(quantization);
    }
    Ok(collection_config)
}

/// Effective placement of a persisted collection config. Collections
/// created before placement was writable carry no explicit value, which
/// the engine treats as its default (cached), so absence normalizes to
/// the default instead of demanding a rebuild under default settings.
fn effective_memory(config: &CollectionConfig) -> SimMemory {
    config
        .default_space()
        .and_then(|space| space.memory())
        .unwrap_or_default()
}

fn quantization_label(quantization: Option<&SimQuantization>) -> &'static str {
    match quantization {
        None => "disabled",
        Some(quant) => match &quant.quant_type {
            SimQuantizationType::Scalar { .. } => "scalar",
            SimQuantizationType::Product { .. } => "product",
            SimQuantizationType::Binary { .. } => "binary",
        },
    }
}

/// Reject an existing collection whose creation-time settings (dimension,
/// distance, placement, byte quotas, quantization tier) disagree with the
/// desired config. These settings are baked into the persisted segments;
/// the only remedy is a full reindex, stated explicitly in the error.
/// Quantization code placement of `None` normalizes to following the
/// column placement, matching how the engine reads it back.
fn check_collection_compatible(
    existing: &CollectionConfig,
    desired: &CollectionConfig,
) -> Result<(), StorageError> {
    if existing.vector_size != desired.vector_size {
        return Err(StorageError::validation(format!(
            "local vector dimension mismatch: collection has {}, config wants {} (rebuild required)",
            existing.vector_size, desired.vector_size
        )));
    }
    if existing.distance != desired.distance {
        return Err(StorageError::validation(format!(
            "local vector distance mismatch: collection has {:?}, config wants {:?} (rebuild required)",
            existing.distance, desired.distance
        )));
    }
    let existing_memory = effective_memory(existing);
    if existing_memory != effective_memory(desired) {
        return Err(StorageError::validation(format!(
            "local vector memory placement mismatch: collection has {existing_memory:?}, config wants {:?} (rebuild required)",
            effective_memory(desired)
        )));
    }
    if existing.soft_bytes != desired.soft_bytes {
        return Err(StorageError::validation(format!(
            "local vector soft byte quota mismatch: collection has {:?}, config wants {:?} (rebuild required)",
            existing.soft_bytes, desired.soft_bytes
        )));
    }
    if existing.max_bytes != desired.max_bytes {
        return Err(StorageError::validation(format!(
            "local vector hard byte quota mismatch: collection has {:?}, config wants {:?} (rebuild required)",
            existing.max_bytes, desired.max_bytes
        )));
    }
    let existing_quantization = existing.quantization_config.as_ref().map(|quant| {
        if quant.memory_placement().is_none() {
            quant.clone().with_memory(existing_memory)
        } else {
            quant.clone()
        }
    });
    if existing_quantization != desired.quantization_config {
        return Err(StorageError::validation(format!(
            "local vector quantization mismatch: collection has {}, config wants {} (rebuild required)",
            quantization_label(existing_quantization.as_ref()),
            quantization_label(desired.quantization_config.as_ref())
        )));
    }
    Ok(())
}

/// Convert shared payload to simvec payload map.
pub fn payload_to_map(payload: &Payload) -> HashMap<String, serde_json::Value> {
    match serde_json::to_value(payload) {
        Ok(serde_json::Value::Object(map)) => map.into_iter().collect(),
        _ => HashMap::new(),
    }
}

fn map_to_payload(map: &HashMap<String, serde_json::Value>) -> Result<Payload, StorageError> {
    let value = serde_json::Value::Object(map.clone().into_iter().collect());
    serde_json::from_value(value)
        .map_err(|e| StorageError::query(format!("invalid local payload: {e}")))
}

fn to_simvec_point(point: &VectorPoint) -> Result<SimPoint, StorageError> {
    if point.vector.iter().any(|v| !v.is_finite()) {
        return Err(StorageError::validation("non-finite vector element"));
    }
    let mut sim = SimPoint::new(point.id.clone(), point.vector.clone());
    sim.payload = Some(payload_to_map(&point.payload));
    Ok(sim)
}

fn from_simvec_point(
    id: String,
    vector: Vec<f32>,
    payload_map: Option<HashMap<String, serde_json::Value>>,
) -> Result<VectorPoint, StorageError> {
    let map = payload_map.unwrap_or_default();
    let payload = map_to_payload(&map)?;
    Ok(VectorPoint {
        id,
        vector,
        payload,
    })
}

/// Map simvec errors to storage errors.
pub fn map_simvec_error(err: VectorSearchError) -> StorageError {
    match err {
        VectorSearchError::CollectionNotFound(name) => StorageError::not_found(name),
        VectorSearchError::InvalidVectorDimension { expected, actual } => StorageError::validation(
            format!("invalid vector dimension: expected {expected}, got {actual}"),
        ),
        VectorSearchError::InvalidConfig(msg) | VectorSearchError::InvalidPointId(msg) => {
            StorageError::validation(msg)
        }
        VectorSearchError::NonFiniteElement(index) => {
            StorageError::validation(format!("non-finite vector element at index {index}"))
        }
        VectorSearchError::Io(e) => {
            StorageError::from(std::io::Error::new(e.kind(), e.to_string()))
        }
        VectorSearchError::Json(e) => StorageError::query(format!("local payload error: {e}")),
        VectorSearchError::Serialization(e) => {
            StorageError::query(format!("local storage error: {e}"))
        }
        other => StorageError::query(other.to_string()),
    }
}

/// Normalize each path and build payload values for a batched `match_any`
/// delete filter, so one filter matches points of any of the given files.
fn normalized_path_values(file_paths: &[&str]) -> Vec<serde_json::Value> {
    file_paths
        .iter()
        .map(|path| serde_json::Value::String(cce_types::normalize_project_path(path)))
        .collect()
}

impl VectorStorage for LocalVectorStore {
    fn backend_name(&self) -> &'static str {
        "local"
    }

    fn write_metrics(&self) -> Option<VectorWriteMetrics> {
        let snapshot = self.engine.collection_metrics(&self.collection).ok()?;
        Some(VectorWriteMetrics {
            txns_applied: snapshot.txns_applied,
            points_upserted: snapshot.points_upserted,
            wal_flushes: snapshot.wal_flushes,
            wal_txns_flushed: snapshot.wal_txns_flushed,
            apply_wait_nanos: snapshot.apply_wait_nanos,
            checkpoints: snapshot.checkpoints,
            checkpoint_total_nanos: snapshot.checkpoint.total_nanos,
            hnsw_builds: snapshot.hnsw_builds,
            hnsw_build_total_nanos: snapshot.hnsw_build.total_nanos,
        })
    }

    async fn ensure_collection(&self) -> Result<bool, StorageError> {
        if self.engine.collection_exists(&self.collection) {
            return Ok(false);
        }
        // Open-time creation already ensures the collection; reaching here
        // means it was deleted out-of-band, so recreate with the exact
        // creation config (placement, quotas, quantization, HNSW) the
        // collection was opened with.
        self.engine
            .create_collection(&self.collection, &self.collection_config)
            .map_err(map_simvec_error)?;
        Ok(true)
    }

    async fn collection_exists(&self) -> Result<bool, StorageError> {
        Ok(self.engine.collection_exists(&self.collection))
    }

    async fn delete_collection(&self) -> Result<(), StorageError> {
        self.engine
            .delete_collection(&self.collection)
            .map_err(map_simvec_error)
    }

    async fn clear_collection(&self) -> Result<(), StorageError> {
        // Physical clear is delete plus recreate so dimension and metric stay.
        let config = self
            .engine
            .collection_config(&self.collection)
            .map_err(map_simvec_error)?
            .ok_or_else(|| StorageError::not_found(format!("collection {}", self.collection)))?;
        self.engine
            .delete_collection(&self.collection)
            .map_err(map_simvec_error)?;
        self.engine
            .create_collection(&self.collection, &config)
            .map_err(map_simvec_error)?;
        Ok(())
    }

    async fn upsert_points(&self, points: &[VectorPoint]) -> Result<(), StorageError> {
        if points.is_empty() {
            return Ok(());
        }
        for point in points {
            if point.vector.len() != self.vector_size {
                return Err(StorageError::validation(format!(
                    "invalid vector dimension: expected {}, got {}",
                    self.vector_size,
                    point.vector.len()
                )));
            }
        }
        let engine = Arc::clone(&self.engine);
        let collection = self.collection.clone();
        let sim_points: Vec<SimPoint> = points
            .iter()
            .map(to_simvec_point)
            .collect::<Result<Vec<_>, _>>()?;
        tokio::task::spawn_blocking(move || {
            engine
                .upsert_batch(&collection, &sim_points)
                .map_err(map_simvec_error)
        })
        .await
        .map_err(|e| StorageError::query(format!("local upsert join failed: {e}")))?
    }

    async fn search_dense(
        &self,
        query: DenseSearchQuery,
    ) -> Result<Vec<ScoredPoint>, StorageError> {
        if query.vector.iter().any(|v| !v.is_finite()) {
            return Err(StorageError::validation("non-finite query vector"));
        }
        if query.vector.len() != self.vector_size {
            return Err(StorageError::validation(format!(
                "invalid query dimension: expected {}, got {}",
                self.vector_size,
                query.vector.len()
            )));
        }
        if query
            .filter
            .as_ref()
            .is_some_and(|filter| filter.raw_filter.is_some())
        {
            return Err(StorageError::validation(
                "raw_filter is Qdrant-only and not supported by the local vector backend",
            ));
        }
        let limit = query.limit.max(1);
        let excluded_len = query
            .filter
            .as_ref()
            .and_then(|f| f.excluded_files.as_ref().map(|v| v.len()))
            .unwrap_or(0);
        // Widen the engine scan only when a post-filter can drop rows here;
        // an unfiltered search scans exactly `limit`.
        let fetch_limit = internal_fetch_limit(
            limit,
            excluded_len,
            query.filter.as_ref(),
            &query.fetch_amplify,
        );
        let mut sim_query = SimQuery::new(query.vector.clone(), fetch_limit);
        if let Some(threshold) = query.score_threshold {
            sim_query = sim_query.with_score_threshold(threshold);
        }
        if let Some(ef) = query.hnsw_ef {
            sim_query = sim_query.with_knn(fetch_limit, Some(ef as usize));
        }
        // Quantized traversal keeps the engine defaults for rescoring
        // (on); only the configured candidate multiplier is injected.
        // Without quantization configured this stays unset and the engine
        // ignores the parameters on the exact path.
        if let Some(oversampling) = self.quantization_oversampling {
            sim_query = sim_query.with_quantization_params(SimQuantizationSearchParams {
                oversampling: Some(oversampling),
                ..SimQuantizationSearchParams::default()
            });
        }
        if let Some(ref filter) = query.filter
            && let Some(sim_filter) = Self::simvec_filter(filter)
        {
            sim_query = sim_query.with_filter(sim_filter);
        }
        let engine = Arc::clone(&self.engine);
        let collection = self.collection.clone();
        let results = tokio::task::spawn_blocking(move || {
            engine
                .search(&collection, &sim_query)
                .map_err(map_simvec_error)
        })
        .await
        .map_err(|e| StorageError::query(format!("local search join failed: {e}")))??;
        let mut scored: Vec<ScoredPoint> = Vec::new();
        for item in results {
            let payload_map = item.payload.unwrap_or_default();
            let payload = match map_to_payload(&payload_map) {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!(error = %e, id = %item.id, "skipping local hit with invalid payload");
                    continue;
                }
            };
            if let Some(ref filter) = query.filter
                && !payload_matches_filter(&payload, filter)
            {
                continue;
            }
            if let Some(threshold) = query.score_threshold
                && item.score < threshold
            {
                continue;
            }
            let id = if !payload.source_id.is_empty() {
                payload.source_id.clone()
            } else {
                item.id.to_string()
            };
            scored.push(ScoredPoint {
                id,
                score: item.score,
                payload,
            });
        }
        scored.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        scored.truncate(limit);
        Ok(scored)
    }

    async fn delete_by_file_path_scoped(
        &self,
        file_path: &str,
        group_id: &str,
        point_type: Option<PointKind>,
    ) -> Result<usize, StorageError> {
        let normalized = cce_types::normalize_project_path(file_path);
        let mut filter = SimFilter::new()
            .must(FilterCondition::match_value("group_id", group_id))
            .must(FilterCondition::match_value("file_path", normalized));
        if let Some(kind) = point_type {
            filter = filter.must(FilterCondition::match_value(
                "type",
                kind.as_u8().to_string(),
            ));
        }
        let engine = Arc::clone(&self.engine);
        let collection = self.collection.clone();
        tokio::task::spawn_blocking(move || {
            engine
                .delete_by_filter(&collection, &filter)
                .map(|deleted| deleted as usize)
                .map_err(map_simvec_error)
        })
        .await
        .map_err(|e| StorageError::query(format!("local delete join failed: {e}")))?
    }

    async fn delete_by_file_path_scoped_epoch(
        &self,
        file_path: &str,
        group_id: &str,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        let normalized = cce_types::normalize_project_path(file_path);
        let filter = SimFilter::new()
            .must(FilterCondition::match_value("group_id", group_id))
            .must(FilterCondition::match_value("file_path", normalized))
            .must(FilterCondition::match_value("epoch", epoch.to_string()));
        self.delete_with_filter(&filter)
    }

    async fn delete_by_file_paths_scoped(
        &self,
        file_paths: &[&str],
        group_id: &str,
        point_type: Option<PointKind>,
    ) -> Result<usize, StorageError> {
        if file_paths.is_empty() {
            return Ok(0);
        }
        let file_any = normalized_path_values(file_paths);
        let mut filter = SimFilter::new()
            .must(FilterCondition::match_value("group_id", group_id))
            .must(FilterCondition::match_any("file_path", file_any));
        if let Some(kind) = point_type {
            filter = filter.must(FilterCondition::match_value(
                "type",
                kind.as_u8().to_string(),
            ));
        }
        let engine = Arc::clone(&self.engine);
        let collection = self.collection.clone();
        tokio::task::spawn_blocking(move || {
            engine
                .delete_by_filter(&collection, &filter)
                .map(|deleted| deleted as usize)
                .map_err(map_simvec_error)
        })
        .await
        .map_err(|e| StorageError::query(format!("local batch delete join failed: {e}")))?
    }

    async fn delete_by_file_paths_scoped_epoch(
        &self,
        file_paths: &[&str],
        group_id: &str,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        if file_paths.is_empty() {
            return Ok(0);
        }
        let file_any = normalized_path_values(file_paths);
        let filter = SimFilter::new()
            .must(FilterCondition::match_value("group_id", group_id))
            .must(FilterCondition::match_any("file_path", file_any))
            .must(FilterCondition::match_value("epoch", epoch.to_string()));
        self.delete_with_filter(&filter)
    }

    async fn delete_by_group_epoch(
        &self,
        group_id: &str,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        let filter = SimFilter::new()
            .must(FilterCondition::match_value("group_id", group_id))
            .must(FilterCondition::match_value("epoch", epoch.to_string()));
        self.delete_with_filter(&filter)
    }

    async fn delete_by_group(&self, group_id: &str) -> Result<usize, StorageError> {
        let filter = SimFilter::new().must(FilterCondition::match_value("group_id", group_id));
        self.delete_with_filter(&filter)
    }

    async fn scroll_all_points(&self) -> Result<Vec<VectorPoint>, StorageError> {
        const PAGE: usize = 5000;
        let mut out = Vec::new();
        let mut offset: Option<PointId> = None;
        loop {
            let engine = Arc::clone(&self.engine);
            let collection = self.collection.clone();
            let current = offset.clone();
            let (points, next) = tokio::task::spawn_blocking(move || {
                engine
                    .scroll(&collection, PAGE, current.as_ref(), Some(true), Some(true))
                    .map_err(map_simvec_error)
            })
            .await
            .map_err(|e| StorageError::query(format!("local scroll join failed: {e}")))??;
            for sim in points {
                let id = sim.id.to_string();
                let vector = sim.vector().to_vec();
                match from_simvec_point(id, vector, sim.payload.clone()) {
                    Ok(point) => out.push(point),
                    Err(e) => {
                        tracing::warn!(error = %e, "skipping local point with invalid payload");
                    }
                }
            }
            match next {
                Some(next_offset) => offset = Some(next_offset),
                None => break,
            }
        }
        Ok(out)
    }

    async fn count_points_by_group(&self, group_id: &str) -> Result<usize, StorageError> {
        // Stream pages and count from payloads only. Vectors are never
        // fetched, so peak memory stays at one page instead of O(N*d).
        const PAGE: usize = 5000;
        let mut count = 0;
        let mut offset: Option<PointId> = None;
        loop {
            let engine = Arc::clone(&self.engine);
            let collection = self.collection.clone();
            let current = offset.clone();
            let (points, next) = tokio::task::spawn_blocking(move || {
                engine
                    .scroll(&collection, PAGE, current.as_ref(), Some(true), Some(false))
                    .map_err(map_simvec_error)
            })
            .await
            .map_err(|e| StorageError::query(format!("local count join failed: {e}")))??;
            for sim in points {
                let Some(map) = sim.payload else {
                    continue;
                };
                match map_to_payload(&map) {
                    Ok(payload) => {
                        if payload.group_id.as_deref() == Some(group_id) {
                            count += 1;
                        }
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "skipping local point with invalid payload");
                    }
                }
            }
            match next {
                Some(next_offset) => offset = Some(next_offset),
                None => break,
            }
        }
        Ok(count)
    }

    async fn count_all_points(&self) -> Result<usize, StorageError> {
        self.engine
            .count(&self.collection)
            .map(|v| v as usize)
            .map_err(map_simvec_error)
    }

    async fn health(&self) -> Result<bool, StorageError> {
        Ok(self.engine.collection_exists(&self.collection))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_config::modules::LocalVectorConfig;
    use cce_storage_common::Payload;
    use cce_types::{FileCategory, PointKind};

    fn test_config(dim: usize) -> LocalVectorConfig {
        LocalVectorConfig {
            vector_size: dim,
            ..Default::default()
        }
    }

    fn point(id: &str, vector: Vec<f32>, file: &str, group: &str, epoch: i64) -> VectorPoint {
        VectorPoint::new(
            id.to_string(),
            vector,
            Payload::new(file)
                .with_source_id(id.to_string())
                .with_group_id(group)
                .with_type(PointKind::Chunk)
                .with_category(FileCategory::Code)
                .with_epoch(epoch)
                .with_test(false),
        )
    }

    #[tokio::test]
    async fn upsert_search_and_delete_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = LocalVectorStore::open_at(dir.path(), &test_config(3)).expect("open store");
        store.ensure_collection().await.expect("ensure collection");

        let points = vec![
            point("p1", vec![1.0, 0.0, 0.0], "src/a.rs", "g1", 1),
            point("p2", vec![0.0, 1.0, 0.0], "src/b.rs", "g1", 1),
        ];
        store.upsert_points(&points).await.expect("upsert");

        let filter = SearchFilter {
            group_id: Some("g1".to_string()),
            epochs: vec![1],
            ..Default::default()
        };
        let results = store
            .search_dense(DenseSearchQuery::new(vec![1.0, 0.0, 0.0], 10).with_filter(filter))
            .await
            .expect("search");
        assert!(!results.is_empty());
        assert_eq!(results[0].id, "p1");

        store
            .delete_by_file_path_scoped("src/a.rs", "g1", None)
            .await
            .expect("delete file");
        assert_eq!(store.count_points_by_group("g1").await.expect("count"), 1);

        store.delete_by_group("g1").await.expect("delete group");
        assert_eq!(store.count_all_points().await.expect("count all"), 0);
    }

    #[tokio::test]
    async fn batch_delete_by_file_paths_matches_sequential() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = LocalVectorStore::open_at(dir.path(), &test_config(2)).expect("open store");
        store.ensure_collection().await.expect("ensure collection");

        let points = vec![
            point("a1", vec![1.0, 0.0], "src/a.rs", "g1", 1),
            point("b1", vec![0.9, 0.1], "src/b.rs", "g1", 1),
            point("c1", vec![0.8, 0.2], "src/c.rs", "g1", 1),
        ];
        store.upsert_points(&points).await.expect("upsert");
        assert_eq!(store.count_all_points().await.expect("count"), 3);

        // One batch call removes two files; the second input is non-normalized
        // to confirm the batch filter normalizes like the single-file path.
        let deleted = store
            .delete_by_file_paths_scoped(&["src/a.rs", "./src/b.rs"], "g1", None)
            .await
            .expect("batch delete");
        assert_eq!(deleted, 2, "two single-point files are removed");

        assert_eq!(
            store.count_all_points().await.expect("count after"),
            1,
            "only the untouched file remains"
        );
    }

    #[tokio::test]
    async fn batch_delete_by_file_paths_epoch_targets_only_that_epoch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = LocalVectorStore::open_at(dir.path(), &test_config(2)).expect("open store");
        store.ensure_collection().await.expect("ensure collection");

        let points = vec![
            point("cur", vec![1.0, 0.0], "src/a.rs", "g1", 5),
            point("old", vec![1.0, 0.0], "src/a.rs", "g1", 4),
        ];
        store.upsert_points(&points).await.expect("upsert");

        let deleted = store
            .delete_by_file_paths_scoped_epoch(&["src/a.rs"], "g1", 5)
            .await
            .expect("epoch batch delete");
        assert_eq!(deleted, 1, "only the current-epoch point is removed");
        assert_eq!(store.count_all_points().await.expect("count"), 1);
    }

    #[tokio::test]
    async fn search_respects_generation_exclusion() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = LocalVectorStore::open_at(dir.path(), &test_config(2)).expect("open store");
        let points = vec![
            point("parent", vec![1.0, 0.0], "src/a.rs", "g1", 4),
            point("own", vec![1.0, 0.1], "src/a.rs", "g1", 5),
        ];
        store.upsert_points(&points).await.expect("upsert");
        let filter = SearchFilter {
            epochs: vec![4, 5],
            excluded_files: Some(vec!["src/a.rs".to_string()]),
            group_id: Some("g1".to_string()),
            ..Default::default()
        };
        let results = store
            .search_dense(DenseSearchQuery::new(vec![1.0, 0.0], 10).with_filter(filter))
            .await
            .expect("search");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "own");
    }

    #[tokio::test]
    async fn rejects_dimension_mismatch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = LocalVectorStore::open_at(dir.path(), &test_config(2)).expect("open store");
        let err = store
            .upsert_points(&[point("bad", vec![1.0], "src/a.rs", "g1", 1)])
            .await
            .expect_err("dimension mismatch must fail");
        assert!(err.to_string().contains("dimension"));
    }

    #[tokio::test]
    async fn budget_rejects_growth_past_hard_quota_and_keeps_data() {
        use cce_config::modules::MemoryPlacement;
        let dir = tempfile::tempdir().expect("tempdir");
        let mut config = test_config(2);
        config.memory_placement = MemoryPlacement::Cold;
        // Above the engine's minimum payload footprint, but with too
        // little headroom for unbounded growth: batches must eventually
        // be rejected by the admission estimate.
        config.memory_budget_bytes = 5 * 1024 * 1024;
        let store = LocalVectorStore::open_at(dir.path(), &config).expect("open store");
        store
            .upsert_points(&[point("seed", vec![1.0, 0.0], "src/a.rs", "g1", 1)])
            .await
            .expect("first batch fits the budget");

        let mut rejected = None;
        for batch in 0..100 {
            let points: Vec<VectorPoint> = (0..200)
                .map(|i| {
                    point(
                        &format!("b{batch}-{i}"),
                        vec![(i as f32) * 0.001, 1.0],
                        "src/a.rs",
                        "g1",
                        1,
                    )
                })
                .collect();
            match store.upsert_points(&points).await {
                Ok(()) => {}
                Err(e) => {
                    rejected = Some(e);
                    break;
                }
            }
        }
        let err = rejected.expect("growth past the hard quota must be rejected");
        assert!(!err.to_string().is_empty());
        // Already-admitted data stays queryable after the rejection.
        assert!(store.count_all_points().await.expect("count") > 0);
        let results = store
            .search_dense(DenseSearchQuery::new(vec![1.0, 0.0], 5))
            .await
            .expect("search after quota rejection");
        assert!(!results.is_empty());
        assert_eq!(results[0].id, "seed");
    }

    #[tokio::test]
    async fn placement_mismatch_requires_rebuild() {
        use cce_config::modules::MemoryPlacement;
        let dir = tempfile::tempdir().expect("tempdir");
        let mut cold = test_config(2);
        cold.memory_placement = MemoryPlacement::Cold;
        let store = LocalVectorStore::open_at(dir.path(), &cold).expect("open cold");
        drop(store);

        let cached = test_config(2);
        let err = LocalVectorStore::open_at(dir.path(), &cached)
            .expect_err("cached against cold collection must fail");
        assert!(
            err.to_string().contains("memory placement mismatch"),
            "unexpected error: {err}"
        );
        // The matching placement opens again.
        let reopened = LocalVectorStore::open_at(dir.path(), &cold).expect("reopen cold");
        drop(reopened);
    }

    #[tokio::test]
    async fn legacy_collection_without_placement_opens_under_default() {
        use cce_config::modules::MemoryPlacement;
        let dir = tempfile::tempdir().expect("tempdir");
        // Create the collection the pre-placement way: bare engine config
        // with no explicit space memory. The engine default is cached, so
        // the default wrapper config must accept it without a rebuild.
        {
            let engine = LocalVectorEngine::open(dir.path()).expect("raw engine");
            let config = CollectionConfig::new(2, SimDistance::Cosine);
            engine
                .create_collection(&vector_collection_name(), &config)
                .expect("create legacy collection");
        }
        let store = LocalVectorStore::open_at(dir.path(), &test_config(2))
            .expect("legacy None placement normalizes to cached default");
        drop(store);
        let mut cold = test_config(2);
        cold.memory_placement = MemoryPlacement::Cold;
        let err = LocalVectorStore::open_at(dir.path(), &cold)
            .expect_err("cold against legacy cached collection must fail");
        assert!(err.to_string().contains("memory placement mismatch"));
    }

    #[tokio::test]
    async fn ensure_collection_recreates_with_configured_tier() {
        use cce_config::modules::{MemoryPlacement, QuantizationConfig};
        let dir = tempfile::tempdir().expect("tempdir");
        let mut config = test_config(16);
        config.memory_placement = MemoryPlacement::Cold;
        config.memory_budget_bytes = 8 * 1024 * 1024;
        config.quantization = QuantizationConfig::Binary;
        let store = LocalVectorStore::open_at(dir.path(), &config).expect("open store");
        store.delete_collection().await.expect("delete");
        assert!(store.ensure_collection().await.expect("recreate"));

        let persisted = store
            .engine
            .collection_config(&store.collection)
            .expect("read config")
            .expect("collection exists");
        assert_eq!(persisted.max_bytes, Some(8 * 1024 * 1024));
        assert_eq!(
            persisted.soft_bytes,
            Some(8 * 1024 * 1024 - 8 * 1024 * 1024 / 5)
        );
        assert!(persisted.quantization_config.is_some());
        assert_eq!(
            effective_memory(&persisted),
            SimMemory::Cold,
            "recreated collection keeps the cold placement"
        );
    }

    #[tokio::test]
    async fn quantized_modes_serve_search() {
        use cce_config::modules::{MemoryPlacement, QuantizationConfig, ScalarQuantizationConfig};
        for quantization in [
            QuantizationConfig::Scalar(ScalarQuantizationConfig::default()),
            QuantizationConfig::Binary,
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let mut config = test_config(16);
            config.memory_placement = MemoryPlacement::Cold;
            config.quantization = quantization;
            config.quantization_oversampling = Some(2.0);
            let store = LocalVectorStore::open_at(dir.path(), &config).expect("open store");
            let mut target = vec![0.0; 16];
            target[0] = 1.0;
            let mut near = target.clone();
            near[1] = 0.1;
            let mut far = vec![0.0; 16];
            far[2] = 1.0;
            store
                .upsert_points(&[
                    point("far", far, "src/b.rs", "g1", 1),
                    point("near", near, "src/a.rs", "g1", 1),
                ])
                .await
                .expect("upsert");
            let results = store
                .search_dense(DenseSearchQuery::new(target, 2).with_filter(SearchFilter {
                    group_id: Some("g1".to_string()),
                    epochs: vec![1],
                    ..Default::default()
                }))
                .await
                .expect("quantized search");
            assert_eq!(results.len(), 2);
            assert_eq!(results[0].id, "near", "quantized serving keeps ranking");
        }
    }

    #[tokio::test]
    async fn unmappable_local_quantization_fails_at_open() {
        use cce_config::modules::{QuantizationConfig, ScalarQuantizationConfig};
        let dir = tempfile::tempdir().expect("tempdir");
        let mut config = test_config(4);
        config.quantization = QuantizationConfig::Scalar(ScalarQuantizationConfig {
            quant_type: "int16".to_string(),
            ..Default::default()
        });
        let err = LocalVectorStore::open_at(dir.path(), &config)
            .expect_err("int16 has no local mapping and must fail");
        assert!(err.to_string().contains("int8"), "unexpected error: {err}");
    }

    #[test]
    fn internal_fetch_window_scales_with_exclusions() {
        use cce_storage_common::FetchAmplifyConfig;
        let amplify = FetchAmplifyConfig::default();
        // No post-filter load: unfiltered searches scan exactly the limit.
        assert_eq!(internal_fetch_limit(10, 0, None, &amplify), 10);
        // A large override set lifts the ceiling one-for-one so excluded
        // parent rows cannot truncate the visible window.
        let filter = SearchFilter {
            excluded_files: Some(vec!["src/a.rs".to_string()]),
            ..Default::default()
        };
        assert_eq!(
            internal_fetch_limit(10, 50_000, Some(&filter), &amplify),
            50_052
        );
        // The requested limit is always a floor.
        assert_eq!(
            internal_fetch_limit(20_000, 0, Some(&filter), &amplify),
            20_000
        );
    }
}
