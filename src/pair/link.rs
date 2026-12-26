//! What the computer near the iPhone and the one with the agent say to each other.
//!
//! The connection is TLS 1.3. The text that the owner gives to the agent has the hash of
//! the only certificate that counts, and a secret that is good for one connection. So a
//! proxy on the way learns nothing and cannot take part.

use std::{
    io,
    net::{IpAddr, SocketAddr},
    str::FromStr,
    sync::Arc,
    time::Duration,
};

use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD as B64};
use rcgen::{CertificateParams, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::{
    CertificateError, ClientConfig, ConnectionCommon, DigitallySignedStruct, ServerConfig,
    SignatureScheme,
    client::{
        Resumption,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{CryptoProvider, verify_tls13_signature},
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    version::TLS13,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};

use super::{AGENT_NAME, Event, MAGIC};
use crate::{
    phone::{Error, Result},
    serve::state::secret,
};

/// Both sides must have the same one.
pub(super) const VERSION: u32 = 1;
/// How long either side may take to say who it is.
pub(super) const GREETING: Duration = Duration::from_secs(10);
/// Everything ends then, whatever is going on.
pub(super) const LIFE: Duration = Duration::from_secs(10 * 60);
/// This many iPhones can be connected at once.
pub(super) const PHONES: usize = 8;
const SENDING: Duration = Duration::from_secs(10);
/// Of one thing that is said, in bytes.
const LONGEST: usize = 32 * 1024;
/// Of one message of the pairing. They are a few hundred bytes.
const LONGEST_MESSAGE: usize = 16 * 1024;

#[cfg(test)]
thread_local! {
    /// Everything that either side said to the other in this test.
    pub(super) static SAID: std::cell::RefCell<Vec<String>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

/// What the owner gives to the agent. It has no `Debug`, because it is a secret.
pub struct Invitation {
    pub(super) address: SocketAddr,
    /// SHA-256 of the certificate.
    pub(super) certificate: [u8; 32],
    pub(super) secret: String,
}

impl Invitation {
    pub(super) fn new(address: SocketAddr, certificate: [u8; 32]) -> Self {
        Self {
            address,
            certificate,
            secret: secret(),
        }
    }

    /// One word. [`Invitation::from_str`] reads it.
    pub fn text(&self) -> String {
        let certificate = B64.encode(self.certificate);
        format!("{}/{certificate}/{}", self.address, self.secret)
    }
}

impl FromStr for Invitation {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let read = || {
            let mut parts = text.trim().split('/');
            let address = parts.next()?.parse().ok()?;
            let certificate = B64.decode(parts.next()?).ok()?.try_into().ok()?;
            let secret = parts.next()?;
            let is_whole = secret.len() == 43 && parts.next().is_none();
            is_whole.then(|| Self {
                address,
                certificate,
                secret: secret.to_owned(),
            })
        };
        // Without the text, which is a secret.
        read().ok_or_else(|| {
            Error::Invalid("this is not the whole text from the computer near the iPhone".into())
        })
    }
}

/// From the computer with the agent.
#[derive(Serialize, Deserialize)]
pub(super) enum ToNear {
    Hello {
        version: u32,
        secret: String,
    },
    /// Its part of the number, after the other side has settled on one.
    Random {
        random: [u8; 32],
    },
    /// What makes the entry in the iPhone's list its own.
    Announce {
        identifier: String,
        tag: String,
    },
    Said {
        phone: u32,
        message: String,
    },
    Gone {
        phone: u32,
    },
    /// For the owner.
    Event(Event),
    /// From here on it cannot be taken back. What came of it follows.
    Paired,
    Tried(Tried),
    Failed(Why),
}

/// What the agent's side could do with the new pairing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tried {
    /// It reached the iPhone by itself, without the other computer.
    Connected,
    /// It has the pairing, but did not reach the iPhone yet.
    NotConnected,
    /// The pairing is lost, but the iPhone still lists it.
    NotSaved,
}

/// From the computer near the iPhone.
#[derive(Serialize, Deserialize)]
pub(super) enum ToFar {
    /// The hash of what it reveals after it got the other part of the number.
    Promise {
        hash: [u8; 32],
    },
    Reveal {
        random: [u8; 32],
    },
    /// How long there is, and where the iPhone is in the tailnet, for afterwards.
    Allowed {
        seconds: u64,
        iphone: IpAddr,
    },
    Listening,
    /// `device` is a number that says nothing about it.
    Came {
        phone: u32,
        device: u32,
    },
    Said {
        phone: u32,
        message: String,
    },
    Gone {
        phone: u32,
    },
    /// The owner wants to let go of the iPhone that is there, if it has no code yet.
    Leave,
    No(Why),
    /// It heard the last thing.
    Bye,
}

/// Why it ended without a pairing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Why {
    OtherVersion,
    NotInvited,
    /// Two parties had the text, so one of them is not the owner's agent.
    UsedTwice,
    Refused,
    /// The entry in the iPhone's list could not be made.
    NotAnnounced,
    Nobody,
    TooManyWrong,
    TimeOver,
    /// The other one ended it, or the connection was lost.
    Other,
}

/// What only the two ends of this one connection know.
pub(super) fn binding<D>(connection: &ConnectionCommon<D>) -> io::Result<[u8; 32]> {
    let label = b"EXPORTER-ohand-pairing-number";
    let bound = connection.export_keying_material([0; 32], label, None);
    bound.map_err(io::Error::other)
}

pub(super) fn promise(random: &[u8; 32]) -> [u8; 32] {
    Sha256::digest(random).into()
}

