//! `ohand pair <FILE> --through`: the agent's part, on a computer that is not on the
//! iPhone's Wi-Fi. See [`far`](crate::pair::far).

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use tokio::time::{Instant, sleep, timeout_at};

use super::{
    choose,
    saved::{self, Address, write_new},
};
use crate::{
    native::{Native, REMOTE_PAIRING_PORT},
    pair::{
        Event,
        far::{self, Invitation, Told, Tried},
    },
    phone::{Error, Result},
    proxy::LocalProxy,
};

/// How long it tries to reach the iPhone with the new pairing. Its owner waits for that.
const TRYING: Duration = Duration::from_secs(90);
const PAUSE: Duration = Duration::from_secs(5);

/// Each line is for the agent and comes at once. `dir` is the folder of `ohand`.
pub async fn run(
    dir: &Path,
    file: &Path,
    invitation: &Invitation,
    proxy: Option<LocalProxy>,
) -> Result<()> {
    let tell = |told: Told| {
        if let Some(line) = line(&told) {
            println!("{line}");
        }
    };
    let mut paired = far::through(invitation, proxy, &tell).await?;
    if let Err(e) = write_new(file, &paired.pairing.to_bytes()) {
        paired.tell(Tried::NotSaved).await;
        return Err(Error::Invalid(format!(
            "cannot write {}: {e}. The iPhone now lists a pairing that this computer lost. Ask \
             your user to remove it there",
            file.display()
        )));
    }
    println!("Paired. Anyone with this file can control the iPhone, so keep it private.");
    println!("Connecting to the iPhone.");
    let reached = reach(dir, file, paired.iphone, proxy).await;
    paired
        .tell(match &reached {
            Ok(_) => Tried::Connected,
            Err(_) => Tried::NotConnected,
        })
        .await;
    let file = file.display();
    let address = reached.map_err(|e| {
        Error::Connect(format!(
            "the iPhone is paired and {file} is saved, but the iPhone was not reached yet: {e}. \
             Do not pair again. Ask your user to unlock the iPhone and to turn on Tailscale \
             there, and then run: ohand use {} --pairing-file {file}, with --proxy if you need \
             one, and ohand status",
            paired.iphone
        ))
    })?;
    if keeps_another(dir, address.host) {
        println!(
            "Connected. Another iPhone is saved here, and it stays the saved one. To use the new \
             one, run: ohand use {} --pairing-file {file}",
            address.host
        );
        return Ok(());
    }
    choose(dir, &address).await?;
    println!("Connected and saved. Commands without options now use this iPhone.");
    println!("Now run `ohand help` once to see how to use it.");
    Ok(())
}

/// `None` for what only the owner needs. They hear it at the other computer.
fn line(told: &Told) -> Option<String> {
    let line = match told {
        Told::Number(number) => {
            return Some(format!(
                "Number: {number}. Tell your user this number now, and keep this command running."
            ));
        }
        Told::Event(event) => match event {
            Event::Listening => {
                "Your user allowed it and now pairs the iPhone. The other computer says how."
            }
            // Not the digits, which this side does not need.
            Event::Code(_) => "The iPhone asks for digits. The other computer says them.",
            Event::WrongCode => "The digits did not match. Your user can try again.",
            Event::WrongCodes(_) => "The digits did not match several times. It goes on soon.",
            _ => return None,
        },
    };
    Some(line.into())
}

/// A saved iPhone is not replaced by another one without being asked. Neither is one that
/// cannot be read, because it may have needed a proxy.
fn keeps_another(dir: &Path, new: IpAddr) -> bool {
    match Address::load(dir) {
        Ok(saved) => saved.is_some_and(|saved| saved.host != new),
        Err(_) => true,
    }
}

/// With the new pairing, so that only the iPhone that was paired counts.
async fn reach(
    dir: &Path,
    file: &Path,
    host: IpAddr,
    proxy: Option<LocalProxy>,
) -> Result<Address> {
    let proxy = match proxy {
        Some(proxy) => Some(proxy),
        None => saved::proxy_for(dir, host)?,
    };
    let address = Address::new(host, REMOTE_PAIRING_PORT, file)?.through(proxy);
    let until = Instant::now() + TRYING;
    loop {
        let Address {
            host,
            port,
            pairing_file,
            proxy,
        } = &address;
        let tried = Native::over_network(*host, *port, pairing_file, *proxy);
        let why = match timeout_at(until, tried).await {
            Ok(Ok(_)) => return Ok(address),
            Ok(Err(e)) => e,
            Err(_) => Error::Connect("it did not answer in time".into()),
        };
        if Instant::now() + PAUSE >= until {
            return Err(why);
        }
        sleep(PAUSE).await;
    }
}

/// Finds out before the iPhone has accepted a pairing.
pub fn check_new(file: PathBuf) -> Result<PathBuf> {
    if file.exists() {
        return Err(Error::Invalid(format!("{} already exists", file.display())));
    }
    let folder = file.parent().filter(|f| !f.as_os_str().is_empty());
    if folder.is_some_and(|f| !f.is_dir()) || file.file_name().is_none() {
        return Err(Error::Invalid(format!("cannot save {}", file.display())));
    }
    Ok(file)
}
