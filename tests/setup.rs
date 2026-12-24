//! `ohand setup` with a pretend iPhone, Tailscale and pairing. No test pairs for
//! real, because that would show up on the iPhones nearby.

mod common;

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fs,
    net::IpAddr,
};

use common::{Folder, pair};
use orchardhand::{
    cli::{
        answer::{Answer, Ending, Why},
        saved::Address,
        setup::{self, World},
        way::{Iphone, Tailnet},
    },
    phone::{Error, Result},
};

const FIRST: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(100, 64, 0, 1));
const SECOND: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(100, 64, 0, 2));
const OTHER: &str = "whatever answered is not the iPhone that was paired";

fn iphone(address: IpAddr) -> Iphone {
    Iphone {
        address,
        online: true,
        is_own: true,
    }
}

struct Pretend {
    /// The next one after each time that the owner did something.
    tailnets: RefCell<VecDeque<Tailnet>>,
    /// Where the paired iPhone is.
    at: IpAddr,
    /// What the others say.
    others: &'static str,
    /// Why there is no picture, one after the other.
    refuses: RefCell<VecDeque<(&'static str, &'static str)>>,
    pairs: Cell<usize>,
    pairing_fails: Cell<bool>,
    proofs: RefCell<Vec<IpAddr>>,
    looks: Cell<usize>,
    /// Somebody presses Return this often.
    patience: Cell<usize>,
    said: RefCell<Vec<String>>,
}

impl Pretend {
    fn new(tailnet: Tailnet) -> Self {
        Self {
            tailnets: RefCell::new([tailnet].into()),
            at: FIRST,
            others: OTHER,
            refuses: RefCell::default(),
            pairs: Cell::new(0),
            pairing_fails: Cell::new(false),
            proofs: RefCell::default(),
            looks: Cell::new(0),
            patience: Cell::new(0),
            said: RefCell::default(),
        }
    }

    fn ready() -> Self {
        Self::new(Tailnet::On(vec![iphone(FIRST)]))
    }

    async fn run(&self, folder: &Folder) -> bool {
        self.run_with(folder, false).await
    }

    async fn run_with(&self, folder: &Folder, again: bool) -> bool {
        self.said.borrow_mut().clear();
        let done = setup::run(&folder.0, again, self).await.unwrap();
        // For the ear: no address, no table, no arrows, and only whole sentences.
        for line in self.said.borrow().iter() {
            for odd in ["100.", "|", ">", "->", "\u{1b}", "  "] {
                assert!(!line.contains(odd), "{line}");
            }
            assert!(line.ends_with('.'), "{line}");
        }
        assert_no_key(folder, &self.said.borrow().join("\n"));
        if let Some(address) = &done {
            assert!(address.is_saved_in(&folder.0));
        }
        done.is_some()
    }

    fn heard(&self, words: &str) -> bool {
        self.said.borrow().iter().any(|line| line.contains(words))
    }

    fn refuse(self, code: &'static str, message: &'static str) -> Self {
        self.refuses.borrow_mut().push_back((code, message));
        self
    }
}

impl World for Pretend {
    fn say(&self, line: &str) {
        self.said.borrow_mut().push(line.into());
    }

    async fn wait(&self) -> bool {
        if self.patience.get() == 0 {
            return false;
        }
        self.patience.set(self.patience.get() - 1);
        true
    }

    async fn tailnet(&self) -> Tailnet {
        let mut tailnets = self.tailnets.borrow_mut();
        match tailnets.len() {
            1 => tailnets[0].clone(),
            _ => tailnets.pop_front().unwrap(),
        }
    }

    async fn pair(&self, how: &[&str]) -> Result<Vec<u8>> {
        how.iter().for_each(|line| self.say(line));
        self.pairs.set(self.pairs.get() + 1);
        if self.pairing_fails.get() {
            return Err(Error::Connect("nobody typed the code in time".into()));
        }
        let file = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        pair(&file);
        let bytes = fs::read(&file).unwrap();
        fs::remove_file(file).unwrap();
        Ok(bytes)
    }

