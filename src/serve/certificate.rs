//! The certificate that `ohand serve` makes for itself.
//!
//! Agents trust an authority of our own, which lasts for years. It signs the
//! certificate for this computer's addresses, which changes often and without
//! anyone noticing. So nobody else is asked, nothing gets into public logs, and
//! agents need nothing new when an address or the certificate changes.

use std::{
    fs, io,
    path::Path,
    sync::{Arc, Mutex},
};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, SerialNumber,
};
use rustls::{
    ServerConfig,
    crypto::ring::sign::any_supported_type,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, pem::PemObject},
    server::{ClientHello, NoServerSessionStorage, ResolvesServerCert},
    sign::CertifiedKey,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use super::{
    private,
    state::{DAY, Store, random},
    tls,
};
use crate::phone::{Error, Result};

const FILE: &str = "certificate.json";
/// Of the authority. Replacing it means a new invitation for every agent.
const LIFE: u64 = 20 * 365 * DAY;
/// Of the certificate for the addresses, and when the next one is made.
const SERVER_LIFE: u64 = 90 * DAY;
const RENEW: u64 = 30 * DAY;
/// Clocks differ.
const EARLY: u64 = DAY;

/// The file. It has no `Debug`, because it holds the key.
#[derive(Serialize, Deserialize)]
struct Kept {
    made: u64,
    certificate: String,
    key: String,
}

struct Authority {
    made: u64,
    certificate: CertificateDer<'static>,
    pem: String,
    key: KeyPair,
}

/// What everyone may know.
pub struct Public {
    pub pem: String,
    /// SHA-256, the way `openssl` shows it.
    pub fingerprint: String,
    pub until: u64,
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error::Invalid(format!("cannot make a certificate: {e}"))
}

/// Never says what is in the file.
fn damaged() -> Error {
    Error::Invalid(format!(
        "{FILE} in the settings folder is damaged. `ohand certificate replace` makes a new one \
         and disconnects every agent"
    ))
}

fn date(seconds: u64) -> Result<OffsetDateTime> {
    let seconds = i64::try_from(seconds).map_err(failed)?;
    OffsetDateTime::from_unix_timestamp(seconds).map_err(failed)
}

fn params(name: String, from: u64, life: u64) -> Result<CertificateParams> {
    let mut params = CertificateParams::default();
    params.distinguished_name = DistinguishedName::new();
    params.distinguished_name.push(DnType::CommonName, name);
    params.not_before = date(from.saturating_sub(EARLY))?;
    params.not_after = date(from + life)?;
    let mut serial = random::<16>();
    serial[0] = serial[0] & 0x7f | 0x40; // positive, and always as long
    params.serial_number = Some(SerialNumber::from_slice(&serial));
    Ok(params)
}

impl Authority {
    /// The name says nothing about this computer. It follows from the key, so that
    /// a program that knows two of them does not mix them up.
    fn params(key: &KeyPair, made: u64) -> Result<CertificateParams> {
        let name = hex(&Sha256::digest(key.public_key_raw())[..4], "");
        let mut params = params(format!("ohand {name}"), made, LIFE)?;
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        Ok(params)
    }

    fn make(made: u64) -> Result<Kept> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(failed)?;
        let certificate = Self::params(&key, made)?.self_signed(&key);
        Ok(Kept {
            made,
            certificate: certificate.map_err(failed)?.pem(),
            key: key.serialize_pem(),
        })
    }

    fn read(data: &[u8]) -> Result<Self> {
        let kept: Kept = serde_json::from_slice(data).map_err(|_| damaged())?;
        let certificate = CertificateDer::from_pem_slice(kept.certificate.as_bytes());
        let certificate = certificate.map_err(|_| damaged())?;
        let key = KeyPair::from_pem(&kept.key).map_err(|_| damaged())?;
        let public = key.public_key_raw();
        if !certificate.windows(public.len()).any(|part| part == public) {
            return Err(damaged());
        }
        Ok(Self {
            made: kept.made,
            certificate,
            pem: kept.certificate,
            key,
        })
    }

    /// The one in the settings folder, or a new one the first time.
    fn open(store: &Store) -> Result<(Vec<u8>, Self)> {
        let file = store.dir().join(FILE);
        {
            let _lock = store.lock(true)?;
            if !fs::exists(&file).map_err(|e| unreadable(&e))? {
                save(store)?;
            }
        }
        // Without the lock, because this can take a second on Windows.
        check(&file)?;
        let data = fs::read(&file).map_err(|e| unreadable(&e))?;
        let authority = Self::read(&data)?;
        Ok((data, authority))
    }

    /// A certificate with a new key for these addresses and names.
    fn issue(&self, names: &[String], now: u64) -> Result<CertifiedKey> {
        let mut params = params("ohand serve".into(), now, SERVER_LIFE)?;
        params.subject_alt_names = CertificateParams::new(names)
            .map_err(failed)?
            .subject_alt_names;
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        // Python refuses certificates without it.
        params.use_authority_key_identifier_extension = true;
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(failed)?;
        let authority = Self::params(&self.key, self.made)?;
        let issuer = Issuer::from_params(&authority, &self.key);
        let certificate = params.signed_by(&key, &issuer).map_err(failed)?;
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let key = any_supported_type(&key).map_err(failed)?;
        Ok(CertifiedKey::new(vec![certificate.der().clone()], key))
    }
}

