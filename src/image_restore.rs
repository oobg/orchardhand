//! Puts Apple's developer disk image back after a restart.
//!
//! The iPhone answers only one connection to its image service at a time; a
//! second one waits forever. So every step opens its own connection and closes
//! it before the next step, and every step has a time limit.

use std::{future::Future, time::Duration};

use idevice::{
    IdeviceError, mobile_image_mounter::ImageMounter, rsd::RsdHandshake, tcp::handle::AdapterHandle,
};
use sha2::{Digest, Sha384};
use tokio::time::{Instant, sleep, timeout};

use crate::{
    developer_image::DeveloperImage,
    media::open_service,
    phone::{Error, Result},
};

/// Tells the person using this what is going on or what they have to do.
pub type Say<'a> = &'a (dyn Fn(&str) + Send + Sync);

/// The iPhone answers questions within a second.
const ASK: Duration = Duration::from_secs(20);
/// Includes one request to Apple.
const SIGN: Duration = Duration::from_secs(60);
/// It took 71 seconds over Wi-Fi and a relay.
const INSTALL: Duration = Duration::from_secs(600);
const UNLOCK: Duration = Duration::from_secs(600);
const UNLOCK_CHECK: Duration = Duration::from_secs(5);

const TYPE: &str = "Personalized";
/// Part of what iOS 27 answers when it has no signature for the image.
const NO_SIGNATURE: &str = "Failed to find a cached manifest";

/// The steps, each on a connection of its own.
trait Images {
    fn is_mounted(&mut self) -> impl Future<Output = Answer<bool>> + Send;
    fn developer_mode(&mut self) -> impl Future<Output = Answer<bool>> + Send;
    fn load(&mut self) -> impl Future<Output = Result<()>> + Send;
    /// The signature this iPhone kept from an earlier time.
    fn saved_signature(&mut self) -> impl Future<Output = Answer<Option<Vec<u8>>>> + Send;
    fn new_signature(&mut self) -> impl Future<Output = Answer<Vec<u8>>> + Send;
    fn install(&mut self, signature: &[u8]) -> impl Future<Output = Answer<()>> + Send;
}

type Answer<T> = std::result::Result<T, IdeviceError>;

/// Run a step within its limit. While the iPhone is locked, ask its owner once
/// to unlock it, and try the step again until they do.
macro_rules! step {
    ($say:expr, $limit:expr, $what:literal, $call:expr) => {{
        let give_up = Instant::now() + UNLOCK;
        let mut asked = false;
        loop {
            match timeout($limit, $call).await {
                Err(_) => {
                    return Err(Error::Device(format!(
                        "the iPhone did not answer while {}",
                        $what
                    )));
                }
                Ok(Err(IdeviceError::DeviceLocked)) if Instant::now() < give_up => {
                    if !asked {
                        $say("The iPhone is locked. Unlock it to continue.");
                        asked = true;
                    }
                    sleep(UNLOCK_CHECK).await;
                }
                Ok(Err(e)) => return Err(explain(&e, $what)),
                Ok(Ok(answer)) => break answer,
            }
        }
    }};
}

fn explain(e: &IdeviceError, what: &str) -> Error {
    Error::Device(match e {
        IdeviceError::DeveloperModeNotEnabled => {
            "turn on Developer Mode in Settings > Privacy & Security".into()
        }
        IdeviceError::DeviceLocked => "the iPhone stayed locked; unlock it and try again".into(),
        e => format!("failed while {what}: {e}"),
    })
}

/// Mount the image unless it is there already.
pub async fn restore(adapter: &mut AdapterHandle, rsd: &RsdHandshake, say: Say<'_>) -> Result<()> {
    let mut phone = Mounter {
        adapter,
        rsd,
        files: None,
    };
    run(&mut phone, say).await
}

