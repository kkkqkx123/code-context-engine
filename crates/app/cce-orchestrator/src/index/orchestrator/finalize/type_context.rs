//! Per-file type context installation.
//!
//! Installation is followed by fixpoint cross-file propagation for the
//! file, so variable bindings derived from other files' return types
//! are resident before relation matching starts instead of depending
//! on lazy per-argument fallbacks in the resolver.

pub(crate) fn install_type_context(
    file: &cce_types::ParsedFile,
    symbols: &cce_codegraph::symbol_table::ProjectSymbolTable,
    persisted_index: Option<cce_codegraph::symbol_table::TypeMemberIndex>,
    persisted_ctx: Option<cce_codegraph::type_inference::TypeInferenceContext>,
) {
    let module_path = symbols.module_path_for(file);
    let package_name = symbols.package_name_for(file);
    // The registration pass already persisted the module's type index;
    // reuse it instead of rebuilding the same index for this file.
    let type_index = match persisted_index {
        Some(index) => index,
        None => cce_codegraph::index::build_file_type_index(file, &module_path, &package_name),
    };
    // The registration pass also persisted its inferred context: install
    // that instead of running the two-pass inference a second time. The
    // intra-file fixpoint propagation still runs below, so cross-file
    // refinements from later write-back rounds are not lost.
    let type_ctx = persisted_ctx
        .unwrap_or_else(|| cce_codegraph::index::infer_file_type_context(file, &type_index));
    symbols.set_type_inference_context(&file.path, type_ctx);
    symbols.propagate_cross_file_variables_for_file(file);
}
