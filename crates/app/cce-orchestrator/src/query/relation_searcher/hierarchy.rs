//! Inheritance and module relations.

use cce_types::{EntityId, ResolvedRelation};

use crate::query::relation_searcher::RelationSearcher;

// ========== Inheritance Queries ==========

impl RelationSearcher {
    /// Get base classes (classes this class extends)
    pub fn get_base_classes(&self, class_id: EntityId) -> Vec<EntityId> {
        self.query.get_base_classes(class_id)
    }

    /// Get derived classes (classes that extend this class)
    pub fn get_derived_classes(&self, class_id: EntityId) -> Vec<EntityId> {
        self.query.get_derived_classes(class_id)
    }

    /// Get implemented interfaces
    pub fn get_implemented_interfaces(&self, class_id: EntityId) -> Vec<EntityId> {
        self.query.get_implemented_interfaces(class_id)
    }

    /// Get implementing classes (classes that implement this interface)
    pub fn get_implementing_classes(&self, interface_id: EntityId) -> Vec<EntityId> {
        self.query.get_implementing_classes(interface_id)
    }

    /// Get inheritance hierarchy (all ancestors), each with its hop distance.
    pub fn get_inheritance_hierarchy(
        &self,
        class_id: EntityId,
        max_depth: usize,
    ) -> Vec<(EntityId, usize)> {
        self.query.get_inheritance_hierarchy(class_id, max_depth)
    }

    /// Get all derived classes (transitive closure), each with its hop distance.
    pub fn get_all_derived_classes(
        &self,
        class_id: EntityId,
        max_depth: usize,
    ) -> Vec<(EntityId, usize)> {
        self.query.get_all_derived_classes(class_id, max_depth)
    }

    // ========== Module Relations ==========

    /// Get module relations (imports, exports, callers) for a file.
    pub fn get_module_relations(&self, file_path: &str) -> ModuleRelations {
        ModuleRelations {
            imports: self.query.get_file_imports(file_path),
            exports: self.query.get_file_exports(file_path),
            callers: self.query.get_file_callers_of_file(file_path),
        }
    }

    /// Get file-level import relations for a file.
    pub fn get_file_imports(&self, file_path: &str) -> Vec<ResolvedRelation> {
        self.query.get_file_imports(file_path)
    }

    /// Get file-level callers of an entity.
    pub fn get_file_callers(&self, callee_id: EntityId) -> Vec<String> {
        self.query.get_file_callers_of(callee_id)
    }

    /// Get exports for a file.
    pub fn get_file_exports(&self, file_path: &str) -> Vec<EntityId> {
        self.query.get_file_exports(file_path)
    }

    // ========== Inheritance Tree ==========

    /// Get complete inheritance tree (ancestors + descendants).
    pub fn get_inheritance_tree(&self, class_id: EntityId, max_depth: usize) -> InheritanceTree {
        InheritanceTree {
            ancestors: self.query.get_inheritance_hierarchy(class_id, max_depth),
            descendants: self.query.get_all_derived_classes(class_id, max_depth),
        }
    }

    /// Default traversal depth for inheritance closures.
    pub const INHERITANCE_MAX_DEPTH: usize = 10;

    /// Get interface implementation hierarchy.
    pub fn get_interface_hierarchy(&self, interface_id: EntityId) -> InterfaceHierarchy {
        InterfaceHierarchy {
            interface_id,
            implementors: self.query.get_implementing_classes(interface_id),
        }
    }
}

/// Module-level relations aggregated for a file.

pub struct ModuleRelations {
    pub imports: Vec<ResolvedRelation>,
    pub exports: Vec<EntityId>,
    pub callers: Vec<String>,
}

/// Inheritance tree with ancestors and descendants, each tagged with its hop
/// distance from the queried class.
pub struct InheritanceTree {
    pub ancestors: Vec<(EntityId, usize)>,
    pub descendants: Vec<(EntityId, usize)>,
}

/// Interface hierarchy with implementors.
pub struct InterfaceHierarchy {
    pub interface_id: EntityId,
    pub implementors: Vec<EntityId>,
}