    async fn prove(&self, address: &Address) -> Result<()> {
        self.proofs.borrow_mut().push(address.host);
        match address.host == self.at {
            true => Ok(()),
            false => Err(Error::Connect(self.others.into())),
        }
    }

    async fn look(&self, _: &Address) -> Result<Answer> {
        self.looks.set(self.looks.get() + 1);
        Ok(match self.refuses.borrow_mut().pop_front() {
            Some((code, message)) => {
                let why = Why {
                    code: code.into(),
                    message: message.into(),
                };
                Answer::new(Ending::Failed, Some(why))
            }
            None => Answer::new(Ending::Ok, None),
        })
    }
}

/// Nothing of any pairing file, except the words that all of them share.
fn assert_no_key(folder: &Folder, said: &str) {
    for (_, content) in files(folder)
        .iter()
        .filter(|(name, _)| name != "iphone.json")
    {
        let content = String::from_utf8_lossy(content);
        let values = content
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with('<'));
        let mut count = 0;
        for value in values {
            assert!(!said.contains(value), "a key was shown");
            count += 1;
        }
        assert!(
            count >= 3,
            "both keys of this computer and the one of the iPhone"
        );
    }
}

/// Every file that setup writes, with its content.
fn files(folder: &Folder) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<_> = fs::read_dir(&folder.0)
        .unwrap()
        .map(|entry| entry.unwrap())
        .map(|entry| (entry.file_name().into_string().unwrap(), entry.path()))
        .filter(|(name, _)| name.starts_with("pairing") || name == "iphone.json")
        .map(|(name, path)| (name, fs::read(path).unwrap()))
        .collect();
    all.sort();
    all
}

fn save(folder: &Folder, host: IpAddr) {
    let file = folder.0.join("mine.plist");
    if !file.exists() {
        pair(&file);
    }
    let address = Address::new(host, 1, &file).unwrap();
    address.save(&folder.0).unwrap();
}

fn saved(folder: &Folder) -> Address {
    Address::load(&folder.0).unwrap().unwrap()
}

#[tokio::test]
async fn pairs_once_and_then_changes_nothing() {
    let (folder, world) = (Folder::new(), Pretend::ready());
    assert!(world.run(&folder).await);
    assert_eq!((world.pairs.get(), world.looks.get()), (1, 1));
    assert_eq!(saved(&folder).host, FIRST);
    let before = files(&folder);
    assert_eq!(before.len(), 2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let about = fs::metadata(saved(&folder).pairing_file).unwrap();
        assert_eq!(about.permissions().mode() & 0o777, 0o600);
    }
    for _ in 0..3 {
        assert!(world.run(&folder).await);
    }
    assert_eq!((world.pairs.get(), world.looks.get()), (1, 4));
    assert_eq!(files(&folder), before);
}

/// Not even the rules of the owner are there yet.
#[tokio::test]
async fn works_in_a_folder_that_does_not_exist_yet() {
    let folder = Folder::new();
    let inside = Folder(folder.0.join("new"));
    let world = Pretend::ready();
    assert!(world.run(&inside).await);
    assert_eq!((world.pairs.get(), world.looks.get()), (1, 1));
}

#[tokio::test]
async fn a_running_server_is_left_alone() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let lock = fs::File::create(folder.0.join("serve.lock")).unwrap();
    lock.lock().unwrap();
    let world = Pretend::ready();
    assert!(world.run(&folder).await);
    assert_eq!(world.looks.get(), 0);
    assert!(world.heard("nothing was checked") && !world.heard("ready"));
}

