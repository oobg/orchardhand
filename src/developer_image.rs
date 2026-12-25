//! Apple's developer disk image, which turns on the services that control the
//! iPhone. It is downloaded when first needed and never shipped with this
//! project, because Apple does not allow others to redistribute it.

use std::{path::Path, time::Duration};

use sha2::{Digest, Sha256};

use crate::{
    aloud::warn_once,
    cli::setup::words::Line,
    phone::{Error, Result},
};

/// A public copy of build 27C47, taken from Xcode. The checksums below decide
/// what is accepted, so the mirror cannot change the files later.
const MIRROR: &str = "https://raw.githubusercontent.com/doronz88/DeveloperDiskImage/ddi-27C47/PersonalizedImages/Xcode_iOS_DDI_Personalized";
const CACHE: &str = "orchardhand/developer-image-27C47";
const IMAGE: (&str, &str) = (
    "Image.dmg",
    "90e3ceb3dfb331f1336a8825a033057ca9472ed7a327bb9aedf86caf734bc51e",
);
const TRUST_CACHE: (&str, &str) = (
    "Image.dmg.trustcache",
    "9a37d231c13a26745a40d5f786c57dc6b7ea9de4243fd196aba02cbd576370f5",
);
const MANIFEST: (&str, &str) = (
    "BuildManifest.plist",
    "9fee1f773fae2c81f313d4e04872a756d4cce2896354d6321e6d66fbb9b91816",
);

pub struct DeveloperImage {
    pub image: Vec<u8>,
    pub trust_cache: Vec<u8>,
    pub manifest: Vec<u8>,
}

impl DeveloperImage {
    /// Read the image from this computer's cache, downloading what is missing.
    pub async fn load() -> Result<Self> {
        let cache = dirs::cache_dir()
            .ok_or_else(|| Error::Invalid("this computer has no cache folder".into()))?
            .join(CACHE);
        Self::load_from(&cache, MIRROR).await
    }

    async fn load_from(cache: &Path, mirror: &str) -> Result<Self> {
        Ok(Self {
            image: fetch(cache, mirror, IMAGE).await?,
            trust_cache: fetch(cache, mirror, TRUST_CACHE).await?,
            manifest: fetch(cache, mirror, MANIFEST).await?,
        })
    }
}

async fn fetch(cache: &Path, mirror: &str, (name, checksum): (&str, &str)) -> Result<Vec<u8>> {
    let file = cache.join(name);
    if let Ok(data) = std::fs::read(&file)
        && matches(&data, checksum)
    {
        return Ok(data);
    }
    let data = download(&format!("{mirror}/{name}")).await.map_err(|e| {
        Error::Connect(format!(
            "cannot download the developer disk image: {}",
            e.without_url()
        ))
    })?;
    if !matches(&data, checksum) {
        return Err(Error::Invalid(format!(
            "the downloaded {name} is not the expected file"
        )));
    }
    if let Err(e) = save(&file, &data) {
        warn_once(Line::NotKept, || {
            complain!("warning: {name} was not cached and will be downloaded again: {e}");
        });
    }
    Ok(data)
}

async fn download(url: &str) -> reqwest::Result<Vec<u8>> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(300))
        .build()?;
    let response = client.get(url).send().await?.error_for_status()?;
    Ok(response.bytes().await?.to_vec())
}

/// Rename into place so that another `ohand` never sees half a file.
fn save(file: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let partial = file.with_extension(format!("{}.partial", std::process::id()));
    std::fs::write(&partial, data)?;
    std::fs::rename(&partial, file)
}

fn matches(data: &[u8], checksum: &str) -> bool {
    let actual: String = Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    actual == checksum
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    const HELLO: (&str, &str) = (
        "hello",
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
    );

    /// Answers one request with `body`, then stops listening.
    async fn mirror(body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            drop(listener);
            let _ = stream.read(&mut [0; 1024]).await;
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(body.as_bytes()).await.unwrap();
        });
        url
    }

    fn empty_dir() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("ohand-test-{}", uuid::Uuid::new_v4()))
    }

    #[tokio::test]
    async fn downloads_once_and_then_uses_the_cache() {
        let dir = empty_dir();
        let url = mirror("hello").await;
        for _ in 0..2 {
            assert_eq!(fetch(&dir, &url, HELLO).await.unwrap(), b"hello");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn replaces_a_damaged_cache() {
        let dir = empty_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hello"), "hel").unwrap();
        let url = mirror("hello").await;
        assert_eq!(fetch(&dir, &url, HELLO).await.unwrap(), b"hello");
        assert_eq!(std::fs::read(dir.join("hello")).unwrap(), b"hello");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn rejects_a_changed_download() {
        let dir = empty_dir();
        let url = mirror("other").await;
        assert!(matches!(
            fetch(&dir, &url, HELLO).await,
            Err(Error::Invalid(_))
        ));
        assert!(!dir.exists());
    }
}
