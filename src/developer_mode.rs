//! Ask an iPhone on the cable to show Developer Mode in its settings. iOS can leave
//! it out until a computer has asked. This never turns it on: only the owner does.

use std::time::Duration;

use idevice::{IdeviceError, IdeviceService, amfi::AmfiClient, provider::IdeviceProvider};
use tokio::time::{Instant, sleep, timeout};

use crate::{
    native,
    phone::{Error, Result},
};

/// For the owner to unlock the iPhone and trust this computer.
pub const PATIENCE: Duration = Duration::from_secs(120);
/// For one try.
const ASK: Duration = Duration::from_secs(15);

/// Sends one request. It does not say whether the entry is really there now.
/// `say` hears once what the owner has to do on the iPhone.
pub async fn show(
    iphone: &dyn IdeviceProvider,
    patience: Duration,
    say: &dyn Fn(&str),
) -> Result<()> {
    let until = Instant::now() + patience;
    let mut was_said = false;
    loop {
        // The system makes this record once the owner trusts this computer.
        let trusted = timeout(ASK, iphone.get_pairing_file())
            .await
            .map_err(|_| slow())?;
        let asked = match trusted {
            Ok(_) => timeout(ASK, ask(iphone)).await.map_err(|_| slow())?,
            Err(IdeviceError::Socket(e)) => Err(IdeviceError::Socket(e)),
            Err(_) => Err(IdeviceError::InvalidHostID),
        };
        match asked {
            Ok(()) => return Ok(()),
            // Also when the iPhone has forgotten this computer.
            Err(IdeviceError::InvalidHostID) => {}
            Err(e) => return Err(native::connect_error(e)),
        }
        if Instant::now() >= until {
            return Err(Error::Invalid(
                "the iPhone does not trust this computer yet, so it was not asked. Unlock it, \
                 choose Trust, and try again. If you chose not to trust it before, the question \
                 may not come back by itself. Then unplug the cable and plug it in again"
                    .into(),
            ));
        }
        if !was_said {
            say("Unlock the iPhone. If it asks whether to trust this computer, choose Trust.");
            was_said = true;
        }
        sleep(Duration::from_secs(1)).await;
    }
}

async fn ask(iphone: &dyn IdeviceProvider) -> std::result::Result<(), IdeviceError> {
    let mut service = AmfiClient::connect(iphone).await?;
    service.reveal_developer_mode_option_in_ui().await
}

fn slow() -> Error {
    Error::Connect("it did not answer in time".into())
}
