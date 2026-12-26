//! Find out whether a real iPhone tells the names of apps as its Home Screen shows them.
//!
//! ```sh
//! OHAND_HOST=<Tailscale address> OHAND_PAIRING_FILE=<file> cargo run --example home_names
//! ```
//!
//! It only reads. It prints field names, counts, and the texts of a few apps of Apple, but
//! never the name or the ID of any other app. Stop every other `ohand` first, with
//! `ohand stop` and by ending `ohand serve`.

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    net::IpAddr,
    time::Duration,
};

use futures_util::TryStreamExt;
use idevice::{
    ReadWrite, core_device::AppServiceClient, rsd::RsdHandshake,
    springboardservices::SpringBoardServicesClient, tcp::handle::AdapterHandle,
};
use orchardhand::native::{Native, REMOTE_PAIRING_PORT};
use plist::Value;
use tokio::time::timeout;

type Failure = Box<dyn Error + Send + Sync>;

const WAIT: Duration = Duration::from_secs(30);
/// The only apps that are printed.
const SHOWN: [&str; 6] = [
    "com.apple.calculator",
    "com.apple.mobiletimer",
    "com.apple.Maps",
    "com.apple.mobilesafari",
    "com.apple.Preferences",
    "com.apple.weather",
];

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Failure> {
    let (Ok(host), Ok(pairing)) = (
        std::env::var("OHAND_HOST"),
        std::env::var("OHAND_PAIRING_FILE"),
    ) else {
        return Err("Set OHAND_HOST and OHAND_PAIRING_FILE.".into());
    };
    let host: IpAddr = host
        .parse()
        .map_err(|_| "OHAND_HOST is not an IP address")?;
    let connecting = Native::over_network(host, REMOTE_PAIRING_PORT, pairing.as_ref(), None);
    let native = timeout(WAIT, connecting)
        .await
        .map_err(|_| "the iPhone did not answer")??;
    let (mut adapter, mut rsd) = native.into_tunnel();
    let listed = timeout(WAIT, listed(&mut adapter, &mut rsd))
        .await
        .map_err(|_| "the list of apps did not come")??;
    println!("{} apps in the list", listed.len());
    for app in SHOWN {
        println!("  {app}: {:?}", listed.get(app));
    }
    for version in [None, Some("2")] {
        println!("\nHome Screen, format {version:?}");
        match timeout(WAIT, icons(&mut adapter, &mut rsd, version)).await {
            Ok(Ok(icons)) => print!("{}", Report::of(&icons, &listed)),
            // The text of an error could have a name in it.
            Ok(Err(_)) => println!("  refused"),
            Err(_) => println!("  no answer"),
        }
    }
    Ok(())
}

/// The names in the list that `ohand` uses now, by bundle ID.
async fn listed(
    adapter: &mut AdapterHandle,
    rsd: &mut RsdHandshake,
) -> Result<BTreeMap<String, String>, Failure> {
    let mut client: AppServiceClient<Box<dyn ReadWrite>> = rsd.connect(adapter).await?;
    let apps: Vec<_> = client
        .stream_apps(false, true, false, false, true)
        .try_collect()
        .await?;
    let named = apps.into_iter().map(|a| (a.bundle_identifier, a.name));
    Ok(named.collect())
}

async fn icons(
    adapter: &mut AdapterHandle,
    rsd: &mut RsdHandshake,
    version: Option<&str>,
) -> Result<Value, Failure> {
    let mut client: SpringBoardServicesClient = rsd.connect(adapter).await?;
    Ok(client.get_icon_state(version).await?)
}

#[derive(Default)]
struct Report {
    /// Every field with the types it had.
    fields: BTreeMap<String, BTreeSet<&'static str>>,
    apps: BTreeSet<String>,
    /// For each text field of an app: how often it is the name in the list, and how often not.
    same: BTreeMap<String, (usize, usize)>,
    shown: Vec<String>,
}

impl Report {
    fn of(icons: &Value, listed: &BTreeMap<String, String>) -> Self {
        let mut report = Self::default();
        report.add(icons, listed);
        report
    }

    fn add(&mut self, value: &Value, listed: &BTreeMap<String, String>) {
        match value {
            Value::Array(all) => all.iter().for_each(|one| self.add(one, listed)),
            Value::Dictionary(all) => {
                let texts = || all.iter().filter_map(|(k, v)| Some((k, v.as_string()?)));
                if let Some((id, name)) = texts().find_map(|(_, id)| listed.get_key_value(id)) {
                    self.apps.insert(id.clone());
                    for (field, text) in texts().filter(|(_, text)| text != id) {
                        let (same, other) = self.same.entry(field.clone()).or_default();
                        *(if text == name { same } else { other }) += 1;
                    }
                    if SHOWN.contains(&id.as_str()) {
                        let texts: Vec<_> = texts().map(|(k, v)| format!("{k}={v}")).collect();
                        self.shown.push(texts.join(", "));
                    }
                }
                for (field, value) in all {
                    // Anything else could be a name.
                    let is_plain = field.chars().all(|c| c.is_ascii_alphanumeric());
                    let field = match is_plain && !listed.contains_key(field) {
                        true => field,
                        false => "(not shown)",
                    };
                    let types = self.fields.entry(field.into()).or_default();
                    types.insert(type_of(value));
                    self.add(value, listed);
                }
            }
            _ => {}
        }
    }
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "  fields: {:?}", self.fields)?;
        writeln!(f, "  apps of the list that are there: {}", self.apps.len())?;
        for (field, (same, other)) in &self.same {
            writeln!(f, "  {field}: {same} like in the list, {other} not")?;
        }
        for app in &self.shown {
            writeln!(f, "  {app}")?;
        }
        Ok(())
    }
}

fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Array(_) => "array",
        Value::Dictionary(_) => "dictionary",
        Value::String(_) => "text",
        Value::Boolean(_) => "boolean",
        Value::Integer(_) | Value::Real(_) => "number",
        Value::Date(_) => "date",
        Value::Data(_) => "data",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_nothing_of_other_apps() {
        let app = |id: &str, name: &str| {
            let texts = [("id", id), ("name", name)];
            let texts = texts.map(|(k, v)| (k.to_owned(), Value::from(v)));
            Value::Dictionary(texts.into_iter().collect())
        };
        let icons = Value::Array(vec![
            Value::Array(vec![app("com.apple.Maps", "지도")]),
            app("com.example.secret", "Secret"),
            app("com.example.unlisted", "Unlisted"),
            Value::Dictionary(
                [("com.example.unlisted".to_owned(), Value::from(true))]
                    .into_iter()
                    .collect(),
            ),
        ]);
        let listed = [("com.apple.Maps", "Maps"), ("com.example.secret", "Secret")];
        let listed = listed.map(|(id, name)| (id.to_owned(), name.to_owned()));
        let said = Report::of(&icons, &listed.into_iter().collect()).to_string();
        assert!(said.contains("id=com.apple.Maps, name=지도"), "{said}");
        assert!(said.contains("name: 1 like in the list, 1 not"), "{said}");
        for private in ["ecret", "nlisted"] {
            assert!(!said.contains(private), "{said}");
        }
    }
}
