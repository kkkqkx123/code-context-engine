//! AST parser types using tree-sitter.
//!
//! Provides `AstNode` (a portable AST representation) and `AstParser`
//! (a thin wrapper around tree-sitter that converts trees to `AstNode`).

use cce_types::ParseError;
use cce_types::language::Language;
use cce_types::position::Span;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::warn;
use tree_sitter::{Node, Parser as TsParser, Tree};

/// Default cap on AST depth accepted when converting a tree-sitter tree..
///
/// Ordinary sources nest far below this (hundreds of levels at most); only
/// pathological inputs such as multi-thousand `else-if` chains or adversarial
/// nesting reach it. The limit exists to turn a process-aborting stack
/// overflow into a counted truncation, never to shape normal output.
/// Deep-tree regression tests pin both the passthrough below the cap and the
/// truncation accounting above it.
pub const DEFAULT_MAX_AST_DEPTH: usize = 2048;

/// Process-wide count of subtrees skipped by the tree limits.
///
/// Conversion runs on short-lived per-worker parsers, so a global counter is
/// the only aggregation point that survives into stage reporting. Runs record
/// a before/after delta; the absolute value is meaningless across concurrent
/// runs in one process.
static AST_TRUNCATED_SUBTREES: AtomicU64 = AtomicU64::new(0);

/// Total subtrees skipped by the tree limits across all parsers in this process.
pub fn ast_truncated_subtrees() -> u64 {
    AST_TRUNCATED_SUBTREES.load(Ordering::Relaxed)
}

/// Default cap on converted nodes per file.
///
/// Width counterpart of the depth cap: wide inputs carry unbounded node
/// counts with nested owned text per node. Ordinary and pathological-but-
/// indexable inputs stay far below; only synthetic extremes trip it. The
/// limit exists to turn unbounded materialization into a counted
/// truncation, never to shape normal output.
pub const DEFAULT_MAX_AST_NODES: usize = 2_000_000;

/// Portable AST node representation.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct AstNode {
    /// Node kind (e.g. `"function_definition"`, `"class_declaration"`).
    pub kind: String,
    /// Source code text of this node.
    pub text: String,
    /// Byte offsets and line/column positions.
    pub span: Span,
    /// Child nodes.
    pub children: Vec<AstNode>,
}

/// Function signature for resolving a [`Language`] to a tree-sitter
/// `Language`.
pub type LanguageResolverFn = fn(&Language) -> Option<tree_sitter::Language>;

static RESOLVER: OnceLock<LanguageResolverFn> = OnceLock::new();

/// Register the global language resolver.
///
/// Must be called once during init (e.g. in `tree_sitter_init`) before
/// any `AstParser::parse_with_tree` call.
pub fn set_language_resolver(resolver: LanguageResolverFn) {
    let _ = RESOLVER.set(resolver);
}

fn resolve_language(language: &Language) -> Option<tree_sitter::Language> {
    RESOLVER.get().and_then(|f| f(language))
}

/// AST parser using tree-sitter.
pub struct AstParser {
    parser: TsParser,
    /// Custom language resolver (if set, overrides the global resolver).
    custom_resolver: Option<LanguageResolverFn>,
    /// Maximum tree depth accepted before a subtree is skipped and counted.
    max_depth: usize,
    /// Maximum converted nodes per file before subtrees are skipped.
    max_nodes: usize,
    /// Subtrees skipped by this parser instance via the depth cap.
    /// Atomic so the parser stays shareable across worker threads.
    truncated_subtrees: AtomicU64,
}

impl AstParser {
    /// Create a new AST parser.
    pub fn new() -> Self {
        Self {
            parser: TsParser::new(),
            custom_resolver: None,
            max_depth: DEFAULT_MAX_AST_DEPTH,
            max_nodes: DEFAULT_MAX_AST_NODES,
            truncated_subtrees: AtomicU64::new(0),
        }
    }

    /// Create a new AST parser with a custom language resolver.
    ///
    /// This allows using a different language resolution strategy than the
    /// global resolver (e.g., using `tree_sitter_init::get_tree_sitter_language`).
    pub fn with_resolver(resolver: LanguageResolverFn) -> Self {
        Self {
            parser: TsParser::new(),
            custom_resolver: Some(resolver),
            max_depth: DEFAULT_MAX_AST_DEPTH,
            max_nodes: DEFAULT_MAX_AST_NODES,
            truncated_subtrees: AtomicU64::new(0),
        }
    }

