use super::*;
use anyhow::{Context, Result, ensure};
use iroh::endpoint::{ConnectError, ConnectingError, Connection, ConnectionError};
use noq::{TransportErrorCode, crypto::rustls::HandshakeData};
use rustls::{AlertDescription, NamedGroup, crypto::ring};
use std::{net::Ipv4Addr, sync::Arc, time::Duration};
use tokio::time::timeout;

const HANDSHAKE_LIMIT: Duration = Duration::from_secs(5);

fn loopback_addr() -> SocketAddr {
    (Ipv4Addr::LOCALHOST, 0).into()
}

async fn bind_mct_loopback() -> Result<MotherIrohEndpoint> {
    Ok(MotherIrohEndpoint::bind(
        MotherIrohEndpointConfig::local_mct().with_bind_addr(loopback_addr()),
    )
    .await?)
}

async fn accept_handshake(endpoint: &Endpoint) -> Result<Connection> {
    Ok(endpoint
        .accept()
        .await
        .context("receive loopback connection")?
        .accept()?
        .await?)
}

#[tokio::test]
async fn mct_endpoints_negotiate_x25519mlkem768() -> Result<()> {
    let mut server = bind_mct_loopback().await?;
    let mut client = bind_mct_loopback().await?;
    let server_endpoint = server.endpoint.as_ref().context("server endpoint")?;
    let client_endpoint = client.endpoint.as_ref().context("client endpoint")?;
    let result = timeout(HANDSHAKE_LIMIT, async {
        let (outgoing, incoming) = tokio::try_join!(
            async {
                Ok(client_endpoint
                    .connect(server_endpoint.addr(), MCT_HELLO_ALPN.as_bytes())
                    .await?)
            },
            accept_handshake(server_endpoint),
        )?;
        for connection in [outgoing, incoming] {
            let data = connection
                .handshake_data()
                .and_then(|data| data.downcast::<HandshakeData>().ok())
                .context("read rustls handshake data")?;
            ensure!(
                data.negotiated_key_exchange_group == Some(NamedGroup::X25519MLKEM768),
                "expected hybrid key exchange, got {:?}",
                data.negotiated_key_exchange_group,
            );
        }
        let relay_groups = client_endpoint
            .tls_config()
            .crypto_provider()
            .kx_groups
            .as_slice();
        ensure!(
            matches!(relay_groups, [group] if group.name() == NamedGroup::X25519MLKEM768),
            "Iroh's relay HTTPS client must use the same hybrid-only provider",
        );
        Ok::<_, anyhow::Error>(())
    })
    .await;
    tokio::join!(client.close(), server.close());
    result?
}

#[tokio::test]
async fn mct_refuses_classical_x25519_only_peer() -> Result<()> {
    let mut server = bind_mct_loopback().await?;
    let server_endpoint = server.endpoint.as_ref().context("server endpoint")?;
    let mut provider = ring::default_provider();
    provider.kx_groups = vec![ring::kx_group::X25519];
    let client = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .crypto_provider(Arc::new(provider))
        .clear_ip_transports()
        .bind_addr(loopback_addr())?
        .bind()
        .await?;
    let result = timeout(HANDSHAKE_LIMIT, async {
        tokio::join!(
            client.connect(server_endpoint.addr(), MCT_HELLO_ALPN.as_bytes()),
            accept_handshake(server_endpoint),
        )
    })
    .await;
    tokio::join!(client.close(), server.close());
    let (outgoing, incoming) =
        result.context("classical peer should receive a close before the test deadline")?;
    ensure!(incoming.is_err(), "MCT accepted an X25519-only peer");
    ensure!(
        matches!(
            &outgoing,
            Err(ConnectError::Connecting {
                source: ConnectingError::ConnectionError {
                    source: ConnectionError::ConnectionClosed(close),
                    ..
                },
                ..
            }) if close.error_code == TransportErrorCode::crypto(u8::from(AlertDescription::HandshakeFailure))
        ),
        "expected the peer to receive a TLS handshake-failure close, got {outgoing:?}",
    );
    Ok(())
}
