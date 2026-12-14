//! Relation builder setup.

use super::*;
use std::sync::Arc;

use cce_codegraph::IndexBuilder;
use cce_metrics::RelationMetrics;

use crate::error::OrchestratorError;
use crate::index::options::IndexOptions;

impl IndexOrchestrator {
    /// Initialize the relation build configuration based on project relation policies.
    ///
    /// Only the build-config parser is cached. The relation builder itself is
    /// per-round local (see `create_relation_builder`) and retired at publish,
    /// so no long-lived builder graph is retained across runs.
    pub(crate) async fn init_relation_builder_async(
        &mut self,
        options: &IndexOptions,
    ) -> Result<(), OrchestratorError> {
        let mut parser = cce_codegraph::BuildConfigParser::new();
        let root = options.root_dir.clone();
        let depth = self.relation_config.manifest_scan_depth;
        if let Err(error) = parser.scan_project_async(root, depth).await {
            if let Some(ref registry) = self.metrics_registry {
                let relation_metrics = RelationMetrics::new(registry, self.project_id);
                relation_metrics.config_scan_failures_total.increment();
            }
            tracing::error!(
                error = %error,
                root = %options.root_dir.display(),
                "Failed to scan build configurations during relation initialization"
            );
            return Err(OrchestratorError::index(
                "relation_build_config",
                format!("Failed to scan build configs: {error}"),
            ));
        }
        self.finish_init_relation_builder(parser)
    }

    /// Assemble a fresh per-round relation builder from cached configuration.
    ///
    /// Configuration, plugin registration, metrics, and build-system scan
    /// wiring are reused; only the target is a round-local variable instead of
    /// a resident member. The returned builder is owned by the caller and
    /// retired at publish, never cleared and reused.
    pub(crate) fn create_relation_builder(&self) -> Result<IndexBuilder, OrchestratorError> {
        let parser = self.cached_build_config.as_ref().ok_or_else(|| {
            OrchestratorError::index(
                "relation_build_config",
                "build config not initialized; init_relation_builder must succeed before finalize",
            )
        })?;
        let params = self.relation_config.to_builder_params();
        let mut builder = IndexBuilder::new();
        builder.auto_load_dependencies(parser);
        builder.set_filter_stdlib_calls(params.filter_stdlib_calls);
        let mut builder = if let Some(ref registry) = self.metrics_registry {
            let relation_metrics = RelationMetrics::new(registry, self.project_id);
            builder.with_metrics(relation_metrics)
        } else {
            builder
        };
        builder.set_graph_options(
            params.max_relations_per_file,
            params.analyze_imports,
            params.track_cross_file_deps,
        );
        builder.set_symbol_extract_enabled(params.symbol_extract_enabled);
        builder.set_semantic_config(&params.semantic);
        builder.with_plugin_symbols_enabled(params.plugin_symbols_enabled);
        let use_plugin_registry = params.plugin_symbols_enabled || params.symbol_extract_enabled;
        let builder = if use_plugin_registry {
            if let Some(registry) = &self.plugin_registry {
                builder.with_plugin_registry(Arc::clone(registry))
            } else {
                builder
            }
        } else {
            builder
        };
        Ok(builder)
    }

    /// Relation metrics sink for spool symbol accumulation, if configured.
    pub(crate) fn relation_metrics(&self) -> Option<Arc<RelationMetrics>> {
        self.metrics_registry
            .as_ref()
            .map(|registry| RelationMetrics::new(registry, self.project_id))
    }

    pub(crate) fn finish_init_relation_builder(
        &mut self,
        parser: cce_codegraph::BuildConfigParser,
    ) -> Result<(), OrchestratorError> {
        self.cached_build_config = Some(parser);

        // Query-only config fields have no effect on the constructed graph.
        if self.relation_config.max_call_depth != 10
            || self.relation_config.index.resolve_call_chains
        {
            tracing::debug!(
                max_call_depth = self.relation_config.max_call_depth,
                resolve_call_chains = self.relation_config.index.resolve_call_chains,
                "Relation query-only config fields have no effect during full index construction"
            );
        }
        Ok(())
    }
}
