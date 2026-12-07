use crate::identity::secret_key_from_hex;
use iroh::{
    Endpoint, RelayMode, RelayProtocolVersion,
    endpoint::{BindError, presets},
};
use mct_kernel::{EndpointIdText, MCT_CALL_ALPN, MCT_HELLO_ALPN, MctKernelError};
use rustls::crypto::{aws_lc_rs::kx_group::X25519MLKEM768, ring};
use serde::{Deserialize, Serialize};
use std::{error::Error as StdError, net::SocketAddr, path::PathBuf, sync::Arc};
use thiserror::Error;

pub type MotherIrohEndpointResult<T> = std::result::Result<T, MotherIrohEndpointError>;

pub(crate) fn boxed_source(
    source: impl StdError + Send + Sync + 'static,
) -> Box<dyn StdError + Send + Sync + 'static> {
    Box::new(source)
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum MotherIrohEndpointError {
    #[error("Mother Iroh endpoint config must accept at least one ALPN")]
    EmptyAcceptedAlpns,

    #[error("invalid Mother Iroh secret key hex: {reason}")]
    InvalidSecretKey { reason: String },

    #[error("Mother Iroh identity file error at {path}: {source}")]
    IdentityFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid Mother Iroh endpoint id '{value}': {source}")]
    InvalidEndpointId {
        value: String,
        #[source]
        source: Box<dyn StdError + Send + Sync + 'static>,
    },

    #[error("invalid Mother Iroh direct address '{value}': {source}")]
    InvalidDirectAddress {
        value: String,
        #[source]
        source: Box<dyn StdError + Send + Sync + 'static>,
    },

    #[error("invalid Mother Iroh relay URL '{value}': {source}")]
    InvalidRelayUrl {
        value: String,
        #[source]
        source: Box<dyn StdError + Send + Sync + 'static>,
    },

    #[error("invalid Mother Iroh bind address '{value}'")]
    InvalidBindAddr { value: String },

    #[error("bind Mother-owned Iroh endpoint")]
    Bind {
        #[source]
        source: BindError,
    },

    #[error("Mother-owned Iroh endpoint relay was not ready")]
    RelayNotReady,

    #[error("Mother-owned Iroh endpoint is closed")]
    EndpointClosed,

    #[error("Mother Iroh protocol {action} failed: {source}")]
    ProtocolIo {
        action: &'static str,
        #[source]
        source: Box<dyn StdError + Send + Sync + 'static>,
    },

    #[error("Mother Iroh protocol {action} JSON failed: {source}")]
    ProtocolJson {
        action: &'static str,
        #[source]
        source: serde_json::Error,
    },

    #[error("Mother Iroh protocol {action} provider failed: {source}")]
    ProtocolProvider {
        action: &'static str,
        #[source]
        source: Box<dyn StdError + Send + Sync + 'static>,
    },

    #[error("Mother Iroh protocol {action} kernel validation failed: {source}")]
    ProtocolKernel {
        action: &'static str,
        #[source]
        source: MctKernelError,
    },

    #[error("Mother Iroh protocol {action} payload failed: {reason:?}: {safe_message}")]
    ProtocolPayload {
        action: &'static str,
        reason: mct_kernel::PayloadIntegrityReason,
        safe_message: String,
    },

    #[error("Mother Iroh protocol {action} timed out")]
    ProtocolTimeout { action: &'static str },

    #[error("unsupported MCT ALPN '{alpn}'")]
    UnsupportedAlpn { alpn: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotherIrohEndpointLifecycle {
    Bound,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotherIrohRelayMode {
    Disabled,
    Default,
}

impl MotherIrohRelayMode {
    fn into_iroh(self) -> RelayMode {
        match self {
            Self::Disabled => RelayMode::Disabled,
            Self::Default => RelayMode::Default,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotherIrohEndpointConfig {
    pub accepted_alpns: Vec<String>,
    pub relay_mode: MotherIrohRelayMode,
    pub secret_key_hex: Option<String>,
    /// Explicit UDP sockets. Empty preserves Iroh's ephemeral IPv4 and IPv6
    /// presets. Any entry clears those presets, then binds each address once.
    /// At most one address per family; an IPv4-only pin does not leave a
    /// random IPv6 socket.
    pub bind_addrs: Vec<SocketAddr>,
}

impl MotherIrohEndpointConfig {
    pub fn local_mct() -> Self {
        Self {
            accepted_alpns: mct_alpns(),
            relay_mode: MotherIrohRelayMode::Disabled,
            secret_key_hex: None,
            bind_addrs: Vec::new(),
        }
    }

    pub fn with_administration(mut self) -> Self {
        if !self
            .accepted_alpns
            .iter()
            .any(|alpn| alpn == crate::MCT_ADMIN_ALPN)
        {
            self.accepted_alpns.push(crate::MCT_ADMIN_ALPN.into());
        }
        self
    }

    pub fn with_relay_mode(mut self, relay_mode: MotherIrohRelayMode) -> Self {
        self.relay_mode = relay_mode;
        self
    }

    pub fn with_secret_key_hex(mut self, secret_key_hex: impl Into<String>) -> Self {
        self.secret_key_hex = Some(secret_key_hex.into());
        self
    }

    pub fn with_bind_addr(mut self, bind_addr: SocketAddr) -> Self {
        self.bind_addrs.push(bind_addr);
        self
    }
}

impl Default for MotherIrohEndpointConfig {
    fn default() -> Self {
        Self::local_mct()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MotherIrohEndpointSnapshot {
    pub endpoint_id: EndpointIdText,
    pub lifecycle: MotherIrohEndpointLifecycle,
    pub accepted_alpns: Vec<String>,
    pub direct_addresses: Vec<String>,
    pub relay_urls: Vec<String>,
    pub relay_mode: MotherIrohRelayMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MotherIrohEndpointTicket {
    pub endpoint_id: EndpointIdText,
    pub direct_addresses: Vec<String>,
    pub relay_urls: Vec<String>,
}

impl MotherIrohEndpointTicket {
    pub fn from_snapshot(snapshot: &MotherIrohEndpointSnapshot) -> Self {
        Self {
            endpoint_id: snapshot.endpoint_id.clone(),
            direct_addresses: snapshot.direct_addresses.clone(),
            relay_urls: snapshot.relay_urls.clone(),
        }
    }

    pub fn to_json(&self) -> MotherIrohEndpointResult<String> {
        serde_json::to_string_pretty(self).map_err(|source| MotherIrohEndpointError::ProtocolJson {
            action: "encode endpoint ticket",
            source,
        })
    }

    pub fn from_json(json: &str) -> MotherIrohEndpointResult<Self> {
        serde_json::from_str(json).map_err(|source| MotherIrohEndpointError::ProtocolJson {
            action: "decode endpoint ticket",
            source,
        })
    }
}

/// Mother-owned Iroh endpoint lifecycle wrapper.
///
/// The raw Iroh endpoint remains private to the adapter. Public callers receive
/// transport facts only, not authority and not child-usable handles.
pub struct MotherIrohEndpoint {
    pub(crate) endpoint: Option<Endpoint>,
    snapshot: MotherIrohEndpointSnapshot,
}

impl MotherIrohEndpoint {
    pub async fn bind_local_mct() -> MotherIrohEndpointResult<Self> {
        Self::bind(MotherIrohEndpointConfig::local_mct()).await
    }

    pub async fn bind(config: MotherIrohEndpointConfig) -> MotherIrohEndpointResult<Self> {
        if config.accepted_alpns.is_empty() {
            return Err(MotherIrohEndpointError::EmptyAcceptedAlpns);
        }

        let accepted_alpns = config.accepted_alpns;
        let relay_mode = config.relay_mode;
        let mut builder = endpoint_builder(relay_mode.into_iroh())
            .alpns(alpn_bytes(&accepted_alpns))
            // One MCT request/response per connection, no unidirectional protocol.
            .transport_config(
                iroh::endpoint::QuicTransportConfig::builder()
                    .max_concurrent_bidi_streams(1u32.into())
                    .max_concurrent_uni_streams(0u32.into())
                    .stream_receive_window((128 * 1024u32).into())
                    .receive_window((128 * 1024u32).into())
                    .build(),
            );
        if matches!(relay_mode, MotherIrohRelayMode::Disabled) {
            builder = builder
                .clear_address_lookup()
                .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
                .net_report_config(iroh::endpoint::NetReportConfig::minimal());
        }
        if let Some(secret_key_hex) = config.secret_key_hex {
            builder = builder.secret_key(secret_key_from_hex(&secret_key_hex)?);
        }
        if !config.bind_addrs.is_empty() {
            builder = builder.clear_ip_transports();
            let mut seen_v4 = false;
            let mut seen_v6 = false;
            for bind_addr in config.bind_addrs {
                let duplicate = match bind_addr {
                    SocketAddr::V4(_) => {
                        let duplicate = seen_v4;
                        seen_v4 = true;
                        duplicate
                    }
                    SocketAddr::V6(_) => {
                        let duplicate = seen_v6;
                        seen_v6 = true;
                        duplicate
                    }
                };
                if duplicate {
                    return Err(MotherIrohEndpointError::InvalidBindAddr {
                        value: format!("{bind_addr} duplicates an address family"),
                    });
                }
                builder = builder.bind_addr(bind_addr).map_err(|_| {
                    MotherIrohEndpointError::InvalidBindAddr {
                        value: bind_addr.to_string(),
                    }
                })?;
            }
        }
        let endpoint = builder
            .bind()
            .await
            .map_err(|source| MotherIrohEndpointError::Bind { source })?;
        if !matches!(relay_mode, MotherIrohRelayMode::Disabled) {
            let relay_ready =
                tokio::time::timeout(std::time::Duration::from_secs(10), endpoint.online()).await;
            if relay_ready.is_err() {
                endpoint.close().await;
                return Err(MotherIrohEndpointError::RelayNotReady);
            }
        }
        let endpoint_addr = endpoint.addr();
        let snapshot = MotherIrohEndpointSnapshot {
            endpoint_id: EndpointIdText::new(endpoint.id().to_string())
                .expect("string ID literal/generated value must be non-empty"),
            lifecycle: MotherIrohEndpointLifecycle::Bound,
            accepted_alpns,
            direct_addresses: endpoint_addr
                .ip_addrs()
                .map(|addr| addr.to_string())
                .collect(),
            relay_urls: endpoint_addr
                .relay_urls()
                .map(|url| url.to_string())
                .collect(),
            relay_mode,
        };

        Ok(Self {
            endpoint: Some(endpoint),
            snapshot,
        })
    }

    /// Send-only shared handle; no bind, serve, or close authority.
    pub fn client(&self) -> MotherIrohEndpointResult<MotherIrohClient> {
        let endpoint = self
            .endpoint
            .as_ref()
            .ok_or(MotherIrohEndpointError::EndpointClosed)?;
        Ok(MotherIrohClient {
            inner: std::sync::Arc::new(Self {
                endpoint: Some(endpoint.clone()),
                snapshot: self.snapshot.clone(),
            }),
        })
    }
    pub fn snapshot(&self) -> MotherIrohEndpointSnapshot {
        self.snapshot.clone()
    }

    pub fn ticket(&self) -> MotherIrohEndpointTicket {
        MotherIrohEndpointTicket::from_snapshot(&self.snapshot)
    }

    pub async fn close(&mut self) {
        if let Some(endpoint) = self.endpoint.take() {
            endpoint.close().await;
        }
        self.snapshot.lifecycle = MotherIrohEndpointLifecycle::Closed;
    }
}

/// Cloning/dropping clients never starts or closes an endpoint.
/// Owner close shuts down the shared Iroh endpoint and all its clients.
#[derive(Clone)]
pub struct MotherIrohClient {
    pub(crate) inner: std::sync::Arc<MotherIrohEndpoint>,
}
impl std::fmt::Debug for MotherIrohClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MotherIrohClient")
            .field("endpoint_id", &self.inner.snapshot.endpoint_id)
            .finish()
    }
}
impl MotherIrohClient {
    pub fn endpoint_id(&self) -> EndpointIdText {
        self.inner.snapshot.endpoint_id.clone()
    }
}
pub(crate) fn mct_alpns() -> Vec<String> {
    vec![MCT_HELLO_ALPN.into(), MCT_CALL_ALPN.into()]
}

#[cfg(test)]
pub(crate) fn mct_alpn_bytes() -> Vec<Vec<u8>> {
    alpn_bytes(&mct_alpns())
}

pub(crate) fn alpn_bytes(alpns: &[String]) -> Vec<Vec<u8>> {
    alpns.iter().map(|alpn| alpn.as_bytes().to_vec()).collect()
}

pub(crate) fn endpoint_builder(relay_mode: RelayMode) -> iroh::endpoint::Builder {
    let mut provider = ring::default_provider();
    // Replace the list so rustls cannot negotiate the hybrid group's classical component alone.
    provider.kx_groups = vec![X25519MLKEM768];
    Endpoint::builder(presets::N0)
        .crypto_provider(Arc::new(provider))
        .relay_mode(relay_mode)
        .min_relay_protocol_version(RelayProtocolVersion::V3)
}

#[cfg(test)]
mod kex_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::{
        EndpointAddr, RelayConfig, SecretKey,
        endpoint::{NetReportConfig, PortmapperConfig},
    };
    use std::{net::Ipv4Addr, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
        time::timeout,
    };

    #[tokio::test]
    async fn endpoint_only_offers_v3_to_relay() -> anyhow::Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let relay_url: iroh::RelayUrl = format!("http://{}", listener.local_addr()?).parse()?;
        let target =
            EndpointAddr::new(SecretKey::generate().public()).with_relay_url(relay_url.clone());
        let relay_mode = RelayMode::Custom(RelayConfig::new(relay_url, None).into());
        let endpoint = endpoint_builder(relay_mode)
            .clear_address_lookup()
            .portmapper_config(PortmapperConfig::Disabled)
            .net_report_config(NetReportConfig::minimal())
            .bind()
            .await?;
        let legacy_relay = async {
            let (stream, _) = listener.accept().await?;
            let mut request = BufReader::new(stream).lines();
            let mut offered = None;
            while let Some(line) = request.next_line().await? {
                if line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("Sec-WebSocket-Protocol")
                {
                    offered = Some(value.trim().to_owned());
                }
            }
            anyhow::ensure!(
                offered.as_deref() == Some(RelayProtocolVersion::V3.to_str()),
                "expected only relay v3, got {offered:?}"
            );
            request
                .get_mut()
                .get_mut()
                .write_all(b"HTTP/1.1 426 Upgrade Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await?;
            Ok::<_, anyhow::Error>(())
        };
        let offer = timeout(Duration::from_secs(5), async {
            tokio::select! {
                result = legacy_relay => result,
                result = endpoint.connect(target, MCT_HELLO_ALPN.as_bytes()) => {
                    anyhow::bail!("expected the relay to see a protocol offer, connect returned {result:?}");
                }
            }
        }).await;
        endpoint.close().await;
        offer??;
        Ok(())
    }
}
