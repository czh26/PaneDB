use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::TryStreamExt;
use mongodb::bson::{doc, Bson, Document};
use mongodb::options::{ClientOptions, Tls, TlsOptions};
use mongodb::Client;
use panedb_core::{
    check_mongo_pipeline_read_only, ConnectionConfig, ConnectionSecrets, DatabaseDriver,
    DatabaseKind, DocumentEngine, DriverCapabilities, MongoDocumentItem, MongoFindRequest,
    MongoFindResponse, MongoIndexMeta, MongoMutation, PaneError, PaneResult, ServerInfo, SslMode,
    TreeNode, TreeNodeKind,
};

pub struct MongoDriver {
    config: ConnectionConfig,
    client: Client,
}

impl MongoDriver {
    pub async fn connect(
        config: ConnectionConfig,
        secrets: ConnectionSecrets,
    ) -> PaneResult<Self> {
        let uri = build_mongo_uri(&config, &secrets);
        let mut opts = ClientOptions::parse(uri)
            .await
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;
        opts.connect_timeout = Some(Duration::from_secs(10));
        opts.server_selection_timeout = Some(Duration::from_secs(10));
        opts.app_name = Some("PaneDB".into());

        match config.ssl_mode {
            SslMode::Disable => {
                opts.tls = Some(Tls::Disabled);
            }
            SslMode::Prefer | SslMode::Require => {
                opts.tls = Some(Tls::Enabled(
                    TlsOptions::builder()
                        .allow_invalid_certificates(true)
                        .build(),
                ));
            }
            SslMode::VerifyCa | SslMode::VerifyFull => {
                opts.tls = Some(Tls::Enabled(TlsOptions::default()));
            }
        }

        let client = Client::with_options(opts)
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;

        // Verify connectivity eagerly
        client
            .database(config.database.as_deref().unwrap_or("admin"))
            .run_command(doc! { "ping": 1 })
            .await
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;

        Ok(Self { config, client })
    }
}

fn build_mongo_uri(config: &ConnectionConfig, secrets: &ConnectionSecrets) -> String {
    let auth = match (
        config.username.trim(),
        secrets.password.as_deref().filter(|p| !p.is_empty()),
    ) {
        (u, Some(p)) if !u.is_empty() => format!("{}:{}@", pct_encode(u), pct_encode(p)),
        (u, None) if !u.is_empty() => format!("{}@", pct_encode(u)),
        _ => String::new(),
    };
    let db = config
        .database
        .as_deref()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or("admin");
    format!(
        "mongodb://{auth}{}:{}/{db}?authSource={db}",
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
impl DatabaseDriver for MongoDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::MongoDb
    }

    fn capabilities(&self) -> DriverCapabilities {
        DriverCapabilities {
            relational: false,
            document: true,
            key_value: false,
            transactions: false,
            cancel_query: false,
            schemas: false,
        }
    }

    async fn ping(&self) -> PaneResult<u64> {
        let start = Instant::now();
        self.client
            .database("admin")
            .run_command(doc! { "ping": 1 })
            .await
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;
        Ok(start.elapsed().as_millis() as u64)
    }

    async fn server_info(&self) -> PaneResult<ServerInfo> {
        let start = Instant::now();
        let res = self
            .client
            .database(self.config.database.as_deref().unwrap_or("admin"))
            .run_command(doc! { "buildInfo": 1 })
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let version = res
            .get_str("version")
            .map(|v| format!("MongoDB {v}"))
            .unwrap_or_else(|_| "MongoDB".into());

        Ok(ServerInfo {
            version,
            kind: DatabaseKind::MongoDb,
            latency_ms: start.elapsed().as_millis() as u64,
            read_only_server: false,
        })
    }

    async fn list_nodes(&self, parent_path: &[String]) -> PaneResult<Vec<TreeNode>> {
        match parent_path {
            [] => {
                let dbs = self
                    .client
                    .list_database_names()
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                Ok(dbs
                    .into_iter()
                    .map(|name| TreeNode {
                        id: format!("mongo_db:{name}"),
                        label: name.clone(),
                        kind: TreeNodeKind::Database,
                        path: vec![name],
                        has_children: true,
                        meta: None,
                    })
                    .collect())
            }
            [db] => {
                let mut cursor = self
                    .client
                    .database(db)
                    .list_collections()
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                let mut nodes = Vec::new();
                while let Some(spec) = cursor
                    .try_next()
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?
                {
                    let name = spec.name;
                    let kind = match spec.collection_type {
                        mongodb::results::CollectionType::View => TreeNodeKind::View,
                        _ => TreeNodeKind::Collection,
                    };
                    nodes.push(TreeNode {
                        id: format!("mongo_coll:{db}:{name}"),
                        label: name.clone(),
                        kind,
                        path: vec![db.clone(), name],
                        has_children: false,
                        meta: None,
                    });
                }
                nodes.sort_by(|a, b| a.label.cmp(&b.label));
                Ok(nodes)
            }
            _ => Ok(Vec::new()),
        }
    }

    fn as_document(&self) -> Option<&dyn DocumentEngine> {
        Some(self)
    }

    async fn close(&self) -> PaneResult<()> {
        Ok(())
    }
}

