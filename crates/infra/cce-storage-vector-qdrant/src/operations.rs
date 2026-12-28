//! Qdrant HTTP API operation handlers

use reqwest::Client;
use serde_json::json;
use std::time::{Duration, Instant};

use cce_types::PointKind;
use cce_utils::transient_backoff;

use crate::config::{HnswConfig, QdrantConfig, QuantizationConfig, VectorStorageConfig, WalConfig};
use crate::error::QdrantError;
use crate::types::{
    CollectionInfo, CollectionStatus, Payload, SearchQuery, SearchResult, VectorPoint,
    to_qdrant_point_id,
};

async fn read_error_body(response: reqwest::Response) -> String {
    match response.text().await {
        Ok(body) if !body.is_empty() => body,
        Ok(_) => "<empty error body>".to_string(),
        Err(error) => format!("<error body unavailable: {error}>"),
    }
}

fn parse_count(payload: &serde_json::Value, context: &str) -> Result<usize, QdrantError> {
    payload
        .pointer("/result/count")
        .and_then(|value| value.as_u64())
        .map(|count| count as usize)
        .ok_or_else(|| {
            QdrantError::ResponseParse(format!(
                "{context} response is missing result.count: {payload}"
            ))
        })
}

/// Collection-level operations (create, info, delete)
pub struct CollectionOperations {
    http_client: Client,
    collection_name: String,
    base_url: String,
    config: QdrantConfig,
}

impl CollectionOperations {
    pub fn new(
        config: QdrantConfig,
        http_client: Client,
        collection_name: String,
        base_url: String,
    ) -> Self {
        Self {
            config,
            http_client,
            collection_name,
            base_url,
        }
    }

