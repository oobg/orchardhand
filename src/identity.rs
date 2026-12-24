//! Make sure that whoever answers is the iPhone that was paired.
//!
//! An iPhone sends its public key once, when it is paired, and signs every later
//! connection with it. The `idevice` library checks neither, so this keeps the
//! key next to the pairing and does the start of a connection itself.
//!
//! Written from the computer's side in `idevice` (MIT). It follows the same
//! steps with the roles swapped.

use std::{
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
};

use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, aead::Aead};
use ed25519_dalek::{Signature, Signer, VerifyingKey};
use hkdf::Hkdf;
use idevice::{
    IdeviceError, ReadWrite,
    remote_pairing::{RpPairingFile, RpPairingSocket, RpPairingSocketProvider},
};
use plist::Value;
use serde::Serialize;
use serde_json::json;
use sha2::Sha512;
use x25519_dalek::{PublicKey, StaticSecret};

use crate::phone::{Error, Result};

/// The name of the iPhone's key in the pairing file. `idevice` ignores it.
const KEY: &str = "iphone_public_key";
const WIRE_VERSION: u8 = 19;

const TOO_OLD: &str = "this pairing file was made before ohand could check that it talks to your \
    iPhone. Pair again with `ohand pair` to a new file. Nothing was sent";
/// These two must not ask for a new pairing, because anyone on the way can cause
/// them.
const SOMEONE_ELSE: &str = "whatever answered is not the iPhone that was paired, so nothing was \
    sent to it";
const UNPROVEN: &str = "whatever answered refused the connection before it proved that it is your \
    iPhone";

/// The iPhone has proved itself by then, but this answer is not signed.
pub(crate) const FORGOTTEN: &str = "this pairing was refused. Only if you removed it on the iPhone, pair \
    again with `ohand pair`";

/// The parts of a pairing message, by their numbers.
mod part {
    pub const IDENTIFIER: u8 = 1;
    pub const PUBLIC_KEY: u8 = 3;
    pub const ENCRYPTED: u8 = 5;
    pub const STATE: u8 = 6;
    pub const ERROR: u8 = 7;
    pub const SIGNATURE: u8 = 10;
}

/// What a pairing file holds: this computer's own keys, and the iPhone's public
/// one. Everyone who has it can control the iPhone.
#[derive(Clone)]
pub struct Pairing {
    pub(crate) ours: RpPairingFile,
    iphone: VerifyingKey,
}

impl Pairing {
    pub fn read(file: &Path) -> Result<Self> {
        let bad = |why: &str| Error::Invalid(format!("cannot read the pairing file: {why}"));
        let data = std::fs::read(file).map_err(|e| bad(&e.kind().to_string()))?;
        let ours = RpPairingFile::from_bytes(&data).map_err(|_| bad("it is damaged"))?;
        let all: plist::Dictionary = plist::from_bytes(&data).map_err(|_| bad("it is damaged"))?;
        let key = all.get(KEY).ok_or_else(|| Error::Invalid(TOO_OLD.into()))?;
        let iphone = key
            .as_data()
            .and_then(public_key)
            .ok_or_else(|| bad("the iPhone's key is damaged"))?;
        Ok(Self { ours, iphone })
    }

    /// Tells iPhones apart, and is no secret. The iPhone proves this key at every
    /// connection.
    pub fn iphone(&self) -> String {
        crate::serve::state::hash(&format!("{:?}", self.iphone.to_bytes()))
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut all: plist::Dictionary =
            plist::from_bytes(&self.ours.to_bytes()).expect("idevice writes a dictionary");
        all.insert(KEY.into(), Value::Data(self.iphone.to_bytes().to_vec()));
        let mut data = Vec::new();
        plist::to_writer_xml(&mut data, &all).expect("writing to memory does not fail");
        data
    }
}

fn public_key(bytes: &[u8]) -> Option<VerifyingKey> {
    let key = VerifyingKey::from_bytes(bytes.try_into().ok()?).ok()?;
    // Such a key would accept signatures that nobody made.
    (!key.is_weak()).then_some(key)
}

