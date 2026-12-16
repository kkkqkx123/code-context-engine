//! Batched vector store.

use super::helpers::*;
use super::staging::*;
use super::*;
use std::time::Instant;

use cce_parser::ast_to_nl::chunker::{ChunkPath, ChunkedResult};
use cce_storage_common::metadb::{WorkUnitCheckpointRecord, WorkUnitStatus};

use crate::error::OrchestratorError;

use super::super::mapping::compute_work_unit_hash;
use super::super::{StorageCoordinator, WriteFailurePoint};

impl StorageCoordinator {
    /// Store vectors from chunked results with batch processing
    ///
    /// This method processes chunks in batches to:
    /// 1. Control memory usage during embedding
    /// 2. Avoid API rate limits by adding delays between batches
    ///
    /// When an embedding stage deadline is configured, the whole pass is
    /// bounded by it: a wedged provider that keeps tripping retries can no
    /// longer hang the index run indefinitely. The deadline surfaces as a
    /// batch-level error so the checkpoint boundary does not advance and a
    /// resume replays the uncommitted work units.
    ///
    /// # Arguments
    ///
    /// * `chunks` - Chunked results to store
    /// * `batch_size` - Number of chunks per embedding API call
    /// * `batch_delay_ms` - Milliseconds to sleep between batches
    pub async fn store_vectors_batched(
        &self,
        chunks: &[ChunkedResult],
        batch_size: usize,
        batch_delay_ms: u64,
    ) -> Result<usize, OrchestratorError> {
        let mut staged = self.vector.clone().map(StagedVectorWrite::new);
        let stored = self
            .stage_vectors_batched(chunks, batch_size, batch_delay_ms, staged.as_mut(), None)
            .await?;
        if let Some(staged) = staged.as_mut() {
            self.commit_staged_vectors(staged).await?;
        }
        Ok(stored)
    }

    /// Generate and buffer vectors without publishing a checkpoint boundary.
    ///
    /// The full-index loop shares one writer across orchestration batches so
    /// the embedded backend performs one WAL commit per aggregation window.
    pub(crate) async fn stage_vectors_batched(
        &self,
        chunks: &[ChunkedResult],
        batch_size: usize,
        batch_delay_ms: u64,
        staged: Option<&mut StagedVectorWrite>,
        source_entity_ids: Option<&std::collections::HashMap<(String, i64), i64>>,
    ) -> Result<usize, OrchestratorError> {
        let embedding_count = chunks
            .iter()
            .filter(|c| c.path == ChunkPath::Embedding)
            .count();
        if embedding_count == 0 {
            return self
                .stage_vectors_batched_impl(
                    chunks,
                    batch_size,
                    batch_delay_ms,
                    staged,
                    source_entity_ids,
                )
                .await;
        }
        // 0 means auto-derive: microbatch count x per-microbatch budget. A
        // configured value overrides it. Either way the pass is bounded so a
        // wedged provider cannot hang the run indefinitely.
        let num_microbatches = embedding_count.div_ceil(batch_size.max(1)) as u64;
        let timeout_secs = if self.embedding_stage_timeout_secs > 0 {
            self.embedding_stage_timeout_secs
        } else {
            num_microbatches.saturating_mul(EMBEDDING_MICROBATCH_BUDGET_SECS)
        };
        let deadline = std::time::Duration::from_secs(timeout_secs);
        match tokio::time::timeout(
            deadline,
            self.stage_vectors_batched_impl(
                chunks,
                batch_size,
                batch_delay_ms,
                staged,
                source_entity_ids,
            ),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(OrchestratorError::index(
                EMBEDDING_STAGE_TIMEOUT_CODE,
                format!(
                    "embedding stage exceeded its {}s deadline; work units left uncommitted for resume",
                    timeout_secs
                ),
            )),
        }
    }