#[async_trait]
impl DocumentEngine for MongoDriver {
    async fn list_collections(&self, database: &str) -> PaneResult<Vec<String>> {
        self.client
            .database(database)
            .list_collection_names()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))
    }

    async fn find_documents(&self, req: &MongoFindRequest) -> PaneResult<MongoFindResponse> {
        let start = Instant::now();
        let coll = self
            .client
            .database(&req.database)
            .collection::<Document>(&req.collection);

        let filter = parse_optional_doc(req.filter_json.as_deref())?;
        let sort = parse_optional_doc(req.sort_json.as_deref())?;
        let projection = parse_optional_doc(req.projection_json.as_deref())?;

        let mut action = coll
            .find(filter.clone())
            .skip(req.skip)
            .limit(req.limit.clamp(1, 500));
        if !sort.is_empty() {
            action = action.sort(sort);
        }
        if !projection.is_empty() {
            action = action.projection(projection);
        }

        let cursor = action
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
        let docs: Vec<Document> = cursor
            .try_collect()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let total_count = coll.count_documents(filter).await.ok();

        Ok(build_mongo_response(
            &req.database,
            &req.collection,
            docs,
            total_count,
            start.elapsed().as_millis() as u64,
        ))
    }

    async fn aggregate_documents(
        &self,
        database: &str,
        collection: &str,
        pipeline_json: &str,
        read_only: bool,
    ) -> PaneResult<MongoFindResponse> {
        if read_only || self.config.read_only {
            check_mongo_pipeline_read_only(pipeline_json)?;
        }

        let start = Instant::now();
        let pipeline: Vec<Document> = serde_json::from_str(pipeline_json)
            .map_err(|e| PaneError::InvalidInput(format!("Invalid aggregation pipeline: {e}")))?;

        let coll = self
            .client
            .database(database)
            .collection::<Document>(collection);
        let cursor = coll
            .aggregate(pipeline)
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
        let docs: Vec<Document> = cursor
            .try_collect()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let total = Some(docs.len() as u64);
        Ok(build_mongo_response(
            database,
            collection,
            docs,
            total,
            start.elapsed().as_millis() as u64,
        ))
    }

    async fn apply_document_mutation(
        &self,
        database: &str,
        collection: &str,
        mutation: &MongoMutation,
        read_only: bool,
    ) -> PaneResult<String> {
        if read_only || self.config.read_only {
            return Err(PaneError::ReadOnlyViolation(
                "Connection is in read-only mode".into(),
            ));
        }

        let coll = self
            .client
            .database(database)
            .collection::<Document>(collection);

        match mutation {
            MongoMutation::Insert { document_ejson } => {
                let doc: Document = serde_json::from_str(document_ejson)
                    .map_err(|e| PaneError::InvalidInput(format!("Invalid EJSON document: {e}")))?;
                let res = coll
                    .insert_one(doc)
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                Ok(format!("Inserted document _id={}", res.inserted_id))
            }
            MongoMutation::Replace {
                id_ejson,
                document_ejson,
            } => {
                let id_bson: Bson = serde_json::from_str(id_ejson)
                    .map_err(|e| PaneError::InvalidInput(format!("Invalid _id EJSON: {e}")))?;
                let mut doc: Document = serde_json::from_str(document_ejson)
                    .map_err(|e| PaneError::InvalidInput(format!("Invalid EJSON document: {e}")))?;
                doc.insert("_id", id_bson.clone());
                let res = coll
                    .replace_one(doc! { "_id": id_bson }, doc)
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                Ok(format!(
                    "Matched {} / modified {} document(s)",
                    res.matched_count, res.modified_count
                ))
            }
            MongoMutation::Delete { id_ejson } => {
                let id_bson: Bson = serde_json::from_str(id_ejson)
                    .map_err(|e| PaneError::InvalidInput(format!("Invalid _id EJSON: {e}")))?;
                let res = coll
                    .delete_one(doc! { "_id": id_bson })
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                Ok(format!("Deleted {} document(s)", res.deleted_count))
            }
        }
    }

    async fn list_indexes(
        &self,
        database: &str,
        collection: &str,
    ) -> PaneResult<Vec<MongoIndexMeta>> {
        let coll = self
            .client
            .database(database)
            .collection::<Document>(collection);
        let cursor = coll
            .list_indexes()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
        let models: Vec<mongodb::IndexModel> = cursor
            .try_collect()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        Ok(models
            .into_iter()
            .map(|m| {
                let opts = m.options.unwrap_or_default();
                let keys_json = serde_json::to_string(&m.keys).unwrap_or_else(|_| "{}".into());
                MongoIndexMeta {
                    name: opts.name.unwrap_or_else(|| keys_json.clone()),
                    keys_json,
                    unique: opts.unique.unwrap_or(false),
                    sparse: opts.sparse.unwrap_or(false),
                }
            })
            .collect())
    }
}