    pub async fn get_info(&self) -> Result<CollectionInfo, QdrantError> {
        let url = format!("{}/collections/{}", self.base_url, self.collection_name);

        let response = self
            .http_client
            .get(&url)
            .send()
            .await
            .map_err(|e| QdrantError::request(e.to_string()))?;

        let status = response.status();
        if !status.is_success() {
            let error_text = read_error_body(response).await;
            if status == reqwest::StatusCode::NOT_FOUND {
                return Err(QdrantError::CollectionNotFound(
                    cce_types::error::NotFoundError::new(&self.collection_name),
                ));
            }
            return Err(QdrantError::api(format!(
                "Failed to get collection info: {} - {}",
                status, error_text
            )));
        }

        let json: serde_json::Value = response
            .json()
            .await
            .map_err(|e| QdrantError::ResponseParse(e.to_string()))?;

        let result = json.get("result").ok_or_else(|| {
            QdrantError::ResponseParse("Missing result field in collection info".to_string())
        })?;

        let name = result
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let status_str = result
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("green");

        let points_count = result
            .pointer("/points_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let indexed_vectors_count = result
            .pointer("/indexed_vectors_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let segments_count = result
            .pointer("/segments_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        let config = result.get("config").and_then(|c| c.get("hnsw_config"));
        let hnsw_config = config.map(|c| crate::types::HnswConfigInfo {
            m: c.get("m").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
            ef_construct: c.get("ef_construct").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
            on_disk: c.get("on_disk").and_then(|v| v.as_bool()).unwrap_or(false),
            payload_m: c
                .get("payload_m")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32),
        });

        Ok(CollectionInfo {
            name,
            vector_size: self.config.vector_size,
            distance_metric: self.config.distance_metric.as_str().to_string(),
            points_count,
            indexed_vectors_count,
            segments_count,
            status: parse_collection_status(status_str),
            hnsw_config,
            vectors_on_disk: false,
        })
    }

    pub async fn exists(&self) -> Result<bool, QdrantError> {
        let url = format!("{}/collections/{}", self.base_url, self.collection_name);

        let response = self
            .http_client
            .get(&url)
            .send()
            .await
            .map_err(|e| QdrantError::request(e.to_string()))?;

        Ok(response.status().is_success())
    }

    pub async fn create_with_config(
        &self,
        hnsw: Option<HnswConfig>,
        quantization: Option<QuantizationConfig>,
        wal: Option<WalConfig>,
        vector_storage: Option<VectorStorageConfig>,
    ) -> Result<(), QdrantError> {
        let url = format!("{}/collections/{}", self.base_url, self.collection_name);

        let mut body = json!({
            "vectors": {
                "size": self.config.vector_size,
                "distance": self.config.distance_metric.as_str(),
            }
        });

        if let Some(hnsw) = hnsw {
            let mut hnsw_body = json!({
                "m": hnsw.m,
                "ef_construct": hnsw.ef_construct,
                "on_disk": hnsw.on_disk,
                "payload_m": hnsw.payload_m.unwrap_or(hnsw.m),
            });
            if let Some(inline_storage) = hnsw.inline_storage {
                hnsw_body["inline_storage"] = json!(inline_storage);
            }
            body["hnsw_config"] = hnsw_body;
        }

        if let Some(quant) = quantization {
            body["quantization_config"] = quantization_body(&quant);
        }

        if let Some(wal) = wal {
            body["wal_config"] = json!({
                "wal_capacity_mb": wal.capacity_mb,
                "wal_segments_ahead": wal.segments,
            });
        }

        if let Some(vector_storage) = vector_storage {
            body["vectors"]["on_disk"] = json!(vector_storage.on_disk);
        }

        let response = self
            .http_client
            .put(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| QdrantError::request(e.to_string()))?;

        let status = response.status();
        if status != reqwest::StatusCode::OK && status != reqwest::StatusCode::CREATED {
            let error_text = read_error_body(response).await;
            return Err(QdrantError::api(format!(
                "Failed to create collection: {} - {}",
                status, error_text
            )));
        }

        Ok(())
    }

    pub async fn delete(&self) -> Result<(), QdrantError> {
        let url = format!("{}/collections/{}", self.base_url, self.collection_name);

        let response = self
            .http_client
            .delete(&url)
            .send()
            .await
            .map_err(|e| QdrantError::request(e.to_string()))?;

        let status = response.status();
        if !status.is_success() {
            let error_text = read_error_body(response).await;
            return Err(QdrantError::api(format!(
                "Failed to delete collection: {} - {}",
                status, error_text
            )));
        }

        Ok(())
    }

    pub async fn clear(&self) -> Result<(), QdrantError> {
        let url = format!(
            "{}/collections/{}/points/delete",
            self.base_url, self.collection_name
        );

        let body = json!({
            "filter": {}
        });

        let response = self
            .http_client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| QdrantError::request(e.to_string()))?;

        let status = response.status();
        if !status.is_success() {
            let error_text = read_error_body(response).await;
            return Err(QdrantError::api(format!(
                "Failed to clear collection: {} - {}",
                status, error_text
            )));
        }

        Ok(())
    }
}

/// Quantization request body for collection creation. Binary uses the
/// server default one-bit encoding with codes kept off RAM (the shared
/// config carries no always_ram knob for binary, matching the local
/// branch where code placement follows the column placement).
fn quantization_body(quant: &QuantizationConfig) -> serde_json::Value {
    match quant {
        QuantizationConfig::Scalar(config) => json!({
            "scalar": {
                "type": config.quant_type,
                "quantile": config.quantile,
                "always_ram": config.always_ram,
            }
        }),
        QuantizationConfig::Product(config) => json!({
            "product": {
                "compression": config.compression,
                "always_ram": config.always_ram,
            }
        }),
        QuantizationConfig::Binary => json!({
            "binary": {
                "always_ram": false,
            }
        }),
        QuantizationConfig::Disabled => json!(null),
    }
}

fn parse_collection_status(s: &str) -> CollectionStatus {
    match s.to_lowercase().as_str() {
        "green" => CollectionStatus::Green,
        "yellow" => CollectionStatus::Yellow,
        "red" => CollectionStatus::Red,
        "grey" => CollectionStatus::Grey,
        _ => CollectionStatus::Green,
    }
}

/// Point-level operations (upsert, delete)
pub struct PointOperations {
    http_client: Client,
    collection_name: String,
    base_url: String,
}

/// Outcome classification of one point-operation attempt: transient failures
/// are retried by the attempt loop, deterministic failures abort immediately.
enum AttemptError {
    Transient(QdrantError),
    Fatal(QdrantError),
}

/// Total attempts (first try plus retries) for a transiently failing
/// point operation.
const POINT_MAX_ATTEMPTS: u32 = 3;
/// First retry delay; doubles with each subsequent attempt.
const POINT_INITIAL_BACKOFF: Duration = Duration::from_millis(200);
/// Upper bound on the total time one point operation may spend retrying.
const POINT_RETRY_DEADLINE: Duration = Duration::from_secs(2);
/// Random jitter ratio added on top of each computed backoff.
const POINT_RETRY_JITTER_RATIO: f64 = 0.3;

fn serialize_point(p: &VectorPoint) -> Result<serde_json::Value, QdrantError> {
    let qdrant_id = to_qdrant_point_id(&p.id);

    let mut payload = p.payload.clone();
    if payload.source_id.is_empty() {
        payload.source_id = p.id.clone();
    }
    if payload.r#type.is_none() {
        payload.r#type = Some(PointKind::Chunk);
    }
    let payload = serde_json::to_value(payload).map_err(|e| {
        QdrantError::ResponseParse(format!("failed to serialize point payload: {e}"))
    })?;
    Ok(json!({
        "id": qdrant_id,
        "vector": p.vector,
        "payload": payload
    }))
}

