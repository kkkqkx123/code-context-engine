//! Graph command definitions.

use clap::Subcommand;

/// Graph traversal commands
#[derive(Subcommand)]
pub enum GraphCommands {
    /// Ego neighborhood of one entity
    Ego {
        /// Stable symbol ID
        id: String,

        /// Traversal depth
        #[arg(long, default_value = "2")]
        depth: usize,

        /// Direction: in, out, or both
        #[arg(long, default_value = "both")]
        direction: String,

        /// Pagination offset
        #[arg(long, default_value = "0")]
        offset: usize,

        /// Pagination limit
        #[arg(long, default_value = "2000")]
        limit: usize,

        /// Comma-separated relation domains (call,dependency,structural,reference,template,other)
        #[arg(long, default_value = "")]
        domains: String,

        /// Comma-separated relation types (e.g. calls,imports,extends)
        #[arg(long, default_value = "")]
        relation_types: String,

        /// Include external edges
        #[arg(long, default_value = "false")]
        include_external: bool,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Shortest path between two entities
    Path {
        /// Start symbol seed (stable ID, file#name, or bare name)
        #[arg(long)]
        from: String,

        /// End symbol seed (stable ID, file#name, or bare name)
        #[arg(long)]
        to: String,

        /// Maximum search depth
        #[arg(long, default_value = "10")]
        depth: usize,

        /// Comma-separated relation domains (call,dependency,structural,reference,template,other)
        #[arg(long, default_value = "")]
        domains: String,

        /// Comma-separated relation types
        #[arg(long, default_value = "")]
        relation_types: String,

        /// Include external edges
        #[arg(long, default_value = "false")]
        include_external: bool,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Induced subgraph over explicit entities (comma-separated stable IDs)
    Subgraph {
        /// Comma-separated stable symbol IDs
        ids: String,

        /// Pagination offset
        #[arg(long, default_value = "0")]
        offset: usize,

        /// Pagination limit
        #[arg(long, default_value = "2000")]
        limit: usize,

        /// Comma-separated relation domains
        #[arg(long, default_value = "")]
        domains: String,

        /// Comma-separated relation types
        #[arg(long, default_value = "")]
        relation_types: String,

        /// Include external edges
        #[arg(long, default_value = "false")]
        include_external: bool,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Connected components over internal edges
    Components {
        /// Pagination offset
        #[arg(long, default_value = "0")]
        offset: usize,

        /// Maximum components
        #[arg(long, default_value = "2000")]
        limit: usize,

        /// Comma-separated relation domains (call,dependency,structural,reference,template,other)
        #[arg(long, default_value = "")]
        domains: String,

        /// Comma-separated relation types
        #[arg(long, default_value = "")]
        relation_types: String,

        /// Include external edges
        #[arg(long, default_value = "false")]
        include_external: bool,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Community partition over internal edges with cohesion metadata
    Communities {
        /// Pagination offset
        #[arg(long, default_value = "0")]
        offset: usize,

        /// Maximum communities
        #[arg(long, default_value = "2000")]
        limit: usize,

        /// Comma-separated relation domains (call,dependency,structural,reference,template,other)
        #[arg(long, default_value = "")]
        domains: String,

        /// Comma-separated relation types
        #[arg(long, default_value = "")]
        relation_types: String,

        /// Include external edges
        #[arg(long, default_value = "false")]
        include_external: bool,

        /// Modularity resolution; larger values yield more communities
        #[arg(long, default_value = "1.0")]
        resolution: f64,

        /// Optional hub-exclusion percentile in `[0, 100)`
        #[arg(long)]
        hub_percentile: Option<f64>,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Full project graph export (node-link JSON)
    Export {
        /// Maximum nodes
        #[arg(long, default_value = "2000")]
        limit: usize,

        /// Pagination offset
        #[arg(long, default_value = "0")]
        offset: usize,

        /// Comma-separated relation domains
        #[arg(long, default_value = "")]
        domains: String,

        /// Comma-separated relation types
        #[arg(long, default_value = "")]
        relation_types: String,

        /// Include external edges
        #[arg(long, default_value = "false")]
        include_external: bool,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// File change impact analysis
    Impact {
        /// File path
        file: String,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Entity change impact analysis
    EntityImpact {
        /// Symbol seed (stable ID, file#name, or bare name)
        entity_id: String,

        /// Maximum dependent depth
        #[arg(long, default_value = "10")]
        max_depth: usize,

        /// Impact scope: entity or file
        #[arg(long, default_value = "entity")]
        scope: String,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Dependency cycles in the call graph or file graph
    Cycles {
        /// Cycle level: entity or file
        #[arg(long, default_value = "entity")]
        level: String,

        /// Maximum cycles to report
        #[arg(long, default_value = "100")]
        limit: usize,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Structural and frontend relations of one entity
    Structural {
        /// Symbol seed (stable ID, file#name, or bare name)
        entity_id: String,

        /// Relation family (see API docs for the full list)
        #[arg(long)]
        kind: String,

        /// Direction: out or in
        #[arg(long, default_value = "out")]
        direction: String,

        /// Maximum relations
        #[arg(long, default_value = "200")]
        limit: usize,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Module-level relations of one file
    Module {
        /// File path
        file: String,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Trace one contract node or symbol seed across the contract and
    /// symbol graphs
    Trace {
        /// Contract node ID or symbol seed (stable symbol id, scoped name,
        /// optionally file-qualified)
        node: String,

        /// Traversal depth applied to both graphs
        #[arg(long, default_value = "3")]
        depth: usize,

        /// Comma-separated relation domains for the symbol expansion
        #[arg(long, default_value = "")]
        domains: String,

        /// Include edges pointing outside the project
        #[arg(long, default_value = "false")]
        include_external: bool,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// List contract nodes (routes, DTOs, tables, statements, ...)
    ContractNodes {
        /// Restrict to one node kind; empty lists every kind
        #[arg(long, default_value = "")]
        kind: String,

        /// Pagination offset
        #[arg(long, default_value = "0")]
        offset: usize,

        /// Pagination limit
        #[arg(long, default_value = "500")]
        limit: usize,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// One contract node with its incident edges
    ContractNode {
        /// Contract node ID
        node: String,

        /// Maximum edges per direction
        #[arg(long, default_value = "500")]
        limit: usize,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Forward impact from one contract node
    ContractImpact {
        /// Contract node ID
        node: String,

        /// Maximum traversal depth
        #[arg(long, default_value = "3")]
        depth: usize,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },

    /// Unresolved references recorded by the contract resolver
    ContractUnresolved {
        /// Pagination offset
        #[arg(long, default_value = "0")]
        offset: usize,

        /// Pagination limit
        #[arg(long, default_value = "500")]
        limit: usize,

        /// Project ID
        #[arg(long)]
        project_id: i64,
    },
}
