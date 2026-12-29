use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{PaneError, PaneResult};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RedisKeyType {
    String,
    Hash,
    List,
    Set,
    ZSet,
    Stream,
    Unknown(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisKeySummary {
    pub key: String,
    pub key_type: RedisKeyType,
    pub ttl_seconds: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisScanPage {
    pub db: u32,
    pub cursor: u64,
    pub keys: Vec<RedisKeySummary>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisHashField {
    pub field: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisZSetMember {
    pub member: String,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisStreamEntry {
    pub id: String,
    pub fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum RedisValuePayload {
    String(String),
    BytesBase64(String),
    Hash(Vec<RedisHashField>),
    List(Vec<String>),
    Set(Vec<String>),
    ZSet(Vec<RedisZSetMember>),
    Stream(Vec<RedisStreamEntry>),
    Empty,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisKeyDetail {
    pub db: u32,
    pub key: String,
    pub key_type: RedisKeyType,
    pub ttl_seconds: i64,
    pub memory_bytes: Option<u64>,
    pub payload: RedisValuePayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RedisMutation {
    SetString {
        value: String,
        ttl_seconds: Option<i64>,
    },
    SetHashField {
        field: String,
        value: String,
    },
    DeleteHashField {
        field: String,
    },
    PushList {
        value: String,
        left: bool,
    },
    SetListIndex {
        index: i64,
        value: String,
    },
    RemoveListValue {
        value: String,
    },
    AddSetMember {
        member: String,
    },
    RemoveSetMember {
        member: String,
    },
    AddZSetMember {
        member: String,
        score: f64,
    },
    RemoveZSetMember {
        member: String,
    },
    SetTtl {
        ttl_seconds: i64,
    },
    DeleteKey,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisCommandResult {
    pub command: String,
    pub output: String,
    pub elapsed_ms: u64,
    pub is_error: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedisPrefixNode {
    pub id: String,
    pub label: String,
    pub full_key: Option<String>,
    pub is_folder: bool,
    pub key_count: usize,
    pub children: Vec<RedisPrefixNode>,
}

/// Tokenizes a Redis CLI command line respecting single and double quotes.
pub fn tokenize_redis_command(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in line.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote == Some('"') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Strict fail-closed read-only allowlist for Redis commands.
/// Explicitly excludes blocking/dangerous commands such as KEYS, FLUSHDB, EVAL, CONFIG, SET, DEL.
pub fn is_redis_command_read_only(command_line: &str) -> bool {
    let tokens = tokenize_redis_command(command_line);
    let Some(first) = tokens.first() else {
        return true;
    };
    let cmd = first.to_ascii_uppercase();
    match cmd.as_str() {
        "PING" | "ECHO" | "DBSIZE" | "INFO" | "TIME" | "TYPE" | "TTL" | "PTTL" | "EXISTS"
        | "SCAN" | "GET" | "MGET" | "STRLEN" | "GETRANGE" | "BITCOUNT" | "GETBIT" | "HGET"
        | "HMGET" | "HGETALL" | "HKEYS" | "HVALS" | "HLEN" | "HEXISTS" | "HSCAN" | "LRANGE"
        | "LLEN" | "LINDEX" | "LPOS" | "SMEMBERS" | "SCARD" | "SISMEMBER" | "SMISMEMBER"
        | "SSCAN" | "ZRANGE" | "ZREVRANGE" | "ZRANGEBYSCORE" | "ZCARD" | "ZCOUNT" | "ZSCORE"
        | "ZRANK" | "ZREVRANK" | "ZSCAN" | "XRANGE" | "XREVRANGE" | "XLEN" | "XINFO" => true,
        "MEMORY" => tokens
            .get(1)
            .map(|sub| matches!(sub.to_ascii_uppercase().as_str(), "USAGE" | "STATS"))
            .unwrap_or(false),
        "OBJECT" => tokens
            .get(1)
            .map(|sub| {
                matches!(
                    sub.to_ascii_uppercase().as_str(),
                    "ENCODING" | "REFCOUNT" | "IDLETIME" | "FREQ"
                )
            })
            .unwrap_or(false),
        _ => false,
    }
}

/// Classifies whether a Redis command is a high-danger wipe/admin command.
pub fn is_redis_command_critical(command_line: &str) -> bool {
    let tokens = tokenize_redis_command(command_line);
    let Some(first) = tokens.first() else {
        return false;
    };
    matches!(
        first.to_ascii_uppercase().as_str(),
        "FLUSHDB" | "FLUSHALL" | "SHUTDOWN" | "DEBUG" | "SWAPDB" | "REPLICAOF" | "SLAVEOF"
    )
}

/// Folds flat Redis keys by a separator (default `:`) into a collapsible prefix tree.
pub fn build_redis_prefix_tree(keys: &[String], delimiter: &str) -> Vec<RedisPrefixNode> {
    #[derive(Default)]
    struct BuilderNode {
        folders: BTreeMap<String, BuilderNode>,
        leaves: Vec<(String, String)>, // (segment_label, full_key)
    }

    let sep = if delimiter.is_empty() { ":" } else { delimiter };
    let mut root = BuilderNode::default();

    for key in keys {
        let parts: Vec<&str> = key.split(sep).collect();
        if parts.len() <= 1 {
            root.leaves.push((key.clone(), key.clone()));
            continue;
        }
        let mut cursor = &mut root;
        for part in &parts[..parts.len() - 1] {
            cursor = cursor.folders.entry((*part).to_string()).or_default();
        }
        cursor
            .leaves
            .push((parts[parts.len() - 1].to_string(), key.clone()));
    }

    fn finalize(prefix: &str, node: BuilderNode) -> (Vec<RedisPrefixNode>, usize) {
        let mut out = Vec::new();
        let mut total = 0usize;

        for (seg, sub) in node.folders {
            let id = if prefix.is_empty() {
                format!("ns:{seg}")
            } else {
                format!("{prefix}:{seg}")
            };
            let (children, count) = finalize(&id, sub);
            total += count;
            out.push(RedisPrefixNode {
                id,
                label: seg,
                full_key: None,
                is_folder: true,
                key_count: count,
                children,
            });
        }

        for (label, full_key) in node.leaves {
            total += 1;
            out.push(RedisPrefixNode {
                id: format!("key:{full_key}"),
                label,
                full_key: Some(full_key),
                is_folder: false,
                key_count: 1,
                children: Vec::new(),
            });
        }

        (out, total)
    }

    finalize("", root).0
}

// ---------------------------------------------------------------------------
// MongoDB Document Engine Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MongoFindRequest {
    pub database: String,
    pub collection: String,
    pub filter_json: Option<String>,
    pub sort_json: Option<String>,
    pub projection_json: Option<String>,
    pub skip: u64,
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MongoDocumentItem {
    pub id_display: String,
    pub id_ejson: String,
    pub ejson: String,
    pub flat_preview: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MongoFindResponse {
    pub database: String,
    pub collection: String,
    pub documents: Vec<MongoDocumentItem>,
    pub inferred_columns: Vec<String>,
    pub total_count: Option<u64>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MongoIndexMeta {
    pub name: String,
    pub keys_json: String,
    pub unique: bool,
    pub sparse: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MongoMutation {
    Insert {
        document_ejson: String,
    },
    Replace {
        id_ejson: String,
        document_ejson: String,
    },
    Delete {
        id_ejson: String,
    },
}

/// Verifies a MongoDB aggregation pipeline contains no write stages (`$out`, `$merge`),
/// including inside nested pipelines (`$facet`, `$unionWith`, `$lookup`).
pub fn check_mongo_pipeline_read_only(pipeline_json: &str) -> PaneResult<()> {
    let parsed: serde_json::Value = serde_json::from_str(pipeline_json)
        .map_err(|e| PaneError::InvalidInput(format!("Invalid aggregation pipeline JSON: {e}")))?;

    fn walk(val: &serde_json::Value) -> PaneResult<()> {
        match val {
            serde_json::Value::Array(items) => {
                for item in items {
                    walk(item)?;
                }
            }
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    if k == "$out" || k == "$merge" {
                        return Err(PaneError::ReadOnlyViolation(format!(
                            "MongoDB write stage '{k}' is blocked in read-only mode"
                        )));
                    }
                    walk(v)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    walk(&parsed)
}
