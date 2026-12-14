//! Tool command definitions.

use clap::Subcommand;

/// Tool commands
#[derive(Subcommand)]
pub enum ToolCommands {
    /// Compress code from file
    Compress {
        /// File path to compress
        #[arg(short, long)]
        file_path: String,

        /// Include entities in compression
        #[arg(long, default_value_t = false)]
        include_entities: bool,

        /// Include groups in compression
        #[arg(long, default_value_t = false)]
        include_groups: bool,
    },

    /// Batch compress multiple files
    BatchCompress {
        /// File paths to compress (multiple --file-path flags)
        #[arg(short, long = "file-path")]
        file_paths: Vec<String>,

        /// Include entities in compression
        #[arg(long, default_value_t = false)]
        include_entities: bool,

        /// Include groups in compression
        #[arg(long, default_value_t = false)]
        include_groups: bool,

        /// Maximum concurrency
        #[arg(long)]
        max_concurrency: Option<usize>,
    },

    /// Diagnose code
    Diagnose {
        /// Code to diagnose
        #[arg(short, long)]
        code: String,

        /// Language
        #[arg(short, long)]
        language: Option<String>,

        /// File name hint
        #[arg(long)]
        file_name: Option<String>,

        /// Include AST in output
        #[arg(long, default_value_t = false)]
        include_ast: bool,
    },

    /// Get symbols from files
    Symbols {
        /// File paths
        #[arg(short, long)]
        paths: Vec<String>,

        /// Project ID
        #[arg(short = 'P', long)]
        project_id: i64,
    },

    /// Find references at a location
    References {
        /// File path
        #[arg(short, long)]
        path: String,

        /// Line number (0-based)
        #[arg(short, long)]
        line: usize,

        /// Column number (optional)
        #[arg(long)]
        column: Option<usize>,

        /// Symbol name (optional, used if file/line/column not provided)
        #[arg(long)]
        symbol: Option<String>,

        /// Number of context lines to show
        #[arg(long)]
        context_lines: Option<usize>,

        /// Include source snippets in output
        #[arg(long)]
        include_snippet: Option<bool>,

        /// Include entity info in output
        #[arg(long)]
        include_entity_info: Option<bool>,

        /// Project ID
        #[arg(short = 'P', long)]
        project_id: i64,
    },

    /// Go to definition
    Definition {
        /// File path
        #[arg(short, long)]
        path: String,

        /// Line number (0-based)
        #[arg(short, long)]
        line: usize,

        /// Column number (optional)
        #[arg(long)]
        column: Option<usize>,

        /// Symbol name (optional, used if file/line/column not provided)
        #[arg(long)]
        symbol: Option<String>,

        /// Include function body in output
        #[arg(long, default_value_t = false)]
        include_body: bool,

        /// Project ID
        #[arg(short = 'P', long)]
        project_id: i64,
    },

    /// Keyword search (BM25-based with raw source snippets)
    KeywordSearch {
        /// Search query
        #[arg(short, long)]
        query: String,

        /// Project ID
        #[arg(short = 'P', long)]
        project_id: i64,

        /// Maximum number of results
        #[arg(short, long, default_value = "10")]
        top_n: usize,

        /// Number of results to skip for pagination
        #[arg(long, default_value = "0")]
        offset: usize,

        /// Term operator combining query terms: or, and
        #[arg(long, default_value = "or")]
        term_operator: String,

        /// Optional index epoch for version-aware filtering (defaults to current)
        #[arg(long)]
        epoch: Option<i64>,
    },

    /// Fold one file into a skeleton
    Fold {
        /// Raw file text
        #[arg(short, long)]
        text: String,

        /// Language hint
        #[arg(short, long)]
        language: Option<String>,

        /// File name hint
        #[arg(long)]
        file_name: Option<String>,

        /// Token budget
        #[arg(long)]
        max_tokens: Option<usize>,

        /// Fold mode
        #[arg(long)]
        mode: Option<String>,
    },

    /// Fold multiple files in one batch
    FoldBatch {
        /// Raw file texts (multiple --items flags)
        #[arg(short, long = "items")]
        items: Vec<String>,

        /// Per-item language hints aligned by index with --items
        #[arg(long)]
        languages: Vec<String>,

        /// Per-item file name hints aligned by index with --items
        #[arg(long)]
        file_names: Vec<String>,

        /// Per-item token budgets aligned by index with --items
        #[arg(long)]
        item_max_tokens: Vec<usize>,

        /// Per-item fold modes aligned by index with --items
        #[arg(long)]
        item_modes: Vec<String>,

        /// Global language default for items without an explicit hint
        #[arg(long)]
        language: Option<String>,

        /// Global token budget default
        #[arg(long)]
        max_tokens: Option<usize>,

        /// Global fold mode default
        #[arg(long)]
        mode: Option<String>,

        /// Maximum concurrency (reserved for forward compatibility)
        #[arg(long)]
        max_concurrency: Option<usize>,
    },
}
