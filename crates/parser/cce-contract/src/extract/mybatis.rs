//! MyBatis mapper XML extraction.
//!
//! Statement bodies are scanned for table references with identifier quotes
//! stripped, so MySQL backticks, ANSI double quotes and SQL Server brackets all
//! resolve to the same table node.

use std::sync::LazyLock;

use cce_types::Confidence;
use regex::Regex;

use crate::facts::{
    FactBatch, FactKind, FactPayload, MapperFact, SemanticFact, SqlStatementFact, TableRefFact,
};
use crate::util::{LineIndex, split_generics, strip_identifier_quotes};

static NAMESPACE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<mapper\s+[^>]*namespace\s*=\s*"([^"]+)""#)
        .expect("mapper namespace pattern is valid")
});

static STATEMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?is)<(select|insert|update|delete)\s+([^>]*)>(.*?)</(?:select|insert|update|delete)\s*>",
    )
    .expect("statement pattern is valid")
});

static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"([A-Za-z_][A-Za-z0-9_]*)\s*=\s*"([^"]*)""#).expect("attribute pattern is valid")
});

static INCLUDE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<include\s+[^>]*refid\s*=\s*"([^"]+)""#).expect("include pattern is valid")
});

static SQL_FRAGMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<sql\s+[^>]*id\s*=\s*"([^"]+)""#).expect("sql fragment pattern is valid")
});

static RESULT_MAP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<resultMap\s+([^>]*)>").expect("result map pattern is valid")
});

static TABLE_REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(from|join|into|update)\s+((?:[`"\[\]\w]+\.)*[`"\[\]\w]+)"#)
        .expect("table reference pattern is valid")
});

/// Extract mapper, statement and table-reference facts from one MyBatis XML.
pub fn extract(source: &str, file: &str, batch: &mut FactBatch) {
    let Some(namespace) = NAMESPACE
        .captures(source)
        .and_then(|captures| captures.get(1))
        .map(|m| m.as_str().to_string())
    else {
        return;
    };
    let index = LineIndex::new(source);
    let mut result_map_types = Vec::new();
    for captures in RESULT_MAP.captures_iter(source) {
        if let Some(attrs) = captures.get(1) {
            for attribute in ATTRIBUTE.captures_iter(attrs.as_str()) {
                if attribute.get(1).map(|m| m.as_str()) == Some("type") {
                    if let Some(raw) = attribute.get(2) {
                        let (base, _) = split_generics(raw.as_str());
                        if !base.is_empty() {
                            result_map_types.push(base);
                        }
                    }
                }
            }
        }
    }
    let fragments: Vec<String> = SQL_FRAGMENT
        .captures_iter(source)
        .filter_map(|captures| captures.get(1).map(|m| m.as_str().to_string()))
        .collect();
    let mapper_fact = MapperFact {
        namespace: namespace.clone(),
        result_map_types: dedup(result_map_types),
        sql_fragments: fragments,
    };
    batch.push(SemanticFact::new(
        format!("mapper:{namespace}"),
        FactKind::Mapper,
        file,
        index.span(0, source.len()),
        Confidence::Extracted,
        FactPayload::Mapper(mapper_fact),
    ));

    for captures in STATEMENT.captures_iter(source) {
        let Some(whole) = captures.get(0) else {
            continue;
        };
        let Some(operation_match) = captures.get(1) else {
            continue;
        };
        let Some(attrs_match) = captures.get(2) else {
            continue;
        };
        let Some(body_match) = captures.get(3) else {
            continue;
        };
        let operation = operation_match.as_str().to_ascii_lowercase();
        let mut id = String::new();
        let mut parameter_type = None;
        let mut result_type = None;
        let mut result_map = None;
        for attribute in ATTRIBUTE.captures_iter(attrs_match.as_str()) {
            let Some(key) = attribute.get(1).map(|m| m.as_str()) else {
                continue;
            };
            let Some(value) = attribute.get(2).map(|m| m.as_str()) else {
                continue;
            };
            match key {
                "id" => id = value.to_string(),
                "parameterType" => parameter_type = Some(value.to_string()),
                "resultType" => result_type = Some(value.to_string()),
                "resultMap" => result_map = Some(value.to_string()),
                _ => {}
            }
        }
        if id.is_empty() {
            continue;
        }
        let include_refs: Vec<String> = INCLUDE
            .captures_iter(body_match.as_str())
            .filter_map(|include| include.get(1).map(|m| m.as_str().to_string()))
            .collect();
        let statement_id = format!("{namespace}.{id}");
        batch.push(SemanticFact::new(
            format!("stmt:{statement_id}"),
            FactKind::SqlStatement,
            file,
            index.span(whole.start(), whole.end()),
            Confidence::Extracted,
            FactPayload::SqlStatement(SqlStatementFact {
                namespace: namespace.clone(),
                id: id.clone(),
                operation: operation.clone(),
                parameter_type,
                result_type,
                result_map,
                include_refs: dedup(include_refs),
            }),
        ));

        let body = body_match.as_str();
        let locked = body.to_ascii_lowercase().contains("for update");
        let mut emitted: Vec<(String, String)> = Vec::new();
        for reference in TABLE_REF.captures_iter(body) {
            let Some(keyword) = reference.get(1).map(|m| m.as_str().to_ascii_lowercase()) else {
                continue;
            };
            let Some(raw_table) = reference.get(2).map(|m| m.as_str()) else {
                continue;
            };
            let qualified = strip_qualified(raw_table);
            let Some(table) = last_segment(&qualified) else {
                continue;
            };
            if is_noise_table(&table) {
                continue;
            }
            let access = classify_access(&operation, &keyword, locked);
            if !emitted
                .iter()
                .any(|(name, kind)| name == &table && kind == access)
            {
                emitted.push((table.clone(), access.to_string()));
                batch.push(SemanticFact::new(
                    format!("tref:{statement_id}:{table}:{access}"),
                    FactKind::TableRef,
                    file,
                    index.span(whole.start(), whole.end()),
                    Confidence::Extracted,
                    FactPayload::TableRef(TableRefFact {
                        namespace: namespace.clone(),
                        statement_id: statement_id.clone(),
                        table,
                        qualified_table: Some(qualified),
                        access: access.to_string(),
                    }),
                ));
            }
        }
    }
}

fn classify_access(operation: &str, keyword: &str, locked: bool) -> &'static str {
    match operation {
        "select" => {
            if locked && keyword != "join" {
                "lock"
            } else {
                "read"
            }
        }
        "insert" => "write",
        "update" => {
            if keyword == "update" {
                "write"
            } else {
                "read"
            }
        }
        "delete" => {
            if keyword == "from" {
                "write"
            } else {
                "read"
            }
        }
        _ => "read",
    }
}

fn strip_qualified(raw: &str) -> String {
    raw.trim()
        .split('.')
        .map(strip_identifier_quotes)
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join(".")
}

fn last_segment(qualified: &str) -> Option<String> {
    let segment = qualified.rsplit('.').next()?.trim();
    if segment.is_empty() {
        return None;
    }
    Some(segment.to_ascii_lowercase())
}

fn is_noise_table(table: &str) -> bool {
    matches!(
        table,
        "select" | "dual" | "values" | "set" | "where" | "table" | "only"
    ) || table.starts_with('(')
}

fn dedup(values: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for value in values {
        if seen.insert(value.clone()) {
            out.push(value);
        }
    }
    out
}
