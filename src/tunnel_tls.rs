//! TLS 1.2 with a shared secret, for the tunnel to the iPhone. OpenSSL does all of
//! it, because rustls has no suites with a shared secret.

use std::{
    io::{self, ErrorKind},
    pin::Pin,
    ptr,
    sync::LazyLock,
};

use openssl::{
    error::ErrorStack,
    ssl::{self, Ssl, SslContext, SslMethod, SslMode, SslOptions, SslVerifyMode, SslVersion},
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_openssl::SslStream;

/// Both sides prove with the secret who they are, so there is no certificate.
const SUITES: &str = "PSK-AES256-CBC-SHA384:PSK-AES128-CBC-SHA";
/// `SSL_R_UNEXPECTED_EOF_WHILE_READING`, which `openssl` does not name.
const CLOSED: i32 = 294;
/// `SSL_OP_LEGACY_SERVER_CONNECT`, which it does not name either.
const LEGACY_SERVER: SslOptions = SslOptions::from_bits_retain(4);

/// `OPENSSL_INIT_NO_LOAD_CONFIG`, which `openssl_sys` does not name.
const NO_LOAD_CONFIG: u64 = 0x80;

/// OpenSSL reads a settings file when it is first used, from `OPENSSL_CONF` or its
/// usual place. That file is for other programs, and could break the tunnel.
/// So this has to run before anything else of OpenSSL.
fn start() -> io::Result<()> {
    static STARTED: LazyLock<bool> = LazyLock::new(|| {
        // The rest is what `openssl_sys::init` asks for.
        let options = NO_LOAD_CONFIG
            | openssl_sys::OPENSSL_INIT_LOAD_SSL_STRINGS
            | openssl_sys::OPENSSL_INIT_NO_ATEXIT;
        // SAFETY: OpenSSL allows this call at any time and from any thread. Without
        // settings, it only takes the options.
        unsafe { openssl_sys::OPENSSL_init_ssl(options, ptr::null()) == 1 }
    });
    if *STARTED {
        Ok(())
    } else {
        Err(io::Error::other("OpenSSL does not start"))
    }
}

/// Fails when the other side does not prove that it has `secret` too.
pub(crate) async fn connect<S>(stream: S, secret: &[u8]) -> io::Result<SslStream<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    start()?;
    let ssl = client(secret)?;
    let mut stream = SslStream::new(ssl, stream)?;
    Pin::new(&mut stream).connect().await.map_err(failure)?;
    Ok(stream)
}

fn client(secret: &[u8]) -> Result<Ssl, ErrorStack> {
    let mut context = SslContext::builder(SslMethod::tls_client())?;
    context.set_min_proto_version(Some(SslVersion::TLS1_2))?;
    context.set_max_proto_version(Some(SslVersion::TLS1_2))?;
    context.set_cipher_list(SUITES)?;
    context.set_verify(SslVerifyMode::PEER);
    // `LEGACY_SERVER`: the iPhone may not say that it knows RFC 5746. That protects
    // from someone who began the connection before us. Nobody can do that here
    // without the secret, and nothing is negotiated again.
    context.set_options(
        SslOptions::NO_COMPRESSION
            | SslOptions::NO_RENEGOTIATION
            | SslOptions::NO_TICKET
            | LEGACY_SERVER,
    );
    // A write that has to wait is repeated later, maybe from another place in memory.
    context.set_mode(
        SslMode::AUTO_RETRY | SslMode::ACCEPT_MOVING_WRITE_BUFFER | SslMode::ENABLE_PARTIAL_WRITE,
    );
    let secret = secret.to_vec();
    context.set_psk_client_callback(move |_, _, name, out| {
        // The name of the secret is empty. A length of 0 ends the handshake.
        name[0] = 0;
        let Some(out) = out.get_mut(..secret.len()) else {
            return Ok(0);
        };
        out.copy_from_slice(&secret);
        Ok(secret.len())
    });
    Ssl::new(&context.build())
}

fn failure(e: ssl::Error) -> io::Error {
    let is_closed = |stack: &ErrorStack| stack.errors().iter().any(|e| e.reason_code() == CLOSED);
    if e.code() == ssl::ErrorCode::ZERO_RETURN || e.ssl_error().is_some_and(is_closed) {
        return ErrorKind::UnexpectedEof.into();
    }
    match e.into_io_error() {
        Ok(e) => e,
        Err(e) if e.ssl_error().is_none() => ErrorKind::UnexpectedEof.into(),
        Err(e) => {
            let stack = e.ssl_error().map(ErrorStack::errors).unwrap_or_default();
            let why = stack.iter().find_map(|e| e.reason()).unwrap_or("no reason");
            io::Error::new(
                ErrorKind::InvalidData,
                format!("the encryption of the tunnel failed: {why}"),
            )
        }
    }
}

#[cfg(test)]
mod tests;
