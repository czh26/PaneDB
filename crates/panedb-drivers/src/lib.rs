use std::sync::Arc;

use async_trait::async_trait;
use panedb_core::{
    ConnectionConfig, ConnectionSecrets, DatabaseDriver, DatabaseKind, DocumentEngine,
    DriverCapabilities, KeyValueEngine, PaneError, PaneResult, RelationalEngine, ServerInfo,
    TreeNode,
};
use panedb_tunnel::{SshTunnelConfig, SshTunnelHandle};
use tokio::sync::Mutex;

pub mod io;
#[cfg(feature = "localfile")]
pub mod localfile;
#[cfg(feature = "mongodb")]
pub mod mongo;
#[cfg(feature = "mssql")]
pub mod mssql;
#[cfg(feature = "mysql")]
pub mod mysql;
#[cfg(feature = "postgres")]
pub mod postgres;
#[cfg(feature = "redis")]
pub mod redis_driver;

pub async fn connect_driver(
    mut config: ConnectionConfig,
    secrets: ConnectionSecrets,
) -> PaneResult<Arc<dyn DatabaseDriver>> {
    // Transparently wrap ANY of the 5 database engines in a pure-Rust `russh` SSH tunnel
    let tunnel_handle = if config.ssh_enabled && config.kind != DatabaseKind::LocalFile {
        let ssh_host = config.ssh_host.clone().unwrap_or_default();
        let ssh_port = config.ssh_port.unwrap_or(22);
        let ssh_username = config.ssh_username.clone().unwrap_or_default();
        let handle = SshTunnelHandle::start(SshTunnelConfig {
            host: ssh_host,
            port: ssh_port,
            username: ssh_username,
            private_key_path: config.ssh_key_path.clone(),
            password: secrets.ssh_password.clone(),
            passphrase: secrets.ssh_passphrase.clone(),
            target_host: config.host.clone(),
            target_port: config.port,
        })
        .await?;
        config.host = "127.0.0.1".to_string();
        config.port = handle.local_port();
        Some(handle)
    } else {
        None
    };

    let inner: Arc<dyn DatabaseDriver> = match config.kind {
        #[cfg(feature = "postgres")]
        DatabaseKind::PostgreSql => {
            Arc::new(postgres::PostgresDriver::connect(config, secrets).await?)
        }
        #[cfg(feature = "mysql")]
        DatabaseKind::MySql => Arc::new(mysql::MySqlDriver::connect(config, secrets).await?),
        #[cfg(feature = "mssql")]
        DatabaseKind::SqlServer => {
            Arc::new(mssql::SqlServerDriver::connect(config, secrets).await?)
        }
        #[cfg(feature = "redis")]
        DatabaseKind::Redis => Arc::new(redis_driver::RedisDriver::connect(config, secrets).await?),
        #[cfg(feature = "mongodb")]
        DatabaseKind::MongoDb => Arc::new(mongo::MongoDriver::connect(config, secrets).await?),
        #[cfg(feature = "localfile")]
        DatabaseKind::LocalFile => Arc::new(localfile::LocalFileDriver::new()),
        #[allow(unreachable_patterns)]
        other => {
            return Err(PaneError::UnsupportedOperation(format!(
                "Driver {:?} is not enabled in this build",
                other
            )));
        }
    };

    if let Some(tunnel) = tunnel_handle {
        Ok(Arc::new(TunneledDriver {
            inner,
            tunnel: Mutex::new(Some(tunnel)),
        }))
    } else {
        Ok(inner)
    }
}

struct TunneledDriver {
    inner: Arc<dyn DatabaseDriver>,
    tunnel: Mutex<Option<SshTunnelHandle>>,
}

#[async_trait]
impl DatabaseDriver for TunneledDriver {
    fn kind(&self) -> DatabaseKind {
        self.inner.kind()
    }
    fn capabilities(&self) -> DriverCapabilities {
        self.inner.capabilities()
    }
    async fn ping(&self) -> PaneResult<u64> {
        self.inner.ping().await
    }
    async fn server_info(&self) -> PaneResult<ServerInfo> {
        self.inner.server_info().await
    }
    async fn list_nodes(&self, parent_path: &[String]) -> PaneResult<Vec<TreeNode>> {
        self.inner.list_nodes(parent_path).await
    }
    fn as_relational(&self) -> Option<&dyn RelationalEngine> {
        self.inner.as_relational()
    }
    fn as_document(&self) -> Option<&dyn DocumentEngine> {
        self.inner.as_document()
    }
    fn as_key_value(&self) -> Option<&dyn KeyValueEngine> {
        self.inner.as_key_value()
    }
    async fn close(&self) -> PaneResult<()> {
        let res = self.inner.close().await;
        if let Some(mut t) = self.tunnel.lock().await.take() {
            t.stop();
        }
        res
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "localfile")]
    #[tokio::test]
    async fn local_file_engine_queries_csv_and_json_with_sql() {
        use super::localfile::LocalFileDriver;
        use panedb_core::RelationalEngine;
        use tokio_util::sync::CancellationToken;

        let dir = std::env::temp_dir();
        let csv_path = dir.join(format!("panedb_test_{}.csv", uuid::Uuid::new_v4().simple()));
        let json_path = dir.join(format!("panedb_test_{}.json", uuid::Uuid::new_v4().simple()));

        std::fs::write(&csv_path, "id,dept,amount\n1,eng,100\n2,eng,250\n3,sales,90\n").unwrap();
        std::fs::write(
            &json_path,
            r#"[{"dept":"eng","lead":"Alice"},{"dept":"sales","lead":"Bob"}]"#,
        )
        .unwrap();

        let drv = LocalFileDriver::new();
        let csv_info = drv.mount_file(csv_path.to_str().unwrap()).await.unwrap();
        let json_info = drv.mount_file(json_path.to_str().unwrap()).await.unwrap();

        let sql = format!(
            "SELECT j.lead, SUM(c.amount) AS total FROM {} c JOIN {} j ON c.dept = j.dept GROUP BY j.lead ORDER BY total DESC",
            csv_info.table_name, json_info.table_name
        );
        let sets = drv
            .execute_sql("s1", None, &sql, true, 100, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].rows.len(), 2);
        assert_eq!(sets[0].rows[0][0].to_display_string(), "Alice");
        assert_eq!(sets[0].rows[0][1].to_display_string(), "350");

        let _ = drv.unmount_file(&csv_info.table_name).await;
        let _ = drv.unmount_file(&json_info.table_name).await;
        let _ = std::fs::remove_file(csv_path);
        let _ = std::fs::remove_file(json_path);
    }
}
