//! Whether a file was built by the release workflow of a repository on GitHub. The
//! workflow signs what it built, and the signature is in a public log.
//!
//! `ohand` never fetches the keys that this trusts. They are part of the program, so an
//! old one may not know newer keys, and then it refuses.

use openssl::{
    bn::BigNumContext,
    ec::{EcGroup, EcKey, EcPoint},
    ecdsa::EcdsaSig,
    hash::{Hasher, MessageDigest, hash},
    nid::Nid,
    pkey::{Id, PKey},
    sha::sha256,
    sign::Verifier as OneShot,
};
use sigstore_verify::{
    VerificationPolicy, Verifier,
    crypto::{
        CryptoProvider, Error as Fault, HashContext, SigningScheme, install_default_provider,
    },
    trust_root::{SigstoreInstance, TrustedRoot},
    types::{Bundle, HashAlgorithm, Sha256Hash, SignatureContent, Statement},
};

use super::versions::Version;

/// Says for GitHub which workflow signs.
const ISSUER: &str = "https://token.actions.githubusercontent.com";

/// Exactly one workflow of one repository, for one version.
pub struct Signer(String);

impl Signer {
    pub fn of_release(version: Version) -> Self {
        Self(format!(
            "https://github.com/oobg/orchardhand/.github/workflows/release.yml@refs/tags/v{version}"
        ))
    }
}

/// `attestations` has one in each line. One that is good for this file under this name is
/// enough.
pub fn check(name: &str, file: &[u8], attestations: &str, signer: &Signer) -> Result<(), String> {
    check_digest(name, sha256(file), attestations, signer)
}

fn check_digest(
    name: &str,
    digest: [u8; 32],
    attestations: &str,
    signer: &Signer,
) -> Result<(), String> {
    // Fails when it is there already.
    let _ = install_default_provider(&OpenSsl);
    let root = TrustedRoot::from_embedded(SigstoreInstance::PublicGood);
    let root = root.map_err(|e| e.to_string())?;
    let verifier = Verifier::new(&root).map_err(|e| e.to_string())?;
    let policy = VerificationPolicy::new(signer.0.as_str(), ISSUER);
    let digest = Sha256Hash::from_bytes(digest);
    let look = |line: &str| {
        let bundle = Bundle::from_json(line).map_err(|e| e.to_string())?;
        let checked = verifier.verify(digest, &bundle, &policy);
        checked.map_err(|e| e.to_string())?;
        is_named(&bundle, name, &digest)
            .then_some(())
            .ok_or_else(|| format!("what was signed has another name than {name}"))
    };
    let mut why = "there is no attestation".to_owned();
    for line in attestations.lines().filter(|line| !line.trim().is_empty()) {
        match look(line) {
            Ok(()) => return Ok(()),
            Err(e) => why = e,
        }
    }
    Err(why)
}

/// The library compares only the digest. Here one file has to have both, so that nobody
/// gives the file for another system the name of this one.
fn is_named(bundle: &Bundle, name: &str, digest: &Sha256Hash) -> bool {
    let SignatureContent::DsseEnvelope(envelope) = &bundle.content else {
        return false;
    };
    serde_json::from_slice::<Statement>(envelope.payload.as_bytes()).is_ok_and(|statement| {
        let mut files = statement.subject.iter();
        files.any(|file| file.name == name && file.digest.sha256.as_ref() == Some(digest))
    })
}

/// Calculates for the library with the OpenSSL that `ohand` has anyway. What it does not
/// know is refused.
#[derive(Debug)]
struct OpenSsl;

struct Hashing(Hasher);

impl HashContext for Hashing {
    fn update(&mut self, data: &[u8]) {
        self.0.update(data).expect("OpenSSL can hash");
    }

    fn finalize(mut self: Box<Self>) -> Vec<u8> {
        self.0.finish().expect("OpenSSL can hash").to_vec()
    }
}

fn digest_of(algorithm: HashAlgorithm) -> Result<MessageDigest, Fault> {
    Ok(match algorithm {
        HashAlgorithm::Sha2256 => MessageDigest::sha256(),
        HashAlgorithm::Sha2384 => MessageDigest::sha384(),
        HashAlgorithm::Sha2512 => MessageDigest::sha512(),
        _ => return Err(Fault::UnsupportedAlgorithm("this hash".into())),
    })
}

fn curve(scheme: SigningScheme) -> Option<Nid> {
    Some(match scheme {
        SigningScheme::EcdsaP256Sha256 | SigningScheme::EcdsaP256Sha384 => Nid::X9_62_PRIME256V1,
        SigningScheme::EcdsaP384Sha256 | SigningScheme::EcdsaP384Sha384 => Nid::SECP384R1,
        _ => return None,
    })
}

