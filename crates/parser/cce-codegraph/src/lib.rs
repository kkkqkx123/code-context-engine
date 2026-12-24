//! Relation index, symbol tables, and call-chain queries.
//!
//! This crate provides:
//! - **Index construction** from `ParsedFile` data
//! - **Call-chain queries** based on `EntityId`
//! - **File state management** (incremental parsing, dependency tracking)
//! - **Four-level symbol table hierarchy** (project / package / module / local)
//! - **Build-system configuration parsing** (Cargo, pom.xml, go.mod, …)

pub mod config_parser;

pub mod communities;
pub mod dependency_graph;
pub mod entity_id;
pub mod error;
pub mod external;
pub mod graph_analysis;
pub mod graph_metrics;
pub mod helpers;
pub mod index;
pub mod policy;
pub mod query;
mod resolution_affinity;
pub mod symbol;
pub mod symbol_table;
pub mod type_inference;
pub mod types;

pub use config_parser::{
    BuildConfigParser, DependencyCollection, Dev, DevDependency, External, ExternalDependency,
    Local, LocalDependency, PackageKind, UntypedDependency,
};
pub use dependency_graph::{DependencyGraphError, FileDependencyGraph, ImpactAnalysis};
pub use error::{IndexError, PersistenceError, RelationError, RelationQueryError, ResolutionError};
pub use index::{
    BuildRelationStore, BuildSymbolView, LayeredSnapshotIndex, LocalCallResolver,
    SymbolViewMetrics, ThreadSafeIndex,
    builder::{IndexBuilder, SymbolBuildSession, SymbolBuildTimings, SymbolTableBuilder},
    compact::CompactRelationIndex,
    core::{CallChainNode, CallChainPath, ExportInfo, ExportType, RelationIndex},
};
pub use query::CallChainQuery;
pub use symbol_table::{
    LocalSymbolTable, ModuleSymbolTable, PackageSymbolTable, ProjectSymbolTable, ResolutionContext,
};
pub use types::CallChainGraph;