#[tokio::test]
async fn says_one_thing_to_do_when_tailscale_is_not_ready() {
    let offline = Iphone {
        online: false,
        ..iphone(FIRST)
    };
    let of_others = Iphone {
        is_own: false,
        ..iphone(FIRST)
    };
    for (tailnet, words) in [
        (Tailnet::Unknown, "Install it from tailscale.com"),
        (Tailnet::Off, "Tailscale is off on this computer"),
        (Tailnet::On(vec![]), "install Tailscale from the App Store"),
        (Tailnet::On(vec![of_others]), "from the App Store"),
        (Tailnet::On(vec![offline]), "open the Tailscale app"),
    ] {
        let (folder, world) = (Folder::new(), Pretend::new(tailnet.clone()));
        assert!(!world.run(&folder).await, "{tailnet:?}");
        assert!(world.heard(words), "{:?}", world.said);
        assert!(world.heard("Then run `ohand setup` again."));
        assert_eq!((world.pairs.get(), world.looks.get()), (0, 0));
        assert_eq!(files(&folder), []);
    }
}

#[tokio::test]
async fn goes_on_in_one_run_when_someone_is_there() {
    let folder = Folder::new();
    let world = Pretend::ready().refuse("locked", "the iPhone is locked");
    *world.tailnets.borrow_mut() = [
        Tailnet::Off,
        Tailnet::On(vec![]),
        Tailnet::On(vec![iphone(FIRST)]),
    ]
    .into();
    // Tailscale here, Tailscale there, Developer Mode, and the lock.
    world.patience.set(4);
    assert!(world.run(&folder).await);
    assert_eq!((world.pairs.get(), world.looks.get()), (1, 2));
    assert!(world.heard("Unlock it"));
}

#[tokio::test]
async fn a_pairing_is_kept_when_it_ends_too_early() {
    let folder = Folder::new();
    let world = Pretend {
        others: "timed out",
        at: SECOND,
        ..Pretend::ready()
    };
    assert!(!world.run(&folder).await);
    assert_eq!(world.pairs.get(), 1);
    assert!(Address::load(&folder.0).unwrap().is_none());
    let before = files(&folder);

    let world = Pretend::ready();
    assert!(world.run(&folder).await);
    assert_eq!(world.pairs.get(), 0, "the code is typed only once");
    assert_eq!(files(&folder)[1..], before);
}

#[tokio::test]
async fn a_failed_pairing_leaves_nothing() {
    let (folder, world) = (Folder::new(), Pretend::ready());
    world.pairing_fails.set(true);
    assert!(!world.run(&folder).await);
    assert!(world.heard("nobody typed the code in time"));
    assert_eq!(files(&folder), []);
}

#[tokio::test]
async fn saves_only_the_iphone_that_proves_itself() {
    let both = || Tailnet::On(vec![iphone(FIRST), iphone(SECOND)]);
    let folder = Folder::new();
    let world = Pretend {
        at: SECOND,
        ..Pretend::new(both())
    };
    assert!(world.run(&folder).await);
    assert_eq!(saved(&folder).host, SECOND);

    let folder = Folder::new();
    let world = Pretend {
        at: "100.64.0.9".parse().unwrap(),
        ..Pretend::new(both())
    };
    assert!(!world.run(&folder).await);
    assert!(world.heard("On the iPhone that you paired"));
    assert!(world.heard("If you paired the wrong iPhone, run `ohand setup --pair-again`"));
    assert_eq!(world.proofs.borrow().len(), 2);
    assert!(Address::load(&folder.0).unwrap().is_none());
}

#[tokio::test]
async fn a_new_address_needs_no_new_pairing() {
    let folder = Folder::new();
    save(&folder, SECOND);
    let world = Pretend::ready();
    assert!(world.run(&folder).await);
    let now = saved(&folder);
    assert_eq!((now.host, now.port, world.pairs.get()), (FIRST, 1, 0));
    assert!(now.pairing_file.ends_with("mine.plist"));
}