/// `None` when something about it is wrong already.
fn has_signed(curve: Nid, key: &[u8], digest: &[u8], signature: &[u8]) -> Option<bool> {
    let group = EcGroup::from_curve_name(curve).ok()?;
    let point = EcPoint::from_bytes(&group, key, &mut *BigNumContext::new().ok()?).ok()?;
    let key = EcKey::from_public_key(&group, &point).ok()?;
    key.check_key().ok()?;
    let signature = EcdsaSig::from_der(signature).ok()?;
    signature.verify(digest, &key).ok()
}

impl CryptoProvider for OpenSsl {
    fn hash(&self, algorithm: HashAlgorithm) -> Result<Box<dyn HashContext>, Fault> {
        let hasher = Hasher::new(digest_of(algorithm)?).expect("OpenSSL can hash");
        Ok(Box::new(Hashing(hasher)))
    }

    fn verify_raw(
        &self,
        scheme: SigningScheme,
        key: &[u8],
        data: &[u8],
        signature: &[u8],
    ) -> Result<(), Fault> {
        let bad = || Fault::SignatureInvalid { scheme };
        if scheme == SigningScheme::Ed25519 {
            let key = PKey::public_key_from_raw_bytes(key, Id::ED25519).map_err(|_| bad())?;
            let mut check = OneShot::new_without_digest(&key).map_err(|_| bad())?;
            let is_good = check.verify_oneshot(signature, data).unwrap_or(false);
            return is_good.then_some(()).ok_or_else(bad);
        }
        let unknown = || Fault::UnsupportedAlgorithm(format!("{scheme:?}"));
        let algorithm = scheme.hash_algorithm().ok_or_else(unknown)?;
        let digest = hash(digest_of(algorithm)?, data).map_err(|_| bad())?;
        self.verify_prehashed(scheme, key, &digest, signature)
    }

    fn verify_prehashed(
        &self,
        scheme: SigningScheme,
        key: &[u8],
        digest: &[u8],
        signature: &[u8],
    ) -> Result<(), Fault> {
        let unknown = || Fault::UnsupportedAlgorithm(format!("{scheme:?}"));
        let curve = curve(scheme).ok_or_else(unknown)?;
        match has_signed(curve, key, digest, signature) {
            Some(true) => Ok(()),
            _ => Err(Fault::SignatureInvalid { scheme }),
        }
    }
}

/// There is no release of `ohand` yet, so this looks at a public one of the GitHub CLI.
/// The changed ones differ from it only in what their name says.
#[cfg(test)]
mod tests {
    use openssl::{
        ec::EcKey,
        pkey::{PKey, Private},
        sign::Signer as Signs,
    };

    use super::*;

    const NAME: &str = "gh_2.108.0_linux_amd64.tar.gz";
    const DIGEST: &str = "09e70fd99387e52be0194131aafbac111d3404970ccc0a936f77654bba5f691e";
    const WORKFLOW: &str =
        "https://github.com/cli/cli/.github/workflows/deployment.yml@refs/heads/trunk";
    const GOOD: &str = include_str!("../../tests/attestations/one.jsonl");

    fn look(digest: &str, attestations: &str, signer: &str) -> Result<(), String> {
        let digest = Sha256Hash::from_hex(digest).unwrap();
        check_digest(
            NAME,
            *digest.as_bytes(),
            attestations,
            &Signer(signer.into()),
        )
    }

    #[test]
    fn takes_only_the_file_that_this_workflow_signed() {
        look(DIGEST, GOOD, WORKFLOW).unwrap();
        // GitHub adds others, and one is enough.
        let several = include_str!("../../tests/attestations/bundles.jsonl");
        assert!(several.lines().count() > 1);
        look(DIGEST, several, WORKFLOW).unwrap();

        let changed_file = DIGEST.replacen('0', "1", 1);
        let why = look(&changed_file, GOOD, WORKFLOW).unwrap_err();
        assert!(!why.is_empty());
        for (from, to) in [
            ("cli/cli/", "cli/other/"),
            ("cli/cli/", "someone/cli/"),
            ("deployment.yml", "other.yml"),
            ("refs/heads/trunk", "refs/heads/other"),
            ("refs/heads/trunk", "refs/tags/v2.0.0"),
            ("refs/heads/trunk", "refs/heads/trun"),
            ("https://github.com", "https://example.com"),
        ] {
            let other = WORKFLOW.replacen(from, to, 1);
            assert_ne!(other, WORKFLOW);
            assert!(look(DIGEST, GOOD, &other).is_err(), "{other}");
        }
        let ours = Signer::of_release("0.2.0".parse().unwrap());
        assert!(look(DIGEST, GOOD, &ours.0).is_err());
        // Not the file with this content, but any other.
        assert!(check(NAME, b"another file", GOOD, &Signer(WORKFLOW.into())).is_err());
    }