    /// Override the accepted tree depth (0 keeps only the root node).
    ///
    /// Normal sources never approach the default; a lower value is a test
    /// and benchmark knob to exercise the truncation path without
    /// multi-thousand-level inputs.
    pub fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    /// Replace the accepted tree depth on a live parser.
    ///
    /// Same effect as [`AstParser::with_max_depth`] without rebuilding the
    /// parser, so configuration applied after construction keeps the
    /// installed language resolver.
    pub fn set_max_depth(&mut self, max_depth: usize) {
        self.max_depth = max_depth;
    }

    /// Override the accepted converted-node count (0 truncates everything
    /// past the root node).
    ///
    /// Width counterpart of [`AstParser::with_max_depth`]: bounds total
    /// materialization per file instead of nesting depth.
    pub fn with_max_nodes(mut self, max_nodes: usize) -> Self {
        self.max_nodes = max_nodes;
        self
    }

    /// Replace the accepted converted-node count on a live parser.
    ///
    /// Same effect as [`AstParser::with_max_nodes`] without rebuilding the
    /// parser, so configuration applied after construction keeps the
    /// installed language resolver.
    pub fn set_max_nodes(&mut self, max_nodes: usize) {
        self.max_nodes = max_nodes;
    }

    /// Subtrees skipped by this parser instance via the depth cap.
    pub fn truncated_subtrees(&self) -> u64 {
        self.truncated_subtrees.load(Ordering::Relaxed)
    }

    /// Drain this parser's truncation count (reporting consumes the delta).
    pub fn take_truncated_subtrees(&self) -> u64 {
        self.truncated_subtrees.swap(0, Ordering::Relaxed)
    }

    /// Parse source code and return both the tree-sitter [`Tree`] and an
    /// [`AstNode`] root.
    pub fn parse_with_tree(
        &mut self,
        content: &str,
        language: &Language,
    ) -> Result<(Tree, AstNode), ParseError> {
        let tree = self.parse_tree_only(content, language)?;
        let ast_node = self.convert_node(tree.root_node(), content);
        Ok((tree, ast_node))
    }

    /// Parse without converting the tree into owned `AstNode` values.
    ///
    /// Callers that only run tree-sitter queries on the tree skip the
    /// full subtree-text materialization `convert_node` performs.
    pub fn parse_tree_only(
        &mut self,
        content: &str,
        language: &Language,
    ) -> Result<Tree, ParseError> {
        // Use custom resolver if set, otherwise fall back to global resolver
        let ts_language = if let Some(resolver) = self.custom_resolver {
            resolver(language)
        } else {
            resolve_language(language)
        }
        .ok_or_else(|| {
            warn!(language = ?language, "Tree-sitter language not found in registry");
            ParseError::ast_parsing(format!(
                "Tree-sitter language not available for {}",
                language
            ))
        })?;

        self.parser
            .set_language(&ts_language)
            .map_err(|e| ParseError::ast_parsing(format!("Failed to set language: {}", e)))?;

        self.parser
            .parse(content, None)
            .ok_or_else(|| ParseError::ast_parsing("Parsing failed".to_string()))
    }

    /// Check if a language is supported for AST parsing.
    ///
    /// Single source of truth lives on [`Language::is_supported_for_ast`];
    /// this wrapper exists so diagnostic tooling shares the pipeline gate
    /// instead of maintaining a second list that drifts (frontend and
    /// plugin languages parse through the embedded/plugin paths).
    pub fn is_supported(language: &Language) -> bool {
        language.is_supported_for_ast()
    }

