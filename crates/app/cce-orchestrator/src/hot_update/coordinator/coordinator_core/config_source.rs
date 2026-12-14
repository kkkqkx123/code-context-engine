//! Project config source port.

/// Project configuration source for hot-update config reloads.
///
/// The coordinator only needs registry reads; the concrete registry lives
/// in the server layer and is injected behind this port.
#[async_trait::async_trait]
pub trait ProjectConfigSource: Send + Sync + 'static {
    async fn get_or_load(
        &self,
        project_id: i64,
    ) -> std::result::Result<
        cce_config::project_registry::ProjectEntry,
        cce_config::project_registry::RegistryError,
    >;
}