    #[test]
    fn the_name_and_the_content_belong_together() {
        let digest = *Sha256Hash::from_hex(DIGEST).unwrap().as_bytes();
        let look = |name: &str| check_digest(name, digest, GOOD, &Signer(WORKFLOW.into()));
        look(NAME).unwrap();
        // This one was signed at the same time, with another content.
        for other in ["gh_2.108.0_linux_386.deb", "", "gh_2.108.0_linux_amd64.tar"] {
            let why = look(other).unwrap_err();
            assert!(why.contains("another name"), "{other}: {why}");
        }
    }

    #[test]
    fn refuses_a_changed_attestation() {
        for (what, changed) in [
            (
                "signature",
                include_str!("../../tests/attestations/signature.jsonl"),
            ),
            (
                "payload",
                include_str!("../../tests/attestations/payload.jsonl"),
            ),
            (
                "certificate",
                include_str!("../../tests/attestations/certificate.jsonl"),
            ),
            ("log", include_str!("../../tests/attestations/log.jsonl")),
            (
                "checkpoint",
                include_str!("../../tests/attestations/checkpoint.jsonl"),
            ),
            ("nothing", ""),
            ("a page", "<html>"),
            ("empty", "{}"),
        ] {
            assert!(look(DIGEST, changed, WORKFLOW).is_err(), "{what}");
            // A bad one does not spoil a good one next to it.
            let both = format!("{}\n{GOOD}", changed.trim());
            look(DIGEST, &both, WORKFLOW).unwrap();
        }
    }

    #[test]
    fn the_signer_names_the_version() {
        assert_eq!(
            Signer::of_release("1.2.3".parse().unwrap()).0,
            "https://github.com/oobg/orchardhand/.github/workflows/release.yml@refs/tags/v1.2.3"
        );
    }

    /// Between the library and OpenSSL.
    #[test]
    fn every_kind_of_signature_is_checked() {
        fn sign(key: &PKey<Private>, digest: Option<MessageDigest>, data: &[u8]) -> Vec<u8> {
            let mut signs = match digest {
                Some(digest) => Signs::new(digest, key),
                None => Signs::new_without_digest(key),
            }
            .unwrap();
            signs.sign_oneshot_to_vec(data).unwrap()
        }
        let mut kinds = Vec::new();
        for (curve, small, large) in [
            (
                Nid::X9_62_PRIME256V1,
                SigningScheme::EcdsaP256Sha256,
                SigningScheme::EcdsaP256Sha384,
            ),
            (
                Nid::SECP384R1,
                SigningScheme::EcdsaP384Sha256,
                SigningScheme::EcdsaP384Sha384,
            ),
        ] {
            let group = EcGroup::from_curve_name(curve).unwrap();
            let key = EcKey::generate(&group).unwrap();
            let form = openssl::ec::PointConversionForm::UNCOMPRESSED;
            let mut numbers = BigNumContext::new().unwrap();
            let public = key.public_key().to_bytes(&group, form, &mut numbers);
            let (key, public) = (PKey::from_ec_key(key).unwrap(), public.unwrap());
            for (scheme, digest) in [
                (small, MessageDigest::sha256()),
                (large, MessageDigest::sha384()),
            ] {
                kinds.push((scheme, public.clone(), sign(&key, Some(digest), b"data")));
            }
        }
        let key = PKey::generate_ed25519().unwrap();
        let public = key.raw_public_key().unwrap();
        kinds.push((SigningScheme::Ed25519, public, sign(&key, None, b"data")));
        for (at, (scheme, key, signature)) in kinds.iter().enumerate() {
            let look = |key: &[u8], data: &[u8], signature: &[u8]| {
                OpenSsl.verify_raw(*scheme, key, data, signature)
            };
            look(key, b"data", signature).unwrap();
            assert!(look(key, b"date", signature).is_err(), "{scheme:?}");
            assert!(look(key, b"data", &signature[1..]).is_err(), "{scheme:?}");
            assert!(look(key, b"data", b"").is_err(), "{scheme:?}");
            assert!(look(b"", b"data", signature).is_err(), "{scheme:?}");
            let others = kinds.iter().enumerate().filter(|(other, _)| *other != at);
            for (_, (_, _, other)) in others {
                assert!(look(key, b"data", other).is_err(), "{scheme:?}");
            }
        }
    }
}
