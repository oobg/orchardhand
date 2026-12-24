//! Commands that control the iPhone from a terminal.
//!
//! Each command becomes a [`Request`] for a [`Session`], and its [`Answer`] is
//! printed. Results go to standard output, everything else to standard error.

pub mod answer;
pub mod calls;
pub mod devices;
pub mod keeper;
mod picture;
pub mod rules;
pub mod saved;
mod script;
pub mod session;
pub(crate) mod switcher;
pub mod wire;

use std::{
    io::{IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Instant,
};

use clap::{Args, Subcommand};

use crate::phone::{Error, Phone, Point, Result};
use answer::{Answer, Ending, Go, Key, Keyboard, Noticed, Press, Request, Wait, Way, Why};
use rules::Rules;
use saved::Address;

/// Slow enough that a list does not glide far.
const SWIPE_SECONDS: f64 = 0.5;

#[derive(Subcommand)]
pub enum Command {
    /// List iPhones and whether they are ready
    Devices {
        #[command(flatten)]
        out: Out,
    },
    /// Save an iPhone, so later commands need no options. Needs --pairing-file
    Use {
        /// The iPhone's Tailscale IP address
        address: std::net::IpAddr,
        /// Forget the proxy that was saved for this iPhone
        #[arg(long)]
        direct: bool,
    },
    /// Read the texts and buttons on the screen, or take a picture of it with --image.
    /// Inputs rely on the last picture you took
    Screen {
        /// Take a picture and save it as a PNG, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        #[command(flatten)]
        out: Out,
    },
    /// Tap a point, given as fractions of the screen (0.5 0.5 is the center)
    Tap {
        x: f64,
        y: f64,
        /// Tap twice
        #[arg(long, conflicts_with = "hold")]
        double: bool,
        /// Keep the finger down for this long
        #[arg(long, value_name = "SECONDS")]
        hold: Option<f64>,
        /// When to come back
        #[arg(
            long,
            value_name = "STATE",
            default_value = "seen",
            conflicts_with = "image"
        )]
        wait: Wait,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Move a finger: up or down by about a third of the screen, or X1 Y1 X2 Y2
    Swipe {
        #[arg(required = true, num_args = 1..=4, value_name = "up|down|X1 Y1 X2 Y2")]
        path: Vec<String>,
        /// Between two points: how long it takes, up to 10. A short one lets a list glide on
        #[arg(long, value_name = "SECONDS")]
        time: Option<f64>,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Press one key or button once
    Key {
        key: Key,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Type into the field that has the keyboard, key by key. Not for passwords
    Type {
        /// Use - to read it from standard input
        text: String,
        /// The keyboard that is on the screen now
        #[arg(long)]
        keyboard: Option<Keyboard>,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Bring an app to the front
    Open {
        /// A bundle ID like com.apple.calculator, or the app's exact name
        app: String,
        /// Save a picture of the result, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        #[command(flatten)]
        out: Out,
    },
    /// Go to the Home Screen, from any app. Not on a locked iPhone
    Home {
        /// Save a picture of the result, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        #[command(flatten)]
        out: Out,
    },
    /// Go back to the app that was in front before this one
    Back {
        /// Save a picture of the result, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        #[command(flatten)]
        out: Out,
    },
    /// Open the app switcher. It gives no picture, because protected apps can be in it
    Recents {
        /// Save a picture of the result, or use - for standard output
        #[arg(long, value_name = "FILE")]
        image: Option<PathBuf>,
        #[command(flatten)]
        out: Out,
    },
    /// List installed apps. iOS leaves some of its own out
    Apps {
        #[command(flatten)]
        out: Out,
    },
    /// Type commands one after another. This is not a shell on the iPhone
    Shell,
    /// Run steps from a file without a pause in between: tap, swipe, type, open,
    /// home, back, recents and wait SECONDS, one per line. Stops at the first surprise
    Run {
        /// Use - to read the steps from standard input
        file: PathBuf,
        #[command(flatten)]
        look: Look,
        #[command(flatten)]
        out: Out,
    },
    /// Show what happens to every tap, as it happens. Ends with Ctrl-C
    Events {
        /// Print one JSON object per line
        #[arg(long)]
        json: bool,
    },
    /// Close the connection that is kept open between commands
    Stop,
    #[command(name = keeper::COMMAND, hide = true)]
    Keep,
}

impl Command {
    /// Whether it uses the saved iPhone and not a runner.
    pub fn needs_no_runner(&self) -> bool {
        matches!(self, Self::Shell | Self::Use { .. })
    }

    /// Whether it is about this computer and not about a runner.
    pub fn is_local(&self) -> bool {
        matches!(
            self,
            Self::Devices { .. } | Self::Use { .. } | Self::Shell | Self::Stop | Self::Keep
        )
    }

    /// Whether options that name an iPhone mean nothing to it.
    pub fn needs_no_iphone(&self) -> bool {
        matches!(self, Self::Stop | Self::Keep)
    }

    /// `ohand key lock`.
    pub fn lock() -> Self {
        Self::Key {
            key: Key::Lock,
            look: Look::default(),
            out: Out::default(),
        }
    }
}

impl Command {
    /// Whether it needs the standard input for itself.
    fn reads_input(&self) -> bool {
        match self {
            Self::Shell | Self::Keep => true,
            Self::Type { text, .. } => text == "-",
            Self::Run { file, .. } => file == Path::new("-"),
            _ => false,
        }
    }
}

#[derive(Args, Default)]
pub struct Look {
    /// The picture this input is based on, if it must not be a newer one
    #[arg(long, value_name = "NAME")]
    capture: Option<String>,
    /// Wait for the result and save a picture of it, or use - for standard output
    #[arg(long, value_name = "FILE")]
    image: Option<PathBuf>,
}

#[derive(Args, Clone, Copy, Default)]
pub struct Out {
    /// Print JSON
    #[arg(long)]
    json: bool,
    /// Show how long each part took
    #[arg(long)]
    timing: bool,
}

/// `given` is the iPhone from the command line. It wins over the saved one.
pub fn run(command: Command, given: Option<Address>) -> ExitCode {
    let done = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(crate::STACK_SIZE)
        .enable_all()
        .build()
        .map_err(|e| Error::Invalid(format!("cannot start: {e}")))
        .and_then(|runtime| {
            runtime
                .block_on(runtime.spawn(carry_out(command, given)))
                .unwrap_or_else(|e| Err(Error::Invalid(format!("ohand broke down: {e}"))))
        });
    done.unwrap_or_else(|e| {
        eprintln!("error: {e}");
        ExitCode::FAILURE
    })
}

async fn carry_out(command: Command, given: Option<Address>) -> Result<ExitCode> {
    let dir = saved::folder()?;
    let find = |given: Option<Address>| match given {
        Some(address) => Ok(Some(address)),
        None => Address::load(&dir),
    };
    let (request, image, out) = match command {
        Command::Use { .. } => {
            let address = given.ok_or_else(|| Error::Invalid("give --pairing-file".into()))?;
            // It may be connected to the iPhone that was saved before.
            keeper::stop(&dir).await?;
            address.save(&dir)?;
            println!("Saved. Commands without options now use this iPhone.");
            if let Some(proxy) = address.proxy {
                let word = if proxy.is_trusted() { " (trusted)" } else { "" };
                println!("They reach it through the proxy at {proxy}{word}.");
            }
            return Ok(ExitCode::SUCCESS);
        }
        Command::Devices { out } => {
            let began = Instant::now();
            let found = devices::list(&dir, find(given)?.as_ref()).await;
            if out.json {
                println!("{}", json(&found)?);
            } else if found.is_empty() {
                println!("No iPhone. Connect one by cable, or save one with `ohand use`.");
            } else {
                for iphone in &found {
                    println!("{}", iphone.line());
                }
            }
            if out.timing {
                show_total(began);
            }
            return Ok(ExitCode::SUCCESS);
        }
        Command::Shell => return Box::pin(shell(given)).await,
        Command::Stop => {
            let text = if keeper::stop(&dir).await? {
                "Closed the connection."
            } else {
                "No connection was open."
            };
            println!("{text}");
            return Ok(ExitCode::SUCCESS);
        }
        Command::Keep => {
            keeper::run().await?;
            return Ok(ExitCode::SUCCESS);
        }
        Command::Events { json } => {
            let address = saved_or(find(given)?)?;
            let each = |event: &serde_json::Value| {
                let line = if json {
                    event.to_string()
                } else {
                    event_line(event)
                };
                writeln!(std::io::stdout(), "{line}")
                    .map_err(|e| Error::Invalid(format!("cannot print: {e}")))
            };
            tokio::select! {
                ended = keeper::watch(&dir, &address, each) => {
                    ended?;
                    eprintln!("The connection was closed.");
                }
                _ = tokio::signal::ctrl_c() => {}
            }
            return Ok(ExitCode::SUCCESS);
        }
        command => request(command)?,
    };
    // Before anything is sent.
    if image.as_deref() == Some(Path::new("-")) && std::io::stdout().is_terminal() {
        return Err(Error::Invalid(
            "a PNG would fill the terminal; send it to a file or a program".into(),
        ));
    }
    let address = saved_or(find(given)?)?;
    let began = Instant::now();
    let say = |message: &str| eprintln!("{message}");
    let answer = tokio::select! {
        answer = keeper::ask(&dir, &address, &request, &say) => answer?,
        // Leaving is enough to stop the request.
        _ = tokio::signal::ctrl_c() => {
            keeper::interrupted(&request, Why::new("stopped", "you stopped it"))
        }
    };
    present(&answer, image.as_deref(), out, began)
}

/// Reads commands until the end of the input. It ends like the last command.
async fn shell(given: Option<Address>) -> Result<ExitCode> {
    let (lines, mut typed) = tokio::sync::mpsc::channel(1);
    // Waiting for a line cannot be stopped, so it gets a thread of its own.
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(std::io::Result::ok) {
            if lines.blocking_send(line).is_err() {
                break;
            }
        }
    });
    let asks = std::io::stdin().is_terminal();
    if asks {
        eprintln!(
            "Commands without `ohand`, for example: tap 0.5 0.5. `help` lists them, `exit` ends."
        );
    }
    let mut last = ExitCode::SUCCESS;
    loop {
        if asks {
            eprint!("ohand> ");
        }
        let line = tokio::select! {
            line = typed.recv() => line,
            _ = tokio::signal::ctrl_c() => None,
        };
        let Some(line) = line else { break };
        if matches!(line.trim(), "exit" | "quit") {
            break;
        }
        let done = match script::command(&line) {
            Ok(None) => continue,
            Ok(Some(command)) if command.reads_input() => Err(Error::Invalid(
                "this does not work inside of `ohand shell`".into(),
            )),
            Ok(Some(command)) => carry_out(command, given.clone()).await,
            Err(e) => Err(e),
        };
        last = done.unwrap_or_else(|e| {
            eprintln!("{e}");
            ExitCode::FAILURE
        });
    }
    Ok(last)
}

fn saved_or(address: Option<Address>) -> Result<Address> {
    address.ok_or_else(|| {
        Error::Invalid(
            "no iPhone is saved. Run: ohand use <Tailscale IP> --pairing-file <FILE>".into(),
        )
    })
}

/// For people. A kind that this version does not know still gets a line.
fn event_line(event: &serde_json::Value) -> String {
    let text = |key: &str| match &event[key] {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Null => None,
        other => Some(other.to_string()),
    };
    let mut parts = vec![
        text("at").unwrap_or_default(),
        text("type").unwrap_or_default(),
    ];
    parts.extend(text("input").map(|n| format!("#{n}")));
    parts.extend(text("state"));
    parts.extend(text("since_ms").map(|ms| format!("after {ms} ms")));
    parts.extend(text("app"));
    parts.extend(text("reason").map(|why| format!("({why})")));
    parts.join("  ")
}

/// For the runner, which has only simple commands. It does not say which app is
/// in front, so only pausing can be respected here.
pub async fn run_on(mut phone: impl Phone, command: Command) -> Result<()> {
    if let Command::Screen { image: None, .. } = command {
        permit()?;
        for node in phone.read().await? {
            println!("{node}");
        }
        return Ok(());
    }
    let (request, image, _) = request(command)?;
    let unsupported = |what| Err(Error::Unsupported(what, "runner"));
    if request.is_input() && image.is_some() {
        return unsupported("--image with an input");
    }
    permit()?;
    match request {
        Request::Screen => {
            let png = phone.screenshot().await?;
            let file = image.unwrap_or_default();
            if file == Path::new("-") {
                std::io::stdout().write_all(&png)
            } else {
                saved::write_private(&file, &png)
            }
            .map_err(|e| Error::Invalid(format!("cannot save the picture: {e}")))
        }
        Request::Tap {
            x,
            y,
            press: Press::Once,
            capture: None,
            ..
        } => phone.tap(Point::new(x, y)?).await,
        Request::Type {
            text,
            capture: None,
            ..
        } => phone.type_text(&text).await,
        Request::Open { app, .. } => phone.open(&app).await,
        _ => unsupported("this command or option"),
    }
}

fn permit() -> Result<()> {
    Rules::in_folder(saved::folder()?)
        .permit()
        .map(|_| ())
        .map_err(|why| Error::Invalid(why.message))
}

type Asked = (Request, Option<PathBuf>, Out);

fn request(command: Command) -> Result<Asked> {
    Ok(match command {
        Command::Apps { out } => (Request::Apps, None, out),
        Command::Screen { image: None, out } => (Request::Read { json: out.json }, None, out),
        Command::Screen { image, out } => (Request::Screen, image, out),
        Command::Tap {
            x,
            y,
            double,
            hold,
            wait,
            look,
            out,
        } => {
            let request = Request::Tap {
                x,
                y,
                press: Press::from_options(double, hold),
                wait,
                capture: look.capture,
                show: look.image.is_some(),
            };
            (request, look.image, out)
        }
        Command::Swipe {
            path,
            time,
            look,
            out,
        } => {
            let request = Request::Swipe {
                path: swipe_path(&path, time)?,
                capture: look.capture,
                show: look.image.is_some(),
            };
            (request, look.image, out)
        }
        Command::Key { key, look, out } => {
            let request = Request::Key {
                key,
                capture: look.capture,
                show: look.image.is_some(),
            };
            (request, look.image, out)
        }
        Command::Type {
            text,
            keyboard,
            look,
            out,
        } => {
            let request = Request::Type {
                text: if text == "-" { read_text()? } else { text },
                keyboard,
                capture: look.capture,
                show: look.image.is_some(),
            };
            (request, look.image, out)
        }
        Command::Open { app, image, out } => {
            let show = image.is_some();
            (Request::Open { app, show }, image, out)
        }
        Command::Home { image, out } => {
            let request = Request::Go {
                to: Go::Home,
                show: image.is_some(),
            };
            (request, image, out)
        }
        Command::Back { image, out } => {
            let request = Request::Go {
                to: Go::Back,
                show: image.is_some(),
            };
            (request, image, out)
        }
        Command::Recents { image, out } => {
            let request = Request::Go {
                to: Go::Recents,
                show: image.is_some(),
            };
            (request, image, out)
        }
        Command::Run { file, look, out } => {
            let text = if file == Path::new("-") {
                read_text()?
            } else {
                std::fs::read_to_string(&file)
                    .map_err(|e| Error::Invalid(format!("cannot read {}: {e}", file.display())))?
            };
            let steps = script::steps(&text)?.into_iter().map(|(_, step)| step);
            let request = Request::Batch {
                steps: steps.collect(),
                capture: look.capture,
                show: look.image.is_some(),
            };
            (request, look.image, out)
        }
        Command::Devices { .. }
        | Command::Use { .. }
        | Command::Shell
        | Command::Events { .. }
        | Command::Stop
        | Command::Keep => {
            return Err(Error::Invalid("this command does not work here".into()));
        }
    })
}

fn swipe_path(words: &[String], seconds: Option<f64>) -> Result<answer::Path> {
    let wrong = |text: &str| Error::Invalid(text.into());
    if let [way] = words {
        let way = <Way as clap::ValueEnum>::from_str(way, false)
            .map_err(|_| wrong("swipe up, down, or from X1 Y1 to X2 Y2"))?;
        if seconds.is_some() {
            return Err(wrong("--time is only for a swipe between two points"));
        }
        return Ok(answer::Path::Way(way));
    }
    let numbers: Vec<f64> = words.iter().map_while(|word| word.parse().ok()).collect();
    let [x1, y1, x2, y2] = numbers[..] else {
        return Err(wrong("a swipe between two points needs four numbers"));
    };
    Ok(answer::Path::Points {
        from: (x1, y1),
        to: (x2, y2),
        seconds: seconds.unwrap_or(SWIPE_SECONDS),
    })
}

/// Without the line break that `echo` and most editors add at the end.
fn read_text() -> Result<String> {
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|e| Error::Invalid(format!("cannot read the text: {e}")))?;
    let end = text.strip_suffix('\n').unwrap_or(&text);
    Ok(end.strip_suffix('\r').unwrap_or(end).to_owned())
}

