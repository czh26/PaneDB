use std::collections::HashMap;

use crate::error::{PaneError, PaneResult};
use crate::m4::ParsedConnectionUri;
use crate::types::{DatabaseKind, EnvironmentTag, SslMode};

/// Parses standard database connection URIs and SQL Server ADO.NET connection strings
/// into structured PaneDB connection fields.
///
/// Supported formats:
/// - `postgres://` / `postgresql://`
/// - `mysql://` / `mariadb://`
/// - `mssql://` / `sqlserver://`
/// - `redis://` / `rediss://`
/// - `mongodb://` / `mongodb+srv://`
/// - ADO.NET key-value SQL Server strings (`Server=host,1433;Database=db;User Id=sa;Password=...;`)
pub fn parse_connection_uri(raw: &str) -> PaneResult<ParsedConnectionUri> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PaneError::InvalidInput(
            "Connection URI cannot be empty".into(),
        ));
    }

    if let Some((scheme_raw, rest)) = trimmed.split_once("://") {
        parse_scheme_uri(scheme_raw, rest)
    } else if looks_like_adonet(trimmed) {
        parse_adonet_mssql(trimmed)
    } else {
        Err(PaneError::InvalidInput(
            "Unsupported connection string. Expected postgres://, mysql://, mssql://, redis://, mongodb://, or SQL Server Server=...;Database=...;".into(),
        ))
    }
}

fn parse_scheme_uri(scheme_raw: &str, rest: &str) -> PaneResult<ParsedConnectionUri> {
    let scheme = scheme_raw.trim().to_ascii_lowercase();
    let (kind, mut ssl_mode, srv_note) = match scheme.as_str() {
        "postgres" | "postgresql" => (DatabaseKind::PostgreSql, SslMode::Prefer, None),
        "mysql" | "mariadb" => (DatabaseKind::MySql, SslMode::Prefer, None),
        "mssql" | "sqlserver" => (DatabaseKind::SqlServer, SslMode::Prefer, None),
        "redis" => (DatabaseKind::Redis, SslMode::Disable, None),
        "rediss" => (DatabaseKind::Redis, SslMode::Require, None),
        "mongodb" => (DatabaseKind::MongoDb, SslMode::Disable, None),
        "mongodb+srv" => (
            DatabaseKind::MongoDb,
            SslMode::Require,
            Some("Parsed from mongodb+srv:// URI (TLS enabled by default)".to_string()),
        ),
        other => {
            return Err(PaneError::InvalidInput(format!(
                "Unsupported URI scheme '{other}://'. Supported: postgres, mysql, mssql, redis, rediss, mongodb, mongodb+srv"
            )));
        }
    };

    // Strip fragment (#...)
    let before_frag = rest.split('#').next().unwrap_or(rest);

    // Split query (?...)
    let (before_query, query_str) = match before_frag.split_once('?') {
        Some((a, q)) => (a, Some(q)),
        None => (before_frag, None),
    };

    // Split authority and path
    let (authority, path_raw) = match before_query.split_once('/') {
        Some((auth, path)) => (auth, Some(path)),
        None => (before_query, None),
    };

    if authority.trim().is_empty() {
        return Err(PaneError::InvalidInput(
            "Connection URI is missing host information".into(),
        ));
    }

    // Use rfind('@') so unencoded '@' inside passwords does not break authority splitting.
    let (userinfo, hostport_raw) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };

    let (username, password) = match userinfo {
        Some(info) => match info.split_once(':') {
            Some((u, p)) => (
                percent_decode(u),
                if p.is_empty() {
                    None
                } else {
                    Some(percent_decode(p))
                },
            ),
            None => (percent_decode(info), None),
        },
        None => (String::new(), None),
    };

    // Handle multi-host URIs (e.g. MongoDB replica sets `h1:27017,h2:27017`) by using primary host.
    let primary_hostport = hostport_raw
        .split(',')
        .next()
        .map(str::trim)
        .unwrap_or_default();

    let (host, parsed_port) = parse_host_port(primary_hostport)?;
    if host.is_empty() {
        return Err(PaneError::InvalidInput(
            "Connection URI has an empty host".into(),
        ));
    }
    let port = parsed_port.unwrap_or_else(|| kind.default_port());

    let query = parse_query_params(query_str.unwrap_or(""));

    let mut database = path_raw
        .map(|p| p.trim_start_matches('/'))
        .filter(|p| !p.is_empty())
        .map(|p| percent_decode(p.split('/').next().unwrap_or(p)));

    if database.is_none() {
        if let Some(db_q) = query
            .get("database")
            .or_else(|| query.get("db"))
            .or_else(|| query.get("authsource"))
        {
            if !db_q.is_empty() {
                database = Some(db_q.clone());
            }
        }
    }

    if let Some(ssl_val) = query
        .get("sslmode")
        .or_else(|| query.get("ssl-mode"))
        .or_else(|| query.get("ssl"))
        .or_else(|| query.get("tls"))
        .or_else(|| query.get("encrypt"))
    {
        if let Some(parsed_ssl) = parse_ssl_mode_str(ssl_val) {
            ssl_mode = parsed_ssl;
        }
    }

    let read_only = query
        .get("readonly")
        .or_else(|| query.get("read_only"))
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);

    let environment = infer_environment(&host);
    let suggested_name = build_suggested_name(kind, &host, database.as_deref());

    let mut notes_parts = Vec::new();
    if let Some(n) = srv_note {
        notes_parts.push(n);
    }
    if hostport_raw.contains(',') {
        notes_parts.push(format!("Original multi-host URI: {hostport_raw}"));
    }

    Ok(ParsedConnectionUri {
        suggested_name,
        kind,
        host,
        port,
        username,
        password,
        database,
        ssl_mode,
        read_only,
        environment,
        notes: if notes_parts.is_empty() {
            None
        } else {
            Some(notes_parts.join("; "))
        },
    })
}