/// Listens in while `idevice` pairs, because it drops the iPhone's key.
#[derive(Debug)]
pub(crate) struct Overheard<R> {
    inner: R,
    last: Last,
}

/// The last encrypted part that the iPhone sent.
#[derive(Debug, Clone, Default)]
pub(crate) struct Last(Arc<Mutex<Vec<u8>>>);

impl<R> Overheard<R> {
    pub(crate) fn new(inner: R) -> (Self, Last) {
        let last = Last::default();
        let heard = last.clone();
        (Self { inner, last }, heard)
    }
}

/// Which side the iPhone was on.
#[derive(Clone, Copy)]
pub(crate) enum Paired {
    /// The computer asked, over the cable.
    Asked,
    /// The iPhone asked, over Wi-Fi.
    WasAsked,
}

impl Last {
    /// `secret` is what `idevice` agreed on with the iPhone while pairing.
    pub(crate) fn finish(
        &self,
        how: Paired,
        ours: RpPairingFile,
        secret: &[u8],
    ) -> Result<Pairing> {
        let nonce = match how {
            Paired::Asked => b"PS-Msg06",
            Paired::WasAsked => b"PS-Msg05",
        };
        let sealed = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let cipher = cipher(secret, "Pair-Setup-Encrypt-Salt", "Pair-Setup-Encrypt-Info");
        let iphone = open(&cipher, nonce, &sealed)
            .and_then(|plain| public_key(&collect(&plain, part::PUBLIC_KEY)))
            .ok_or_else(|| {
                Error::Device("it did not send its key while pairing, nothing was saved".into())
            })?;
        Ok(Pairing { ours, iphone })
    }
}

type Sending<'a> = Pin<Box<dyn Future<Output = std::result::Result<(), IdeviceError>> + Send + 'a>>;
type Receiving<'a> =
    Pin<Box<dyn Future<Output = std::result::Result<Value, IdeviceError>> + Send + 'a>>;

impl<R: RpPairingSocketProvider + Send> RpPairingSocketProvider for Overheard<R> {
    fn send_plain(&mut self, value: impl Serialize, seq: usize) -> Sending<'_> {
        self.inner.send_plain(value, seq)
    }

    fn send_encrypted(&mut self, ciphertext: Vec<u8>, seq: usize) -> Sending<'_> {
        self.inner.send_encrypted(ciphertext, seq)
    }

    fn recv_plain<'a>(&'a mut self) -> Receiving<'a> {
        Box::pin(async move {
            let message = self.inner.recv_plain().await?;
            if let Some(data) = pairing_data(&message)
                .cloned()
                .and_then(R::deserialize_bytes)
            {
                let sealed = collect(&data, part::ENCRYPTED);
                if !sealed.is_empty() {
                    *self.last.0.lock().unwrap_or_else(|e| e.into_inner()) = sealed;
                }
            }
            Ok(message)
        })
    }

    fn serialize_bytes(b: &[u8]) -> Value {
        R::serialize_bytes(b)
    }

    fn deserialize_bytes(v: Value) -> Option<Vec<u8>> {
        R::deserialize_bytes(v)
    }
}

/// A connection to the iPhone that was paired. Both sides have proved who they
/// are.
pub(crate) struct Proved<S: ReadWrite> {
    socket: RpPairingSocket<S>,
    sent: usize,
    secret: [u8; 32],
}

