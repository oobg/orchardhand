//! The certificate that `ohand serve` makes for itself.
//!
//! Agents trust an authority of our own, which lasts for years. It signs the
//! certificate for this computer's addresses, which changes often and without
//! anyone noticing. So nobody else is asked, nothing gets into public logs, and
//! agents need nothing new when an address or the certificate changes.

use std::{
    fs, io, iter,
    net::IpAddr,
    path::Path,
    sync::{Arc, Mutex},
};

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose,
    GeneralSubtree, IsCa, Issuer, KeyPair, KeyUsagePurpose, NameConstraints,
    PKCS_ECDSA_P256_SHA256, SerialNumber,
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
    invite::{self, Trust},
    private,
    state::{DAY, Store, random},
    tls,
};
use crate::{
    aloud::warn_once,
    cli::setup::words::{Line, Words},
    phone::{Error, Result},
};

const FILE: &str = "certificate.json";
/// Of the authority. Replacing it means a new invitation for every agent.
const LIFE: u64 = 20 * 365 * DAY;
/// Of the certificate for the addresses, and when the next one is made.
const SERVER_LIFE: u64 = 90 * DAY;
const RENEW: u64 = 30 * DAY;
/// The end of every name that Tailscale gives.
const TAILSCALE: &str = "ts.net";
/// Clocks differ.
const EARLY: u64 = DAY;

/// The file. It has no `Debug`, because it holds the key.
#[derive(Serialize, Deserialize)]
struct Kept {
    made: u64,
    /// Those besides Tailscale's that it is good for.
    #[serde(default)]
    names: Vec<String>,
    certificate: String,
    key: String,
}

struct Authority {
    made: u64,
    names: Vec<String>,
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

fn params(from: u64, life: u64) -> Result<CertificateParams> {
    let mut params = CertificateParams::default();
    params.distinguished_name = DistinguishedName::new();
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
    ///
    /// Whoever got the key could not use it for other names. Addresses are not
    /// limited, because the Python that comes with macOS then refuses all of them.
    /// Nor are directory names, because the curl of macOS would refuse the server.
    fn params(key: &KeyPair, made: u64, names: &[String]) -> Result<CertificateParams> {
        let name = hex(&Sha256::digest(key.public_key_raw())[..4], "");
        let mut params = params(made, LIFE)?;
        let name = format!("ohand {name}");
        params.distinguished_name.push(DnType::CommonName, name);
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let names = names.iter().map(String::as_str).chain([TAILSCALE]);
        params.name_constraints = Some(NameConstraints {
            permitted_subtrees: names.map(|n| GeneralSubtree::DnsName(n.into())).collect(),
            excluded_subtrees: Vec::new(),
        });
        Ok(params)
    }

    fn make(made: u64, names: Vec<String>) -> Result<Kept> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(failed)?;
        let certificate = Self::params(&key, made, &names)?.self_signed(&key);
        Ok(Kept {
            made,
            names,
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
            names: kept.names,
            certificate,
            pem: kept.certificate,
            key,
        })
    }

    /// The one in the settings folder, or a new one for these names the first time.
    fn open_or_make(store: &Store, names: &[String]) -> Result<(Vec<u8>, Self)> {
        {
            let _lock = store.lock(true)?;
            if !fs::exists(store.dir().join(FILE)).map_err(|e| unreadable(&e))? {
                let others = names.iter().filter(|name| !is_within(name, &[]));
                save(store, others.cloned().collect())?;
            }
        }
        let (data, authority) = Self::open(store)?;
        if let Some(name) = names.iter().find(|n| !is_within(n, &authority.names)) {
            let all: Vec<_> = names.iter().map(|n| format!(" --allow-host {n}")).collect();
            return Err(Error::Invalid(format!(
                "ohand's certificate is not good for {name}, because it was made without this \
                 name. `ohand certificate replace{}` makes a new one and disconnects every agent, \
                 which then needs a new invitation",
                all.concat()
            )));
        }
        Ok((data, authority))
    }

    fn open(store: &Store) -> Result<(Vec<u8>, Self)> {
        let file = store.dir().join(FILE);
        if !fs::exists(&file).map_err(|e| unreadable(&e))? {
            return Err(Error::Invalid(
                "there is no certificate yet. `ohand serve` makes it when it starts".into(),
            ));
        }
        // Without the lock, because this can take a second on Windows.
        check(&file)?;
        let data = fs::read(&file).map_err(|e| unreadable(&e))?;
        let authority = Self::read(&data)?;
        Ok((data, authority))
    }

