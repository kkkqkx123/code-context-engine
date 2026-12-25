//! Contract graph persistence for the PostgreSQL branch.
//!
//! Semantic facts are stored as opaque serialized extractor output per file;
//! the resolved contract graph is stored as graph-domain node, edge and
//! unresolved payloads. Both are scoped to a relation epoch and removed with
//! its manifest.

use cce_storage_common::metadb::ContractFactRecord;
use cce_types::{ContractGraphSnapshot, GraphEdge, GraphNode, StorageError, UnresolvedReference};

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

        self.run(async move {
            let mut client = self.pooled().await?;
            let tx = client.transaction().await.map_err(classify_pg)?;
            for table in [
                "contract_graph_nodes",
                "contract_graph_edges",
                "contract_graph_unresolved",
            ] {
                tx.execute(
                    &format!(
                        "DELETE FROM {table} WHERE project_id = $1 AND relation_epoch = $2"
                    ),
                    &[&project_id, &epoch],
                )
                .await
                .map_err(classify_pg)?;
            }
            for (node_id, kind, schema_version, payload) in &node_rows {
                tx.execute(
                    "INSERT INTO contract_graph_nodes \
                     (project_id, relation_epoch, node_id, kind, schema_version, payload_json) \
                     VALUES ($1, $2, $3, $4, $5, $6)",
                    &[&project_id, &epoch, node_id, kind, schema_version, payload],
                )
                .await
                .map_err(classify_pg)?;
            }
            for (edge_seq, from, to, kind, payload) in &edge_rows {
                tx.execute(
                    "INSERT INTO contract_graph_edges \
                     (project_id, relation_epoch, edge_seq, from_node, to_node, kind, payload_json) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7)",
                    &[&project_id, &epoch, edge_seq, from, to, kind, payload],
                )
                .await
                .map_err(classify_pg)?;
            }
            for (seq, kind, subject, file, payload) in &unresolved_rows {
                tx.execute(
                    "INSERT INTO contract_graph_unresolved \
                     (project_id, relation_epoch, seq, kind, subject, file, payload_json) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7)",
                    &[&project_id, &epoch, seq, kind, subject, file, payload],
                )
                .await
                .map_err(classify_pg)?;
            }
            let created_at = chrono::Utc::now().timestamp_millis();
            let schema_version = i64::from(graph.schema_version);
            tx.execute(
                "INSERT INTO contract_graph_meta \
                 (project_id, relation_epoch, schema_version, created_at) \
                 VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (project_id, relation_epoch) DO UPDATE SET \
                    schema_version = EXCLUDED.schema_version, \
                    created_at = EXCLUDED.created_at",
                &[&project_id, &epoch, &schema_version, &created_at],
            )
            .await
            .map_err(classify_pg)?;
            tx.commit().await.map_err(classify_pg)?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn contract_copy_graph(
        &self,
        project_id: i64,
        source_epoch: i64,
        target_epoch: i64,
    ) -> Result<usize, StorageError> {
        self.run(async move {
            let mut client = self.pooled().await?;
            let tx = client.transaction().await.map_err(classify_pg)?;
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
                    &format!("DELETE FROM {table} WHERE project_id = $1 AND relation_epoch = $2"),
                    &[&project_id, &target_epoch],
                )
                .await
                .map_err(classify_pg)?;
                let select_columns = columns.split(", ").skip(2).collect::<Vec<_>>().join(", ");
                let affected = tx
                    .execute(
                        &format!(
                            "INSERT INTO {table} ({columns}) \
                             SELECT project_id, $2, {select_columns} FROM {table} \
                             WHERE project_id = $1 AND relation_epoch = $3",
                        ),
                        &[&project_id, &target_epoch, &source_epoch],
                    )
                    .await
                    .map_err(classify_pg)?;
                copied += affected as usize;
            }
            tx.commit().await.map_err(classify_pg)?;
            Ok(copied)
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
            let node_rows = client
                .query(
                    "SELECT payload_json FROM contract_graph_nodes \
                     WHERE project_id = $1 AND relation_epoch = $2 ORDER BY node_id",
                    &[&project_id, &epoch],
                )
                .await
                .map_err(classify_pg)?;
            let Some(first) = node_rows.first() else {
                return Ok(None);
            };
            let schema_version: i64 = first.get(1);
            let mut nodes = Vec::with_capacity(node_rows.len());
            for row in &node_rows {
                let payload: String = row.get(0);
                nodes.push(
                    serde_json::from_str(&payload)
                        .map_err(|error| StorageError::Query(error.to_string()))?,
                );
            }
            let edge_rows = client
                .query(
                    "SELECT payload_json FROM contract_graph_edges \
                     WHERE project_id = $1 AND relation_epoch = $2 ORDER BY edge_seq",
                    &[&project_id, &epoch],
                )
                .await
                .map_err(classify_pg)?;
            let mut edges = Vec::with_capacity(edge_rows.len());
            for row in &edge_rows {
                let payload: String = row.get(0);
                edges.push(
                    serde_json::from_str(&payload)
                        .map_err(|error| StorageError::Query(error.to_string()))?,
                );
            }
            let unresolved_rows = client
                .query(
                    "SELECT payload_json FROM contract_graph_unresolved \
                     WHERE project_id = $1 AND relation_epoch = $2 ORDER BY seq",
                    &[&project_id, &epoch],
                )
                .await
                .map_err(classify_pg)?;
            let mut unresolved = Vec::with_capacity(unresolved_rows.len());
            for row in &unresolved_rows {
                let payload: String = row.get(0);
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
        })
        .await
    }

    pub(crate) async fn contract_graph_published(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<bool, StorageError> {
        self.run(async move {
            let client = self.pooled().await?;
            let row = client
                .query_one(
                    "SELECT COUNT(*) FROM contract_graph_meta \
                     WHERE project_id = $1 AND relation_epoch = $2",
                    &[&project_id, &epoch],
                )
                .await
                .map_err(classify_pg)?;
            let count: i64 = row.get(0);
            Ok(count > 0)
        })
        .await
    }

    pub(crate) async fn contract_nodes_page(
        &self,
        project_id: i64,
        epoch: i64,
        kind: Option<&str>,
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<GraphNode>, usize), StorageError> {
        let kind = kind.map(str::to_string);
        self.run(async move {
            let client = self.pooled().await?;
            let total: i64 = client
                .query_one(
                    "SELECT COUNT(*) FROM contract_graph_nodes \
                     WHERE project_id = $1 AND relation_epoch = $2 \
                       AND ($3::text IS NULL OR kind = $3)",
                    &[&project_id, &epoch, &kind],
                )
                .await
                .map_err(classify_pg)?
                .get(0);
            let rows = client
                .query(
                    "SELECT payload_json FROM contract_graph_nodes \
                     WHERE project_id = $1 AND relation_epoch = $2 \
                       AND ($3::text IS NULL OR kind = $3) \
                     ORDER BY node_id LIMIT $4 OFFSET $5",
                    &[
                        &project_id,
                        &epoch,
                        &kind,
                        &(limit as i64),
                        &(offset as i64),
                    ],
                )
                .await
                .map_err(classify_pg)?;
            let mut nodes = Vec::with_capacity(rows.len());
            for row in &rows {
                let payload: String = row.get(0);
                nodes.push(
                    serde_json::from_str(&payload)
                        .map_err(|error| StorageError::Query(error.to_string()))?,
                );
            }
            Ok((nodes, total as usize))
        })
        .await
    }

    pub(crate) async fn contract_node(
        &self,
        project_id: i64,
        epoch: i64,
        node_id: &str,
    ) -> Result<Option<GraphNode>, StorageError> {
        self.run(async move {
            let client = self.pooled().await?;
            let rows = client
                .query(
                    "SELECT payload_json FROM contract_graph_nodes \
                     WHERE project_id = $1 AND relation_epoch = $2 AND node_id = $3",
                    &[&project_id, &epoch, &node_id],
                )
                .await
                .map_err(classify_pg)?;
            rows.first()
                .map(|row| {
                    let payload: String = row.get(0);
                    serde_json::from_str(&payload)
                        .map_err(|error| StorageError::Query(error.to_string()))
                })
                .transpose()
        })
        .await
    }

    pub(crate) async fn contract_edges_from(
        &self,
        project_id: i64,
        epoch: i64,
        node_id: &str,
        limit: usize,
    ) -> Result<Vec<GraphEdge>, StorageError> {
        self.contract_edges_direction(project_id, epoch, node_id, limit, true)
            .await
    }

    pub(crate) async fn contract_edges_to(
        &self,
        project_id: i64,
        epoch: i64,
        node_id: &str,
        limit: usize,
    ) -> Result<Vec<GraphEdge>, StorageError> {
        self.contract_edges_direction(project_id, epoch, node_id, limit, false)
            .await
    }

    async fn contract_edges_direction(
        &self,
        project_id: i64,
        epoch: i64,
        node_id: &str,
        limit: usize,
        outgoing: bool,
    ) -> Result<Vec<GraphEdge>, StorageError> {
        let column = if outgoing { "from_node" } else { "to_node" };
        let query = format!(
            "SELECT payload_json FROM contract_graph_edges \
             WHERE project_id = $1 AND relation_epoch = $2 AND {column} = $3 \
             ORDER BY edge_seq LIMIT $4"
        );
        self.run(async move {
            let client = self.pooled().await?;
            let rows = client
                .query(
                    &query,
                    &[&project_id, &epoch, &node_id, &(limit as i64 + 1)],
                )
                .await
                .map_err(classify_pg)?;
            let mut edges = Vec::with_capacity(rows.len());
            for row in &rows {
                let payload: String = row.get(0);
                edges.push(
                    serde_json::from_str(&payload)
                        .map_err(|error| StorageError::Query(error.to_string()))?,
                );
            }
            Ok(edges)
        })
        .await
    }

    pub(crate) async fn contract_unresolved_page(
        &self,
        project_id: i64,
        epoch: i64,
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<UnresolvedReference>, usize), StorageError> {
        self.run(async move {
            let client = self.pooled().await?;
            let total: i64 = client
                .query_one(
                    "SELECT COUNT(*) FROM contract_graph_unresolved \
                     WHERE project_id = $1 AND relation_epoch = $2",
                    &[&project_id, &epoch],
                )
                .await
                .map_err(classify_pg)?
                .get(0);
            let rows = client
                .query(
                    "SELECT payload_json FROM contract_graph_unresolved \
                     WHERE project_id = $1 AND relation_epoch = $2 \
                     ORDER BY seq LIMIT $3 OFFSET $4",
                    &[&project_id, &epoch, &(limit as i64), &(offset as i64)],
                )
                .await
                .map_err(classify_pg)?;
            let mut entries = Vec::with_capacity(rows.len());
            for row in &rows {
                let payload: String = row.get(0);
                entries.push(
                    serde_json::from_str(&payload)
                        .map_err(|error| StorageError::Query(error.to_string()))?,
                );
            }
            Ok((entries, total as usize))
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
            for table in [
                "contract_facts",
                "contract_graph_nodes",
                "contract_graph_edges",
                "contract_graph_unresolved",
            ] {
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
