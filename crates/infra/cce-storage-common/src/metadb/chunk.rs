//! Chunk and entity-detail mapping record types.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkRecord {
    pub chunk_id: String,
    pub file_path: String,
    pub content: String,
    pub start_line: i64,
    pub end_line: i64,
    pub entity_ids: String,
    pub entity_names: String,
    /// Display kinds positionally aligned with `entity_ids`, same convention
    /// as `entity_names`. May be empty on legacy rows; consumers must fall
    /// back to the chunk-level type for missing entries.
    pub entity_kinds: String,
    /// Group title for multi-entity display fallback (owner-qualified).
    /// Empty on legacy rows; consumers then keep the first-name fallback.
    pub group_title: String,
    pub chunk_type: String,
    pub test_status: u8,
    pub test_source: u8,
    pub created_at: i64,
    pub updated_at: i64,
    pub project_id: Option<i64>,
    pub epoch: i64,
    pub batch_id: i64,
    pub path: String,
    pub bm25_keywords: String,
    pub segment_id: String,
    pub truncated: u8,
}

impl ChunkRecord {
    pub fn new(
        chunk_id: String,
        file_path: String,
        content: String,
        start_line: i64,
        end_line: i64,
    ) -> Self {
        use chrono::Utc;
        let now = Utc::now().timestamp();
        Self {
            chunk_id,
            file_path,
            content,
            start_line,
            end_line,
            entity_ids: "[]".to_string(),
            entity_names: "[]".to_string(),
            entity_kinds: "[]".to_string(),
            group_title: String::new(),
            chunk_type: "unknown".to_string(),
            test_status: 0,
            test_source: 0,
            created_at: now,
            updated_at: now,
            project_id: None,
            epoch: 0,
            batch_id: 0,
            path: "emb".to_string(),
            bm25_keywords: String::new(),
            segment_id: String::new(),
            truncated: 0,
        }
    }

