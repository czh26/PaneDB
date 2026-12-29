use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use panedb_core::{
    is_redis_command_read_only, tokenize_redis_command, ConnectionConfig, ConnectionSecrets,
    DatabaseDriver, DatabaseKind, DriverCapabilities, KeyValueEngine, PaneError, PaneResult,
    RedisCommandResult, RedisHashField, RedisKeyDetail, RedisKeySummary, RedisKeyType,
    RedisMutation, RedisScanPage, RedisStreamEntry, RedisValuePayload, RedisZSetMember, ServerInfo,
    SslMode, TreeNode, TreeNodeKind,
};
use redis::aio::MultiplexedConnection;
use redis::{Client, Value};

pub struct RedisDriver {
    config: ConnectionConfig,
    client: Client,
}

impl RedisDriver {
    pub async fn connect(
        config: ConnectionConfig,
        secrets: ConnectionSecrets,
    ) -> PaneResult<Self> {
        let uri = build_redis_uri(&config, &secrets);
        let client =
            Client::open(uri).map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;

        // Verify connectivity eagerly
        let mut conn = Self::open_conn(&client).await?;
        let _: String = redis::cmd("PING")
            .query_async(&mut conn)
            .await
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;

        Ok(Self { config, client })
    }

    async fn open_conn(client: &Client) -> PaneResult<MultiplexedConnection> {
        tokio::time::timeout(
            Duration::from_secs(10),
            client.get_multiplexed_async_connection(),
        )
        .await
        .map_err(|_| PaneError::ConnectionFailed("Redis connection timed out".into()))?
        .map_err(|e| PaneError::ConnectionFailed(e.to_string()))
    }

    async fn conn_for_db(&self, db_index: u32) -> PaneResult<MultiplexedConnection> {
        let mut conn = Self::open_conn(&self.client).await?;
        if db_index > 0 {
            let _: () = redis::cmd("SELECT")
                .arg(db_index)
                .query_async(&mut conn)
                .await
                .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
        }
        Ok(conn)
    }
}

fn build_redis_uri(config: &ConnectionConfig, secrets: &ConnectionSecrets) -> String {
    let scheme = if config.ssl_mode == SslMode::Disable {
        "redis"
    } else {
        "rediss"
    };
    let auth = match (
        config.username.trim(),
        secrets.password.as_deref().filter(|p| !p.is_empty()),
    ) {
        ("", Some(pwd)) => format!(":{}@", pct_encode(pwd)),
        (user, Some(pwd)) => format!("{}:{}@", pct_encode(user), pct_encode(pwd)),
        (user, None) if !user.is_empty() && user != "default" => format!("{}@", pct_encode(user)),
        _ => String::new(),
    };
    let db_segment = config
        .database
        .as_deref()
        .and_then(|d| d.trim().parse::<u32>().ok())
        .map(|n| format!("/{n}"))
        .unwrap_or_else(|| "/0".into());

    let insecure_suffix = match config.ssl_mode {
        SslMode::Prefer | SslMode::Require => "#insecure",
        _ => "",
    };

    format!(
        "{scheme}://{auth}{}:{}{db_segment}{insecure_suffix}",
        config.host, config.port
    )
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[async_trait]
impl DatabaseDriver for RedisDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::Redis
    }

    fn capabilities(&self) -> DriverCapabilities {
        DriverCapabilities {
            relational: false,
            document: false,
            key_value: true,
            transactions: false,
            cancel_query: false,
            schemas: false,
        }
    }

    async fn ping(&self) -> PaneResult<u64> {
        let start = Instant::now();
        let mut conn = Self::open_conn(&self.client).await?;
        let _: String = redis::cmd("PING")
            .query_async(&mut conn)
            .await
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;
        Ok(start.elapsed().as_millis() as u64)
    }

    async fn server_info(&self) -> PaneResult<ServerInfo> {
        let start = Instant::now();
        let mut conn = Self::open_conn(&self.client).await?;
        let info: String = redis::cmd("INFO")
            .arg("server")
            .query_async(&mut conn)
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let version = info
            .lines()
            .find_map(|l| l.strip_prefix("redis_version:"))
            .map(|v| format!("Redis {}", v.trim()))
            .unwrap_or_else(|| "Redis".into());

        Ok(ServerInfo {
            version,
            kind: DatabaseKind::Redis,
            latency_ms: start.elapsed().as_millis() as u64,
            read_only_server: false,
        })
    }

    async fn list_nodes(&self, parent_path: &[String]) -> PaneResult<Vec<TreeNode>> {
        if !parent_path.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = Self::open_conn(&self.client).await?;
        let keyspace: String = redis::cmd("INFO")
            .arg("keyspace")
            .query_async(&mut conn)
            .await
            .unwrap_or_default();

        let mut counts: BTreeMap<u32, String> = BTreeMap::new();
        for line in keyspace.lines() {
            if let Some(rest) = line.strip_prefix("db") {
                if let Some((idx_str, meta)) = rest.split_once(':') {
                    if let Ok(idx) = idx_str.parse::<u32>() {
                        let keys_part = meta
                            .split(',')
                            .find_map(|p| p.strip_prefix("keys="))
                            .unwrap_or("0");
                        counts.insert(idx, format!("{keys_part} keys"));
                    }
                }
            }
        }

        let max_db = counts.keys().copied().max().unwrap_or(0).max(15);
        Ok((0..=max_db)
            .map(|idx| TreeNode {
                id: format!("redis_db:{idx}"),
                label: format!("DB {idx}"),
                kind: TreeNodeKind::Database,
                path: vec![idx.to_string()],
                has_children: false,
                meta: counts.get(&idx).cloned(),
            })
            .collect())
    }

    fn as_key_value(&self) -> Option<&dyn KeyValueEngine> {
        Some(self)
    }

    async fn close(&self) -> PaneResult<()> {
        Ok(())
    }
}

