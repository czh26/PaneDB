use chrono::{DateTime, Utc};
use directories::ProjectDirs;
use panedb_core::{
    default_mask_rules, ConnectionConfig, ConnectionSecrets, DatabaseKind, EnvironmentTag,
    MaskRuleConfig, PaneError, PaneResult, QueryHistoryEntry, SaveConnectionRequest, SslMode,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use crate::keyring_store::{
    password_key, ssh_passphrase_key, ssh_password_key, OsKeyringStore, SecretStore,
};

pub struct LocalStore {
    pub(crate) conn: Mutex<Connection>,
    secrets: Arc<dyn SecretStore>,
}

impl LocalStore {
    pub fn open_default() -> PaneResult<Self> {
        let path = default_db_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| PaneError::StorageError(format!("Create data dir failed: {e}")))?;
        }
        let conn = Connection::open(&path)
            .map_err(|e| PaneError::StorageError(format!("Open SQLite failed: {e}")))?;
        Self::init(conn, Arc::new(OsKeyringStore))
    }

    pub fn open_in_memory(secrets: Arc<dyn SecretStore>) -> PaneResult<Self> {
        let conn = Connection::open_in_memory()
            .map_err(|e| PaneError::StorageError(format!("Open in-memory SQLite failed: {e}")))?;
        Self::init(conn, secrets)
    }

    fn init(conn: Connection, secrets: Arc<dyn SecretStore>) -> PaneResult<Self> {
        conn.execute_batch(SCHEMA_SQL)
            .map_err(|e| PaneError::StorageError(format!("Migrate SQLite schema failed: {e}")))?;
        // Idempotent M3 migrations for existing installations
        for alter in [
            "ALTER TABLE connections ADD COLUMN ssh_enabled INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE connections ADD COLUMN ssh_host TEXT",
            "ALTER TABLE connections ADD COLUMN ssh_port INTEGER",
            "ALTER TABLE connections ADD COLUMN ssh_username TEXT",
            "ALTER TABLE connections ADD COLUMN ssh_key_path TEXT",
        ] {
            let _ = conn.execute(alter, []);
        }
        Ok(Self {
            conn: Mutex::new(conn),
            secrets,
        })
    }

    pub fn list_connections(&self) -> PaneResult<Vec<(ConnectionConfig, bool)>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn
            .prepare(
                "SELECT id, name, kind, group_name, host, port, username, database_name,
                        ssl_mode, read_only, environment, color_hex, mcp_enabled,
                        mcp_mask_sensitive, notes, created_at, updated_at,
                        ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_key_path
                 FROM connections
                 ORDER BY COALESCE(group_name, ''), name COLLATE NOCASE",
            )
            .map_err(map_sql_err)?;

        let rows = stmt
            .query_map([], row_to_connection_config)
            .map_err(map_sql_err)?;

        let mut results = Vec::new();
        for row in rows {
            let cfg = row.map_err(map_sql_err)?;
            let has_pwd = self
                .secrets
                .get_secret(&password_key(&cfg.id))
                .ok()
                .flatten()
                .is_some();
            results.push((cfg, has_pwd));
        }
        Ok(results)
    }

    pub fn get_connection(&self, id: &str) -> PaneResult<(ConnectionConfig, ConnectionSecrets)> {
        let conn = self.conn.lock().expect("sqlite lock");
        let cfg = conn
            .query_row(
                "SELECT id, name, kind, group_name, host, port, username, database_name,
                        ssl_mode, read_only, environment, color_hex, mcp_enabled,
                        mcp_mask_sensitive, notes, created_at, updated_at,
                        ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_key_path
                 FROM connections WHERE id = ?1",
                params![id],
                row_to_connection_config,
            )
            .optional()
            .map_err(map_sql_err)?
            .ok_or_else(|| PaneError::NotFound(format!("Connection '{id}' not found")))?;

        let password = self.secrets.get_secret(&password_key(&cfg.id))?;
        let ssh_password = self.secrets.get_secret(&ssh_password_key(&cfg.id))?;
        let ssh_passphrase = self.secrets.get_secret(&ssh_passphrase_key(&cfg.id))?;
        Ok((
            cfg,
            ConnectionSecrets {
                password,
                ssh_password,
                ssh_passphrase,
            },
        ))
    }

    pub fn save_connection(&self, req: SaveConnectionRequest) -> PaneResult<ConnectionConfig> {
        let now = Utc::now();
        let id = req.id.unwrap_or_else(|| Uuid::new_v4().to_string());
        let existing_created = {
            let conn = self.conn.lock().expect("sqlite lock");
            conn.query_row(
                "SELECT created_at FROM connections WHERE id = ?1",
                params![&id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(map_sql_err)?
        };
        let created_at = existing_created
            .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or(now);

        let cfg = ConnectionConfig {
            id: id.clone(),
            name: req.name.trim().to_string(),
            kind: req.kind,
            group_name: req
                .group_name
                .map(|g| g.trim().to_string())
                .filter(|g| !g.is_empty()),
            host: req.host.trim().to_string(),
            port: req.port,
            username: req.username.trim().to_string(),
            database: req
                .database
                .map(|d| d.trim().to_string())
                .filter(|d| !d.is_empty()),
            ssl_mode: req.ssl_mode,
            read_only: req.read_only,
            environment: req.environment,
            color_hex: req.color_hex.filter(|c| !c.trim().is_empty()),
            mcp_enabled: req.mcp_enabled,
            mcp_mask_sensitive: req.mcp_mask_sensitive,
            ssh_enabled: req.ssh_enabled,
            ssh_host: req
                .ssh_host
                .map(|h| h.trim().to_string())
                .filter(|h| !h.is_empty()),
            ssh_port: req.ssh_port,
            ssh_username: req
                .ssh_username
                .map(|u| u.trim().to_string())
                .filter(|u| !u.is_empty()),
            ssh_key_path: req
                .ssh_key_path
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty()),
            notes: req.notes.filter(|n| !n.trim().is_empty()),
            created_at,
            updated_at: now,
        };

        let kind_str = serde_json::to_string(&cfg.kind).map_err(map_ser_err)?;
        let ssl_str = serde_json::to_string(&cfg.ssl_mode).map_err(map_ser_err)?;
        let env_str = serde_json::to_string(&cfg.environment).map_err(map_ser_err)?;

        {
            let conn = self.conn.lock().expect("sqlite lock");
            conn.execute(
                "INSERT INTO connections (
                    id, name, kind, group_name, host, port, username, database_name,
                    ssl_mode, read_only, environment, color_hex, mcp_enabled,
                    mcp_mask_sensitive, notes, created_at, updated_at,
                    ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_key_path
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
                 ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    kind = excluded.kind,
                    group_name = excluded.group_name,
                    host = excluded.host,
                    port = excluded.port,
                    username = excluded.username,
                    database_name = excluded.database_name,
                    ssl_mode = excluded.ssl_mode,
                    read_only = excluded.read_only,
                    environment = excluded.environment,
                    color_hex = excluded.color_hex,
                    mcp_enabled = excluded.mcp_enabled,
                    mcp_mask_sensitive = excluded.mcp_mask_sensitive,
                    notes = excluded.notes,
                    updated_at = excluded.updated_at,
                    ssh_enabled = excluded.ssh_enabled,
                    ssh_host = excluded.ssh_host,
                    ssh_port = excluded.ssh_port,
                    ssh_username = excluded.ssh_username,
                    ssh_key_path = excluded.ssh_key_path",
                params![
                    &cfg.id,
                    &cfg.name,
                    kind_str,
                    &cfg.group_name,
                    &cfg.host,
                    cfg.port as i64,
                    &cfg.username,
                    &cfg.database,
                    ssl_str,
                    cfg.read_only as i64,
                    env_str,
                    &cfg.color_hex,
                    cfg.mcp_enabled as i64,
                    cfg.mcp_mask_sensitive as i64,
                    &cfg.notes,
                    cfg.created_at.to_rfc3339(),
                    cfg.updated_at.to_rfc3339(),
                    cfg.ssh_enabled as i64,
                    &cfg.ssh_host,
                    cfg.ssh_port.map(|p| p as i64),
                    &cfg.ssh_username,
                    &cfg.ssh_key_path,
                ],
            )
            .map_err(map_sql_err)?;
        }

        if req.clear_password {
            self.secrets.delete_secret(&password_key(&cfg.id))?;
        } else if let Some(pwd) = req.password {
            if !pwd.is_empty() {
                self.secrets.set_secret(&password_key(&cfg.id), &pwd)?;
            }
        }
        if let Some(ssh_pwd) = req.ssh_password.filter(|p| !p.is_empty()) {
            self.secrets
                .set_secret(&ssh_password_key(&cfg.id), &ssh_pwd)?;
        }
        if let Some(ssh_pp) = req.ssh_passphrase.filter(|p| !p.is_empty()) {
            self.secrets
                .set_secret(&ssh_passphrase_key(&cfg.id), &ssh_pp)?;
        }

        Ok(cfg)
    }

    pub fn delete_connection(&self, id: &str) -> PaneResult<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute("DELETE FROM connections WHERE id = ?1", params![id])
            .map_err(map_sql_err)?;
        let _ = self.secrets.delete_secret(&password_key(id));
        let _ = self.secrets.delete_secret(&ssh_password_key(id));
        let _ = self.secrets.delete_secret(&ssh_passphrase_key(id));
        Ok(())
    }

    pub fn record_query_history(&self, entry: &QueryHistoryEntry) -> PaneResult<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "INSERT INTO query_history (
                id, connection_id, sql_text, elapsed_ms, row_count, succeeded, error_message, executed_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                &entry.id,
                &entry.connection_id,
                &entry.sql,
                entry.elapsed_ms as i64,
                entry.row_count.map(|v| v as i64),
                entry.succeeded as i64,
                &entry.error_message,
                entry.executed_at.to_rfc3339(),
            ],
        )
        .map_err(map_sql_err)?;
        Ok(())
    }

    pub fn list_query_history(
        &self,
        connection_id: Option<&str>,
        limit: usize,
    ) -> PaneResult<Vec<QueryHistoryEntry>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut results = Vec::new();
        if let Some(cid) = connection_id {
            let mut stmt = conn
                .prepare(
                    "SELECT id, connection_id, sql_text, elapsed_ms, row_count, succeeded, error_message, executed_at
                     FROM query_history WHERE connection_id = ?1
                     ORDER BY executed_at DESC LIMIT ?2",
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map(params![cid, limit as i64], row_to_history)
                .map_err(map_sql_err)?;
            for row in rows {
                results.push(row.map_err(map_sql_err)?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, connection_id, sql_text, elapsed_ms, row_count, succeeded, error_message, executed_at
                     FROM query_history ORDER BY executed_at DESC LIMIT ?1",
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map(params![limit as i64], row_to_history)
                .map_err(map_sql_err)?;
            for row in rows {
                results.push(row.map_err(map_sql_err)?);
            }
        }
        Ok(results)
    }

    pub fn get_workspace_value(&self, key: &str) -> PaneResult<Option<String>> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            "SELECT value_json FROM workspace_state WHERE key = ?1",
            params![key],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(map_sql_err)
    }

    pub fn set_workspace_value(&self, key: &str, value_json: &str) -> PaneResult<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "INSERT INTO workspace_state (key, value_json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![key, value_json, Utc::now().to_rfc3339()],
        )
        .map_err(map_sql_err)?;
        Ok(())
    }

    pub fn load_mask_rules(&self) -> PaneResult<Vec<MaskRuleConfig>> {
        match self.get_workspace_value("privacy_mask_rules")? {
            Some(raw) => serde_json::from_str(&raw).map_err(map_ser_err),
            None => Ok(default_mask_rules()),
        }
    }

    pub fn save_mask_rules(&self, rules: &[MaskRuleConfig]) -> PaneResult<()> {
        let json = serde_json::to_string(rules).map_err(map_ser_err)?;
        self.set_workspace_value("privacy_mask_rules", &json)
    }
}

