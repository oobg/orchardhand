//! Opens a web page on the iPhone, for the owner. No agent can ask the server for this.

use std::time::Duration;

use idevice::{
    IdeviceError, ReadWrite, RsdService, core_device::CoreDeviceServiceClient, xpc::XPCObject,
};
use plist::{Dictionary, Value};
use tokio::time::timeout;

use crate::{
    cli::links::is_web,
    native::Native,
    phone::{Error, Result},
};

const LIMIT: Duration = Duration::from_secs(10);

pub(crate) struct Apps(CoreDeviceServiceClient<Box<dyn ReadWrite>>);

impl RsdService for Apps {
    fn rsd_service_name() -> std::borrow::Cow<'static, str> {
        "com.apple.coredevice.appservice".into()
    }

    async fn from_stream(stream: Box<dyn ReadWrite>) -> std::result::Result<Self, IdeviceError> {
        Ok(Self(CoreDeviceServiceClient::new(stream).await?))
    }
}

impl Apps {
    pub async fn open(&mut self, app: &str, url: &str) -> std::result::Result<(), IdeviceError> {
        let request: XPCObject = Value::Dictionary(request(app, url)).into();
        let what = "com.apple.coredevice.feature.launchapplication";
        self.0.invoke(what, request.to_dictionary()).await.map(drop)
    }
}

fn dictionary<const N: usize>(all: [(&str, Value); N]) -> Dictionary {
    all.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

impl Native {
    /// Tells this app to open an address. That it was told does not mean that the
    /// page is there.
    pub async fn open_page(&mut self, app: &str, url: &str) -> Result<()> {
        if !url::Url::parse(url).is_ok_and(|url| is_web(&url)) {
            return Err(Error::Invalid("only http and https addresses".into()));
        }
        let failed =
            |e: IdeviceError| Error::Invalid(format!("the iPhone did not accept the address: {e}"));
        let work = async {
            let mut apps = Apps::connect_rsd(&mut self.adapter, &mut self.rsd).await?;
            apps.open(app, url).await
        };
        timeout(LIMIT, work)
            .await
            .map_err(|_| Error::Invalid("the iPhone did not answer in time".into()))?
            .map_err(failed)
    }
}

/// As when an app is opened, and what it should open.
fn request(app: &str, url: &str) -> Dictionary {
    let mut nothing = Vec::new();
    let empty = Dictionary::new();
    plist::to_writer_xml(&mut nothing, &empty).expect("memory takes everything");
    let name = dictionary([("_0", app.into())]);
    let options = dictionary([
        ("arguments", Value::Array(Vec::new())),
        ("environmentVariables", empty.clone().into()),
        ("payloadURL", dictionary([("relative", url.into())]).into()),
        ("platformSpecificOptions", Value::Data(nothing)),
        ("standardIOUsesPseudoterminals", true.into()),
        ("startStopped", false.into()),
        ("terminateExisting", false.into()),
        ("user", dictionary([("active", true.into())]).into()),
    ]);
    dictionary([
        (
            "applicationSpecifier",
            dictionary([("bundleIdentifier", name.into())]).into(),
        ),
        ("options", options.into()),
        ("standardIOIdentifiers", empty.into()),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_the_address_as_the_iphone_wants_it() {
        let request = request("com.example.browser", "https://example.com/#1");
        let options = request["options"].as_dictionary().unwrap();
        let address = options["payloadURL"].as_dictionary().unwrap();
        assert_eq!(
            address["relative"].as_string(),
            Some("https://example.com/#1")
        );
        let app = request["applicationSpecifier"].as_dictionary().unwrap();
        let app = app["bundleIdentifier"].as_dictionary().unwrap();
        assert_eq!(app["_0"].as_string(), Some("com.example.browser"));
    }
}