async fn run(phone: &mut impl Images, say: Say<'_>) -> Result<()> {
    if step!(say, ASK, "looking for the image", phone.is_mounted()) {
        return Ok(());
    }
    if !step!(say, ASK, "checking Developer Mode", phone.developer_mode()) {
        return Err(explain(&IdeviceError::DeveloperModeNotEnabled, ""));
    }
    say("Mounting Apple's developer disk image, needed after every restart...");
    phone.load().await?;
    let signature = match step!(say, ASK, "looking for a signature", phone.saved_signature()) {
        Some(signature) => signature,
        None => {
            say("Asking Apple to sign it for this iPhone...");
            step!(say, SIGN, "getting a signature", phone.new_signature())
        }
    };
    step!(
        say,
        INSTALL,
        "mounting the image",
        phone.install(&signature)
    );
    Ok(())
}

struct Mounter<'a> {
    adapter: &'a mut AdapterHandle,
    rsd: &'a RsdHandshake,
    files: Option<DeveloperImage>,
}

impl Mounter<'_> {
    /// Dropping the result closes the connection.
    async fn open(&mut self) -> Answer<ImageMounter> {
        open_service(self.adapter, self.rsd).await
    }

    fn files(&self) -> Answer<&DeveloperImage> {
        self.files
            .as_ref()
            .ok_or_else(|| IdeviceError::UnexpectedResponse("the image is not loaded".into()))
    }
}

/// The iPhone answers "nothing there" by saying so in one of two ways or by
/// hanging up.
fn or_nothing<T>(answer: Answer<T>) -> Answer<Option<T>> {
    match answer {
        Ok(found) => Ok(Some(found)),
        Err(IdeviceError::NotFound) => Ok(None),
        Err(IdeviceError::InternalError(why)) if why.contains(NO_SIGNATURE) => Ok(None),
        Err(IdeviceError::Socket(e)) if e.kind() != std::io::ErrorKind::TimedOut => Ok(None),
        Err(e) => Err(e),
    }
}