#[tokio::test]
async fn what_was_measured_goes_when_another_address_is_saved() {
    let folder = Folder::new();
    let times = folder.0.join("times.json");
    save(&folder, FIRST);
    fs::write(&times, "{}").unwrap();
    assert!(Pretend::ready().run(&folder).await);
    assert!(times.exists(), "it is the same iPhone");

    // It cannot be deleted, so the iPhone from before stays.
    save(&folder, SECOND);
    fs::remove_file(&times).unwrap();
    fs::create_dir(&times).unwrap();
    let world = Pretend::ready();
    assert!(!world.run(&folder).await);
    assert!(
        world.heard("times.json: it is a folder"),
        "{:?}",
        world.said
    );
    assert_eq!(saved(&folder).host, SECOND);

    fs::remove_dir(&times).unwrap();
    fs::write(&times, "{}").unwrap();
    assert!(world.run(&folder).await);
    assert_eq!(saved(&folder).host, FIRST);
    assert!(!times.exists());
}

/// The same iPhone can be in Tailscale twice, and the old one stays there as offline.
#[tokio::test]
async fn finds_the_saved_iphone_behind_an_offline_address() {
    let gone = Iphone {
        online: false,
        ..iphone(SECOND)
    };
    let both = || Tailnet::On(vec![gone, iphone(FIRST)]);
    let folder = Folder::new();
    save(&folder, SECOND);
    let world = Pretend::new(both());
    assert!(world.run(&folder).await);
    let now = saved(&folder);
    assert_eq!((now.host, now.port, world.pairs.get()), (FIRST, 1, 0));
    assert!(now.pairing_file.ends_with("mine.plist"));
    assert_eq!(*world.proofs.borrow(), [FIRST]);

    // Only another device of the owner is there, whatever it says.
    for others in [OTHER, "timed out", "connection refused"] {
        let folder = Folder::new();
        save(&folder, SECOND);
        let before = files(&folder);
        let world = Pretend {
            at: SECOND,
            others,
            ..Pretend::new(both())
        };
        assert!(!world.run(&folder).await);
        assert!(world.heard("Your iPhone is offline"), "{:?}", world.said);
        assert_eq!((world.pairs.get(), files(&folder)), (0, before));
    }
}

#[tokio::test]
async fn a_damaged_file_does_not_keep_anyone_from_pairing_again() {
    let folder = Folder::new();
    save(&folder, FIRST);
    fs::write(folder.0.join("iphone.json"), b"{\"host\":").unwrap();
    let world = Pretend::ready();
    assert!(!world.run(&folder).await);
    assert!(world.heard("damaged") && world.heard("--pair-again"));
    assert_eq!(world.pairs.get(), 0);

    // It ends before the iPhone was found, and goes on with the same pairing.
    let lost = Pretend {
        at: SECOND,
        others: "timed out",
        ..Pretend::ready()
    };
    assert!(!lost.run_with(&folder, true).await);
    assert!(lost.heard("without a proxy"), "{:?}", lost.said);
    // Only when somebody says that no proxy is needed.
    let before = files(&folder);
    assert!(!world.run(&folder).await);
    assert!(world.heard("Nobody answered"), "{:?}", world.said);
    assert!(world.proofs.borrow().is_empty() && world.looks.get() == 0);
    assert_eq!(files(&folder), before);
    world.patience.set(1);
    assert!(world.run(&folder).await);
    assert!(world.heard("Check if you need one."), "{:?}", world.said);
    assert_eq!((lost.pairs.get(), world.pairs.get()), (1, 0));
    assert_eq!(saved(&folder).host, FIRST);
    assert!(world.run(&folder).await);
    assert!(!world.heard("proxy"));

    // Nobody can even read this one, so nothing is paired.
    let folder = Folder::new();
    fs::create_dir(folder.0.join("iphone.json")).unwrap();
    let world = Pretend::ready();
    assert!(setup::run(&folder.0, true, &world).await.is_err());
    assert_eq!(world.pairs.get(), 0);
}

#[tokio::test]
async fn says_that_a_server_is_in_the_way_before_the_code() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let before = files(&folder);
    let lock = fs::File::create(folder.0.join("serve.lock")).unwrap();
    lock.lock().unwrap();
    let world = Pretend::ready();
    assert!(!world.run_with(&folder, true).await);
    assert!(world.heard("Stop `ohand serve` first"), "{:?}", world.said);
    assert_eq!((world.pairs.get(), files(&folder)), (0, before));
    drop(lock);
    assert!(world.run_with(&folder, true).await);
    assert_eq!(world.pairs.get(), 1);
}