    fn convert_node(&self, root: Node, source: &str) -> AstNode {
        // Iterative post-order traversal with an explicit worklist, so stack
        // consumption stays flat no matter how deep the tree nests. The
        // previous recursive form spent one frame per tree level plus a chain
        // of iterator-adapter frames per level, which turned ordinary
        // long `else-if` / call / boolean chains (thousands of levels,
        // nearly no bracket nesting) into worker stack overflows and
        // process-level aborts. Each worklist frame owns its children's
        // results; children are visited with plain index loops instead of
        // combinator chains so no per-level adapter frames remain.
        struct Frame<'a> {
            node: Node<'a>,
            depth: usize,
            next_child: usize,
            child_count: usize,
            kind: String,
            text: String,
            span: Span,
            children: Vec<AstNode>,
        }
        fn node_text(node: &Node, source: &str, kind: &str) -> String {
            match node.utf8_text(source.as_bytes()) {
                Ok(text) => text.to_string(),
                Err(error) => {
                    warn!(
                        kind = %kind,
                        start_byte = node.start_byte(),
                        end_byte = node.end_byte(),
                        error = %error,
                        "AST node text is not valid UTF-8; storing empty text for this node"
                    );
                    String::new()
                }
            }
        }
        fn node_span(node: &Node) -> Span {
            let start_pos = node.start_position();
            let end_pos = node.end_position();
            Span::new(
                node.start_byte(),
                node.end_byte(),
                start_pos.row,
                start_pos.column,
                end_pos.row,
                end_pos.column,
            )
        }
        let kind = root.kind().to_string();
        let text = node_text(&root, source, &kind);
        let span = node_span(&root);
        let mut stack = vec![Frame {
            node: root,
            depth: 0,
            next_child: 0,
            child_count: root.child_count(),
            kind,
            text,
            span,
            children: Vec::new(),
        }];
        // The root frame never leaves the stack without yielding the result.
        let mut finished_root: Option<AstNode> = None;
        // Nodes materialized so far, including the root: bounds total
        // per-file memory no matter how wide the tree is.
        let mut converted_nodes = 1usize;
        while !stack.is_empty() {
            // Descend to the next unvisited child, if any. The worklist
            // borrow ends before any push/pop so the stack itself can be
            // mutated; `Node` is a plain copy of the tree pointer, so the
            // child outlives the borrow.
            let descent = {
                let frame = match stack.last_mut() {
                    Some(frame) => frame,
                    None => break,
                };
                if frame.next_child >= frame.child_count {
                    None
                } else {
                    let index = frame.next_child;
                    frame.next_child += 1;
                    Some((frame.node, index, frame.depth))
                }
            };
            if let Some((parent, index, depth)) = descent {
                let Some(child) = parent.child(index as u32) else {
                    continue;
                };
                if depth + 1 > self.max_depth {
                    self.truncated_subtrees.fetch_add(1, Ordering::Relaxed);
                    AST_TRUNCATED_SUBTREES.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                if converted_nodes >= self.max_nodes {
                    self.truncated_subtrees.fetch_add(1, Ordering::Relaxed);
                    AST_TRUNCATED_SUBTREES.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                converted_nodes += 1;
                let kind = child.kind().to_string();
                let text = node_text(&child, source, &kind);
                let span = node_span(&child);
                let child_count = child.child_count();
                stack.push(Frame {
                    node: child,
                    depth: depth + 1,
                    next_child: 0,
                    child_count,
                    kind,
                    text,
                    span,
                    children: Vec::new(),
                });
                continue;
            }
            let Some(frame) = stack.pop() else { break };
            let node = AstNode {
                kind: frame.kind,
                text: frame.text,
                span: frame.span,
                children: frame.children,
            };
            if let Some(parent) = stack.last_mut() {
                parent.children.push(node);
            } else {
                finished_root = Some(node);
            }
        }
        finished_root.unwrap_or_default()
    }
}

impl Default for AstParser {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::language::Language;

    #[test]
    fn test_ast_node_default() {
        let node = AstNode::default();
        assert!(node.kind.is_empty());
        assert!(node.children.is_empty());
    }

    #[test]
    fn test_is_supported() {
        assert!(AstParser::is_supported(&Language::C));
        assert!(AstParser::is_supported(&Language::Python));
        assert!(AstParser::is_supported(&Language::Rust));
        assert!(!AstParser::is_supported(&Language::Unknown));
    }

    fn test_resolver(language: &Language) -> Option<tree_sitter::Language> {
        match language {
            Language::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
            Language::Python => Some(tree_sitter_python::LANGUAGE.into()),
            _ => None,
        }
    }

    /// Parse Rust source with an isolated per-parser resolver.
    ///
    /// Uses `with_resolver` on purpose: the global resolver is process-wide
    /// shared state, and touching it here would poison other tests in this
    /// binary that need the JavaScript/TypeScript grammars.
    fn parse_rust(code: &str, max_depth: Option<usize>) -> (AstNode, u64) {
        let mut parser = match max_depth {
            Some(limit) => AstParser::with_resolver(test_resolver).with_max_depth(limit),
            None => AstParser::with_resolver(test_resolver),
        };
        let (_tree, root) = parser
            .parse_with_tree(code, &Language::Rust)
            .expect("test source must parse");
        let truncated = parser.truncated_subtrees();
        (root, truncated)
    }

