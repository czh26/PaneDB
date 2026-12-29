use panedb_core::{DatabaseKind, DbValue, FilterOperator, RowFilter, SortDirection, SortSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlDialectKind {
    Postgres,
    MySql,
    MsSql,
}

impl SqlDialectKind {
    pub fn from_db_kind(kind: DatabaseKind) -> Option<Self> {
        match kind {
            DatabaseKind::PostgreSql => Some(Self::Postgres),
            DatabaseKind::MySql => Some(Self::MySql),
            DatabaseKind::SqlServer => Some(Self::MsSql),
            _ => None,
        }
    }

    pub fn quote_ident(self, ident: &str) -> String {
        match self {
            Self::Postgres => format!("\"{}\"", ident.replace('"', "\"\"")),
            Self::MySql => format!("`{}`", ident.replace('`', "``")),
            Self::MsSql => format!("[{}]", ident.replace(']', "]]")),
        }
    }

    pub fn qualify_table(self, schema: Option<&str>, table: &str) -> String {
        match schema.filter(|s| !s.trim().is_empty()) {
            Some(s) => format!("{}.{}", self.quote_ident(s), self.quote_ident(table)),
            None => self.quote_ident(table),
        }
    }

    pub fn format_literal(self, val: &DbValue) -> String {
        match val {
            DbValue::Null => "NULL".to_string(),
            DbValue::Bool(b) => match self {
                Self::MsSql => if *b { "1" } else { "0" }.to_string(),
                _ => if *b { "TRUE" } else { "FALSE" }.to_string(),
            },
            DbValue::Int(i) => i.to_string(),
            DbValue::UInt(u) => u.to_string(),
            DbValue::Float(f) => {
                if f.is_finite() {
                    f.to_string()
                } else {
                    format!("'{}'", f)
                }
            }
            DbValue::Decimal(d) => {
                // Validate numeric format before emitting unquoted literal
                if d.chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))
                    && !d.is_empty()
                {
                    d.clone()
                } else {
                    quote_string(d)
                }
            }
            DbValue::Text(s)
            | DbValue::Date(s)
            | DbValue::Time(s)
            | DbValue::DateTime(s)
            | DbValue::Json(s)
            | DbValue::Uuid(s) => quote_string(s),
            DbValue::Bytes(bytes) => {
                let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                match self {
                    Self::Postgres => format!("'\\x{hex}'::bytea"),
                    Self::MySql => format!("X'{hex}'"),
                    Self::MsSql => format!("0x{hex}"),
                }
            }
            DbValue::Array(items) => {
                let inner: Vec<String> = items.iter().map(|v| self.format_literal(v)).collect();
                match self {
                    Self::Postgres => format!("ARRAY[{}]", inner.join(", ")),
                    _ => quote_string(&format!("[{}]", inner.join(", "))),
                }
            }
            DbValue::TypedRaw { display, .. } => quote_string(display),
        }
    }

    pub fn build_select_page_sql(
        self,
        schema: Option<&str>,
        table: &str,
        filters: &[RowFilter],
        sort: Option<&SortSpec>,
        limit: u64,
        offset: u64,
    ) -> String {
        let target = self.qualify_table(schema, table);
        let where_clause = self.build_where_clause(filters);
        let order_clause = match sort {
            Some(s) => {
                let dir = match s.direction {
                    SortDirection::Asc => "ASC",
                    SortDirection::Desc => "DESC",
                };
                format!(" ORDER BY {} {dir}", self.quote_ident(&s.column))
            }
            None => String::new(),
        };

        match self {
            Self::MsSql => {
                let effective_order = if order_clause.is_empty() {
                    " ORDER BY (SELECT NULL)".to_string()
                } else {
                    order_clause
                };
                format!(
                    "SELECT * FROM {target}{where_clause}{effective_order} OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY"
                )
            }
            Self::Postgres | Self::MySql => {
                format!("SELECT * FROM {target}{where_clause}{order_clause} LIMIT {limit} OFFSET {offset}")
            }
        }
    }

    pub fn build_count_sql(
        self,
        schema: Option<&str>,
        table: &str,
        filters: &[RowFilter],
    ) -> String {
        let target = self.qualify_table(schema, table);
        let where_clause = self.build_where_clause(filters);
        format!("SELECT COUNT(*) FROM {target}{where_clause}")
    }

    pub fn build_where_clause(self, filters: &[RowFilter]) -> String {
        let parts: Vec<String> = filters
            .iter()
            .map(|f| {
                let col = self.quote_ident(&f.column);
                let val = f.value.as_deref().unwrap_or("");
                match f.operator {
                    FilterOperator::IsNull => format!("{col} IS NULL"),
                    FilterOperator::IsNotNull => format!("{col} IS NOT NULL"),
                    FilterOperator::Eq => format!("{col} = {}", format_filter_rhs(val)),
                    FilterOperator::Neq => format!("{col} <> {}", format_filter_rhs(val)),
                    FilterOperator::Gt => format!("{col} > {}", format_filter_rhs(val)),
                    FilterOperator::Gte => format!("{col} >= {}", format_filter_rhs(val)),
                    FilterOperator::Lt => format!("{col} < {}", format_filter_rhs(val)),
                    FilterOperator::Lte => format!("{col} <= {}", format_filter_rhs(val)),
                    FilterOperator::Contains => {
                        let escaped = escape_like(val);
                        match self {
                            Self::Postgres => format!("CAST({col} AS TEXT) ILIKE '%{escaped}%'"),
                            _ => format!("{col} LIKE '%{escaped}%'"),
                        }
                    }
                    FilterOperator::StartsWith => {
                        let escaped = escape_like(val);
                        match self {
                            Self::Postgres => format!("CAST({col} AS TEXT) ILIKE '{escaped}%'"),
                            _ => format!("{col} LIKE '{escaped}%'"),
                        }
                    }
                }
            })
            .collect();

        if parts.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", parts.join(" AND "))
        }
    }
}

pub fn quote_string(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn format_filter_rhs(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("false") {
        return trimmed.to_ascii_uppercase();
    }
    if !trimmed.is_empty()
        && trimmed.parse::<i64>().is_ok()
        && !(trimmed.len() > 1 && trimmed.starts_with('0'))
    {
        return trimmed.to_string();
    }
    quote_string(raw)
}

fn escape_like(s: &str) -> String {
    s.replace('\'', "''")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