fn default_db_path() -> PaneResult<PathBuf> {
    let dirs = ProjectDirs::from("dev", "PaneDB", "PaneDB")
        .ok_or_else(|| PaneError::StorageError("Could not resolve local AppData directory".into()))?;
    Ok(dirs.data_local_dir().join("panedb.sqlite3"))
}

fn row_to_connection_config(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectionConfig> {
    let kind_raw: String = row.get(2)?;
    let ssl_raw: String = row.get(8)?;
    let env_raw: String = row.get(10)?;
    let created_raw: String = row.get(15)?;
    let updated_raw: String = row.get(16)?;

    let kind: DatabaseKind =
        serde_json::from_str(&kind_raw).unwrap_or(DatabaseKind::PostgreSql);
    let ssl_mode: SslMode = serde_json::from_str(&ssl_raw).unwrap_or(SslMode::Prefer);
    let environment: EnvironmentTag =
        serde_json::from_str(&env_raw).unwrap_or(EnvironmentTag::Local);
    let created_at = DateTime::parse_from_rfc3339(&created_raw)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());
    let updated_at = DateTime::parse_from_rfc3339(&updated_raw)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());

    Ok(ConnectionConfig {
        id: row.get(0)?,
        name: row.get(1)?,
        kind,
        group_name: row.get(3)?,
        host: row.get(4)?,
        port: row.get::<_, i64>(5)? as u16,
        username: row.get(6)?,
        database: row.get(7)?,
        ssl_mode,
        read_only: row.get::<_, i64>(9)? != 0,
        environment,
        color_hex: row.get(11)?,
        mcp_enabled: row.get::<_, i64>(12)? != 0,
        mcp_mask_sensitive: row.get::<_, i64>(13)? != 0,
        ssh_enabled: row.get::<_, i64>(17).unwrap_or(0) != 0,
        ssh_host: row.get(18).unwrap_or(None),
        ssh_port: row.get::<_, Option<i64>>(19).unwrap_or(None).map(|p| p as u16),
        ssh_username: row.get(20).unwrap_or(None),
        ssh_key_path: row.get(21).unwrap_or(None),
        notes: row.get(14)?,
        created_at,
        updated_at,
    })
}

