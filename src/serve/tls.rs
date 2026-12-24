//! HTTPS with a certificate from the owner, for example from `tailscale cert`.

use std::{path::Path, sync::Arc};

use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};

use super::private;
use crate::phone::{Error, Result};

pub fn load(cert: &Path, key: &Path) -> Result<Arc<ServerConfig>> {
    let bad = |what: &str, e: &dyn std::fmt::Display| {
        Error::Invalid(format!("not started: cannot use the {what}: {e}"))
    };
    let certs = CertificateDer::pem_file_iter(cert)
        .and_then(Iterator::collect::<std::result::Result<Vec<_>, _>>)
        .map_err(|e| bad("certificate", &e))?;
    private::check_file(key).map_err(|e| bad("certificate's key", &e))?;
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| bad("certificate's key", &e))?;
    // The alternative needs a C toolchain with CMake on Windows.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| bad("TLS library", &e))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| bad("certificate", &e))?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}
