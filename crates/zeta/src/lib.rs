//! Zeta is an opinionated IRC bot with a bunch of plugins.
//!
//! The bundled plugins live in the `plugins` crate; their API lives in `zeta-plugin`, and the
//! registry, plugin tasks, and event dispatch that run them live in `zeta-plugin-runtime`. This
//! crate carries the IRC bot itself: the client loop and configuration.

/// Configuration loading and validation.
pub mod config;
/// Commonly used constants.
mod consts;
/// Database integration.
#[cfg(feature = "database")]
pub mod database;
mod error;
mod zeta;

pub use config::Config;
pub use error::Error;
pub use zeta::Zeta;

#[cfg(all(test, feature = "rustls"))]
mod tls_tests {
    use rustls::NamedGroup;

    /// Guards the post-quantum TLS requirement: `aws-lc-rs` is the only built-in rustls provider
    /// that offers hybrid ML-KEM key exchange, and it must remain the preferred group.
    #[test]
    fn aws_lc_provider_prefers_post_quantum() {
        assert_eq!(
            rustls::crypto::aws_lc_rs::DEFAULT_KX_GROUPS[0].name(),
            NamedGroup::X25519MLKEM768,
        );
    }
}
