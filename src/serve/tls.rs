//! HTTPS with a certificate from the owner, for example from `tailscale cert`.
//! Without one, there is [`certificate`](super::certificate).

use std::{path::Path, sync::Arc};

use rustls::{
    ConfigBuilder, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::WantsServerCert,
};

use super::private;
use crate::phone::{Error, Result};

fn bad(what: &str, e: &dyn std::fmt::Display) -> Error {
    Error::Invalid(format!("not started: cannot use the {what}: {e}"))
}

pub fn load(cert: &Path, key: &Path) -> Result<Arc<ServerConfig>> {
    let certs = CertificateDer::pem_file_iter(cert)
        .and_then(Iterator::collect::<std::result::Result<Vec<_>, _>>)
        .map_err(|e| bad("certificate", &e))?;
    private::check_file(key).map_err(|e| bad("certificate's key", &e))?;
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| bad("certificate's key", &e))?;
    let config = builder()?
        .with_single_cert(certs, key)
        .map_err(|e| bad("certificate", &e))?;
    Ok(finish(config))
}

pub fn builder() -> Result<ConfigBuilder<ServerConfig, WantsServerCert>> {
    // The alternative needs a C toolchain with CMake on Windows.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| bad("TLS library", &e))?
        .with_no_client_auth())
}

pub fn finish(mut config: ServerConfig) -> Arc<ServerConfig> {
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(config)
}
