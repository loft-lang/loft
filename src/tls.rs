// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I77 — Registry / manifest / lockfile resolution (the TLS trust every HTTPS request uses)

//! The one TLS client configuration every HTTPS request loft makes uses.
//!
//! It trusts what the machine trusts: the bundled Mozilla roots (`webpki-roots`) PLUS the
//! platform's store, read by `rustls-native-certs` — the system bundle, or `SSL_CERT_FILE` /
//! `SSL_CERT_DIR` when set, as curl and git read them.  A TLS-inspecting proxy whose CA is
//! installed there is therefore trusted here too.  Certificates are always validated; there
//! is no switch that turns that off.
//!
//! ureq's own default trusts the bundled roots only, and its `native-certs` feature REPLACES
//! them with the platform's rather than adding to them, so the store is built here and every
//! agent is made by [`agent_builder`].

use std::sync::{Arc, OnceLock};

/// The crypto provider every TLS configuration loft makes is built on — the client here, and
/// the servers its tests stand up.  It is *ring*, the provider loft builds on every target.
/// rustls 0.23.48 deprecates it because *ring* has no post-quantum key exchange; moving to
/// aws-lc-rs (which prefers `X25519MLKEM768`) is an open decision, so the choice lives in this
/// one function.
#[must_use]
pub fn provider() -> rustls::crypto::CryptoProvider {
    #[expect(
        deprecated,
        reason = "ring stays loft's TLS provider until the move to a post-quantum one is decided"
    )]
    rustls::crypto::ring::default_provider()
}

/// The shared client config, built once per process: the platform store is read from disk.
/// The web library's WebSocket client wraps its `wss://` sockets in it too.
pub(crate) fn client_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            let native = rustls_native_certs::load_native_certs();
            let (_, unusable) = roots.add_parsable_certificates(native.certs);
            // A source that could not be read, or a certificate in it that rustls cannot use,
            // is skipped: the bundled roots still stand, and one bad entry in a system bundle
            // must not stop every download.  Said once, because a proxy CA that silently fails
            // to load is exactly what someone debugging an UnknownIssuer needs to see.  The
            // notes carry no value read from the store: what the store holds is not loft's to
            // print, and where it lives is `SSL_CERT_FILE` / `SSL_CERT_DIR` or the system path.
            if !native.errors.is_empty() {
                eprintln!(
                    "loft: a certificate source in the machine's trust store could not be read \
                     and is skipped (check SSL_CERT_FILE / SSL_CERT_DIR)"
                );
            }
            if unusable > 0 {
                eprintln!(
                    "loft: a certificate in the machine's trust store could not be used and is \
                     skipped"
                );
            }
            Arc::new(
                rustls::ClientConfig::builder_with_provider(provider().into())
                    .with_protocol_versions(&[&rustls::version::TLS12, &rustls::version::TLS13])
                    .expect("the ring provider supports TLS 1.2 and 1.3")
                    .with_root_certificates(roots)
                    .with_no_client_auth(),
            )
        })
        .clone()
}

/// An agent builder carrying the shared TLS config.  Every HTTPS client in loft starts here
/// and adds its own timeouts.
#[must_use]
pub(crate) fn agent_builder() -> ureq::AgentBuilder {
    ureq::AgentBuilder::new().tls_config(client_config())
}