#[async_trait]
impl KeyValueEngine for RedisDriver {
    async fn scan_keys(
        &self,
        db_index: u32,
        cursor: u64,
        pattern: &str,
        count: u64,
    ) -> PaneResult<RedisScanPage> {
        let start = Instant::now();
        let mut conn = self.conn_for_db(db_index).await?;
        let pat = if pattern.trim().is_empty() { "*" } else { pattern.trim() };
        let capped_count = count.clamp(10, 500);

        let (next_cursor, raw_keys): (u64, Vec<String>) = redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(pat)
            .arg("COUNT")
            .arg(capped_count)
            .query_async(&mut conn)
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let mut summaries = Vec::with_capacity(raw_keys.len());
        if !raw_keys.is_empty() {
            let mut pipe = redis::pipe();
            for key in &raw_keys {
                pipe.cmd("TYPE").arg(key);
                pipe.cmd("TTL").arg(key);
            }
            let values: Vec<Value> = pipe
                .query_async(&mut conn)
                .await
                .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

            for (i, key) in raw_keys.into_iter().enumerate() {
                let type_str = values
                    .get(i * 2)
                    .map(value_to_plain_string)
                    .unwrap_or_else(|| "unknown".into());
                let ttl = values
                    .get(i * 2 + 1)
                    .and_then(|v| match v {
                        Value::Int(n) => Some(*n),
                        _ => None,
                    })
                    .unwrap_or(-1);
                summaries.push(RedisKeySummary {
                    key,
                    key_type: parse_redis_type(&type_str),
                    ttl_seconds: ttl,
                });
            }
        }

        Ok(RedisScanPage {
            db: db_index,
            cursor: next_cursor,
            keys: summaries,
            elapsed_ms: start.elapsed().as_millis() as u64,
        })
    }

