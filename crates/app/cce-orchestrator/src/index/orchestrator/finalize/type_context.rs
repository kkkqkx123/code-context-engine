//! Per-file type context installation.

pub(crate) fn install_type_context(
    file: &cce_types::ParsedFile,
    symbols: &cce_codegraph::symbol_table::ProjectSymbolTable,
) {
    let module_path = cce_codegraph::index::file_module_path(file, &symbols.root_path);
    let package_name = cce_codegraph::index::project_package_name(&symbols.root_path);
    let type_index = cce_codegraph::index::build_file_type_index(file, &module_path, &package_name);
    let type_ctx = cce_codegraph::index::infer_file_type_context(file, &type_index);
    symbols.set_type_inference_context(&file.path, type_ctx);
}
