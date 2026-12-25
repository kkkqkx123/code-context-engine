//! API handlers
//!
//! This module provides HTTP handlers for all API endpoints.
//! SharedContext and router are defined in the parent module (state.rs, router.rs).
//!
//! ## Module Structure
//!
//! - `entity/` - Entity queries (immediate return, read-only)
//! - `graph` - Graph traversal over the relation snapshot (read-only)
//! - `index/` - Index operations (long-running, resource-intensive)
//! - `project/` - Project management (configuration management)
//! - `tools/` - Tool APIs for programming tasks (compression, diagnosis, symbol lookup)
//! - `metrics` - Metrics export (Prometheus, JSON)
//! - `search` - Search queries (immediate return, read-only)
//! - `storage` - Storage management (data lifecycle management)
//! - `summary` - File summary generation
//! - `watch` - Hot reload (background task management)

#[cfg(feature = "admission")]
pub mod admission;
pub mod config;
pub mod entity;
pub mod entity_search;
pub mod graph;
pub mod health;
pub mod index;
#[cfg(feature = "admission")]
pub mod ingest;
pub mod logs;
pub mod metrics;
pub mod project;
pub mod qdrant_admin;
pub mod retry_queue;
pub mod search;
pub mod storage;
pub mod summary;
pub mod tools;
pub mod watch;
pub mod wiki;