    /// Publish one vector aggregation window.
    ///
    /// Points are flushed first, then their chunk/entity metadata is written
    /// in one transaction, and only then are the window's work units marked
    /// committed. A crash before any of those steps leaves the work units
    /// uncommitted so replay overwrites the same deterministic point IDs.
    pub(crate) async fn commit_staged_vectors(
        &self,
        staged: &mut StagedVectorWrite,
    ) -> Result<(), OrchestratorError> {
        if self.injected_failure(WriteFailurePoint::VectorBeforeFlush) {
            return Err(OrchestratorError::index(
                "test_write_failure",
                "vector flush failed before publishing points",
            ));
        }
        let flush_started = Instant::now();
        staged.flush_points().await?;
        self.vector_stage.add_flush(flush_started.elapsed());

        if !staged.chunk_records.is_empty() || !staged.entity_mappings.is_empty() {
            let started = Instant::now();
            self.store_chunks_and_mappings(&staged.chunk_records, &staged.entity_mappings)
                .await?;
            self.vector_stage.add_metadata(started.elapsed());
            staged.chunk_records.clear();
            staged.entity_mappings.clear();
        }

        if self.injected_failure(WriteFailurePoint::VectorBeforeWorkUnits) {
            return Err(OrchestratorError::index(
                "test_write_failure",
                "vector work units failed after points were published",
            ));
        }
        let started = Instant::now();
        let hashes = staged.take_hashes();
        if let (Some(cm), Some(op_id)) =
            (self.checkpoint_manager.as_ref(), self.operation_id.as_ref())
            && !hashes.is_empty()
            && let Err(e) = cm
                .update_work_unit_statuses(
                    op_id,
                    "embedding_generation",
                    &hashes,
                    WorkUnitStatus::Committed,
                )
                .await
        {
            tracing::warn!(error = %e, "Failed to update embedding work unit checkpoints to committed");
        }
        self.vector_stage.add_work_unit(started.elapsed());
        Ok(())
    }