fn json(value: &impl serde::Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|e| Error::Invalid(e.to_string()))
}

/// Prints an answer and says how the program ends.
fn present(answer: &Answer, image: Option<&Path>, out: Out, began: Instant) -> Result<ExitCode> {
    let to_stdout = image == Some(Path::new("-"));
    let mut lost = None;
    if let (Some(png), Some(file)) = (&answer.png, image) {
        let saved = if to_stdout {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(png).and_then(|()| stdout.flush())
        } else {
            saved::write_private(file, png)
        };
        lost = saved.err();
    } else if let Some(file) = image
        && !to_stdout
        && answer.outcome != Ending::NotSent
        && forget_picture(file)
    {
        eprintln!("The old picture was removed, because it does not show the screen any more.");
    }
    let read = answer.text.as_ref().filter(|text| !text.is_empty());
    let text = if let Some(text) = read {
        text.trim_end().to_owned()
    } else if out.json {
        json(answer)?
    } else {
        describe(answer)
    };
    // Standard output belongs to the picture then.
    if to_stdout {
        eprintln!("{text}");
    } else {
        println!("{text}");
    }
    if out.timing {
        show_timing(answer, began);
    }
    if let Some(e) = lost {
        eprintln!("error: the picture could not be saved: {e}");
        // An input that went out stays sent, so that nobody repeats it.
        if answer.outcome == Ending::Ok {
            return Ok(ExitCode::FAILURE);
        }
    }
    Ok(ExitCode::from(answer.outcome.exit_code()))
}