fn row_to_history(row: &rusqlite::Row<'_>) -> rusqlite::Result<QueryHistoryEntry> {
    let executed_raw: String = row.get(7)?;
    let executed_at = DateTime::parse_from_rfc3339(&executed_raw)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());
    Ok(QueryHistoryEntry {
        id: row.get(0)?,
        connection_id: row.get(1)?,
        sql: row.get(2)?,
        elapsed_ms: row.get::<_, i64>(3)? as u64,
        row_count: row.get::<_, Option<i64>>(4)?.map(|v| v as u64),
        succeeded: row.get::<_, i64>(5)? != 0,
        error_message: row.get(6)?,
        executed_at,
    })
}

pub(crate) fn map_sql_err(e: rusqlite::Error) -> PaneError {
    PaneError::StorageError(e.to_string())
}

pub(crate) fn map_ser_err(e: serde_json::Error) -> PaneError {
    PaneError::StorageError(e.to_string())
}

const SCHEMA_SQL: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS connections (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    group_name TEXT,
    host TEXT NOT NULL,
    port INTEGER NOT NULL,
    username TEXT NOT NULL,
    database_name TEXT,
    ssl_mode TEXT NOT NULL,
    read_only INTEGER NOT NULL DEFAULT 0,
    environment TEXT NOT NULL,
    color_hex TEXT,
    mcp_enabled INTEGER NOT NULL DEFAULT 0,
    mcp_mask_sensitive INTEGER NOT NULL DEFAULT 1,
    notes TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS query_history (
    id TEXT PRIMARY KEY,
    connection_id TEXT NOT NULL,
    sql_text TEXT NOT NULL,
    elapsed_ms INTEGER NOT NULL,
    row_count INTEGER,
    succeeded INTEGER NOT NULL,
    error_message TEXT,
    executed_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_query_history_conn_time
    ON query_history (connection_id, executed_at DESC);

CREATE TABLE IF NOT EXISTS workspace_state (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- Pre-provisioned tables for M2 AI Change Proposals, Audit Logs, and Time Capsule Snapshots
CREATE TABLE IF NOT EXISTS ai_proposals (
    id TEXT PRIMARY KEY,
    connection_id TEXT NOT NULL,
    client_name TEXT NOT NULL,
    title TEXT NOT NULL,
    reason TEXT NOT NULL,
    rollback_plan TEXT,
    steps_json TEXT NOT NULL,
    payload_hash TEXT NOT NULL,
    status TEXT NOT NULL,
    reviewer_note TEXT,
    execution_report_json TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_logs (
    id TEXT PRIMARY KEY,
    source TEXT NOT NULL,
    connection_id TEXT NOT NULL,
    action TEXT NOT NULL,
    summary TEXT NOT NULL,
    payload_json TEXT,
    succeeded INTEGER NOT NULL,
    affected_rows INTEGER,
    elapsed_ms INTEGER,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS time_capsule_snapshots (
    id TEXT PRIMARY KEY,
    connection_id TEXT NOT NULL,
    schema_name TEXT,
    table_name TEXT NOT NULL,
    source TEXT NOT NULL,
    rows_json TEXT NOT NULL,
    reverse_sql_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sql_snippets (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    connection_id TEXT,
    tags_json TEXT NOT NULL,
    sql_text TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
"#;