fn unreadable(e: &io::Error) -> Error {
    Error::Invalid(format!("cannot read ohand's certificate: {e}"))
}

fn check(file: &Path) -> Result<()> {
    private::check_file(file).map_err(|e| {
        Error::Invalid(format!(
            "the key of ohand's certificate is not safe: {e}. The file is {}. If someone may have \
             copied it, run `ohand certificate replace` instead",
            file.display()
        ))
    })
}

/// The caller holds the lock.
fn save(store: &Store) -> Result<()> {
    let kept = Authority::make(store.now())?;
    serde_json::to_vec(&kept)
        .map_err(io::Error::from)
        .and_then(|data| store.replace(FILE, &data))
        .map_err(|e| Error::Invalid(format!("cannot save the certificate: {e}")))
}

fn hex(bytes: &[u8], between: &str) -> String {
    let bytes: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
    bytes.join(between)
}

/// What agents need to know the server again.
pub fn public(store: &Store) -> Result<Public> {
    let (_, authority) = Authority::open(store)?;
    Ok(Public {
        fingerprint: hex(&Sha256::digest(&authority.certificate), ":"),
        until: authority.made + LIFE,
        pem: authority.pem,
    })
}

/// Makes a new authority and disconnects every agent, because whoever has the old
/// key could have read what they sent. A running server changes at once. Returns
/// how many there were.
pub fn replace(store: &Store) -> Result<usize> {
    store.update(|state| {
        let gone = state.disconnect_all();
        save(store).map(|()| gone)
    })?
}

/// Has a valid certificate for every new connection.
struct Current {
    store: Store,
    names: Vec<String>,
    issued: Mutex<Issued>,
}

struct Issued {
    /// The file it was made with.
    with: Vec<u8>,
    at: u64,
    key: Arc<CertifiedKey>,
}

impl Issued {
    fn new(with: Vec<u8>, authority: &Authority, names: &[String], at: u64) -> Result<Self> {
        let key = Arc::new(authority.issue(names, at)?);
        Ok(Self { with, at, key })
    }
}

impl Current {
    fn open(store: Store, names: Vec<String>) -> Result<Self> {
        let (file, authority) = Authority::open(&store)?;
        let issued = Issued::new(file, &authority, &names, store.now())?;
        Ok(Self {
            store,
            names,
            issued: Mutex::new(issued),
        })
    }

    fn get(&self) -> Result<Arc<CertifiedKey>> {
        let file = fs::read(self.store.dir().join(FILE)).map_err(|e| unreadable(&e))?;
        let now = self.store.now();
        let mut issued = self.issued.lock().unwrap_or_else(|e| e.into_inner());
        // The clock may have been set back.
        let is_fresh = (issued.at..issued.at + RENEW).contains(&now);
        if issued.with != file || !is_fresh {
            let authority = Authority::read(&file)?;
            *issued = Issued::new(file, &authority, &self.names, now)?;
        }
        Ok(issued.key.clone())
    }
}

impl std::fmt::Debug for Current {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Current").finish_non_exhaustive()
    }
}

impl ResolvesServerCert for Current {
    /// Without a certificate, the connection is refused.
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.get()
            .inspect_err(|e| eprintln!("warning: no agent can connect: {e}"))
            .ok()
    }
}

/// HTTPS for these addresses and names.
pub fn config(store: &Store, names: Vec<String>) -> Result<Arc<ServerConfig>> {
    let current = Current::open(store.clone(), names)
        .map_err(|e| Error::Invalid(format!("not started: {e}")))?;
    let mut config = tls::builder()?.with_cert_resolver(Arc::new(current));
    // An agent that comes back checks the certificate again.
    config.session_storage = Arc::new(NoServerSessionStorage {});
    config.send_tls13_tickets = 0;
    Ok(tls::finish(config))
}

#[cfg(test)]
mod tests {
    use rustls::{
        RootCertStore,
        client::{WebPkiServerVerifier, danger::ServerCertVerifier},
        pki_types::{ServerName, UnixTime},
    };
    use std::time::Duration;

    use super::*;
    use crate::serve::state::{Rights, temporary};

    const IP: &str = "100.64.0.1";
    const NAME: &str = "my-mac.example.ts.net";

    fn names() -> Vec<String> {
        vec![IP.into(), NAME.into()]
    }