impl PointOperations {
    pub fn new(http_client: Client, collection_name: String, base_url: String) -> Self {
        Self {
            http_client,
            collection_name,
            base_url,
        }
    }

    /// Upsert points and confirm full application.
    ///
    /// `wait=true` forces Qdrant to apply the batch before responding; the
    /// response `result.status` must be `ok` or `completed` (newer Qdrant
    /// releases). An `ack` status means the batch
    /// was not fully applied and HTTP 200 alone would hide point-level
    /// failures. Transient failures (transport, 5xx/429/408, non-applied
    /// batch) are retried with backoff; other 4xx is a deterministic request
    /// or collection error and fails fast.
    pub async fn upsert(&self, points: &[VectorPoint]) -> Result<(), QdrantError> {
        let url = format!(
            "{}/collections/{}/points?wait=true",
            self.base_url, self.collection_name
        );

        let points_json: Vec<serde_json::Value> = points
            .iter()
            .map(serialize_point)
            .collect::<Result<Vec<_>, _>>()?;

        let body = json!({
            "points": points_json
        });

        let start = Instant::now();
        let mut attempt: u32 = 0;
        loop {
            attempt += 1;
            match self.try_upsert(&url, &body, points.len()).await {
                Ok(()) => return Ok(()),
                Err(AttemptError::Fatal(error)) => return Err(error),
                Err(AttemptError::Transient(error)) => {
                    match transient_backoff(
                        start,
                        attempt,
                        POINT_MAX_ATTEMPTS,
                        POINT_INITIAL_BACKOFF,
                        POINT_RETRY_DEADLINE,
                        POINT_RETRY_JITTER_RATIO,
                    ) {
                        Some(delay) => {
                            tracing::warn!(
                                collection = %self.collection_name,
                                attempt,
                                error = %error,
                                "Qdrant upsert failed with transient error; retrying"
                            );
                            tokio::time::sleep(delay).await;
                        }
                        None => return Err(error),
                    }
                }
            }
        }
    }

    async fn try_upsert(
        &self,
        url: &str,
        body: &serde_json::Value,
        point_count: usize,
    ) -> Result<(), AttemptError> {
        let response = self
            .http_client
            .put(url)
            .json(body)
            .send()
            .await
            .map_err(|e| {
                AttemptError::Transient(QdrantError::request(format!(
                    "upsert of {} points failed: {}",
                    point_count, e
                )))
            })?;

        let status = response.status();
        if !status.is_success() {
            let error_text = read_error_body(response).await;
            let error = QdrantError::api(format!(
                "Failed to upsert {} points: {} - {}",
                point_count, status, error_text
            ));
            let transient = status.is_server_error()
                || status == reqwest::StatusCode::REQUEST_TIMEOUT
                || status == reqwest::StatusCode::TOO_MANY_REQUESTS;
            return Err(if transient {
                AttemptError::Transient(error)
            } else {
                AttemptError::Fatal(error)
            });
        }

        let payload: serde_json::Value = response.json().await.map_err(|e| {
            AttemptError::Transient(QdrantError::ResponseParse(format!(
                "upsert response: {}",
                e
            )))
        })?;

        match payload.pointer("/result/status").and_then(|v| v.as_str()) {
            Some("ok" | "completed") => Ok(()),
            Some(other) => Err(AttemptError::Transient(QdrantError::api(format!(
                "Upsert of {} points was not fully applied: status '{}'",
                point_count, other
            )))),
            None => Err(AttemptError::Fatal(QdrantError::ResponseParse(format!(
                "Upsert response for {} points is missing result.status",
                point_count
            )))),
        }
    }