fn looks_like_adonet(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    (lower.contains("server=") || lower.contains("data source=")) && lower.contains(';')
}

fn parse_adonet_mssql(input: &str) -> PaneResult<ParsedConnectionUri> {
    let mut kv: HashMap<String, String> = HashMap::new();
    for segment in input.split(';') {
        let seg = segment.trim();
        if seg.is_empty() {
            continue;
        }
        if let Some((k, v)) = seg.split_once('=') {
            kv.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let raw_server = kv
        .get("server")
        .or_else(|| kv.get("data source"))
        .or_else(|| kv.get("address"))
        .ok_or_else(|| PaneError::InvalidInput("SQL Server connection string missing Server=".into()))?;

    // ADO.NET accepts `host,port` or `tcp:host,port` or `host:port`
    let cleaned_server = raw_server
        .strip_prefix("tcp:")
        .or_else(|| raw_server.strip_prefix("TCP:"))
        .unwrap_or(raw_server)
        .trim();

    let (host, port) = if let Some((h, p)) = cleaned_server.rsplit_once(',') {
        let parsed_p = p
            .trim()
            .parse::<u16>()
            .map_err(|_| PaneError::InvalidInput(format!("Invalid SQL Server port '{p}'")))?;
        (h.trim().to_string(), parsed_p)
    } else {
        let (h, p) = parse_host_port(cleaned_server)?;
        (h, p.unwrap_or(DatabaseKind::SqlServer.default_port()))
    };

    if host.is_empty() {
        return Err(PaneError::InvalidInput(
            "SQL Server connection string has empty host".into(),
        ));
    }

    let database = kv
        .get("database")
        .or_else(|| kv.get("initial catalog"))
        .filter(|s| !s.is_empty())
        .cloned();

    let username = kv
        .get("user id")
        .or_else(|| kv.get("uid"))
        .or_else(|| kv.get("user"))
        .cloned()
        .unwrap_or_default();

    let password = kv
        .get("password")
        .or_else(|| kv.get("pwd"))
        .filter(|s| !s.is_empty())
        .cloned();

    let mut ssl_mode = SslMode::Prefer;
    if let Some(enc) = kv.get("encrypt") {
        if let Some(mode) = parse_ssl_mode_str(enc) {
            ssl_mode = mode;
        }
    }
    if let Some(trust) = kv.get("trustservercertificate") {
        if matches!(trust.to_ascii_lowercase().as_str(), "true" | "1" | "yes")
            && matches!(ssl_mode, SslMode::VerifyCa | SslMode::VerifyFull)
        {
            ssl_mode = SslMode::Require;
        }
    }

    let environment = infer_environment(&host);
    let suggested_name = build_suggested_name(DatabaseKind::SqlServer, &host, database.as_deref());

    Ok(ParsedConnectionUri {
        suggested_name,
        kind: DatabaseKind::SqlServer,
        host,
        port,
        username,
        password,
        database,
        ssl_mode,
        read_only: false,
        environment,
        notes: None,
    })
}

fn parse_host_port(input: &str) -> PaneResult<(String, Option<u16>)> {
    let trimmed = input.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        // IPv6 literal: [::1] or [::1]:5432
        let (addr, after) = rest
            .split_once(']')
            .ok_or_else(|| PaneError::InvalidInput("Unclosed IPv6 bracket in URI host".into()))?;
        if after.is_empty() {
            return Ok((addr.to_string(), None));
        }
        if let Some(port_str) = after.strip_prefix(':') {
            let port = port_str
                .parse::<u16>()
                .map_err(|_| PaneError::InvalidInput(format!("Invalid port '{port_str}'")))?;
            return Ok((addr.to_string(), Some(port)));
        }
        return Err(PaneError::InvalidInput(format!(
            "Invalid host/port segment '{trimmed}'"
        )));
    }

    if let Some((h, p)) = trimmed.rsplit_once(':') {
        if p.is_empty() {
            return Ok((h.to_string(), None));
        }
        let port = p
            .parse::<u16>()
            .map_err(|_| PaneError::InvalidInput(format!("Invalid port '{p}'")))?;
        Ok((h.to_string(), Some(port)))
    } else {
        Ok((trimmed.to_string(), None))
    }
}

fn parse_query_params(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        let key = percent_decode(k).to_ascii_lowercase();
        let val = percent_decode(v);
        map.insert(key, val);
    }
    map
}

