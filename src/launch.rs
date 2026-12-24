//! Starts a runner that is already installed on the iPhone.

use std::{net::IpAddr, sync::Arc};

use idevice::{
    IdeviceError, IdeviceService,
    provider::IdeviceProvider,
    services::{
        dvt::xctest::{TestConfig, XCUITestService, listener::XCUITestListener},
        installation_proxy::InstallationProxyClient,
    },
};
use plist::Dictionary;

use crate::{
    native::{Native, usb_provider},
    phone::{Error, Result},
};

struct Progress;

/// Runner log lines are not shown: they contain the iPhone's address.
impl XCUITestListener for Progress {
    async fn did_begin_executing_test_plan(&mut self) -> std::result::Result<(), IdeviceError> {
        println!("Runner started. Keep this open; Ctrl-C disconnects.");
        Ok(())
    }

    async fn did_fail_to_bootstrap(
        &mut self,
        description: &str,
    ) -> std::result::Result<(), IdeviceError> {
        eprintln!("runner failed to start: {description}");
        Ok(())
    }

    async fn initialization_for_ui_testing_did_fail(
        &mut self,
        description: &str,
    ) -> std::result::Result<(), IdeviceError> {
        eprintln!("runner could not get UI access: {description}");
        Ok(())
    }
}

/// Start the runner and stay connected until it ends. The runner has no
/// authentication, so `bind` decides who can control the iPhone.
pub async fn run(bundle_id: &str, bind: IpAddr, port: u16) -> Result<()> {
    if bind.is_unspecified() {
        return Err(Error::Invalid(
            "the runner has no authentication, so it must listen on one address only".into(),
        ));
    }
    Native::over_usb().await?.prepare().await?;
    let provider: Arc<dyn IdeviceProvider> = Arc::from(usb_provider().await?);
    let failed = |e: IdeviceError| Error::Device(e.to_string());
    let mut apps = InstallationProxyClient::connect(&*provider)
        .await
        .map_err(failed)?;
    let mut config = TestConfig::from_installation_proxy(&mut apps, bundle_id, None)
        .await
        .map_err(|e| Error::Device(format!("{bundle_id} is not a usable runner: {e}")))?;
    config.runner_env = Some(environment(bind, port));
    XCUITestService::new(provider)
        .run(config, &mut Progress, None)
        .await
        .map_err(failed)
}

fn environment(bind: IpAddr, port: u16) -> Dictionary {
    let mut env = Dictionary::new();
    env.insert("USE_PORT".into(), port.to_string().into());
    env.insert("USE_IP".into(), bind.to_string().into());
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn never_listens_on_every_network() {
        for bind in ["0.0.0.0", "::"] {
            let result = run("com.example.runner", bind.parse().unwrap(), 8100).await;
            assert!(matches!(result, Err(Error::Invalid(_))), "{bind}");
        }
    }

    #[test]
    fn the_runner_is_told_where_to_listen() {
        let env = environment(IpAddr::from([127, 0, 0, 1]), 8100);
        assert_eq!(env["USE_IP"].as_string(), Some("127.0.0.1"));
        assert_eq!(env["USE_PORT"].as_string(), Some("8100"));
    }
}