/// It was saved by hand, so it counts although it is someone else's.
#[tokio::test]
async fn a_saved_iphone_stays_the_one() {
    let folder = Folder::new();
    save(&folder, SECOND);
    let shared = Iphone {
        is_own: false,
        ..iphone(SECOND)
    };
    let world = Pretend::new(Tailnet::On(vec![iphone(FIRST), shared]));
    assert!(world.run(&folder).await);
    assert_eq!(saved(&folder).host, SECOND);
    assert!(world.proofs.borrow().is_empty());

    // Tailscale here cannot tell anything about these.
    let world = Pretend::new(Tailnet::Unknown);
    assert!(world.run(&folder).await);
    let proxied = saved(&folder).through(Some("127.0.0.1:1055".parse().unwrap()));
    proxied.save(&folder.0).unwrap();
    let world = Pretend::new(Tailnet::Off);
    assert!(world.run(&folder).await);
    assert!(saved(&folder) == proxied);
}

#[tokio::test]
async fn nothing_that_goes_wrong_replaces_a_pairing() {
    for (code, message, words) in [
        ("locked", "the iPhone is locked", "Unlock it"),
        ("app_hidden", "hidden", "Developer Mode is off"),
        (
            "not_connected",
            "Developer Mode is off",
            "then Developer Mode, and turn it on",
        ),
        ("not_connected", "this pairing was refused", "--pair-again"),
        ("not_connected", OTHER, "--pair-again"),
        ("not_connected", "this pairing file is old", "--pair-again"),
        ("not_connected", "timed out", "Wake the iPhone"),
        ("not_connected", "connection refused", "to Wi-Fi"),
        ("not_connected", "something new", "Something new."),
        ("taken_over", "the owner has control", "ohand give"),
    ] {
        let folder = Folder::new();
        save(&folder, FIRST);
        let before = files(&folder);
        let world = Pretend::ready().refuse(code, message);
        assert!(!world.run(&folder).await, "{message}");
        assert!(world.heard(words), "{message}: {:?}", world.said);
        assert_eq!(world.pairs.get(), 0, "{message}");
        assert_eq!(files(&folder), before, "{message}");
    }
}

#[tokio::test]
async fn a_protected_app_in_front_is_no_failure() {
    for code in ["protected", "app_unclear", "app_switcher"] {
        let folder = Folder::new();
        save(&folder, FIRST);
        let world = Pretend::ready().refuse(code, "no");
        assert!(world.run(&folder).await, "{code}");
        assert!(world.heard("did not look at the screen"), "{code}");
    }
}

#[tokio::test]
async fn pairs_again_only_when_asked_and_into_a_new_file() {
    let (folder, world) = (Folder::new(), Pretend::ready());
    assert!(world.run(&folder).await);
    let first = saved(&folder).pairing_file;
    let content = fs::read(&first).unwrap();

    // It ends before the new one is saved, and then goes on with that one.
    let lost = Pretend {
        at: SECOND,
        others: "timed out",
        ..Pretend::ready()
    };
    assert!(!lost.run_with(&folder, true).await);
    assert_eq!(saved(&folder).pairing_file, first);
    let world = Pretend::ready();
    assert!(world.run(&folder).await);
    assert_eq!((lost.pairs.get(), world.pairs.get()), (1, 0));
    let second = saved(&folder).pairing_file;
    assert_ne!(second, first);
    assert_eq!(fs::read(&first).unwrap(), content);

    // Whoever goes back to the first one by hand keeps it.
    Address::new(FIRST, 1, &first)
        .unwrap()
        .save(&folder.0)
        .unwrap();
    assert!(world.run(&folder).await);
    assert_eq!(saved(&folder).pairing_file, first);
}

