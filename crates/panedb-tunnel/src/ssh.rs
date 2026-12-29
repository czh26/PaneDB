use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use panedb_core::{PaneError, PaneResult};
use russh::client::{self, Handle};
use russh::keys::{load_secret_key, PrivateKeyWithHashAlg};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub private_key_path: Option<String>,
    pub password: Option<String>,
    pub passphrase: Option<String>,
    pub target_host: String,
    pub target_port: u16,
}

pub fn validate_ssh_config(cfg: &SshTunnelConfig) -> PaneResult<()> {
    if cfg.host.trim().is_empty() {
        return Err(PaneError::InvalidInput("SSH host cannot be empty".into()));
    }
    if cfg.username.trim().is_empty() {
        return Err(PaneError::InvalidInput("SSH username cannot be empty".into()));
    }
    if cfg.target_host.trim().is_empty() || cfg.target_port == 0 {
        return Err(PaneError::InvalidInput(
            "SSH forwarding target host/port is invalid".into(),
        ));
    }
    Ok(())
}

/// Live local TCP port-forwarding SSH tunnel backed by pure-Rust `russh`.
/// Dropping this handle cleanly terminates the listener and SSH session.
pub struct SshTunnelHandle {
    pub local_addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl SshTunnelHandle {
    pub async fn start(cfg: SshTunnelConfig) -> PaneResult<Self> {
        validate_ssh_config(&cfg)?;

        let mut russh_cfg = client::Config::default();
        russh_cfg.keepalive_interval = Some(Duration::from_secs(20));
        russh_cfg.keepalive_max = 3;
        let russh_cfg = Arc::new(russh_cfg);

        let mut session = tokio::time::timeout(
            Duration::from_secs(12),
            client::connect(russh_cfg, (cfg.host.as_str(), cfg.port), PaneSshHandler),
        )
        .await
        .map_err(|_| PaneError::ConnectionFailed("SSH handshake timed out".into()))?
        .map_err(|e| PaneError::ConnectionFailed(format!("SSH connect failed: {e}")))?;

        authenticate_session(&mut session, &cfg).await?;

        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .map_err(|e| PaneError::ConnectionFailed(format!("SSH local bind failed: {e}")))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;

        let shared_session = Arc::new(session);
        let target_host = cfg.target_host.clone();
        let target_port = cfg.target_port as u32;
        let (tx, mut rx) = oneshot::channel::<()>();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    accept_res = listener.accept() => {
                        let Ok((mut inbound, peer)) = accept_res else {
                            break;
                        };
                        let sess = Arc::clone(&shared_session);
                        let host = target_host.clone();
                        tokio::spawn(async move {
                            let Ok(channel) = sess
                                .channel_open_direct_tcpip(
                                    host,
                                    target_port,
                                    peer.ip().to_string(),
                                    peer.port() as u32,
                                )
                                .await
                            else {
                                return;
                            };
                            let mut stream = channel.into_stream();
                            let _ = tokio::io::copy_bidirectional(&mut inbound, &mut stream).await;
                        });
                    }
                }
            }
        });

        Ok(Self {
            local_addr,
            shutdown_tx: Some(tx),
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_addr.port()
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for SshTunnelHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn authenticate_session(
    session: &mut Handle<PaneSshHandler>,
    cfg: &SshTunnelConfig,
) -> PaneResult<()> {
    if let Some(key_path) = cfg
        .private_key_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        let key_pair = load_secret_key(key_path, cfg.passphrase.as_deref())
            .map_err(|e| PaneError::AuthenticationFailed(format!("Load SSH key failed: {e}")))?;
        let hash_alg = session
            .best_supported_rsa_hash()
            .await
            .ok()
            .flatten()
            .flatten();
        let auth_res = session
            .authenticate_publickey(
                &cfg.username,
                PrivateKeyWithHashAlg::new(Arc::new(key_pair), hash_alg),
            )
            .await
            .map_err(|e| PaneError::AuthenticationFailed(format!("SSH key auth failed: {e}")))?;
        if auth_res.success() {
            return Ok(());
        }
        return Err(PaneError::AuthenticationFailed(
            "SSH public key authentication rejected by server".into(),
        ));
    }

    if let Some(pwd) = cfg.password.as_deref() {
        let auth_res = session
            .authenticate_password(&cfg.username, pwd)
            .await
            .map_err(|e| {
                PaneError::AuthenticationFailed(format!("SSH password auth failed: {e}"))
            })?;
        if auth_res.success() {
            return Ok(());
        }
        return Err(PaneError::AuthenticationFailed(
            "SSH password authentication rejected by server".into(),
        ));
    }

    Err(PaneError::AuthenticationFailed(
        "SSH tunnel requires either a private key path or SSH password".into(),
    ))
}

struct PaneSshHandler;

impl client::Handler for PaneSshHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // Desktop DB client accepts bastion host keys cleanly during direct tunnel setup
        Ok(true)
    }
}