    pub async fn delete_by_file_path_scoped(
        &self,
        file_path: &str,
        group_id: Option<&str>,
        point_type: Option<PointKind>,
    ) -> Result<usize, QdrantError> {
        let normalized = cce_types::normalize_project_path(file_path);
        let mut must = vec![json!({
            "key": "file_path",
            "match": { "value": normalized }
        })];

        if let Some(group_id) = group_id {
            must.push(json!({
                "key": "group_id",
                "match": { "value": group_id }
            }));
        }

        if let Some(point_type) = point_type {
            must.push(json!({
                "key": "type",
                "match": { "value": point_type.as_u8() }
            }));
        }

        self.delete_by_filter(json!({ "must": must })).await
    }

    pub async fn delete_by_file_path_scoped_epoch(
        &self,
        file_path: &str,
        group_id: &str,
        epoch: i64,
    ) -> Result<usize, QdrantError> {
        let normalized = cce_types::normalize_project_path(file_path);
        self.delete_by_filter(json!({
            "must": [
                { "key": "file_path", "match": { "value": normalized } },
                { "key": "group_id", "match": { "value": group_id } },
                { "key": "epoch", "match": { "value": epoch } }
            ]
        }))
        .await
    }

    pub async fn delete_by_group_epoch(
        &self,
        group_id: &str,
        epoch: i64,
    ) -> Result<usize, QdrantError> {
        self.delete_by_filter(json!({
            "must": [
                { "key": "group_id", "match": { "value": group_id } },
                { "key": "epoch", "match": { "value": epoch } }
            ]
        }))
        .await
    }

    pub async fn delete_by_group(&self, group_id: &str) -> Result<usize, QdrantError> {
        let filter = json!({
            "must": [{
                "key": "group_id",
                "match": { "value": group_id }
            }]
        });
        self.delete_by_filter(filter).await
    }

    pub async fn count_all_points(&self) -> Result<usize, QdrantError> {
        let url = format!(
            "{}/collections/{}/points/count",
            self.base_url, self.collection_name
        );

        let body = json!({
            "exact": true
        });

        let response = self
            .http_client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| QdrantError::request(e.to_string()))?;

        let status = response.status();
        if !status.is_success() {
            let error_text = read_error_body(response).await;
            return Err(QdrantError::api(format!(
                "Failed to count all points: {} - {}",
                status, error_text
            )));
        }

        let resp_json: serde_json::Value = response
            .json()
            .await
            .map_err(|e| QdrantError::request(format!("Failed to parse count response: {}", e)))?;

