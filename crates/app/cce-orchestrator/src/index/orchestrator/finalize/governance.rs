//! Governance edge injection.

use cce_codegraph::index::BuildIndexSink;

use super::super::IndexOrchestrator;

impl IndexOrchestrator {
    pub(crate) fn inject_governance_edges<I: BuildIndexSink>(
        sink: &I,
        parser: &cce_codegraph::BuildConfigParser,
    ) {
        use cce_types::relation::CallContext;
        use cce_types::{EntityId, LanguageInfo, RelationType, ResolvedRelation, Span};
        use std::collections::{HashMap, HashSet};

        let mut pkg_to_configs: HashMap<String, Vec<String>> = HashMap::new();
        for (cfg, deps) in parser.config_file_dependencies() {
            for dep in deps {
                pkg_to_configs
                    .entry(dep.name.clone())
                    .or_default()
                    .push(cfg.clone());
            }
        }
        if pkg_to_configs.is_empty() {
            return;
        }
        sink.for_each_import(|path, table| {
            let lang = LanguageInfo::detect_from_path(path).language;
            let mut matched_configs: HashSet<String> = HashSet::new();
            for imp in &table.standardized_imports {
                for (pkg, cfgs) in &pkg_to_configs {
                    if cce_types::build_system::imports_match_package(&imp.source, pkg, lang) {
                        for cfg in cfgs {
                            matched_configs.insert(cfg.clone());
                        }
                    }
                    if let Some(alias) = &imp.alias
                        && cce_types::build_system::imports_match_package(alias, pkg, lang)
                    {
                        for cfg in cfgs {
                            matched_configs.insert(cfg.clone());
                        }
                    }
                }
            }
            if matched_configs.is_empty() {
                return;
            }
            for cfg in matched_configs {
                sink.add_dependency(path, &cfg);
                let cfg_entities = sink.entities_of_file(&cfg);
                if let Some(cfg_entity) = cfg_entities.first() {
                    let rel = ResolvedRelation {
                        caller: EntityId(0),
                        callee_id: Some(cfg_entity.id),
                        callee_name: cfg.clone(),
                        relation_type: RelationType::DirectCall,
                        span: Span::default(),
                        is_external: false,
                        external_type: None,
                        callee_symbol: None,
                        stdlib_category: None,
                        owner_type: None,
                        call_context: CallContext::Direct,
                        overload_signature: None,
                        call_frequency: 1,
                        cfg_condition: None,
                    };
                    sink.add_file_relation(path, rel);
                }
            }
        });
    }
}