    /// Whether someone who trusts only `pem` accepts this server under `name`.
    fn accepts(pem: &str, key: &CertifiedKey, name: &str, at: u64) -> bool {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(pem.as_bytes()).unwrap())
            .unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = WebPkiServerVerifier::builder_with_provider(roots.into(), provider);
        let name = ServerName::try_from(name.to_owned()).unwrap();
        let now = UnixTime::since_unix_epoch(Duration::from_secs(at));
        let (certificate, rest) = key.cert.split_first().unwrap();
        let verifier = verifier.build().unwrap();
        verifier
            .verify_server_cert(certificate, rest, &name, &[], now)
            .is_ok()
    }

    #[test]
    fn agents_go_on_through_renewals_restarts_and_new_addresses() {
        let store = temporary();
        let pem = public(&store).unwrap().pem;
        let server = Current::open(store.clone(), names()).unwrap();
        let mut last = server.get().unwrap();
        for _ in 0..12 {
            store.wait(RENEW / 2);
            assert!(Arc::ptr_eq(&server.get().unwrap(), &last), "still good");
            store.wait(RENEW / 2);
            let next = server.get().unwrap();
            assert_ne!(next.cert, last.cert);
            for name in [IP, NAME] {
                assert!(accepts(&pem, &next, name, store.now()));
            }
            assert!(!accepts(&pem, &next, "100.64.0.2", store.now()));
            last = next;
        }
        // Slow clocks, and a computer that slept for a while.
        for at in [store.now() - EARLY + 60, store.now() + SERVER_LIFE - 60] {
            assert!(accepts(&pem, &last, IP, at));
        }
        assert!(!accepts(&pem, &last, IP, store.now() + SERVER_LIFE + 60));

        let moved = Current::open(store.clone(), vec!["100.64.0.9".into()]).unwrap();
        let moved = moved.get().unwrap();
        assert!(accepts(&pem, &moved, "100.64.0.9", store.now()));
        assert_eq!(public(&store).unwrap().pem, pem);
        store.wait(LIFE - 400 * DAY);
        assert!(accepts(&pem, &server.get().unwrap(), IP, store.now()));
    }

    #[test]
    fn a_new_authority_ends_the_old_one_and_every_login() {
        let store = temporary();
        let before = public(&store).unwrap();
        let server = Current::open(store.clone(), names()).unwrap();
        let old = server.get().unwrap();
        store
            .update(|s| s.connect(0, "A".into(), "a".into(), Rights::ALL, "r".into()))
            .unwrap();
        assert_eq!(replace(&store).unwrap(), 1);
        assert!(store.read().unwrap().connections.is_empty());
        let after = public(&store).unwrap();
        assert_ne!(before.fingerprint, after.fingerprint);
        // The server was not started again.
        let new = server.get().unwrap();
        let now = store.now();
        assert!(!accepts(&before.pem, &new, IP, now) && accepts(&after.pem, &new, IP, now));
        assert!(!accepts(&after.pem, &old, IP, now));
    }

    #[test]
    fn a_damaged_file_is_not_used_and_nothing_quotes_it() {
        let store = temporary();
        public(&store).unwrap();
        let server = Current::open(store.clone(), names()).unwrap();
        let file = store.dir().join(FILE);
        let good = fs::read_to_string(&file).unwrap();
        let mut kept: Kept = serde_json::from_str(&good).unwrap();
        // The key of another certificate.
        kept.key = KeyPair::generate().unwrap().serialize_pem();
        let mixed = serde_json::to_string(&kept).unwrap();
        for bad in ["", "{}", &good[..good.len() / 2], &mixed] {
            fs::write(&file, bad).unwrap();
            let why = public(&store).err().unwrap().to_string();
            assert!(why.contains("ohand certificate replace"), "{why}");
            assert!(!why.contains("PRIVATE") && !why.contains("MIG"), "{why}");
            assert!(server.get().is_err());
        }
        fs::remove_file(&file).unwrap();
        assert!(server.get().is_err());
        replace(&store).unwrap();
        assert!(server.get().is_ok());
        assert_eq!(format!("{server:?}"), "Current { .. }");
    }

    #[cfg(unix)]
    #[test]
    fn does_not_start_when_others_can_read_the_key() {
        use std::os::unix::fs::PermissionsExt;
        let store = temporary();
        public(&store).unwrap();
        let file = store.dir().join(FILE);
        let mode = || fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(), 0o600);
        for open in [0o640, 0o604] {
            fs::set_permissions(&file, fs::Permissions::from_mode(open)).unwrap();
            let why = config(&store, names()).unwrap_err().to_string();
            assert!(
                why.starts_with("not started") && why.contains("others can read it"),
                "{why}"
            );
        }
        // A new key is safe again.
        replace(&store).unwrap();
        assert_eq!(mode(), 0o600);
        assert!(config(&store, names()).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn does_not_start_when_others_can_read_the_key() {
        let store = temporary();
        assert!(config(&store, names()).is_ok());
        let file = store.dir().join(FILE);
        let everyone = std::process::Command::new("icacls")
            .arg(&file)
            .args(["/grant", "*S-1-1-0:R"])
            .output()
            .unwrap();
        assert!(everyone.status.success());
        let why = config(&store, names()).unwrap_err().to_string();
        assert!(why.contains("others have access to it"), "{why}");
        replace(&store).unwrap();
        assert!(config(&store, names()).is_ok());
    }
}