/// Someone could take an old picture for the result, and repeat what they did.
/// Only removes a picture, because a mistyped name may be another file.
fn forget_picture(file: &Path) -> bool {
    let mut start = [0; 8];
    let is_picture = std::fs::File::open(file)
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut start))
        .is_ok_and(|()| start == *b"\x89PNG\r\n\x1a\n");
    is_picture && std::fs::remove_file(file).is_ok()
}

fn describe(answer: &Answer) -> String {
    if let Some(apps) = &answer.apps {
        let lines = apps.iter().map(|a| format!("{}  {}", a.bundle_id, a.name));
        return lines.collect::<Vec<_>>().join("\n");
    }
    let mut text = match answer.outcome {
        Ending::Ok => "ok",
        Ending::Failed => "failed",
        Ending::Sent => "sent",
        Ending::NotSent => "not_sent",
        Ending::Unknown => "unknown",
        Ending::Partial => "partial",
    }
    .to_owned();
    if let Some(done) = answer.done {
        text += &format!("  steps done: {done}");
    }
    match answer.state {
        Some(Noticed::Seen) => text += "  the screen changed",
        Some(Noticed::NoChange) => text += "  no change was noticed",
        None => {}
    }
    if let Some(app) = &answer.app {
        text += &format!("  app: {app}");
    }
    if let Some(capture) = &answer.capture {
        text += &format!("  capture: {capture}");
    }
    if let Some(why) = &answer.reason {
        text += &format!("  {}: {}", why.code, why.message);
    }
    text
}

fn show_timing(answer: &Answer, began: Instant) {
    for step in &answer.timing {
        eprintln!("{:>8} ms  {}", step.ms, step.step);
    }
    show_total(began);
    if !answer.calls.is_empty() {
        eprintln!("Calls to the iPhone, which can overlap:");
    }
    for call in &answer.calls {
        eprintln!("{:>8} ms  {}, from {} ms", call.ms, call.call, call.at_ms);
    }
}

fn show_total(began: Instant) {
    eprintln!("{:>8} ms  total", began.elapsed().as_millis());
}