    pub fn with_bm25_keywords(mut self, keywords: impl Into<String>) -> Self {
        self.bm25_keywords = keywords.into();
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_truncated(mut self, truncated: bool) -> Self {
        self.truncated = truncated as u8;
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_entity_ids(mut self, entity_ids: &[i64]) -> Self {
        self.entity_ids = serde_json::to_string(entity_ids).unwrap_or_else(|error| {
            tracing::warn!(error = %error, "Failed to serialize entity ids; storing empty list");
            "[]".to_string()
        });
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_entity_ids_json(mut self, entity_ids_json: impl Into<String>) -> Self {
        self.entity_ids = entity_ids_json.into();
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_entity_names(mut self, entity_names: &[String]) -> Self {
        self.entity_names = serde_json::to_string(entity_names).unwrap_or_else(|error| {
            tracing::warn!(error = %error, "Failed to serialize entity names; storing empty list");
            "[]".to_string()
        });
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_entity_kinds(mut self, entity_kinds: &[String]) -> Self {
        self.entity_kinds = serde_json::to_string(entity_kinds).unwrap_or_else(|error| {
            tracing::warn!(error = %error, "Failed to serialize entity kinds; storing empty list");
            "[]".to_string()
        });
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_group_title(mut self, group_title: String) -> Self {
        self.group_title = group_title;
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_chunk_type(mut self, chunk_type: String) -> Self {
        self.chunk_type = chunk_type;
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_test_status(mut self, test_status: u8) -> Self {
        self.test_status = test_status;
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_test_source(mut self, test_source: u8) -> Self {
        self.test_source = test_source;
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_project_id(mut self, project_id: i64) -> Self {
        self.project_id = Some(project_id);
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_epoch(mut self, epoch: i64) -> Self {
        self.epoch = epoch;
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_batch_id(mut self, batch_id: i64) -> Self {
        self.batch_id = batch_id;
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = path.into();
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_segment_id(mut self, segment_id: impl Into<String>) -> Self {
        self.segment_id = segment_id.into();
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn get_entity_ids(&self) -> Vec<i64> {
        match serde_json::from_str(&self.entity_ids) {
            Ok(ids) => ids,
            Err(error) => {
                tracing::warn!(error = %error, "Corrupt entity ids; returning empty list");
                Vec::new()
            }
        }
    }

    pub fn try_get_entity_ids(&self) -> Result<Vec<i64>, serde_json::Error> {
        serde_json::from_str(&self.entity_ids)
    }

    pub fn get_entity_names(&self) -> Vec<String> {
        match serde_json::from_str(&self.entity_names) {
            Ok(names) => names,
            Err(error) => {
                tracing::warn!(error = %error, "Corrupt entity names; returning empty list");
                Vec::new()
            }
        }
    }

    pub fn get_entity_kinds(&self) -> Vec<String> {
        match serde_json::from_str(&self.entity_kinds) {
            Ok(kinds) => kinds,
            Err(error) => {
                tracing::warn!(error = %error, "Corrupt entity kinds; returning empty list");
                Vec::new()
            }
        }
    }

    pub fn try_get_entity_names(&self) -> Result<Vec<String>, serde_json::Error> {
        serde_json::from_str(&self.entity_names)
    }

    pub fn has_entity_id(&self, entity_id: i64) -> bool {
        self.get_entity_ids().contains(&entity_id)
    }
}

/// Deterministic key of the group row holding a chunk record's shared
/// fields (file path, segment, entity refs/names/kinds, group title,
/// chunk type).
///
/// Two path rows of one group share a key only when their shared-field
/// tuple is byte-identical: fragments of one segment covering different
/// entity subsets keep distinct group rows instead of being merged.
/// BM25 keywords are deliberately excluded from the tuple — they are
/// fragment-derived and the embedding path's copy is unreachable — so
/// the group row's keyword copy is owned by the BM25-path writer (see
/// the storage-layer upsert). The segment component falls back to the
/// chunk id when the record carries no segment, mirroring the
/// alignment-key fallback applied at record build time. The hash is
/// FNV-1a so keys are stable across processes. Keywords excluded;
/// callers persist the key on the chunk row and join the group row by
/// `(project_id, epoch, segment_key)`.
pub fn chunk_group_key(record: &ChunkRecord) -> String {
    let segment = if record.segment_id.is_empty() {
        record.chunk_id.as_str()
    } else {
        record.segment_id.as_str()
    };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(record.entity_ids.as_bytes());
    mix(record.entity_names.as_bytes());
    mix(record.entity_kinds.as_bytes());
    mix(record.group_title.as_bytes());
    mix(record.chunk_type.as_bytes());
    format!("{}\u{1f}{}\u{1f}{hash:016x}", record.file_path, segment)
}

/// Chunk text needed to rebuild BM25 documents during compaction.
///
/// The tantivy `content`/`keywords` fields are index-only, so the clone
/// path reconstructs them from this storage-side projection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChunkContent {
    pub chunk_id: String,
    pub content: String,
    pub bm25_keywords: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityDetailMapping {
    pub id: i64,
    pub entity_id: i64,
    pub project_id: Option<i64>,
    pub epoch: i64,
    pub qdrant_point_ids: String,
    pub bm25_doc_ids: String,
    pub chunk_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

impl EntityDetailMapping {
    pub fn new(entity_id: i64) -> Self {
        use chrono::Utc;
        let now = Utc::now().timestamp();
        Self {
            id: 0,
            entity_id,
            project_id: None,
            epoch: 0,
            qdrant_point_ids: "[]".to_string(),
            bm25_doc_ids: "[]".to_string(),
            chunk_count: 0,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn with_project_id(mut self, project_id: i64) -> Self {
        self.project_id = Some(project_id);
        self
    }

    pub fn with_epoch(mut self, epoch: i64) -> Self {
        self.epoch = epoch;
        self
    }

    pub fn with_qdrant_point_ids(mut self, point_ids: &[String]) -> Self {
        self.qdrant_point_ids = serde_json::to_string(point_ids).unwrap_or_else(|error| {
            tracing::warn!(error = %error, "Failed to serialize qdrant point ids; storing empty list");
            "[]".to_string()
        });
        self.chunk_count = point_ids.len() as i64;
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn with_bm25_doc_ids(mut self, doc_ids: &[String]) -> Self {
        self.bm25_doc_ids = serde_json::to_string(doc_ids).unwrap_or_else(|error| {
            tracing::warn!(error = %error, "Failed to serialize bm25 doc ids; storing empty list");
            "[]".to_string()
        });
        self.updated_at = chrono::Utc::now().timestamp();
        self
    }

    pub fn get_qdrant_point_ids(&self) -> Vec<String> {
        match serde_json::from_str(&self.qdrant_point_ids) {
            Ok(ids) => ids,
            Err(error) => {
                tracing::warn!(error = %error, "Corrupt qdrant point ids; returning empty list");
                Vec::new()
            }
        }
    }

    pub fn try_get_qdrant_point_ids(&self) -> Result<Vec<String>, serde_json::Error> {
        serde_json::from_str(&self.qdrant_point_ids)
    }

    pub fn get_bm25_doc_ids(&self) -> Vec<String> {
        match serde_json::from_str(&self.bm25_doc_ids) {
            Ok(ids) => ids,
            Err(error) => {
                tracing::warn!(error = %error, "Corrupt bm25 doc ids; returning empty list");
                Vec::new()
            }
        }
    }

    pub fn try_get_bm25_doc_ids(&self) -> Result<Vec<String>, serde_json::Error> {
        serde_json::from_str(&self.bm25_doc_ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(chunk_id: &str, segment: &str, entity_ids: &[i64]) -> ChunkRecord {
        ChunkRecord::new(
            chunk_id.to_string(),
            "src/lib.rs".to_string(),
            "body".to_string(),
            1,
            2,
        )
        .with_entity_ids(entity_ids)
        .with_segment_id(segment.to_string())
    }

    #[test]
    fn group_key_merges_identical_tuples_only() {
        let emb = record("g_emb_0", "g", &[1, 2]);
        let bm25_same_tuple =
            record("g_bm25_0", "g", &[1, 2]).with_bm25_keywords("alpha beta".to_string());
        assert_ne!(emb.bm25_keywords, bm25_same_tuple.bm25_keywords);
        assert_eq!(chunk_group_key(&emb), chunk_group_key(&bm25_same_tuple));

        let different_entities = record("g_bm25_1", "g", &[1, 3]);
        assert_ne!(chunk_group_key(&emb), chunk_group_key(&different_entities));

        let different_file = ChunkRecord::new(
            "g_emb_0".to_string(),
            "src/other.rs".to_string(),
            "body".to_string(),
            1,
            2,
        )
        .with_entity_ids(&[1, 2])
        .with_segment_id("g".to_string());
        assert_ne!(chunk_group_key(&emb), chunk_group_key(&different_file));
    }

    #[test]
    fn group_key_empty_segment_falls_back_to_chunk_id() {
        let a = record("a_emb_0", "", &[1]);
        let b = record("a_bm25_0", "", &[1]);
        assert_ne!(
            chunk_group_key(&a),
            chunk_group_key(&b),
            "empty segments must not merge distinct chunks"
        );
        assert_eq!(
            chunk_group_key(&a),
            chunk_group_key(&record("a_emb_0", "", &[1]))
        );
    }
}