impl<S: ReadWrite> Proved<S> {
    /// Until the iPhone has proved itself, it only gets a key made for this one
    /// connection.
    pub(crate) async fn new(stream: S, pairing: &Pairing) -> Result<Self> {
        let mut secret = [0; 32];
        getrandom::fill(&mut secret)
            .map_err(|e| Error::Invalid(format!("no random numbers: {e}")))?;
        let secret = StaticSecret::from(secret);
        let ours = PublicKey::from(&secret);
        let mut this = Self {
            socket: RpPairingSocket::new(stream),
            sent: 0,
            secret: [0; 32],
        };

        // Only prove the existing pairing. Asking for a new one would put a
        // surprise prompt on the phone.
        this.send(json!({"request": {"_0": {"handshake": {"_0": {
            "hostOptions": {"attemptPairVerify": true},
            "wireProtocolVersion": WIRE_VERSION
        }}}}}))
        .await?;
        // Nobody has signed this answer, so nothing in it counts.
        this.receive().await?;

        this.send_parts(
            &[(part::STATE, &[1]), (part::PUBLIC_KEY, ours.as_bytes())],
            true,
        )
        .await?;
        let answer = this.receive_parts(UNPROVEN).await?;
        let theirs: [u8; 32] = collect(&answer, part::PUBLIC_KEY)
            .try_into()
            .map_err(|_| Error::Invalid(SOMEONE_ELSE.into()))?;
        let theirs = PublicKey::from(theirs);
        this.secret = secret.diffie_hellman(&theirs).to_bytes();
        let cipher = cipher(
            &this.secret,
            "Pair-Verify-Encrypt-Salt",
            "Pair-Verify-Encrypt-Info",
        );
        open(&cipher, b"PV-Msg02", &collect(&answer, part::ENCRYPTED))
            .filter(|proof| is_signed(proof, &pairing.iphone, &theirs, &ours))
            .ok_or_else(|| Error::Invalid(SOMEONE_ELSE.into()))?;

        let name = pairing.ours.identifier.as_bytes();
        let signed = [ours.as_bytes(), name, theirs.as_bytes()].concat();
        let signature = pairing.ours.e_private_key.sign(&signed).to_bytes();
        let proof = join(&[(part::IDENTIFIER, name), (part::SIGNATURE, &signature)]);
        let sealed = seal(&cipher, *b"\0\0\0\0PV-Msg03", &proof)?;
        this.send_parts(&[(part::STATE, &[3]), (part::ENCRYPTED, &sealed)], false)
            .await?;
        this.receive_parts(FORGOTTEN).await?;
        Ok(this)
    }

    /// Shared with the iPhone, for this connection only.
    pub(crate) fn secret(&self) -> &[u8] {
        &self.secret
    }

    /// Ask the iPhone for a port to open the tunnel on. Works once.
    pub(crate) async fn tunnel_port(&mut self) -> Result<u16> {
        let request = json!({"request": {"_0": {"createListener": {
            "key": self.secret_text(), "transportProtocolType": "tcp"}}}});
        let sealed = seal(
            &self.main("ClientEncrypt-main"),
            [0; 12],
            request.to_string().as_bytes(),
        )?;
        self.socket
            .send_encrypted(sealed, self.sent)
            .await
            .map_err(lost)?;
        self.sent += 1;
        let answer = self.receive().await?;
        let answer = at(&answer, &["message", "streamEncrypted", "_0"])
            .cloned()
            .and_then(RpPairingSocket::<S>::deserialize_bytes)
            .and_then(|sealed| {
                self.main("ServerEncrypt-main")
                    .decrypt(&Nonce::default(), &sealed[..])
                    .ok()
            })
            .and_then(|plain| serde_json::from_slice::<serde_json::Value>(&plain).ok());
        answer
            .as_ref()
            .and_then(|a| a.pointer("/response/_1/createListener/port")?.as_u64())
            .and_then(|port| u16::try_from(port).ok())
            .ok_or_else(|| Error::Connect("the iPhone did not open a tunnel".into()))
    }

    fn secret_text(&self) -> Value {
        RpPairingSocket::<S>::serialize_bytes(&self.secret)
    }

    fn main(&self, info: &str) -> ChaCha20Poly1305 {
        cipher(&self.secret, "", info)
    }

    async fn send(&mut self, value: serde_json::Value) -> Result<()> {
        self.socket
            .send_plain(value, self.sent)
            .await
            .map_err(lost)?;
        self.sent += 1;
        Ok(())
    }

    async fn send_parts(&mut self, parts: &[(u8, &[u8])], first: bool) -> Result<()> {
        let data = RpPairingSocket::<S>::serialize_bytes(&join(parts));
        self.send(json!({"event": {"_0": {"pairingData": {"_0": {
            "data": data, "kind": "verifyManualPairing", "startNewSession": first}}}}}))
            .await
    }