fn parse_ssl_mode_str(raw: &str) -> Option<SslMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "disable" | "disabled" | "false" | "0" | "no" | "off" => Some(SslMode::Disable),
        "prefer" | "preferred" | "allow" => Some(SslMode::Prefer),
        "require" | "required" | "true" | "1" | "yes" | "on" => Some(SslMode::Require),
        "verify-ca" | "verify_ca" | "verifyca" => Some(SslMode::VerifyCa),
        "verify-full" | "verify_full" | "verifyfull" | "strict" => Some(SslMode::VerifyFull),
        _ => None,
    }
}

fn infer_environment(host: &str) -> EnvironmentTag {
    let lower = host.to_ascii_lowercase();
    if lower == "localhost"
        || lower == "127.0.0.1"
        || lower == "::1"
        || lower.ends_with(".local")
    {
        EnvironmentTag::Local
    } else if lower.contains("prod") || lower.contains("prd") {
        EnvironmentTag::Production
    } else if lower.contains("stage") || lower.contains("stg") || lower.contains("uat") {
        EnvironmentTag::Staging
    } else {
        EnvironmentTag::Dev
    }
}

fn build_suggested_name(kind: DatabaseKind, host: &str, database: Option<&str>) -> String {
    let prefix = match kind {
        DatabaseKind::PostgreSql => "PostgreSQL",
        DatabaseKind::MySql => "MySQL",
        DatabaseKind::SqlServer => "SQL Server",
        DatabaseKind::Redis => "Redis",
        DatabaseKind::MongoDb => "MongoDB",
        DatabaseKind::LocalFile => "Local Files",
    };
    match database.filter(|d| !d.is_empty()) {
        Some(db) => format!("{prefix} · {host}/{db}"),
        None => format!("{prefix} · {host}"),
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