        let count = parse_count(&resp_json, "Count all points")?;
        Ok(count)
    }

    pub async fn count_by_group(&self, group_id: &str) -> Result<usize, QdrantError> {
        let url = format!(
            "{}/collections/{}/points/count",
            self.base_url, self.collection_name
        );

        let body = json!({
            "filter": {
                "must": [{
                    "key": "group_id",
                    "match": { "value": group_id }
                }]
            },
            "exact": true
        });

        let response = self
            .http_client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| QdrantError::request(e.to_string()))?;

        let status = response.status();
        if !status.is_success() {
            let error_text = read_error_body(response).await;
            return Err(QdrantError::api(format!(
                "Failed to count points by group: {} - {}",
                status, error_text
            )));
        }

        let resp_json: serde_json::Value = response
            .json()
            .await
            .map_err(|e| QdrantError::request(format!("Failed to parse count response: {}", e)))?;

        let count = parse_count(&resp_json, "Count points by group")?;
        Ok(count)
    }

    pub async fn delete_by_file_paths_scoped(
        &self,
        file_paths: &[&str],
        group_id: Option<&str>,
        point_type: Option<PointKind>,
    ) -> Result<usize, QdrantError> {
        if file_paths.is_empty() {
            return Ok(0);
        }
        let should = file_paths
            .iter()
            .map(|fp| {
                let normalized = cce_types::normalize_project_path(fp);
                let mut must = vec![json!({
                    "key": "file_path",
                    "match": { "value": normalized }
                })];

                if let Some(group_id) = group_id {
                    must.push(json!({
                        "key": "group_id",
                        "match": { "value": group_id }
                    }));
                }

                if let Some(point_type) = point_type {
                    must.push(json!({
                        "key": "type",
                        "match": { "value": point_type.as_u8() }
                    }));
                }

                json!({ "must": must })
            })
            .collect::<Vec<_>>();

        self.delete_by_filter(json!({
            "min_should": {
                "conditions": should,
                "min_count": 1
            }
        }))
        .await
    }

    pub async fn delete_by_file_paths_scoped_epoch(
        &self,
        file_paths: &[&str],
        group_id: &str,
        epoch: i64,
    ) -> Result<usize, QdrantError> {
        if file_paths.is_empty() {
            return Ok(0);
        }
        let should = file_paths
            .iter()
            .map(|fp| {
                let normalized = cce_types::normalize_project_path(fp);
                json!({ "must": [
                    { "key": "file_path", "match": { "value": normalized } },
                    { "key": "group_id", "match": { "value": group_id } },
                    { "key": "epoch", "match": { "value": epoch } },
                ]})
            })
            .collect::<Vec<_>>();

        self.delete_by_filter(json!({
            "min_should": {
                "conditions": should,
                "min_count": 1
            }
        }))
        .await
    }

    pub async fn scroll_all(&self) -> Result<Vec<VectorPoint>, QdrantError> {
        const PAGE_SIZE: usize = 5000;

        let url = format!(
            "{}/collections/{}/points/scroll",
            self.base_url, self.collection_name
        );

        let mut all_points = Vec::new();
        let mut next_page: Option<serde_json::Value> = None;

        loop {
            let mut body = json!({
                "limit": PAGE_SIZE,
                "with_payload": true,
                "with_vector": true,
            });
            if let Some(ref off) = next_page {
                body["offset"] = off.clone();
            }

            let response = self
                .http_client
                .post(&url)
                .json(&body)
                .send()
                .await
                .map_err(|e| QdrantError::request(e.to_string()))?;

            let status = response.status();
            if !status.is_success() {
                let error_text = read_error_body(response).await;
                return Err(QdrantError::api(format!(
                    "Failed to scroll points: {} - {}",
                    status, error_text
                )));
            }

            let scroll_resp: serde_json::Value = response.json().await.map_err(|e| {
                QdrantError::request(format!("Failed to parse scroll response: {}", e))
            })?;

            let result = &scroll_resp["result"];
            let points = &result["points"];

            if let Some(arr) = points.as_array() {
                for point in arr {
                    let payload: Payload = serde_json::from_value(point["payload"].clone())
                        .map_err(|e| {
                            QdrantError::request(format!(
                                "Failed to parse scroll point payload: {}",
                                e
                            ))
                        })?;

                    let vector: Vec<f32> = serde_json::from_value(point["vector"].clone())
                        .map_err(|e| {
                            QdrantError::request(format!(
                                "Failed to parse scroll point vector: {}",
                                e
                            ))
                        })?;

                    let id = payload.source_id.clone();

                    all_points.push(VectorPoint {
                        id,
                        vector,
                        payload,
                    });
                }
            }

            match result["next_page_offset"].clone() {
                serde_json::Value::Null => break,
                val => next_page = Some(val),
            }
        }

        Ok(all_points)
    }

    /// Delete points by filter, retrying transient failures with backoff.
    ///
    /// Transport errors and 5xx/408/429 responses are retried; other 4xx is a
    /// deterministic request or collection error and fails fast.
    ///
    /// Returns the number of removed points. A pre-delete exact count probes
    /// the filter first: zero-hit filters skip the delete round-trip entirely.
    pub async fn delete_by_filter(&self, filter: serde_json::Value) -> Result<usize, QdrantError> {
        let matched = self.count_by_filter(&filter).await?;
        if matched == 0 {
            return Ok(0);
        }
        let url = format!(
            "{}/collections/{}/points/delete",
            self.base_url, self.collection_name
        );

        let body = json!({
            "filter": filter
        });

        let start = Instant::now();
        let mut attempt: u32 = 0;
        loop {
            attempt += 1;
            match self.try_delete(&url, &body).await {
                Ok(()) => return Ok(matched),
                Err(AttemptError::Fatal(error)) => return Err(error),
                Err(AttemptError::Transient(error)) => {
                    match transient_backoff(
                        start,
                        attempt,
                        POINT_MAX_ATTEMPTS,
                        POINT_INITIAL_BACKOFF,
                        POINT_RETRY_DEADLINE,
                        POINT_RETRY_JITTER_RATIO,
                    ) {
                        Some(delay) => {
                            tracing::warn!(
                                collection = %self.collection_name,
                                attempt,
                                error = %error,
                                "Qdrant delete failed with transient error; retrying"
                            );
                            tokio::time::sleep(delay).await;
                        }
                        None => return Err(error),
                    }
                }
            }
        }
    }

    async fn count_by_filter(&self, filter: &serde_json::Value) -> Result<usize, QdrantError> {
        let url = format!(
            "{}/collections/{}/points/count",
            self.base_url, self.collection_name
        );
        let body = json!({
            "filter": filter,
            "exact": true
        });
        let response = self
            .http_client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| QdrantError::request(e.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let error_text = read_error_body(response).await;
            return Err(QdrantError::api(format!(
                "Failed to count points for delete filter: {} - {}",
                status, error_text
            )));
        }
        let resp_json: serde_json::Value = response
            .json()
            .await
            .map_err(|e| QdrantError::request(format!("Failed to parse count response: {}", e)))?;
        parse_count(&resp_json, "Count points for delete filter")
    }

    async fn try_delete(&self, url: &str, body: &serde_json::Value) -> Result<(), AttemptError> {
        let response = self
            .http_client
            .post(url)
            .json(body)
            .send()
            .await
            .map_err(|e| AttemptError::Transient(QdrantError::request(e.to_string())))?;

        let status = response.status();
        if !status.is_success() {
            let error_text = read_error_body(response).await;
            let error = QdrantError::api(format!(
                "Failed to delete points: {} - {}",
                status, error_text
            ));
            let transient = status.is_server_error()
                || status == reqwest::StatusCode::REQUEST_TIMEOUT
                || status == reqwest::StatusCode::TOO_MANY_REQUESTS;
            return Err(if transient {
                AttemptError::Transient(error)
            } else {
                AttemptError::Fatal(error)
            });
        }

        Ok(())
    }
}