fn parse_optional_doc(raw: Option<&str>) -> PaneResult<Document> {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Document::new());
    };
    serde_json::from_str::<Document>(text)
        .map_err(|e| PaneError::InvalidInput(format!("Invalid MongoDB EJSON: {e}")))
}

fn build_mongo_response(
    database: &str,
    collection: &str,
    docs: Vec<Document>,
    total_count: Option<u64>,
    elapsed_ms: u64,
) -> MongoFindResponse {
    let mut col_set: BTreeSet<String> = BTreeSet::new();
    let mut items = Vec::with_capacity(docs.len());

    for doc in docs {
        let id_bson = doc.get("_id").cloned().unwrap_or(Bson::Null);
        let id_display = bson_short_display(&id_bson);
        let id_ejson = serde_json::to_string(&id_bson.into_relaxed_extjson())
            .unwrap_or_else(|_| "null".into());

        let mut flat_preview = BTreeMap::new();
        for (k, v) in &doc {
            col_set.insert(k.clone());
            flat_preview.insert(k.clone(), bson_short_display(v));
        }

        let ejson_val = Bson::Document(doc).into_relaxed_extjson();
        let ejson = serde_json::to_string_pretty(&ejson_val).unwrap_or_else(|_| "{}".into());

        items.push(MongoDocumentItem {
            id_display,
            id_ejson,
            ejson,
            flat_preview,
        });
    }

    let mut inferred_columns = Vec::with_capacity(col_set.len());
    if col_set.remove("_id") {
        inferred_columns.push("_id".into());
    }
    inferred_columns.extend(col_set);

    MongoFindResponse {
        database: database.to_string(),
        collection: collection.to_string(),
        documents: items,
        inferred_columns,
        total_count,
        elapsed_ms,
    }
}

fn bson_short_display(b: &Bson) -> String {
    match b {
        Bson::Null => "null".into(),
        Bson::Boolean(v) => v.to_string(),
        Bson::Int32(i) => i.to_string(),
        Bson::Int64(i) => i.to_string(),
        Bson::Double(d) => d.to_string(),
        Bson::String(s) => s.clone(),
        Bson::ObjectId(oid) => format!("ObjectId(\"{oid}\")"),
        Bson::DateTime(dt) => dt.try_to_rfc3339_string().unwrap_or_else(|_| dt.to_string()),
        Bson::Decimal128(d) => d.to_string(),
        Bson::Array(arr) => format!("[{} items]", arr.len()),
        Bson::Document(d) => format!("{{{} fields}}", d.len()),
        Bson::Binary(bin) => format!("<Binary {} B>", bin.bytes.len()),
        other => other.to_string(),
    }
}
