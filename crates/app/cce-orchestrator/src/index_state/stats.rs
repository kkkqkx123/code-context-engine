//! Update statistics for hot update operations.

use std::collections::HashMap;

use super::ModuleType;
/// Update statistics for hot update operations
#[derive(Debug, Clone, Default)]
pub struct UpdateStats {
    /// Total number of files to update
    pub total_files: usize,
    /// Number of fully updated files
    pub fully_updated: usize,
    /// Number of files with failures
    pub has_failures: usize,
    /// Module-specific success counts
    pub module_success: HashMap<ModuleType, usize>,
}

impl UpdateStats {
    /// Get success count for a specific module
    pub fn get_module_success(&self, module: ModuleType) -> usize {
        *self.module_success.get(&module).unwrap_or(&0)
    }

    /// Increment success count for a specific module
    pub fn increment_module_success(&mut self, module: ModuleType) {
        *self.module_success.entry(module).or_insert(0) += 1;
    }
}
