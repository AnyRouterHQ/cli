//! TLS client config shared by ureq (HTTPS) and tungstenite (relay websocket).
//!
//! Both run on the rustls aws-lc-rs provider with the `prefer-post-quantum`
//! feature, so the ClientHello offers the hybrid X25519MLKEM768 group first. A
//! server without it picks the X25519 key share the client already sent, with
//! no HelloRetryRequest, and the handshake still completes.
//!
//! ureq builds its own ring config unless it is handed one, and tungstenite's
//! fallback needs a process default provider, so callers pass this config
//! explicitly and nothing is installed globally.

use std::sync::{Arc, OnceLock};

use rustls::crypto::aws_lc_rs;
use rustls::{ClientConfig, RootCertStore};

/// The one client config: aws-lc-rs provider, webpki roots, no client auth.
pub(crate) fn client_config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            let config =
                ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                    .with_safe_default_protocol_versions()
                    .expect("aws-lc-rs supports the default TLS protocol versions")
                    .with_root_certificates(roots)
                    .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::crypto::CryptoProvider;
    use rustls::NamedGroup;

    fn group_names(provider: &CryptoProvider) -> Vec<NamedGroup> {
        provider.kx_groups.iter().map(|g| g.name()).collect()
    }

    /// The supported_groups of the ClientHello that `config` puts on the wire.
    fn offered_groups(config: Arc<ClientConfig>) -> Vec<u16> {
        let mut conn = rustls::ClientConnection::new(config, "example.com".try_into().unwrap())
            .expect("client connection");
        let mut hello = Vec::new();
        conn.write_tls(&mut hello).expect("write ClientHello");
        // Record header (5), handshake header (4), version (2), random (32).
        let mut at = 5 + 4 + 2 + 32;
        for width in [1, 2, 1] {
            // session id, cipher suites, compression methods
            let len = hello[at..at + width]
                .iter()
                .fold(0usize, |n, b| (n << 8) | *b as usize);
            at += width + len;
        }
        let end = at + 2 + (((hello[at] as usize) << 8) | hello[at + 1] as usize);
        at += 2;
        while at < end {
            let kind = u16::from_be_bytes([hello[at], hello[at + 1]]);
            let len = u16::from_be_bytes([hello[at + 2], hello[at + 3]]) as usize;
            let body = &hello[at + 4..at + 4 + len];
            const SUPPORTED_GROUPS: u16 = 10;
            if kind == SUPPORTED_GROUPS {
                return body[2..]
                    .chunks(2)
                    .map(|g| u16::from_be_bytes([g[0], g[1]]))
                    .collect();
            }
            at += 4 + len;
        }
        panic!("ClientHello has no supported_groups extension");
    }

    #[test]
    fn provider_offers_hybrid_group_first() {
        let groups = group_names(&aws_lc_rs::default_provider());
        assert_eq!(groups.first(), Some(&NamedGroup::X25519MLKEM768));
        // A classical group stays available for servers without ML-KEM.
        assert!(groups.contains(&NamedGroup::X25519));
    }

    #[test]
    fn client_hello_offers_hybrid_group_first_then_x25519() {
        let groups = offered_groups(client_config());
        assert_eq!(groups.first(), Some(&u16::from(NamedGroup::X25519MLKEM768)));
        assert!(groups.contains(&u16::from(NamedGroup::X25519)));
    }
}