/// What the owner compares. Two digits are enough, because neither side can choose them
/// and there is only one try.
pub(super) fn number(binding: &[u8; 32], near: &[u8; 32], far: &[u8; 32]) -> u8 {
    let mixed = Sha256::digest([*binding, *near, *far].concat());
    let part = mixed
        .iter()
        .take(7)
        .fold(0, |sum, b| sum << 8 | u64::from(*b));
    10 + (part % 90) as u8
}

/// How it stands with the iPhone when it ended early. Once an iPhone got an answer,
/// the last one may have arrived although nobody here heard of it.
pub(super) fn outcome(answered: bool) -> String {
    match answered {
        false => "Nothing was paired".into(),
        true => format!(
            "The iPhone may have been paired all the same, so look for {AGENT_NAME} in its list of \
             paired computers"
        ),
    }
}

pub(super) async fn send(
    to: &mut (impl AsyncWrite + Unpin),
    what: &impl Serialize,
) -> io::Result<()> {
    let data = serde_json::to_vec(what)?;
    #[cfg(test)]
    SAID.with_borrow_mut(|said| said.push(String::from_utf8_lossy(&data).into_owned()));
    let length = u32::try_from(data.len()).map_err(io::Error::other)?;
    let sending = async {
        to.write_all(&[&length.to_be_bytes()[..], &data].concat())
            .await?;
        to.flush().await
    };
    timeout(SENDING, sending).await?
}

/// Not safe to give up in the middle.
pub(super) async fn receive<T: DeserializeOwned>(
    from: &mut (impl AsyncRead + Unpin),
) -> io::Result<T> {
    let length = usize::try_from(from.read_u32().await?).map_err(io::Error::other)?;
    if length > LONGEST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; length];
    from.read_exact(&mut data).await?;
    Ok(serde_json::from_slice(&data)?)
}

/// One whole message of the pairing, without what goes around it.
pub(super) async fn read_message(from: &mut (impl AsyncRead + Unpin)) -> io::Result<String> {
    let mut start = [0; MAGIC.len()];
    from.read_exact(&mut start).await?;
    let length = usize::from(from.read_u16().await?);
    if start != *MAGIC || length > LONGEST_MESSAGE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut message = vec![0; length];
    from.read_exact(&mut message).await?;
    String::from_utf8(message).map_err(io::Error::other)
}

pub(super) async fn write_message(
    to: &mut (impl AsyncWrite + Unpin),
    message: &str,
) -> io::Result<()> {
    if message.len() > LONGEST_MESSAGE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let length = u16::try_from(message.len()).map_err(io::Error::other)?;
    let whole = [MAGIC, &length.to_be_bytes(), message.as_bytes()].concat();
    let sending = async {
        to.write_all(&whole).await?;
        to.flush().await
    };
    timeout(SENDING, sending).await?
}

/// Whether the iPhone says this before a pairing is finished. What comes later is
/// encrypted for whoever has the key, and is for a connection to control it.
pub(super) fn is_from_pairing(message: &str) -> bool {
    plain(message).is_some()
}

/// Whether a computer answers this to an iPhone that pairs. Nothing else goes there.
pub(super) fn is_answer(message: &str) -> bool {
    let Some(said) = plain(message) else {
        return false;
    };
    let only =
        |key: &str| said.as_object().is_some_and(|all| all.len() == 1) && said[key].is_object();
    let kind = &said["event"]["_0"]["pairingData"]["_0"]["kind"];
    only("response") && said["response"]["_1"]["handshake"].is_object()
        || only("event") && kind == "setupManualPairing"
}

fn plain(message: &str) -> Option<Value> {
    let mut all: Value = serde_json::from_str(message).ok()?;
    let message = all.get_mut("message")?.as_object_mut()?;
    let said = message.remove("plain")?;
    message.is_empty().then(|| said["_0"].clone())
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error::Invalid(format!("cannot make a certificate: {e}"))
}

fn provider() -> Arc<CryptoProvider> {
    // See `serve::tls`.
    #[allow(deprecated)]
    Arc::new(rustls::crypto::ring::default_provider())
}

/// A certificate for one pairing, and its hash. The key is only in memory.
pub(super) fn server() -> Result<(Arc<ServerConfig>, [u8; 32])> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(failed)?;
    let made = CertificateParams::new(vec!["ohand".into()]).and_then(|p| p.self_signed(&key));
    let certificate = made.map_err(failed)?.der().clone();
    let hash = Sha256::digest(&certificate).into();
    let key = PrivatePkcs8KeyDer::from(key.serialize_der()).into();
    let mut config = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&TLS13])
        .map_err(failed)?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .map_err(failed)?;
    config.send_tls13_tickets = 0;
    Ok((Arc::new(config), hash))
}

/// Accepts only the certificate with this hash.
pub(super) fn client(certificate: [u8; 32]) -> Result<Arc<ClientConfig>> {
    let provider = provider();
    let only = Only {
        certificate,
        provider: provider.clone(),
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .map_err(failed)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(only))
        .with_no_client_auth();
    config.resumption = Resumption::disabled();
    Ok(Arc::new(config))
}

/// Stricter than the usual check: who signed it, its name and its dates do not matter,
/// because it must be this very certificate. Whoever answers has to prove its key.
#[derive(Debug)]
struct Only {
    certificate: [u8; 32],
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Only {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if Sha256::digest(certificate)[..] == self.certificate {
            return Ok(ServerCertVerified::assertion());
        }
        Err(CertificateError::ApplicationVerificationFailure.into())
    }

    /// Only TLS 1.3 is offered.
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is not used here".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        let known = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signed, known)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