    async fn get_key_detail(&self, db_index: u32, key: &str) -> PaneResult<RedisKeyDetail> {
        let mut conn = self.conn_for_db(db_index).await?;
        let type_str: String = redis::cmd("TYPE")
            .arg(key)
            .query_async(&mut conn)
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
        let key_type = parse_redis_type(&type_str);

        let ttl_seconds: i64 = redis::cmd("TTL")
            .arg(key)
            .query_async(&mut conn)
            .await
            .unwrap_or(-1);

        let memory_bytes: Option<u64> = redis::cmd("MEMORY")
            .arg("USAGE")
            .arg(key)
            .query_async(&mut conn)
            .await
            .ok();

        let payload = match &key_type {
            RedisKeyType::String => {
                let bytes: Option<Vec<u8>> = redis::cmd("GET")
                    .arg(key)
                    .query_async(&mut conn)
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                match bytes {
                    None => RedisValuePayload::Empty,
                    Some(b) => match String::from_utf8(b) {
                        Ok(text) => RedisValuePayload::String(text),
                        Err(err) => RedisValuePayload::BytesBase64(BASE64.encode(err.into_bytes())),
                    },
                }
            }
            RedisKeyType::Hash => {
                let pairs: Vec<(String, String)> = redis::cmd("HGETALL")
                    .arg(key)
                    .query_async(&mut conn)
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                RedisValuePayload::Hash(
                    pairs
                        .into_iter()
                        .map(|(field, value)| RedisHashField { field, value })
                        .collect(),
                )
            }
            RedisKeyType::List => {
                let items: Vec<String> = redis::cmd("LRANGE")
                    .arg(key)
                    .arg(0)
                    .arg(499)
                    .query_async(&mut conn)
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                RedisValuePayload::List(items)
            }
            RedisKeyType::Set => {
                let (_, members): (u64, Vec<String>) = redis::cmd("SSCAN")
                    .arg(key)
                    .arg(0)
                    .arg("COUNT")
                    .arg(500)
                    .query_async(&mut conn)
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                RedisValuePayload::Set(members)
            }
            RedisKeyType::ZSet => {
                let items: Vec<(String, f64)> = redis::cmd("ZRANGE")
                    .arg(key)
                    .arg(0)
                    .arg(499)
                    .arg("WITHSCORES")
                    .query_async(&mut conn)
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                RedisValuePayload::ZSet(
                    items
                        .into_iter()
                        .map(|(member, score)| RedisZSetMember { member, score })
                        .collect(),
                )
            }
            RedisKeyType::Stream => {
                let raw: Value = redis::cmd("XRANGE")
                    .arg(key)
                    .arg("-")
                    .arg("+")
                    .arg("COUNT")
                    .arg(100)
                    .query_async(&mut conn)
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                RedisValuePayload::Stream(parse_stream_entries(raw))
            }
            RedisKeyType::Unknown(_) => RedisValuePayload::Empty,
        };

        Ok(RedisKeyDetail {
            db: db_index,
            key: key.to_string(),
            key_type,
            ttl_seconds,
            memory_bytes,
            payload,
        })
    }

    async fn mutate_key(
        &self,
        db_index: u32,
        key: &str,
        mutation: &RedisMutation,
        read_only: bool,
    ) -> PaneResult<String> {
        if read_only || self.config.read_only {
            return Err(PaneError::ReadOnlyViolation(
                "Connection is in read-only mode".into(),
            ));
        }

        let mut conn = self.conn_for_db(db_index).await?;
        let res: Value = match mutation {
            RedisMutation::SetString { value, ttl_seconds } => {
                let mut cmd = redis::cmd("SET");
                cmd.arg(key).arg(value);
                if let Some(ttl) = ttl_seconds.filter(|t| *t > 0) {
                    cmd.arg("EX").arg(ttl);
                }
                cmd.query_async(&mut conn).await
            }
            RedisMutation::SetHashField { field, value } => {
                redis::cmd("HSET")
                    .arg(key)
                    .arg(field)
                    .arg(value)
                    .query_async(&mut conn)
                    .await
            }
            RedisMutation::DeleteHashField { field } => {
                redis::cmd("HDEL")
                    .arg(key)
                    .arg(field)
                    .query_async(&mut conn)
                    .await
            }
            RedisMutation::PushList { value, left } => {
                redis::cmd(if *left { "LPUSH" } else { "RPUSH" })
                    .arg(key)
                    .arg(value)
                    .query_async(&mut conn)
                    .await
            }
            RedisMutation::SetListIndex { index, value } => {
                redis::cmd("LSET")
                    .arg(key)
                    .arg(index)
                    .arg(value)
                    .query_async(&mut conn)
                    .await
            }
            RedisMutation::RemoveListValue { value } => {
                redis::cmd("LREM")
                    .arg(key)
                    .arg(1)
                    .arg(value)
                    .query_async(&mut conn)
                    .await
            }
            RedisMutation::AddSetMember { member } => {
                redis::cmd("SADD")
                    .arg(key)
                    .arg(member)
                    .query_async(&mut conn)
                    .await
            }
            RedisMutation::RemoveSetMember { member } => {
                redis::cmd("SREM")
                    .arg(key)
                    .arg(member)
                    .query_async(&mut conn)
                    .await
            }
            RedisMutation::AddZSetMember { member, score } => {
                redis::cmd("ZADD")
                    .arg(key)
                    .arg(score)
                    .arg(member)
                    .query_async(&mut conn)
                    .await
            }
            RedisMutation::RemoveZSetMember { member } => {
                redis::cmd("ZREM")
                    .arg(key)
                    .arg(member)
                    .query_async(&mut conn)
                    .await
            }
            RedisMutation::SetTtl { ttl_seconds } => {
                if *ttl_seconds <= 0 {
                    redis::cmd("PERSIST").arg(key).query_async(&mut conn).await
                } else {
                    redis::cmd("EXPIRE")
                        .arg(key)
                        .arg(ttl_seconds)
                        .query_async(&mut conn)
                        .await
                }
            }
            RedisMutation::DeleteKey => redis::cmd("DEL").arg(key).query_async(&mut conn).await,
        }
        .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        Ok(format_redis_value(&res, 0))
    }