    pub(crate) async fn stage_vectors_batched_impl(
        &self,
        chunks: &[ChunkedResult],
        batch_size: usize,
        batch_delay_ms: u64,
        staged: Option<&mut StagedVectorWrite>,
        source_entity_ids: Option<&std::collections::HashMap<(String, i64), i64>>,
    ) -> Result<usize, OrchestratorError> {
        // Filter to only Embedding-path chunks first: empty work succeeds
        // regardless of backend configuration. Runs without an embedder or
        // vector backend (local indexing, tests, CLI debug runs) skip the
        // vector stage entirely instead of failing the run; production
        // assemblies always wire both backends.
        let embedding_chunks: Vec<&ChunkedResult> = chunks
            .iter()
            .filter(|c| c.path == ChunkPath::Embedding)
            .collect();

        if embedding_chunks.is_empty() {
            return Ok(0);
        }

        let embedder = match &self.embedder {
            Some(e) => e,
            None => {
                // Runs without an embedder (tests, CLI debug runs) still
                // persist chunk rows and entity mappings so hot-update
                // identity and incremental flows keep working; only the
                // vector upsert is skipped. Production always wires both.
                tracing::warn!(
                    chunks = embedding_chunks.len(),
                    "Embedder is not configured; persisting chunk metadata without vectors"
                );
                return self.persist_chunks_without_vectors(&embedding_chunks).await;
            }
        };

        if self.vector.is_none() {
            tracing::warn!(
                chunks = embedding_chunks.len(),
                "Vector store is not configured; persisting chunk metadata without vectors"
            );
            return self.persist_chunks_without_vectors(&embedding_chunks).await;
        }
        self.ensure_project_group_id()?;

        // Points and their derived records accumulate in the caller-owned
        // staging window across microbatches and orchestration batches.
        let staged = staged.ok_or_else(|| {
            OrchestratorError::index(
                "vector_writer",
                "vector staging window is required when a vector backend is configured",
            )
        })?;

        let mut total_stored = 0;

        let wk_cm = self.checkpoint_manager.clone();
        let wk_op = self.operation_id.clone();

        // Batches rejected by a rate limit (429) or a transient server error
        // (5xx) are retried once after the whole pass: retries do not add
        // load while other batches are still embedding, and the inter-batch
        // delay acts as natural backoff.
        pub(crate) type DeferredBatch<'a> = (&'a [&'a ChunkedResult], Option<String>);
        let mut deferred_retries: Vec<DeferredBatch<'_>> = Vec::new();
        let mut deferred_retry_after_ms: u64 = 0;
        let mut deferred_reason: Option<String> = None;
        let mut deferred_failures: usize = 0;

        // Checkpoint pre-pass: skip already-committed microbatches and stage
        // the pending Running records for a single batched insert instead of
        // one transaction per microbatch. A missing record replays exactly
        // like a Running one, so the deferred insert never skips work.
        let work_unit_started = Instant::now();
        let mut pending_batches: Vec<(&[&ChunkedResult], Option<String>)> = Vec::new();
        if let (Some(cm), Some(op_id)) = (wk_cm.clone(), wk_op.clone()) {
            let query_started = Instant::now();
            let committed: std::collections::HashMap<String, WorkUnitStatus> = match cm
                .get_work_units(&op_id, "embedding_generation")
                .await
            {
                Ok(records) => records
                    .into_iter()
                    .map(|record| (record.work_unit_hash, record.status))
                    .collect(),
                Err(e) => {
                    tracing::warn!(error = %e, "Failed to read embedding work unit checkpoints; replaying all microbatches");
                    std::collections::HashMap::new()
                }
            };
            self.vector_stage
                .record_work_unit_query(query_started.elapsed());
            let mut running = Vec::new();
            for batch in embedding_chunks.chunks(batch_size) {
                let hash = compute_work_unit_hash(batch);
                if committed.get(&hash) == Some(&WorkUnitStatus::Committed) {
                    total_stored += batch.len();
                } else {
                    running.push(WorkUnitCheckpointRecord {
                        id: None,
                        project_id: self.project_id,
                        operation_id: op_id.clone(),
                        stage: "embedding_generation".to_string(),
                        target_epoch: self.epoch(),
                        work_unit_hash: hash.clone(),
                        status: WorkUnitStatus::Running,
                        item_count: batch.len() as u32,
                        created_at: chrono::Utc::now().to_rfc3339(),
                        updated_at: chrono::Utc::now().to_rfc3339(),
                    });
                    pending_batches.push((batch, Some(hash)));
                }
            }
            if let Err(e) = cm.insert_work_units(&running).await {
                tracing::warn!(
                    error = %e,
                    "Failed to insert embedding work unit checkpoints"
                );
            }
        } else {
            for batch in embedding_chunks.chunks(batch_size) {
                pending_batches.push((batch, None));
            }
        }
        self.vector_stage.add_work_unit(work_unit_started.elapsed());
        let pending_count = pending_batches.len();
        // Work-unit hashes live inside the staging window and are marked
        // Committed only after its points and metadata have been published.

        // The full-index loop owns an incremental map; a single-call path
        // (hot update, dead-letter retry) loads the epoch's rows on demand.
        let loaded_ids;
        let source_entity_ids = match source_entity_ids {
            Some(ids) => ids,
            None => {
                let lookup_started = Instant::now();
                loaded_ids = self.load_source_entity_ids().await?;
                self.vector_stage
                    .add_entity_lookup(lookup_started.elapsed());
                &loaded_ids
            }
        };

        // A concurrency above 1 dispatches microbatch embedding calls with
        // bounded overlap; persistence and the deferred retry pass below stay
        // ordered so work-unit bookkeeping and commit boundaries match the
        // sequential loop exactly.
        let microbatch_concurrency = self.embedding_microbatch_concurrency.max(1);
        if microbatch_concurrency > 1 {
            let (stored, deferred, retry_after, reason) = self
                .embed_microbatches_concurrent(
                    &pending_batches,
                    embedder,
                    batch_delay_ms,
                    microbatch_concurrency,
                    &mut *staged,
                    source_entity_ids,
                )
                .await?;
            total_stored += stored;
            for idx in deferred {
                let (batch, hash) = &pending_batches[idx];
                deferred_retries.push((*batch, hash.clone()));
            }
            deferred_retry_after_ms = deferred_retry_after_ms.max(retry_after);
            if reason.is_some() {
                deferred_reason = reason;
            }
        } else {
            for (batch_idx, (batch, hash)) in pending_batches.iter().enumerate() {
                // Prepare texts for this batch
                let texts: Vec<&str> = batch.iter().map(|c| c.text.as_str()).collect();

                if texts.is_empty() {
                    tracing::warn!("No embedding text found in batch {}", batch_idx);
                    continue;
                }

                // Generate embeddings for this batch; rate-limited or transiently
                // failed (5xx) batches are deferred to the retry pass at the end
                // of the loop.
                let embed_started = Instant::now();
                let embed_result = embedder.embed(&texts).await;
                self.vector_stage.add_embed(embed_started.elapsed());
                self.vector_stage.add_microbatch();
                let embeddings = match embed_result {
                    Ok(embeddings) => embeddings,
                    Err(err) if is_retryable_llm_error(&err) => {
                        if let cce_llm::LlmError::RateLimitExceeded(retry_after) = &err {
                            deferred_retry_after_ms = deferred_retry_after_ms.max(*retry_after);
                        }
                        deferred_reason = Some(err.to_string());
                        tracing::warn!(
                            batch = batch_idx,
                            error = %err,
                            "Embedding batch failed transiently, deferring retry to batch end"
                        );
                        deferred_retries.push((*batch, hash.clone()));
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };

                total_stored += self
                    .persist_embedding_batch(
                        batch,
                        &embeddings,
                        staged,
                        source_entity_ids,
                        hash.clone(),
                    )
                    .await?;

                // Sleep between batches to avoid rate limits (skip last batch)
                if batch_delay_ms > 0 && batch_idx + 1 < pending_count {
                    let delay_started = Instant::now();
                    tokio::time::sleep(tokio::time::Duration::from_millis(batch_delay_ms)).await;
                    self.vector_stage.add_delay(delay_started.elapsed());
                }
            }
        }

        // Retry pass for deferred (rate-limited / transient 5xx) batches: honor the
        // longest retry-after window seen so the upstream has time to recover.
        if !deferred_retries.is_empty() {
            tracing::warn!(
                count = deferred_retries.len(),
                error = deferred_reason.as_deref().unwrap_or(""),
                "Embedding batches failed transiently, retrying deferred batches"
            );
            let backoff_ms = deferred_retry_after_ms.max(batch_delay_ms);
            if backoff_ms > 0 {
                let delay_started = Instant::now();
                tokio::time::sleep(tokio::time::Duration::from_millis(backoff_ms)).await;
                self.vector_stage.add_delay(delay_started.elapsed());
            }
            for (batch, hash) in deferred_retries {
                let texts: Vec<&str> = batch.iter().map(|c| c.text.as_str()).collect();
                let embed_started = Instant::now();
                let embed_result = embedder.embed(&texts).await;
                self.vector_stage.add_embed(embed_started.elapsed());
                self.vector_stage.add_microbatch();
                match embed_result {
                    Ok(embeddings) => {
                        total_stored += self
                            .persist_embedding_batch(
                                batch,
                                &embeddings,
                                staged,
                                source_entity_ids,
                                hash,
                            )
                            .await?;
                    }
                    Err(err) if is_retryable_llm_error(&err) => {
                        // Record the failure: the work unit stays Running
                        // (uncommitted) so a resume replays exactly this unit,
                        // but the caller must not treat the pass as complete.
                        let work_unit_hash = hash.as_deref().unwrap_or("<none>");
                        tracing::warn!(
                            work_unit_hash,
                            error = %err,
                            "Embedding batch still failing after retry; work unit left uncommitted"
                        );
                        deferred_failures += 1;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }

        // A deferred batch that is still failing means vectors were not
        // produced for this pass. Reporting Ok here would let the batch loop
        // advance the checkpoint boundary over silently-missing vectors, so
        // the failure must surface as a batch-level error.
        if deferred_failures > 0 {
            if let Some(metrics) = &self.quality_metrics {
                metrics.record_deferred_uncommitted(deferred_failures);
            }
            return Err(OrchestratorError::index(
                "embedding_deferred_retry",
                format!(
                    "{deferred_failures} embedding batch(es) still failing after the deferred retry; work units left uncommitted for resume"
                ),
            ));
        }

        Ok(total_stored)
    }

    /// Embed microbatches with bounded concurrent dispatch.
    ///
    /// Only the embedding calls overlap: tasks own their inputs (texts,
    /// embedder handle, delay) and report back in completion order, then
    /// persistence runs in index order (so staged commits and work-unit
    /// hashes follow the historical sequence) and the deferred retry pass
    /// stays sequential. Returns stored points, deferred microbatch indexes
    /// in order, the longest retry-after hint seen, and the last transient
    /// reason.
    async fn embed_microbatches_concurrent(
        &self,
        pending_batches: &[(&[&ChunkedResult], Option<String>)],
        embedder: &std::sync::Arc<cce_llm_client::OpenAICompatibleProvider>,
        batch_delay_ms: u64,
        concurrency: usize,
        staged: &mut StagedVectorWrite,
        source_entity_ids: &std::collections::HashMap<(String, i64), i64>,
    ) -> Result<(usize, Vec<usize>, u64, Option<String>), OrchestratorError> {
        // Each task owns everything it touches, so dispatch needs no shared
        // borrows: texts, the embedder handle, the pacing delay and the
        // work-unit hash are all moved in. Metrics and persistence stay on
        // this task in index order below.
        //
        // (index, outcome, embed latency, pacing delay slept, work-unit hash).
        type Attempt = (
            usize,
            Option<Result<cce_llm::EmbeddingResult, cce_llm::LlmError>>,
            std::time::Duration,
            std::time::Duration,
            Option<String>,
        );
        let mut tasks = tokio::task::JoinSet::new();
        let mut ordered: Vec<Attempt> = Vec::with_capacity(pending_batches.len());
        for (idx, (batch, hash)) in pending_batches.iter().enumerate() {
            // Bound in-flight tasks: wait for a slot before dispatching the
            // next microbatch, so at most `concurrency` calls overlap.
            while tasks.len() >= concurrency.max(1) {
                match tasks.join_next().await {
                    Some(Ok(attempt)) => ordered.push(attempt),
                    Some(Err(join)) => {
                        return Err(OrchestratorError::index(
                            "file_task_join",
                            format!("embedding worker failed: {join}"),
                        ));
                    }
                    None => break,
                }
            }
            let texts: Vec<String> = batch.iter().map(|chunk| chunk.text.clone()).collect();
            if texts.is_empty() {
                tracing::warn!("No embedding text found in batch {}", idx);
                continue;
            }
            let worker = embedder.clone();
            let worker_hash = hash.clone();
            let pacing = if batch_delay_ms > 0 && idx > 0 {
                batch_delay_ms
            } else {
                0
            };
            tasks.spawn(async move {
                let mut slept = std::time::Duration::ZERO;
                if pacing > 0 {
                    let delay_started = Instant::now();
                    tokio::time::sleep(tokio::time::Duration::from_millis(pacing)).await;
                    slept = delay_started.elapsed();
                }
                let refs: Vec<&str> = texts.iter().map(|text| text.as_str()).collect();
                let embed_started = Instant::now();
                let result = worker.embed(&refs).await;
                (
                    idx,
                    Some(result),
                    embed_started.elapsed(),
                    slept,
                    worker_hash,
                )
            });
        }
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok(attempt) => ordered.push(attempt),
                Err(join) => {
                    return Err(OrchestratorError::index(
                        "file_task_join",
                        format!("embedding worker failed: {join}"),
                    ));
                }
            }
        }
        // Persist in index order so staged commits, work-unit hashes and
        // deferred bookkeeping match the sequential loop exactly.
        ordered.sort_by_key(|(idx, _, _, _, _)| *idx);
        let mut total_stored = 0;
        let mut deferred = Vec::new();
        let mut retry_after_ms = 0u64;
        let mut reason = None;
        for (idx, attempt, embed_elapsed, slept, hash) in ordered {
            self.vector_stage.add_delay(slept);
            let Some(result) = attempt else { continue };
            self.vector_stage.add_embed(embed_elapsed);
            self.vector_stage.add_microbatch();
            match result {
                Ok(embeddings) => {
                    let (batch, _) = &pending_batches[idx];
                    total_stored += self
                        .persist_embedding_batch(
                            batch,
                            &embeddings,
                            &mut *staged,
                            source_entity_ids,
                            hash,
                        )
                        .await?;
                }
                Err(err) if is_retryable_llm_error(&err) => {
                    if let cce_llm::LlmError::RateLimitExceeded(retry_after) = &err {
                        retry_after_ms = retry_after_ms.max(*retry_after);
                    }
                    reason = Some(err.to_string());
                    tracing::warn!(
                        batch = idx,
                        error = %err,
                        "Embedding batch failed transiently, deferring retry to batch end"
                    );
                    deferred.push(idx);
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok((total_stored, deferred, retry_after_ms, reason))
    }
}
