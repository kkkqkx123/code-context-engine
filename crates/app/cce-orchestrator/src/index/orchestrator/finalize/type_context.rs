//! Per-file type context installation.
//!
//! Installation is followed by fixpoint cross-file propagation for the
//! file, so variable bindings derived from other files' return types
//! are resident before relation matching starts instead of depending
//! on lazy per-argument fallbacks in the resolver.

pub(crate) fn install_type_context(
    file: &cce_types::ParsedFile,
    symbols: &cce_codegraph::symbol_table::ProjectSymbolTable,
) {
    let module_path = symbols.module_path_for(file);
    let package_name = symbols.package_name_for(file);
    let type_index = cce_codegraph::index::build_file_type_index(file, &module_path, &package_name);
    let type_ctx = cce_codegraph::index::infer_file_type_context(file, &type_index);
    symbols.set_type_inference_context(&file.path, type_ctx);
    symbols.propagate_cross_file_variables_for_file(file);
}