    async fn receive(&mut self) -> Result<Value> {
        self.socket.recv_plain().await.map_err(lost)
    }

    async fn receive_parts(&mut self, refused: &str) -> Result<Vec<u8>> {
        let message = self.receive().await?;
        pairing_data(&message)
            .cloned()
            .and_then(RpPairingSocket::<S>::deserialize_bytes)
            .filter(|data| collect(data, part::ERROR).is_empty())
            .ok_or_else(|| Error::Invalid(refused.into()))
    }
}

/// The iPhone signs both keys of this connection, so nobody can use a signature
/// from another one.
fn is_signed(proof: &[u8], iphone: &VerifyingKey, theirs: &PublicKey, ours: &PublicKey) -> bool {
    let name = collect(proof, part::IDENTIFIER);
    let signed = [theirs.as_bytes(), &name[..], ours.as_bytes()].concat();
    Signature::from_slice(&collect(proof, part::SIGNATURE))
        .is_ok_and(|signature| iphone.verify_strict(&signed, &signature).is_ok())
}

/// The library's own words could hold what the other side sent.
fn lost(e: IdeviceError) -> Error {
    Error::Connect(match e {
        IdeviceError::Socket(e) => e.kind().to_string(),
        _ => "it did not answer like an iPhone".into(),
    })
}

fn pairing_data(message: &Value) -> Option<&Value> {
    at(message, &["event", "_0", "pairingData", "_0", "data"])
}

fn at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter()
        .try_fold(value, |value, key| value.as_dictionary()?.get(key))
}

fn cipher(secret: &[u8], salt: &str, info: &str) -> ChaCha20Poly1305 {
    let mut key = [0; 32];
    Hkdf::<Sha512>::new(Some(salt.as_bytes()), secret)
        .expand(info.as_bytes(), &mut key)
        .expect("32 bytes is a valid length");
    ChaCha20Poly1305::new(&key.into())
}

fn open(cipher: &ChaCha20Poly1305, message: &[u8; 8], sealed: &[u8]) -> Option<Vec<u8>> {
    let mut nonce = [0; 12];
    nonce[4..].copy_from_slice(message);
    cipher.decrypt(&nonce.into(), sealed).ok()
}

fn seal(cipher: &ChaCha20Poly1305, nonce: [u8; 12], plain: &[u8]) -> Result<Vec<u8>> {
    cipher
        .encrypt(&nonce.into(), plain)
        .map_err(|_| Error::Invalid("cannot encrypt".into()))
}

/// Parts longer than 255 bytes come in pieces with the same number.
fn collect(data: &[u8], number: u8) -> Vec<u8> {
    let (mut rest, mut found) = (data, Vec::new());
    while let [kind, length, tail @ ..] = rest {
        let Some((value, tail)) = tail.split_at_checked(usize::from(*length)) else {
            return Vec::new();
        };
        if *kind == number {
            found.extend_from_slice(value);
        }
        rest = tail;
    }
    found
}

fn join(parts: &[(u8, &[u8])]) -> Vec<u8> {
    let mut data = Vec::new();
    for (number, value) in parts {
        for piece in value.chunks(255) {
            data.extend([*number, piece.len() as u8]);
            data.extend(piece);
        }
    }
    data
}

#[cfg(test)]
pub(crate) mod tests {
    use ed25519_dalek::SigningKey;
    use tokio::io::{AsyncReadExt, DuplexStream, duplex};

    use super::*;

    pub(crate) const PORT: u16 = 50_123;

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    pub(crate) fn pairing() -> Pairing {
        Pairing {
            ours: RpPairingFile::generate("test"),
            iphone: key(1).verifying_key(),
        }
    }

    /// Of another iPhone.
    pub(crate) fn another_pairing() -> Pairing {
        Pairing {
            iphone: key(2).verifying_key(),
            ..pairing()
        }
    }