    fn count_kind(node: &AstNode, kind: &str) -> usize {
        let mut stack = vec![node];
        let mut count = 0;
        while let Some(current) = stack.pop() {
            if current.kind == kind {
                count += 1;
            }
            stack.extend(current.children.iter());
        }
        count
    }

    #[test]
    fn test_shallow_tree_identical_under_any_limit() {
        let code = "fn foo() { bar(); }";
        let (full, full_truncated) = parse_rust(code, None);
        let (limited, limited_truncated) = parse_rust(code, Some(8));
        assert_eq!(full_truncated, 0);
        assert_eq!(limited_truncated, 0);
        assert_eq!(full.kind, limited.kind);
        assert_eq!(full.children.len(), limited.children.len());
        assert_eq!(count_kind(&full, "call_expression"), 1);
        assert_eq!(
            count_kind(&full, "call_expression"),
            count_kind(&limited, "call_expression")
        );
    }

    #[test]
    fn test_deep_else_if_chain_converts_without_overflow() {
        // Shape of the rustc regression input: thousands of `else if` levels
        // with almost no bracket nesting. The old recursive converter aborted
        // the worker on this shape; the worklist must survive it.
        let mut code = String::from("fn f(x: i32) -> i32 { if x == 0 { 0 }");
        for i in 1..3000 {
            code.push_str(&format!(" else if x == {i} {{ {i} }}"));
        }
        code.push_str(" else { -1 } }");
        let before = ast_truncated_subtrees();
        let (root, truncated) = parse_rust(&code, None);
        assert_eq!(root.kind, "source_file");
        // The chain is deeper than the default cap, so part of it is skipped
        // and counted instead of aborting the process.
        assert!(truncated > 0, "deep chain must hit the depth cap");
        assert!(ast_truncated_subtrees() > before);
        // A raised cap converts the whole chain with no truncation.
        let (full, full_truncated) = parse_rust(&code, Some(100_000));
        assert_eq!(full_truncated, 0);
        assert_eq!(count_kind(&full, "if_expression"), 3000);
    }

    #[test]
    fn test_wide_file_converts_without_overflow() {
        // Flat and wide: thousands of sequential statements at depth 3.
        // The depth cap never engages here; only the node cap bounds
        // materialization.
        let mut code = String::from("fn f() {\n");
        for i in 0..3000 {
            code.push_str(&format!("let v{i} = {i};\n"));
        }
        code.push('}');
        // Default node cap leaves ordinary wide inputs untouched.
        let (full, full_truncated) = parse_rust(&code, None);
        assert_eq!(full_truncated, 0);
        assert_eq!(full.kind, "source_file");
        // A tight node cap routes over-limit subtrees into the counted
        // truncation path instead of materializing everything.
        let mut parser = AstParser::with_resolver(test_resolver).with_max_nodes(1000);
        let (_tree, limited) = parser
            .parse_with_tree(&code, &Language::Rust)
            .expect("test source must parse");
        assert!(parser.truncated_subtrees() > 0);
        assert_eq!(limited.kind, "source_file");
    }

    #[test]
    fn test_deep_nested_calls_truncate_and_count() {
        let depth = 3000;
        let code = format!(
            "fn f() {{ f({}0{}); }}",
            "f(".repeat(depth),
            ")".repeat(depth)
        );
        let (root, truncated) = parse_rust(&code, Some(64));
        assert_eq!(root.kind, "source_file");
        assert!(truncated > 0, "levels past the cap must be counted");
        let parser_truncated = {
            let mut parser = AstParser::with_resolver(test_resolver).with_max_depth(64);
            let _ = parser
                .parse_with_tree(&code, &Language::Rust)
                .expect("test source must parse");
            assert!(parser.truncated_subtrees() > 0);
            parser.take_truncated_subtrees()
        };
        assert!(parser_truncated > 0);
        // Draining resets the per-parser count while the global keeps growing.
        let mut drain_parser = AstParser::with_resolver(test_resolver).with_max_depth(64);
        let _ = drain_parser
            .parse_with_tree(&code, &Language::Rust)
            .expect("test source must parse");
        assert!(drain_parser.take_truncated_subtrees() > 0);
        assert_eq!(drain_parser.truncated_subtrees(), 0);
    }
}