impl Clone for PointOperations {
    fn clone(&self) -> Self {
        Self {
            http_client: self.http_client.clone(),
            collection_name: self.collection_name.clone(),
            base_url: self.base_url.clone(),
        }
    }
}

/// Search operations
pub struct SearchOperations {
    http_client: Client,
    collection_name: String,
    base_url: String,
}

impl SearchOperations {
    pub fn new(http_client: Client, collection_name: String, base_url: String) -> Self {
        Self {
            http_client,
            collection_name,
            base_url,
        }
    }

    pub async fn search(&self, query: SearchQuery) -> Result<Vec<SearchResult>, QdrantError> {
        let url = format!(
            "{}/collections/{}/points/search",
            self.base_url, self.collection_name
        );

        let mut body = json!({
            "vector": query.vector,
            "limit": query.limit,
            "with_payload": true
        });

        if let Some(min_score) = query.min_score {
            body["score_threshold"] = json!(min_score);
        }

        if let Some(hnsw_ef) = query.hnsw_ef {
            body["params"] = json!({ "hnsw_ef": hnsw_ef });
        }

        if let Some(prefix) = &query.directory_prefix {
            let normalized = cce_types::normalize_project_path(prefix);
            let trimmed = normalized.trim_end_matches('/');
            let wildcard = if trimmed.is_empty() {
                "*".to_string()
            } else {
                format!("{trimmed}/*")
            };
            body["filter"] = json!({
                "must": [{
                    "key": "file_path",
                    "wildcard": wildcard
                }]
            });
        }

        let response = self
            .http_client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| QdrantError::request(e.to_string()))?;

        let status = response.status();
        if !status.is_success() {
            let error_text = read_error_body(response).await;
            return Err(QdrantError::api(format!(
                "Search failed: {} - {}",
                status, error_text
            )));
        }

        let json: serde_json::Value = response
            .json()
            .await
            .map_err(|e| QdrantError::ResponseParse(e.to_string()))?;