    /// What the other side does wrong.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub(crate) enum Trick {
        None,
        /// An error instead of a proof.
        Refuses,
        OtherKey,
        NoProof,
        /// A real signature, but from another connection.
        OldProof,
        BrokenProof,
        NoKey,
        Forgot,
    }

    /// The iPhone's side of a connection. Returns whether it got anything after
    /// its own proof.
    pub(crate) async fn answer(stream: DuplexStream, ours: RpPairingFile, trick: Trick) -> bool {
        let mut socket = RpPairingSocket::new_device(stream);
        let mut sent = 0;
        let hello = socket.recv_plain().await.unwrap();
        assert!(at(&hello, &["request", "_0", "handshake"]).is_some());
        socket
            .send_plain(json!({"response": {"_1": {"handshake": {"_0": {}}}}}), sent)
            .await
            .unwrap();
        sent += 1;
        let mut send = async |socket: &mut RpPairingSocket<DuplexStream>, parts: &[(u8, &[u8])]| {
            let data = RpPairingSocket::<DuplexStream>::serialize_bytes(&join(parts));
            let event = json!({"event": {"_0": {"pairingData": {"_0": {"data": data}}}}});
            socket.send_plain(event, sent).await.unwrap();
            sent += 1;
        };
        let parts = |message: &Value| {
            let data = pairing_data(message).unwrap().clone();
            RpPairingSocket::<DuplexStream>::deserialize_bytes(data).unwrap()
        };

        let first = parts(&socket.recv_plain().await.unwrap());
        // Nothing but a key for this connection.
        assert_eq!(first.len(), 3 + 34);
        let theirs: [u8; 32] = collect(&first, part::PUBLIC_KEY).try_into().unwrap();
        let secret = StaticSecret::from([5; 32]);
        let public = PublicKey::from(&secret);
        let shared = secret.diffie_hellman(&PublicKey::from(theirs)).to_bytes();
        let cipher = cipher(
            &shared,
            "Pair-Verify-Encrypt-Salt",
            "Pair-Verify-Encrypt-Info",
        );
        let signer = key(if trick == Trick::OtherKey { 2 } else { 1 });
        let seen = if trick == Trick::OldProof {
            [6; 32]
        } else {
            theirs
        };
        let signature = signer.sign(&[public.as_bytes(), &b"iPhone"[..], &seen].concat());
        let proof = join(&[
            (part::IDENTIFIER, b"iPhone"),
            (part::SIGNATURE, &signature.to_bytes()),
        ]);
        let mut sealed = seal(&cipher, *b"\0\0\0\0PV-Msg02", &proof).unwrap();
        if trick == Trick::BrokenProof {
            sealed[0] ^= 1;
        }
        let mut reply = vec![(part::STATE, &[2][..])];
        if trick != Trick::NoKey {
            reply.push((part::PUBLIC_KEY, public.as_bytes()));
        }
        if trick != Trick::NoProof {
            reply.push((part::ENCRYPTED, &sealed));
        }
        if trick == Trick::Refuses {
            reply = vec![(part::STATE, &[2]), (part::ERROR, &[2])];
        }
        send(&mut socket, &reply).await;
        if !matches!(trick, Trick::None | Trick::Forgot) {
            return socket.inner.read(&mut [0; 1]).await.unwrap() > 0;
        }

        let last = parts(&socket.recv_plain().await.unwrap());
        let proof = open(&cipher, b"PV-Msg03", &collect(&last, part::ENCRYPTED)).unwrap();
        let name = collect(&proof, part::IDENTIFIER);
        assert_eq!(name, ours.identifier.as_bytes());
        let signature = Signature::from_slice(&collect(&proof, part::SIGNATURE)).unwrap();
        ours.e_public_key
            .verify_strict(
                &[&theirs, &name[..], public.as_bytes()].concat(),
                &signature,
            )
            .unwrap();
        if trick == Trick::Forgot {
            send(&mut socket, &[(part::STATE, &[4]), (part::ERROR, &[2])]).await;
            return true;
        }
        send(&mut socket, &[(part::STATE, &[4])]).await;

        let request = socket.recv_plain().await.unwrap();
        let sealed = at(&request, &["message", "streamEncrypted", "_0"]).unwrap();
        let sealed = RpPairingSocket::<DuplexStream>::deserialize_bytes(sealed.clone()).unwrap();
        let from = super::cipher(&shared, "", "ClientEncrypt-main");
        let plain = from.decrypt(&Nonce::default(), &sealed[..]).unwrap();
        assert!(String::from_utf8(plain).unwrap().contains("createListener"));
        let answer = json!({"response": {"_1": {"createListener": {"port": PORT}}}});
        let to = super::cipher(&shared, "", "ServerEncrypt-main");
        let sealed = seal(&to, [0; 12], answer.to_string().as_bytes()).unwrap();
        socket.send_encrypted(sealed, 9).await.unwrap();
        // Keeps the connection open, as an iPhone does.
        let _ = socket.recv_plain().await;
        true
    }

    async fn connect(trick: Trick) -> (Result<u16>, bool) {
        let pairing = pairing();
        let (here, there) = duplex(64 * 1024);
        let phone = answer(there, pairing.ours.clone(), trick);
        let work = async {
            let mut proved = Proved::new(here, &pairing).await?;
            proved.tunnel_port().await
        };
        tokio::join!(work, phone)
    }

    #[tokio::test]
    async fn the_paired_iphone_opens_a_tunnel() {
        assert_eq!(connect(Trick::None).await.0.unwrap(), PORT);
    }

    #[tokio::test]
    async fn anyone_else_gets_nothing() {
        for trick in [
            Trick::OtherKey,
            Trick::NoProof,
            Trick::OldProof,
            Trick::BrokenProof,
            Trick::NoKey,
        ] {
            let (result, got_more) = connect(trick).await;
            let error = result.unwrap_err().to_string();
            assert!(error.contains("not the iPhone that was paired"), "{error}");
            assert!(!got_more, "{trick:?}");
        }
    }

    #[tokio::test]
    async fn says_when_the_iphone_forgot_this_computer() {
        let error = connect(Trick::Forgot).await.0.unwrap_err().to_string();
        assert!(
            error.contains("Only if you removed it on the iPhone"),
            "{error}"
        );
    }

    #[test]
    fn a_file_keeps_the_key_and_an_old_one_is_refused() {
        let file = std::env::temp_dir().join(format!("ohand-{}.plist", uuid::Uuid::new_v4()));
        let read = |data: &[u8]| {
            std::fs::write(&file, data).unwrap();
            Pairing::read(&file)
        };
        let pairing = pairing();
        let same = read(&pairing.to_bytes()).unwrap();
        assert_eq!(same.iphone, pairing.iphone);
        assert_eq!(same.ours.to_bytes(), pairing.ours.to_bytes());
        // Programs that use `idevice` can still read it.
        assert!(RpPairingFile::from_bytes(&pairing.to_bytes()).is_ok());

        let refused = |data: &[u8], why: &str| {
            let error = read(data).err().unwrap().to_string();
            assert!(error.contains(why), "{error}");
        };
        refused(&pairing.ours.to_bytes(), "Pair again");
        refused(b"nonsense", "damaged");
        let mut all: plist::Dictionary = plist::from_bytes(&pairing.to_bytes()).unwrap();
        // The second one is a key that anyone can sign for.
        for bad in [vec![1; 31], [&[1][..], &[0; 31]].concat()] {
            all.insert(KEY.into(), Value::Data(bad));
            let mut data = Vec::new();
            plist::to_writer_xml(&mut data, &all).unwrap();
            refused(&data, "key is damaged");
        }
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn broken_parts_are_no_parts() {
        assert_eq!(collect(&[5, 2, 7, 8, 6, 1, 1, 5, 1, 9], 5), [7, 8, 9]);
        assert!(collect(&[5, 1, 7, 5, 200, 1], 5).is_empty());
        let long = vec![3; 300];
        assert_eq!(collect(&join(&[(5, &long)]), 5), long);
    }
}
