//! Centralized metadata key constants
//!
//! All entity producers (parsers, extractors, processors) and consumers
//! (templates, relationship processors) must reference these constants
//! instead of raw string literals to ensure consistency.

pub const AUTO_TRAITS: &str = "auto_traits";

pub const IMPL_SOURCE: &str = "impl_source";

pub const ANNOTATIONS: &str = "annotations";

/// Conditional-compilation predicates (`#[cfg(...)]` / `#[cfg_attr(...)]`) that
/// gate an entity. Stored separately from the general `annotations` bag so the
/// stable symbol identity can fold the compilation condition that selects this
/// definition among mutually-exclusive `cfg` variants.
pub const CFG_PREDICATE: &str = "cfg_predicate";

/// Zero-based source-order index among siblings that share the same resolved
/// scoped name and kind. The stable symbol key does not hash the signature, so
/// both rebound names (a test function defining `class Module` twice) and true
/// overloads (same name, distinct signatures) need the ordinal to stay
/// addressable on the stable symbol key. Absent for entities without such
/// duplicates.
pub const DUPLICATE_SIBLING_ORDINAL: &str = "duplicate_sibling_ordinal";

pub const INHERENT_IMPL_COUNT: &str = "inherent_impl_count";

pub const CALL_PATHS: &str = "call_paths";

/// Same-file resolved call targets (subset of [`CALL_PATHS`]).
///
/// Populated by the grouper via `LocalCallResolver`: every name listed here
/// resolved to an internal entity in the same file, so it is by definition
/// distinctive even when its spelling collides with stdlib/boilerplate.
/// Call pruning keeps resolved names unconditionally, mirroring the relation
/// layer where resolution runs before stdlib filtering. Cross-file
/// resolution happens later in the codegraph index builder and is not
/// visible here; that gap is conservative (keeps pruning name-based).
pub const RESOLVED_CALLS: &str = "resolved_calls";

pub const TYPE_BOUNDS: &str = "type_bounds";

pub const BASE_CLASSES: &str = "base_classes";

pub const PARAM_DEFAULTS: &str = "param_defaults";

/// Marks an entity downgraded from a property-descriptor function key.
/// Present only on accessors proven (directly or via a one-hop variable)
/// to sit inside a `defineProperty`/`defineProperties` descriptor argument.
/// Call resolution consults the entity kind, not this flag; the flag keeps
/// the provenance auditable for review tooling.
pub const DESCRIPTOR_ACCESSOR: &str = "descriptor_accessor";

/// Accessor role within its descriptor (`get`, `set`, or the literal key
/// for value-style fields). Recorded alongside [`DESCRIPTOR_ACCESSOR`].
pub const ACCESSOR_ROLE: &str = "accessor_role";

pub const IMPL_SOURCE_INHERENT: &str = "inherent";

/// Byte offsets of the entity's AST `body` field node, when the grammar
/// exposes one and it lies inside the entity span. The index-enrichment
/// body slicing uses these as the authoritative body range, falling back
/// to line-based heuristics for shapes without a body field.
pub const BODY_START_BYTE: &str = "body_start_byte";

pub const BODY_END_BYTE: &str = "body_end_byte";