#[tokio::test]
async fn a_lost_pairing_file_is_said_and_not_replaced_in_silence() {
    let folder = Folder::new();
    save(&folder, FIRST);
    fs::remove_file(folder.0.join("mine.plist")).unwrap();
    let world = Pretend::ready();
    assert!(!world.run(&folder).await);
    assert!(world.heard("--pair-again"), "{:?}", world.said);
    assert_eq!(world.pairs.get(), 0);
    assert!(world.run_with(&folder, true).await);
    assert_eq!(world.pairs.get(), 1);
}

#[cfg(unix)]
mod program {
    use std::{os::unix::fs::PermissionsExt, process::Output, time::Duration};

    use super::*;
    use common::{Fake, keep, ohand, text};
    use orchardhand::control::Front;

    /// Always prints something. Otherwise the program would ask the Tailscale of this
    /// computer.
    fn tailscale(folder: &Folder, says: &str) {
        let file = folder.0.join("bin").join("tailscale");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, format!("#!/bin/sh\necho '{says}'\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
    }

    async fn setup(folder: &Folder, args: &[&str]) -> Output {
        assert!(folder.0.join("bin/tailscale").exists());
        let mut command = ohand(folder);
        let path = [folder.0.join("bin"), "/bin".into()];
        command
            .env("PATH", std::env::join_paths(path).unwrap())
            .stdin(std::process::Stdio::null())
            .arg("setup")
            .args(args);
        tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap()
    }

    const ON: &str = r#"{"BackendState":"Running","Self":{"UserID":1},"Peer":{"nodekey:SECRET":
        {"HostName":"SECRET","OS":"iOS","UserID":1,"Online":true,"TailscaleIPs":["100.64.0.0"]}}}"#;

    #[tokio::test(flavor = "multi_thread")]
    async fn looks_once_through_the_open_connection() {
        let (phone, folder) = (Fake::new(), Folder::new());
        let _keeping = keep(&folder, &phone, Duration::from_secs(600)).await;
        let before = files(&folder);
        tailscale(&folder, ON);
        for looks in 1..3 {
            let out = setup(&folder, &[]).await;
            let said = text(&out.stdout);
            assert!(out.status.success(), "{said}{}", text(&out.stderr));
            assert!(said.contains("Your iPhone is ready."), "{said}");
            assert!(!said.contains("SECRET") && !said.contains("100."), "{said}");
            assert_eq!(phone.at().captures, looks);
        }
        assert_eq!(files(&folder), before);
        assert!(phone.at().touches.is_empty() && phone.at().buttons.is_empty());

        phone.at().front = Front::Locked;
        let out = setup(&folder, &[]).await;
        assert_eq!(out.status.code(), Some(1));
        assert!(text(&out.stdout).contains("Unlock it"));
        folder.rules(true);
        let out = setup(&folder, &[]).await;
        assert_eq!(out.status.code(), Some(1));
        assert!(text(&out.stdout).contains("ohand give"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ends_with_what_is_missing() {
        let folder = Folder::new();
        tailscale(&folder, r#"{"BackendState":"Stopped"}"#);
        let out = setup(&folder, &[]).await;
        assert_eq!(out.status.code(), Some(1));
        assert!(
            text(&out.stdout).ends_with("Then run `ohand setup` again. It goes on from here.\n")
        );
        for name in ["OHAND_PROXY", "OHAND_HOST", "OHAND_PAIRING_FILE"] {
            let mut elsewhere = ohand(&folder);
            let out = elsewhere.env(name, "127.0.0.1:1").arg("setup").output();
            let out = out.unwrap();
            assert_eq!(out.status.code(), Some(1));
            assert!(text(&out.stderr).contains(name));
        }
        for args in [["--host", "100.64.0.0"], ["--proxy", "127.0.0.1:1"]] {
            let out = setup(&folder, &args).await;
            assert_eq!(out.status.code(), Some(1));
            assert!(text(&out.stderr).contains("Leave out"), "{args:?}");
        }
    }
}