    async fn execute_command(
        &self,
        db_index: u32,
        command_line: &str,
        read_only: bool,
    ) -> PaneResult<RedisCommandResult> {
        let effective_ro = read_only || self.config.read_only;
        if effective_ro && !is_redis_command_read_only(command_line) {
            return Err(PaneError::ReadOnlyViolation(format!(
                "Redis command blocked in read-only mode: {command_line}"
            )));
        }

        let tokens = tokenize_redis_command(command_line);
        if tokens.is_empty() {
            return Ok(RedisCommandResult {
                command: command_line.to_string(),
                output: String::new(),
                elapsed_ms: 0,
                is_error: false,
            });
        }

        let start = Instant::now();
        let mut conn = self.conn_for_db(db_index).await?;
        let mut cmd = redis::cmd(&tokens[0]);
        for arg in &tokens[1..] {
            cmd.arg(arg);
        }

        match cmd.query_async::<Value>(&mut conn).await {
            Ok(val) => Ok(RedisCommandResult {
                command: command_line.to_string(),
                output: format_redis_value(&val, 0),
                elapsed_ms: start.elapsed().as_millis() as u64,
                is_error: false,
            }),
            Err(e) => Ok(RedisCommandResult {
                command: command_line.to_string(),
                output: e.to_string(),
                elapsed_ms: start.elapsed().as_millis() as u64,
                is_error: true,
            }),
        }
    }
}

fn parse_redis_type(raw: &str) -> RedisKeyType {
    match raw.trim().to_ascii_lowercase().as_str() {
        "string" => RedisKeyType::String,
        "hash" => RedisKeyType::Hash,
        "list" => RedisKeyType::List,
        "set" => RedisKeyType::Set,
        "zset" => RedisKeyType::ZSet,
        "stream" => RedisKeyType::Stream,
        other => RedisKeyType::Unknown(other.to_string()),
    }
}

fn value_to_plain_string(v: &Value) -> String {
    match v {
        Value::SimpleString(s) => s.clone(),
        Value::BulkString(b) => String::from_utf8_lossy(b).into_owned(),
        Value::Int(i) => i.to_string(),
        Value::Double(d) => d.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Okay => "OK".into(),
        Value::Nil => "(nil)".into(),
        _ => format_redis_value(v, 0),
    }
}

fn format_redis_value(v: &Value, indent: usize) -> String {
    let pad = "  ".repeat(indent);
    match v {
        Value::Nil => "(nil)".into(),
        Value::Int(i) => format!("(integer) {i}"),
        Value::Double(d) => d.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Okay => "OK".into(),
        Value::SimpleString(s) => s.clone(),
        Value::BulkString(bytes) => match std::str::from_utf8(bytes) {
            Ok(s) => s.to_string(),
            Err(_) => format!("<binary {} bytes>", bytes.len()),
        },
        Value::Array(items) | Value::Set(items) => {
            if items.is_empty() {
                return "(empty array)".into();
            }
            items
                .iter()
                .enumerate()
                .map(|(idx, item)| format!("{pad}{}) {}", idx + 1, format_redis_value(item, indent + 1)))
                .collect::<Vec<_>>()
                .join("\n")
        }
        Value::Map(pairs) => pairs
            .iter()
            .map(|(k, val)| {
                format!(
                    "{pad}{}: {}",
                    value_to_plain_string(k),
                    format_redis_value(val, indent + 1)
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => format!("{other:?}"),
    }
}

fn parse_stream_entries(val: Value) -> Vec<RedisStreamEntry> {
    let Value::Array(entries) = val else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries {
        if let Value::Array(mut parts) = entry {
            if parts.len() >= 2 {
                let id = value_to_plain_string(&parts[0]);
                let mut fields = BTreeMap::new();
                if let Value::Array(kvs) = parts.remove(1) {
                    let mut iter = kvs.into_iter();
                    while let (Some(k), Some(v)) = (iter.next(), iter.next()) {
                        fields.insert(value_to_plain_string(&k), value_to_plain_string(&v));
                    }
                }
                out.push(RedisStreamEntry { id, fields });
            }
        }
    }
    out
}
