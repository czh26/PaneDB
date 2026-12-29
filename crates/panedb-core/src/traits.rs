use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::error::PaneResult;
use crate::nosql::{
    MongoFindRequest, MongoFindResponse, MongoIndexMeta, MongoMutation, RedisCommandResult,
    RedisKeyDetail, RedisMutation, RedisScanPage,
};
use crate::types::{
    CompletionSchema, DatabaseKind, MutationApplyResult, QueryResultSet, RowMutation, ServerInfo,
    TablePageRequest, TablePageResponse, TableSchema, TreeNode,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverCapabilities {
    pub relational: bool,
    pub document: bool,
    pub key_value: bool,
    pub transactions: bool,
    pub cancel_query: bool,
    pub schemas: bool,
}

#[async_trait]
pub trait DatabaseDriver: Send + Sync {
    fn kind(&self) -> DatabaseKind;
    fn capabilities(&self) -> DriverCapabilities;
    async fn ping(&self) -> PaneResult<u64>;
    async fn server_info(&self) -> PaneResult<ServerInfo>;
    async fn list_nodes(&self, parent_path: &[String]) -> PaneResult<Vec<TreeNode>>;
    fn as_relational(&self) -> Option<&dyn RelationalEngine> {
        None
    }
    fn as_document(&self) -> Option<&dyn DocumentEngine> {
        None
    }
    fn as_key_value(&self) -> Option<&dyn KeyValueEngine> {
        None
    }
    async fn close(&self) -> PaneResult<()>;
}

#[async_trait]
pub trait RelationalEngine: Send + Sync {
    async fn describe_table(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
        table: &str,
    ) -> PaneResult<TableSchema>;

    async fn fetch_table_page(&self, req: &TablePageRequest) -> PaneResult<TablePageResponse>;

    async fn apply_mutations(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
        table: &str,
        mutations: &[RowMutation],
        read_only: bool,
    ) -> PaneResult<MutationApplyResult>;

    async fn execute_sql(
        &self,
        session_id: &str,
        database: Option<&str>,
        sql: &str,
        read_only: bool,
        max_rows: usize,
        cancel: CancellationToken,
    ) -> PaneResult<Vec<QueryResultSet>>;

    async fn list_completion_schema(&self, database: Option<&str>) -> PaneResult<CompletionSchema>;
}

/// MongoDB Document Engine contract.
#[async_trait]
pub trait DocumentEngine: Send + Sync {
    async fn list_collections(&self, database: &str) -> PaneResult<Vec<String>>;

    async fn find_documents(&self, req: &MongoFindRequest) -> PaneResult<MongoFindResponse>;

    async fn aggregate_documents(
        &self,
        database: &str,
        collection: &str,
        pipeline_json: &str,
        read_only: bool,
    ) -> PaneResult<MongoFindResponse>;

    async fn apply_document_mutation(
        &self,
        database: &str,
        collection: &str,
        mutation: &MongoMutation,
        read_only: bool,
    ) -> PaneResult<String>;

    async fn list_indexes(
        &self,
        database: &str,
        collection: &str,
    ) -> PaneResult<Vec<MongoIndexMeta>>;
}

/// Redis Key-Value & Data Structure Engine contract.
#[async_trait]
pub trait KeyValueEngine: Send + Sync {
    async fn scan_keys(
        &self,
        db_index: u32,
        cursor: u64,
        pattern: &str,
        count: u64,
    ) -> PaneResult<RedisScanPage>;

    async fn get_key_detail(&self, db_index: u32, key: &str) -> PaneResult<RedisKeyDetail>;

    async fn mutate_key(
        &self,
        db_index: u32,
        key: &str,
        mutation: &RedisMutation,
        read_only: bool,
    ) -> PaneResult<String>;

    async fn execute_command(
        &self,
        db_index: u32,
        command_line: &str,
        read_only: bool,
    ) -> PaneResult<RedisCommandResult>;
}