        let result_array = json.get("result").ok_or_else(|| {
            QdrantError::ResponseParse(format!("Search response is missing result field: {json}"))
        })?;
        let result_array = result_array.as_array().ok_or_else(|| {
            QdrantError::ResponseParse(format!("Search response result is not an array: {json}"))
        })?;
        let results: Vec<SearchResult> = result_array
            .iter()
            .filter_map(|item| {
                let score = item.get("score")?.as_f64()? as f32;
                let payload: Payload = serde_json::from_value(item.get("payload")?.clone()).ok()?;
                let id = if !payload.source_id.is_empty() {
                    payload.source_id.clone()
                } else {
                    item.get("id")?.as_str()?.to_string()
                };
                Some(SearchResult::new(id, score, payload))
            })
            .collect();

        Ok(results)
    }
}

impl Clone for SearchOperations {
    fn clone(&self) -> Self {
        Self {
            http_client: self.http_client.clone(),
            collection_name: self.collection_name.clone(),
            base_url: self.base_url.clone(),
        }
    }
}

impl Clone for CollectionOperations {
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            http_client: self.http_client.clone(),
            collection_name: self.collection_name.clone(),
            base_url: self.base_url.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::{FileCategory, PointKind, TestSource};
    use std::sync::{Arc, Mutex};

