//! Contract graph persistence for the PostgreSQL branch.
//!
//! Semantic facts are stored as opaque serialized extractor output per file;
//! the resolved contract graph is stored as graph-domain node, edge and
//! unresolved payloads. Both are scoped to a relation epoch and removed with
//! its manifest.

use cce_storage_common::metadb::ContractFactRecord;
use cce_types::{ContractGraphSnapshot, StorageError};

use crate::PostgresClient;
use crate::error::classify_pg;

impl PostgresClient {
    pub(crate) async fn contract_replace_facts(
        &self,
        project_id: i64,
        epoch: i64,
        facts: &[ContractFactRecord],
    ) -> Result<(), StorageError> {
        let facts = facts.to_vec();
        if facts.is_empty() {
            return Ok(());
        }
        self.run(async move {
            let mut client = self.pooled().await?;
            let tx = client.transaction().await.map_err(classify_pg)?;
            for record in &facts {
                if record.is_empty() {
                    tx.execute(
                        "DELETE FROM contract_facts \
                         WHERE project_id = $1 AND relation_epoch = $2 AND file = $3",
                        &[&project_id, &epoch, &record.file],
                    )
                    .await
                    .map_err(classify_pg)?;
                    continue;
                }
                tx.execute(
                    "INSERT INTO contract_facts \
                     (project_id, relation_epoch, file, facts_json, fact_count) \
                     VALUES ($1, $2, $3, $4, $5) \
                     ON CONFLICT (project_id, relation_epoch, file) DO UPDATE SET \
                        facts_json = EXCLUDED.facts_json, \
                        fact_count = EXCLUDED.fact_count",
                    &[
                        &project_id,
                        &epoch,
                        &record.file,
                        &record.facts_json,
                        &i64::from(record.fact_count),
                    ],
                )
                .await
                .map_err(classify_pg)?;
            }
            tx.commit().await.map_err(classify_pg)?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn contract_copy_facts(
        &self,
        project_id: i64,
        source_epoch: i64,
        target_epoch: i64,
    ) -> Result<usize, StorageError> {
        self.run(async move {
            let client = self.pooled().await?;
            let rows = client
                .query(
                    "INSERT INTO contract_facts \
                     (project_id, relation_epoch, file, facts_json, fact_count) \
                     SELECT project_id, $2, file, facts_json, fact_count FROM contract_facts \
                     WHERE project_id = $1 AND relation_epoch = $3 \
                     ON CONFLICT (project_id, relation_epoch, file) DO UPDATE SET \
                        facts_json = EXCLUDED.facts_json, \
                        fact_count = EXCLUDED.fact_count \
                     RETURNING file",
                    &[&project_id, &target_epoch, &source_epoch],
                )
                .await
                .map_err(classify_pg)?;
            Ok(rows.len())
        })
        .await
    }

    pub(crate) async fn contract_facts(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Vec<ContractFactRecord>, StorageError> {
        self.run(async move {
            let client = self.pooled().await?;
            let rows = client
                .query(
                    "SELECT file, facts_json, fact_count FROM contract_facts \
                     WHERE project_id = $1 AND relation_epoch = $2 ORDER BY file",
                    &[&project_id, &epoch],
                )
                .await
                .map_err(classify_pg)?;
            Ok(rows
                .iter()
                .map(|row| ContractFactRecord {
                    file: row.get(0),
                    facts_json: row.get(1),
                    fact_count: row.get::<_, i64>(2).max(0) as u32,
                })
                .collect())
        })
        .await
    }

    pub(crate) async fn contract_write_graph(
        &self,
        project_id: i64,
        epoch: i64,
        graph: &ContractGraphSnapshot,
    ) -> Result<(), StorageError> {
        let nodes_json = serde_json::to_string(&graph.nodes)
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let edges_json = serde_json::to_string(&graph.edges)
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let unresolved_json = serde_json::to_string(&graph.unresolved)
            .map_err(|error| StorageError::Query(error.to_string()))?;
        let node_count = graph.nodes.len() as i64;
        let edge_count = graph.edges.len() as i64;
        let unresolved_count = graph.unresolved.len() as i64;
        let schema_version = i64::from(graph.schema_version);
        let created_at = chrono::Utc::now().timestamp_millis();
        self.run(async move {
            let client = self.pooled().await?;
            client
                .execute(
                    "INSERT INTO contract_graph \
                     (project_id, relation_epoch, schema_version, nodes_json, edges_json, \
                      unresolved_json, node_count, edge_count, unresolved_count, created_at) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
                     ON CONFLICT (project_id, relation_epoch) DO UPDATE SET \
                        schema_version = EXCLUDED.schema_version, \
                        nodes_json = EXCLUDED.nodes_json, \
                        edges_json = EXCLUDED.edges_json, \
                        unresolved_json = EXCLUDED.unresolved_json, \
                        node_count = EXCLUDED.node_count, \
                        edge_count = EXCLUDED.edge_count, \
                        unresolved_count = EXCLUDED.unresolved_count, \
                        created_at = EXCLUDED.created_at",
                    &[
                        &project_id,
                        &epoch,
                        &schema_version,
                        &nodes_json,
                        &edges_json,
                        &unresolved_json,
                        &node_count,
                        &edge_count,
                        &unresolved_count,
                        &created_at,
                    ],
                )
                .await
                .map_err(classify_pg)?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn contract_graph(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Option<ContractGraphSnapshot>, StorageError> {
        self.run(async move {
            let client = self.pooled().await?;
            let rows = client
                .query(
                    "SELECT schema_version, nodes_json, edges_json, unresolved_json \
                     FROM contract_graph WHERE project_id = $1 AND relation_epoch = $2",
                    &[&project_id, &epoch],
                )
                .await
                .map_err(classify_pg)?;
            let Some(row) = rows.first() else {
                return Ok(None);
            };
            let nodes_json: String = row.get(1);
            let edges_json: String = row.get(2);
            let unresolved_json: String = row.get(3);
            let decode = |payload: &str| -> Result<serde_json::Value, StorageError> {
                serde_json::from_str(payload)
                    .map_err(|error| StorageError::Query(error.to_string()))
            };
            Ok(Some(ContractGraphSnapshot {
                schema_version: row.get::<_, i64>(0).max(0) as u32,
                nodes: serde_json::from_value(decode(&nodes_json)?)
                    .map_err(|error| StorageError::Query(error.to_string()))?,
                edges: serde_json::from_value(decode(&edges_json)?)
                    .map_err(|error| StorageError::Query(error.to_string()))?,
                unresolved: serde_json::from_value(decode(&unresolved_json)?)
                    .map_err(|error| StorageError::Query(error.to_string()))?,
            }))
        })
        .await
    }

    pub(crate) async fn contract_delete_epoch(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<usize, StorageError> {
        self.run(async move {
            let mut client = self.pooled().await?;
            let tx = client.transaction().await.map_err(classify_pg)?;
            let mut removed = 0usize;
            for table in ["contract_facts", "contract_graph"] {
                let affected = tx
                    .execute(
                        &format!(
                            "DELETE FROM {table} WHERE project_id = $1 AND relation_epoch = $2"
                        ),
                        &[&project_id, &epoch],
                    )
                    .await
                    .map_err(classify_pg)?;
                removed += affected as usize;
            }
            tx.commit().await.map_err(classify_pg)?;
            Ok(removed)
        })
        .await
    }
}
