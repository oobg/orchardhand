//! Control through a WebDriverAgent runner that is already serving HTTP.

use std::time::Duration;

use base64::{Engine, prelude::BASE64_STANDARD};
use reqwest::{Client, Method};
use serde_json::{Value, json};

use crate::phone::{Error, Node, Phone, Point, Reach, Result};

pub(crate) const NOT_READY: &str = "the runner is up but not ready";

/// The address of a runner.
pub struct RunnerAt(pub String);

impl Reach for RunnerAt {
    type Phone = Runner;

    async fn reach(&self) -> Result<Runner> {
        Runner::new(&self.0)
    }
}

pub struct Runner {
    base: String,
    http: Client,
    session: Option<String>,
}

impl Runner {
    pub fn new(url: &str) -> Result<Self> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(60))
            // The address is a phone on a private network. Never hand it to a proxy.
            .no_proxy()
            // A second copy of a tap is a second tap.
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| Error::Connect(e.to_string()))?;
        Ok(Self {
            base: url.trim_end_matches('/').to_owned(),
            http,
            session: None,
        })
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        self.exchange(method, path, body).await.map_err(|(_, e)| e)
    }

    /// The step that touches the iPhone. Unless the connection was never made,
    /// a failure does not tell whether the runner acted before it.
    async fn act(&self, path: &str, body: Value) -> Result<()> {
        match self.exchange(Method::POST, path, Some(body)).await {
            Ok(_) => Ok(()),
            Err((Reached::No, e)) => Err(e),
            Err((Reached::Maybe, Error::Connect(m) | Error::Device(m))) => Err(Error::Uncertain(m)),
            Err((Reached::Maybe, e)) => Err(Error::Uncertain(e.to_string())),
        }
    }

    async fn exchange(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> std::result::Result<Value, (Reached, Error)> {
        let mut request = self.http.request(method, format!("{}{path}", self.base));
        if let Some(body) = body {
            request = request.json(&body);
        }
        // `without_url`: the address must not end up in logs people paste.
        let response = request.send().await.map_err(|e| {
            let reached = if e.is_connect() || e.is_builder() {
                Reached::No
            } else {
                Reached::Maybe
            };
            (reached, Error::Connect(e.without_url().to_string()))
        })?;
        let ok = response.status().is_success();
        let mut reply: Value = response
            .json()
            .await
            .map_err(|e| (Reached::Maybe, Error::Device(e.without_url().to_string())))?;
        let value = reply["value"].take();
        if ok && value.get("error").is_none_or(Value::is_null) {
            return Ok(value);
        }
        let message = value["message"].as_str().unwrap_or("unknown error");
        Err((Reached::Maybe, Error::Device(message.to_owned())))
    }

    /// Input needs a session. It is made without an app, so no app is launched.
    async fn session(&mut self) -> Result<String> {
        if let Some(id) = &self.session {
            return Ok(id.clone());
        }
        let body = json!({ "capabilities": { "alwaysMatch": {} } });
        let value = self.call(Method::POST, "/session", Some(body)).await?;
        let id = value["sessionId"]
            .as_str()
            .ok_or_else(|| Error::Device("the runner did not return a session".into()))?;
        self.session = Some(id.to_owned());
        Ok(id.to_owned())
    }

    async fn screen_size(&self) -> Result<(f64, f64)> {
        let value = self.call(Method::GET, "/wda/screen", None).await?;
        let size = &value["screenSize"];
        match (size["width"].as_f64(), size["height"].as_f64()) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Ok((w, h)),
            _ => Err(Error::Device(
                "the runner did not report a screen size".into(),
            )),
        }
    }
}

/// Whether a request can have reached the runner.
enum Reached {
    No,
    Maybe,
}

/// Only display a short numeric major.minor or major.minor.patch from the runner.
fn ios_version(text: &str) -> bool {
    if text.len() > 11 || text.starts_with('0') {
        return false;
    }
    let mut parts = text.split('.');
    (2..=3).contains(&parts.clone().count())
        && parts.all(|part| {
            (1..=3).contains(&part.len())
                && (part == "0" || !part.starts_with('0'))
                && part.bytes().all(|b| b.is_ascii_digit())
        })
}

impl Phone for Runner {
    async fn status(&mut self) -> Result<String> {
        let value = self.call(Method::GET, "/status", None).await?;
        if value["ready"].as_bool() != Some(true) {
            return Err(Error::Device(NOT_READY.into()));
        }
        let ios = value["os"]["version"]
            .as_str()
            .filter(|version| ios_version(version))
            .unwrap_or("unknown");
        Ok(format!("ready (runner, iOS {ios})"))
    }

    async fn read(&mut self) -> Result<Vec<Node>> {
        let size = self.screen_size().await?;
        let tree = self.call(Method::GET, "/source?format=json", None).await?;
        let mut nodes = Vec::new();
        collect(&tree, size, &mut nodes);
        Ok(nodes)
    }

    async fn screenshot(&mut self) -> Result<Vec<u8>> {
        let value = self.call(Method::GET, "/screenshot", None).await?;
        BASE64_STANDARD
            .decode(value.as_str().unwrap_or_default())
            .ok()
            .filter(|png| !png.is_empty())
            .ok_or_else(|| Error::Device("the runner returned no image".into()))
    }

    async fn tap(&mut self, at: Point) -> Result<()> {
        let (w, h) = self.screen_size().await?;
        let session = self.session().await?;
        let body = json!({ "x": at.x() * w, "y": at.y() * h });
        self.act(&format!("/session/{session}/wda/tap"), body).await
    }

    async fn open(&mut self, bundle_id: &str) -> Result<()> {
        let session = self.session().await?;
        let path = format!("/session/{session}/wda/apps/launch");
        let body = json!({ "bundleId": bundle_id });
        self.act(&path, body).await
    }

    /// WebDriverAgent opens Siri instead of locking on iOS 27 (WDA issue 1301).
    async fn lock(&mut self) -> Result<()> {
        Err(Error::Unsupported("locking the screen", "runner"))
    }

    async fn type_text(&mut self, text: &str) -> Result<()> {
        let session = self.session().await?;
        let body = json!({ "value": [text] });
        self.act(&format!("/session/{session}/wda/keys"), body)
            .await
    }
}

fn is_true(value: &Value) -> bool {
    value.as_bool() == Some(true) || matches!(value.as_str(), Some("1" | "true"))
}

/// Keep visible, labelled elements whose center is on screen.
fn collect(tree: &Value, (w, h): (f64, f64), out: &mut Vec<Node>) {
    let label = ["label", "value", "name"]
        .iter()
        .find_map(|key| tree[key].as_str().filter(|s| !s.trim().is_empty()));
    let rect = &tree["rect"];
    let center = |origin: &str, length: &str, full: f64| {
        Some((rect[origin].as_f64()? + rect[length].as_f64()? / 2.0) / full)
    };
    if let (Some(label), Some(x), Some(y)) =
        (label, center("x", "width", w), center("y", "height", h))
        && is_true(&tree["isVisible"])
        && let Ok(center) = Point::new(x, y)
    {
        let kind = tree["type"].as_str().unwrap_or("Other").to_owned();
        out.push(Node {
            kind,
            label: label.to_owned(),
            center,
        });
    }
    for child in tree["children"].as_array().into_iter().flatten() {
        collect(child, (w, h), out);
    }
}
