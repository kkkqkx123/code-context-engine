//! Entity hierarchy tree.

use super::*;

use cce_types::entity::EntityKind;

use crate::aggregator::EntityNlDocument;

impl MarkdownFormatter {
    pub(crate) fn build_entity_tree(&self, entities: &[EntityNlDocument]) -> Vec<EntityNode> {
        // Final dedup pass: keep at most one InherentImpl/TraitImpl per (kind, name) pair globally
        let filtered_entities = {
            use std::collections::HashSet;
            let mut seen: HashSet<(EntityKind, String)> = HashSet::new();
            let mut result = Vec::new();

            for entity in entities {
                match entity.kind {
                    EntityKind::InherentImpl | EntityKind::TraitImpl => {
                        let key = (entity.kind, entity.name.clone());
                        if !seen.contains(&key) {
                            result.push(entity.clone());
                            seen.insert(key);
                        }
                        // Skip duplicate (kind, name) pair
                    }
                    _ => {
                        // All non-containers and other containers: always add
                        result.push(entity.clone());
                    }
                }
            }
            result
        };

        // Separate container entities from others
        let mut containers: Vec<(usize, &EntityNlDocument)> = Vec::new();
        let mut others: Vec<&EntityNlDocument> = Vec::new();

        for entity in &filtered_entities {
            if self.is_container_kind(entity.kind) {
                containers.push((entity.span.start_position.row, entity));
            } else {
                others.push(entity);
            }
        }

        // Sort containers by position
        containers.sort_by_key(|(row, _)| *row);

        // Assign each non-container to its containing parent
        let mut tree: Vec<EntityNode> = containers
            .into_iter()
            .map(|(_, entity)| EntityNode {
                entity: entity.clone(),
                children: Vec::new(),
                is_container: true,
            })
            .collect();

        for other in others {
            let parent = tree.iter_mut().rev().find(|node| {
                let ps = node.entity.span.start_position.row;
                let pe = node.entity.span.end_position.row;
                let cs = other.span.start_position.row;
                let ce = other.span.end_position.row;
                // Only parenthesize if child is strictly within parent's span
                // (exclude exact same span - that would be self-containment)
                cs >= ps && ce <= pe && !(cs == ps && ce == pe)
            });

            if let Some(parent_node) = parent {
                parent_node.children.push(EntityNode {
                    entity: other.clone(),
                    children: Vec::new(),
                    is_container: false,
                });
            } else {
                // Top-level non-container entity
                tree.push(EntityNode {
                    entity: other.clone(),
                    children: Vec::new(),
                    is_container: false,
                });
            }
        }

        // Merge adjacent constants within each node's children list
        for node in &mut tree {
            node.children = self.merge_adjacent_constants(&node.children);
        }

        // Also merge adjacent constants at the top level
        self.merge_adjacent_constants(&tree)
    }

    /// Merge adjacent constant nodes into aggregate entries
    ///
    /// Multiple consecutive Constant entities at the same level are merged into a single node:
    /// "Constants: INCOMPLETE, RUNNING, COMPLETE (in line 125-127)"
    pub(crate) fn merge_adjacent_constants(&self, nodes: &[EntityNode]) -> Vec<EntityNode> {
        if nodes.is_empty() {
            return Vec::new();
        }

        let mut result = Vec::new();
        let mut i = 0;

        while i < nodes.len() {
            if nodes[i].entity.kind == EntityKind::Constant {
                // Collect consecutive constants
                let mut consts = Vec::new();
                let mut j = i;
                while j < nodes.len() && nodes[j].entity.kind == EntityKind::Constant {
                    consts.push(&nodes[j].entity);
                    j += 1;
                }

                if consts.len() >= 2 {
                    // Merge into a single aggregate node
                    let merged = self.create_merged_constant_node(&consts);
                    result.push(merged);
                } else {
                    // Single constant, keep as-is
                    result.push(nodes[i].clone());
                }

                i = j;
            } else {
                result.push(nodes[i].clone());
                i += 1;
            }
        }

        result
    }

    /// Create a merged entity node from multiple adjacent constants
    pub(crate) fn create_merged_constant_node(
        &self,
        constants: &[&EntityNlDocument],
    ) -> EntityNode {
        let names: Vec<&str> = constants.iter().map(|c| c.name.as_str()).collect();
        let first_span = constants[0].span;
        let last_span = constants[constants.len() - 1].span;

        let merged_span = cce_types::Span {
            start_byte: first_span.start_byte,
            end_byte: last_span.end_byte,
            start_position: first_span.start_position,
            end_position: last_span.end_position,
        };

        EntityNode {
            entity: EntityNlDocument::new(
                names.join(", "),
                EntityKind::Constant,
                Vec::new(),
                String::new(),
                merged_span,
                constants[0].group_type,
            ),
            children: Vec::new(),
            is_container: false,
        }
    }
}