    /// A certificate with a new key for these addresses and names.
    fn issue(&self, ip: IpAddr, names: &[String], now: u64) -> Result<CertifiedKey> {
        let all: Vec<_> = iter::once(ip.to_string())
            .chain(names.iter().cloned())
            .collect();
        // It has no name of its own, because Windows takes that for a DNS name when
        // there are only addresses, and one that the authority may not sign.
        let mut params = params(now, SERVER_LIFE)?;
        params.subject_alt_names = CertificateParams::new(all)
            .map_err(failed)?
            .subject_alt_names;
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        // Python refuses certificates without it.
        params.use_authority_key_identifier_extension = true;
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(failed)?;
        let authority = Self::params(&self.key, self.made, &self.names)?;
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

/// Whether the certificate may be for this name.
fn is_within(name: &str, names: &[String]) -> bool {
    let mut ends = names.iter().map(String::as_str).chain([TAILSCALE]);
    ends.any(|end| {
        let rest = name.strip_suffix(end);
        rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    })
}

/// The caller holds the lock.
fn save(store: &Store, names: Vec<String>) -> Result<()> {
    let kept = Authority::make(store.now(), names)?;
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
/// how many there were. Without `names`, it is good for the same ones as before.
pub fn replace(store: &Store, names: Vec<String>) -> Result<usize> {
    let served = served(store);
    let names = if names.is_empty() {
        let kept = fs::read(store.dir().join(FILE)).ok();
        let kept = kept.and_then(|data| serde_json::from_slice::<Kept>(&data).ok());
        // When the file is damaged, the server that runs still knows them.
        kept.map_or_else(|| served.clone(), |kept| kept.names)
    } else {
        let names = names.into_iter().map(|name| name.to_ascii_lowercase());
        names.filter(|name| !is_within(name, &[])).collect()
    };
    if let Some(name) = served.iter().find(|name| !is_within(name, &names)) {
        return Err(Error::Invalid(format!(
            "nothing was changed. `ohand serve` runs for {name}, and no agent could connect with a \
             certificate without that name. Add --allow-host {name}, or stop the server first"
        )));
    }
    store.update(|state| {
        let gone = state.disconnect_all();
        save(store, names).map(|()| gone)
    })?
}

/// The names that the server that runs now needs in our certificate.
fn served(store: &Store) -> Vec<String> {
    let serving = invite::serving(store).filter(|serving| serving.trust == Trust::Own);
    let addresses = serving.map(|serving| serving.addresses).unwrap_or_default();
    // The first one is the Tailscale address, which every certificate is good for.
    let names = addresses.iter().skip(1).filter_map(|address| {
        let url = url::Url::parse(address).ok()?;
        url.host_str().map(str::to_owned)
    });
    names.filter(|name| !is_within(name, &[])).collect()
}

/// Has a valid certificate for every new connection.
struct Current {
    store: Store,
    ip: IpAddr,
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
    fn new(
        with: Vec<u8>,
        authority: &Authority,
        ip: IpAddr,
        names: &[String],
        at: u64,
    ) -> Result<Self> {
        let key = Arc::new(authority.issue(ip, names, at)?);
        Ok(Self { with, at, key })
    }
}

impl Current {
    fn open(store: Store, ip: IpAddr, names: Vec<String>) -> Result<Self> {
        let (file, authority) = Authority::open_or_make(&store, &names)?;
        let issued = Issued::new(file, &authority, ip, &names, store.now())?;
        Ok(Self {
            store,
            ip,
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
            *issued = Issued::new(file, &authority, self.ip, &self.names, now)?;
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
            .inspect_err(|e| {
                warn_once(Words::because(Line::NoneCanConnect, e), || {
                    complain!("warning: no agent can connect: {e}");
                });
            })
            .ok()
    }
}

/// HTTPS for this address and these names.
pub fn config(store: &Store, ip: IpAddr, names: Vec<String>) -> Result<Arc<ServerConfig>> {
    let current = Current::open(store.clone(), ip, names)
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

    fn ip() -> IpAddr {
        IP.parse().unwrap()
    }

    fn names() -> Vec<String> {
        vec![NAME.into()]
    }

    /// As when the server starts the first time.
    fn made() -> Store {
        let store = temporary();
        assert!(public(&store).is_err(), "only the server makes it");
        config(&store, ip(), names()).unwrap();
        store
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
        let store = made();
        let pem = public(&store).unwrap().pem;
        let server = Current::open(store.clone(), ip(), names()).unwrap();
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

        let moved =
            Current::open(store.clone(), "100.64.0.9".parse().unwrap(), Vec::new()).unwrap();
        let moved = moved.get().unwrap();
        assert!(accepts(&pem, &moved, "100.64.0.9", store.now()));
        assert_eq!(public(&store).unwrap().pem, pem);
        store.wait(LIFE - 400 * DAY);
        assert!(accepts(&pem, &server.get().unwrap(), IP, store.now()));
    }

    #[test]
    fn a_new_authority_ends_the_old_one_and_every_login() {
        let store = made();
        let before = public(&store).unwrap();
        let server = Current::open(store.clone(), ip(), names()).unwrap();
        let old = server.get().unwrap();
        store
            .update(|s| s.connect(0, "A".into(), "a".into(), Rights::ALL, "r".into()))
            .unwrap();
        assert_eq!(replace(&store, Vec::new()).unwrap(), 1);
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
    fn it_is_only_good_for_tailscale_and_the_names_of_the_owner() {
        let store = temporary();
        let open = |names: &[&str]| {
            let names = names.iter().map(|name| (*name).to_owned()).collect();
            Current::open(store.clone(), ip(), names)
        };
        open(&["my-mac", "iphone.example"]).unwrap();
        let pem = public(&store).unwrap().pem;
        let (_, authority) = Authority::open(&store).unwrap();
        let is_accepted = |name: &str| {
            let key = authority.issue(ip(), &[name.into()], store.now()).unwrap();
            accepts(&pem, &key, name, store.now())
        };
        for good in [NAME, "my-mac", "iphone.example", "a.iphone.example"] {
            assert!(is_accepted(good) && open(&[good]).is_ok(), "{good}");
        }
        for bad in ["bank.example", "example", "xts.net", "other-mac"] {
            assert!(!is_accepted(bad), "{bad}");
            let why = open(&[NAME, bad]).err().unwrap().to_string();
            let command = format!("replace --allow-host {NAME} --allow-host {bad}`");
            assert!(why.contains(&command), "{why}");
        }
        // The names stay, unless there are new ones.
        replace(&store, Vec::new()).unwrap();
        assert!(open(&["my-mac"]).is_ok());
        replace(&store, vec!["Bank.example".into()]).unwrap();
        assert!(open(&["bank.example", NAME]).is_ok() && open(&["my-mac"]).is_err());
    }

    #[test]
    fn a_damaged_file_is_not_used_and_nothing_quotes_it() {
        let store = made();
        let server = Current::open(store.clone(), ip(), names()).unwrap();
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
        replace(&store, Vec::new()).unwrap();
        assert!(server.get().is_ok());
        assert_eq!(format!("{server:?}"), "Current { .. }");
    }

    #[cfg(unix)]
    #[test]
    fn does_not_start_when_others_can_read_the_key() {
        use std::os::unix::fs::PermissionsExt;
        let store = made();
        let file = store.dir().join(FILE);
        let mode = || fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(), 0o600);
        for open in [0o640, 0o604] {
            fs::set_permissions(&file, fs::Permissions::from_mode(open)).unwrap();
            let why = config(&store, ip(), names()).unwrap_err().to_string();
            assert!(
                why.starts_with("not started") && why.contains("others can read it"),
                "{why}"
            );
        }
        // A new key is safe again.
        replace(&store, Vec::new()).unwrap();
        assert_eq!(mode(), 0o600);
        assert!(config(&store, ip(), names()).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn does_not_start_when_others_can_read_the_key() {
        let store = temporary();
        assert!(config(&store, ip(), names()).is_ok());
        let file = store.dir().join(FILE);
        let everyone = std::process::Command::new("icacls")
            .arg(&file)
            .args(["/grant", "*S-1-1-0:R"])
            .output()
            .unwrap();
        assert!(everyone.status.success());
        let why = config(&store, ip(), names()).unwrap_err().to_string();
        assert!(why.contains("others have access to it"), "{why}");
        replace(&store, Vec::new()).unwrap();
        assert!(config(&store, ip(), names()).is_ok());
    }
}