    /// In-process Qdrant stand-in that answers every request with `body`.
    async fn spawn_mock_url(body: &'static str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock qdrant port");
        let addr = listener.local_addr().expect("local addr");
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(accepted) => accepted,
                    Err(_) => break,
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\ncontent-type: application/json\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}")
    }

    fn sample_points() -> Vec<VectorPoint> {
        vec![VectorPoint::new(
            "group_1_emb_0".to_string(),
            vec![0.5_f32, 0.5],
            Payload::new("src/lib.rs"),
        )]
    }

    #[tokio::test]
    async fn upsert_returns_ok_when_status_is_ok() {
        let base_url = spawn_mock_url(r#"{"result":{"operation_id":1,"status":"ok"}}"#).await;
        let ops = PointOperations::new(Client::new(), "test".to_string(), base_url);
        ops.upsert(&sample_points())
            .await
            .expect("upsert should succeed on ok status");
    }

    #[tokio::test]
    async fn upsert_returns_ok_when_status_is_completed() {
        let base_url =
            spawn_mock_url(r#"{"result":{"operation_id":1,"status":"completed"}}"#).await;
        let ops = PointOperations::new(Client::new(), "test".to_string(), base_url);
        ops.upsert(&sample_points())
            .await
            .expect("completed status must be treated as applied");
    }

    #[tokio::test]
    async fn upsert_returns_err_when_batch_not_applied() {
        let base_url = spawn_mock_url(r#"{"result":{"operation_id":1,"status":"ack"}}"#).await;
        let ops = PointOperations::new(Client::new(), "test".to_string(), base_url);
        let err = ops
            .upsert(&sample_points())
            .await
            .expect_err("ack status must not be treated as success");
        assert!(
            err.to_string().contains("not fully applied"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn quantization_body_maps_every_variant() {
        use crate::config::{ProductQuantizationConfig, ScalarQuantizationConfig};
        let scalar = quantization_body(&QuantizationConfig::Scalar(
            ScalarQuantizationConfig::default(),
        ));
        assert_eq!(scalar["scalar"]["type"], "int8");
        let product = quantization_body(&QuantizationConfig::Product(
            ProductQuantizationConfig::default(),
        ));
        assert_eq!(product["product"]["compression"], "x32");
        let binary = quantization_body(&QuantizationConfig::Binary);
        assert_eq!(binary["binary"]["always_ram"], false);
        assert!(binary.get("scalar").is_none());
        assert_eq!(
            quantization_body(&QuantizationConfig::Disabled),
            serde_json::Value::Null
        );
    }

    #[test]
    fn test_serialize_point_keeps_full_payload() {
        let payload = Payload::new("src/main.rs")
            .with_source_id("group_1_emb_0")
            .with_group_id("group-1")
            .with_type(PointKind::Chunk)
            .with_category(FileCategory::Code)
            .with_epoch(3)
            .with_batch_id(7)
            .with_entity_ids(vec![42, 43])
            .with_segment_id("group_1")
            .with_test(false)
            .with_test_source(TestSource::Ast);

        let point = VectorPoint::new("group_1_emb_0".to_string(), vec![0.1, 0.2], payload);
        let json = serialize_point(&point).expect("valid payload must serialize");

        let p = &json["payload"];
        assert_eq!(p["source_id"], "group_1_emb_0");
        assert_eq!(p["file_path"], "src/main.rs");
        assert_eq!(p["group_id"], "group-1");
        assert_eq!(p["type"], PointKind::Chunk.as_u8());
        assert_eq!(p["category"], FileCategory::Code.as_u8());
        assert_eq!(p["epoch"], 3);
        assert_eq!(p["batch_id"], 7);
        assert_eq!(p["entity_ids"], serde_json::json!([42, 43]));
        assert_eq!(p["segment_id"], "group_1");
        assert_eq!(p["test"], false);
        assert_eq!(p["test_source"], TestSource::Ast.as_u8());
    }

    #[test]
    fn test_serialize_point_falls_back_to_point_id_and_chunk_type() {
        let payload = Payload::new("src/lib.rs");
        let point = VectorPoint::new("legacy_point".to_string(), vec![0.5], payload);
        let json = serialize_point(&point).expect("valid payload must serialize");

        assert_eq!(json["payload"]["source_id"], "legacy_point");
        assert_eq!(json["payload"]["type"], PointKind::Chunk.as_u8());
    }

    #[test]
    fn test_serialize_point_omits_unset_optional_fields() {
        let payload = Payload::new("src/lib.rs");
        let point = VectorPoint::new("p1".to_string(), vec![0.5], payload);
        let json = serialize_point(&point).expect("valid payload must serialize");

        assert!(json["payload"].get("entity_ids").is_none());
        assert!(json["payload"].get("segment_id").is_none());
        assert!(json["payload"].get("epoch").is_none());
    }

    /// In-process Qdrant stand-in that answers the delete pre-count with
    /// `count` and captures the body of the subsequent delete request so the
    /// test can inspect the filter that was actually sent.
    async fn spawn_delete_capture_mock(
        count: usize,
        captured: Arc<Mutex<Option<String>>>,
    ) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock qdrant port");
        let addr = listener.local_addr().expect("local addr");
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(accepted) => accepted,
                    Err(_) => break,
                };
                let captured = Arc::clone(&captured);
                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let body = if request.contains("/points/delete") {
                        if let Some(split) = request.find("\r\n\r\n") {
                            *captured.lock().expect("capture lock") =
                                Some(request[split + 4..].to_string());
                        }
                        r#"{"result":{"operation_id":1,"status":"ok"}}"#.to_string()
                    } else {
                        serde_json::json!({ "result": { "count": count } }).to_string()
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\ncontent-type: application/json\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn delete_by_file_path_scoped_sends_normalized_filter_path() {
        let captured = Arc::new(Mutex::new(None));
        let base_url = spawn_delete_capture_mock(1, Arc::clone(&captured)).await;
        let ops = PointOperations::new(Client::new(), "test".to_string(), base_url);

        let deleted = ops
            .delete_by_file_path_scoped("./src\\lib.rs", Some("group_1"), None)
            .await
            .expect("delete should succeed");
        assert_eq!(deleted, 1, "matched count is echoed on success");

        let body = captured
            .lock()
            .expect("capture lock")
            .clone()
            .expect("delete request body captured");
        let parsed: serde_json::Value =
            serde_json::from_str(body.trim()).expect("delete body is json");
        let value = &parsed["filter"]["must"][0]["match"]["value"];
        assert_eq!(
            value, "src/lib.rs",
            "qdrant delete filter must carry the normalized path, not the raw input"
        );
    }

    #[tokio::test]
    async fn delete_by_file_paths_scoped_normalizes_each_filter_path() {
        let captured = Arc::new(Mutex::new(None));
        let base_url = spawn_delete_capture_mock(2, Arc::clone(&captured)).await;
        let ops = PointOperations::new(Client::new(), "test".to_string(), base_url);

        let deleted = ops
            .delete_by_file_paths_scoped(&["./src/a.rs", "src\\lib.rs"], Some("group_1"), None)
            .await
            .expect("batch delete should succeed");
        assert_eq!(deleted, 2);

        let body = captured
            .lock()
            .expect("capture lock")
            .clone()
            .expect("delete request body captured");
        let parsed: serde_json::Value =
            serde_json::from_str(body.trim()).expect("delete body is json");
        let value = &parsed["filter"]["min_should"]["conditions"][0]["must"][0]["match"]["value"];
        assert_eq!(
            value, "src/a.rs",
            "qdrant batch delete filter must carry the normalized path, not the raw input"
        );
    }
}