impl Images for Mounter<'_> {
    async fn is_mounted(&mut self) -> Answer<bool> {
        let mut mounter = self.open().await?;
        Ok(or_nothing(mounter.lookup_image(TYPE).await)?.is_some())
    }

    async fn developer_mode(&mut self) -> Answer<bool> {
        self.open().await?.query_developer_mode_status().await
    }

    async fn load(&mut self) -> Result<()> {
        self.files = Some(DeveloperImage::load().await?);
        Ok(())
    }

    async fn saved_signature(&mut self) -> Answer<Option<Vec<u8>>> {
        let digest = Sha384::digest(&self.files()?.image).to_vec();
        let mut mounter = self.open().await?;
        or_nothing(
            mounter
                .query_personalization_manifest("DeveloperDiskImage", digest)
                .await,
        )
    }

    async fn new_signature(&mut self) -> Answer<Vec<u8>> {
        let manifest: plist::Dictionary = plist::from_bytes(&self.files()?.manifest)?;
        let chip = self
            .rsd
            .properties
            .get("UniqueChipID")
            .and_then(plist::Value::as_unsigned_integer)
            .ok_or_else(|| IdeviceError::UnexpectedResponse("no chip ID".into()))?;
        self.open()
            .await?
            .get_manifest_from_tss(&manifest, chip)
            .await
    }

    async fn install(&mut self, signature: &[u8]) -> Answer<()> {
        let mut mounter = self.open().await?;
        let files = self.files()?;
        mounter
            .upload_image(TYPE, &files.image, signature.to_vec())
            .await?;
        let trust_cache = Some(files.trust_cache.clone());
        mounter
            .mount_image(TYPE, signature.to_vec(), trust_cache, None)
            .await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct Fake {
        mounted: bool,
        no_developer_mode: bool,
        saved: Option<Vec<u8>>,
        /// How many times installing is refused because of the lock.
        locked: u32,
        hangs: bool,
        steps: Vec<&'static str>,
        installed: Option<Vec<u8>>,
    }

    impl Images for Fake {
        async fn is_mounted(&mut self) -> Answer<bool> {
            self.steps.push("mounted?");
            Ok(self.mounted)
        }

        async fn developer_mode(&mut self) -> Answer<bool> {
            self.steps.push("mode?");
            Ok(!self.no_developer_mode)
        }

        async fn load(&mut self) -> Result<()> {
            self.steps.push("load");
            Ok(())
        }

        async fn saved_signature(&mut self) -> Answer<Option<Vec<u8>>> {
            self.steps.push("saved?");
            if self.hangs {
                std::future::pending().await
            }
            Ok(self.saved.clone())
        }

        async fn new_signature(&mut self) -> Answer<Vec<u8>> {
            self.steps.push("sign");
            Ok(vec![2])
        }

        async fn install(&mut self, signature: &[u8]) -> Answer<()> {
            self.steps.push("install");
            if self.locked > 0 {
                self.locked -= 1;
                return Err(IdeviceError::DeviceLocked);
            }
            self.installed = Some(signature.to_vec());
            Ok(())
        }
    }

    async fn restored(mut phone: Fake) -> (Fake, Result<()>, Vec<String>) {
        let said = Mutex::new(Vec::new());
        let say = |message: &str| said.lock().unwrap().push(message.to_owned());
        let result = run(&mut phone, &say).await;
        (phone, result, said.into_inner().unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn an_image_that_is_there_is_left_alone() {
        let (phone, result, said) = restored(Fake {
            mounted: true,
            ..Fake::default()
        })
        .await;
        assert!(result.is_ok() && said.is_empty());
        assert_eq!(phone.steps, ["mounted?"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_saved_signature_is_used_before_asking_apple() {
        let (phone, result, _) = restored(Fake {
            saved: Some(vec![1]),
            ..Fake::default()
        })
        .await;
        assert!(result.is_ok());
        assert_eq!(phone.installed, Some(vec![1]));
        assert!(!phone.steps.contains(&"sign"));

        let (phone, ..) = restored(Fake::default()).await;
        assert_eq!(phone.installed, Some(vec![2]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_locked_phone_is_waited_for_and_its_owner_asked_once() {
        let (phone, result, said) = restored(Fake {
            locked: 20,
            ..Fake::default()
        })
        .await;
        assert!(result.is_ok() && phone.installed.is_some());
        let asked = said.iter().filter(|s| s.contains("Unlock")).count();
        assert_eq!(asked, 1);

        let began = Instant::now();
        let (_, result, _) = restored(Fake {
            locked: u32::MAX,
            ..Fake::default()
        })
        .await;
        assert!(result.unwrap_err().to_string().contains("stayed locked"));
        assert!(began.elapsed() <= UNLOCK + UNLOCK_CHECK);
    }

    #[tokio::test(start_paused = true)]
    async fn a_phone_that_never_answers_does_not_hang_the_restore() {
        let began = Instant::now();
        let (_, result, _) = restored(Fake {
            hangs: true,
            ..Fake::default()
        })
        .await;
        assert!(result.unwrap_err().to_string().contains("did not answer"));
        assert_eq!(began.elapsed(), ASK);
    }

    #[tokio::test(start_paused = true)]
    async fn without_developer_mode_nothing_is_loaded() {
        let (phone, result, _) = restored(Fake {
            no_developer_mode: true,
            ..Fake::default()
        })
        .await;
        assert!(result.unwrap_err().to_string().contains("Developer Mode"));
        assert_eq!(phone.steps, ["mounted?", "mode?"]);
    }

    #[test]
    fn a_missing_signature_is_not_a_failure() {
        // Shortened from what an iPhone answered.
        let missing = r#"Error Domain=com.apple.MobileStorage.ErrorDomain Code=-2 "Failed to copy personalization manifest." UserInfo={NSUnderlyingError=... "Failed to find a cached manifest (im4m) for variant DeveloperDiskImage (personalization required)."}"#;
        let answer = |why: &str| -> Answer<()> { Err(IdeviceError::InternalError(why.into())) };
        assert!(or_nothing(answer(missing)).unwrap().is_none());
        assert!(or_nothing(answer("something else")).is_err());
    }

    #[test]
    fn hanging_up_means_nothing_there_but_silence_does_not() {
        let broken =
            |kind: std::io::ErrorKind| -> Answer<()> { Err(IdeviceError::Socket(kind.into())) };
        assert!(
            or_nothing(broken(std::io::ErrorKind::BrokenPipe))
                .unwrap()
                .is_none()
        );
        assert!(or_nothing(broken(std::io::ErrorKind::TimedOut)).is_err());
    }
}
