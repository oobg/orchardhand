//! The commands for the owner, run as separate programs on one state folder.

#[macro_use]
mod common;

use std::{
    io::{BufRead, BufReader, Write},
    net::IpAddr,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use orchardhand::serve::{
    handover,
    state::{Asking, Rights, State, Store},
};

struct Owner(PathBuf);

impl Owner {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("ohand-manage-{}", uuid::Uuid::new_v4())))
    }

    fn command(&self, command: &str) -> Command {
        let mut program = Command::new(env!("CARGO_BIN_EXE_ohand"));
        program
            .env("OHAND_STATE_DIR", &self.0)
            .env("LC_ALL", "en_US.UTF-8");
        program.args(command.split(' '));
        program
    }

    fn run(&self, command: &str) -> (bool, String) {
        #[cfg(unix)]
        if matches!(command, "give" | "resume")
            || command.starts_with("protected guide ")
            || command.starts_with("protected remove ")
        {
            return common::answer(self.command(command), "y\n");
        }
        let output = self.command(command).output().unwrap();
        let text = [output.stdout, output.stderr].concat();
        (output.status.success(), String::from_utf8(text).unwrap())
    }

    fn ok(&self, command: &str) -> String {
        let (ok, text) = self.run(command);
        assert!(ok, "{command}: {text}");
        text
    }

    fn refused(&self, command: &str) {
        let (ok, text) = self.run(command);
        assert!(!ok, "{command}: {text}");
    }

    fn connect(&self, name: &str) -> String {
        let store = Store::open(&self.0).unwrap();
        let connect = |s: &mut State| {
            let resource = "http://100.64.0.1:7717/mcp".into();
            s.connect(
                store.now(),
                name.into(),
                "app".into(),
                Rights::ALL,
                resource,
            )
        };
        store.update(connect).unwrap().0
    }
}

#[cfg(unix)]
#[test]
fn the_owner_keeps_control_until_giving_it_back() {
    let owner = Owner::new();
    assert!(owner.ok("give").contains("already"));
    assert!(owner.ok("take").contains("nothing had to stop"));
    owner.ok("take");
    assert!(owner.ok("connections").contains("You have control"));
    let given = owner.ok("give");
    assert!(
        given.contains("may not see the screen can open apps"),
        "{given}"
    );
    assert!(!owner.ok("connections").contains("You have control"));
    let log = owner.ok("activity");
    // Taking it twice changes nothing.
    assert_eq!(log.matches("control.taken").count(), 1, "{log}");
    assert_eq!(log.matches("control.returned").count(), 1, "{log}");
    // Their names in an earlier version.
    owner.ok("pause");
    assert!(owner.ok("connections").contains("You have control"));
    owner.ok("resume");
    assert!(!owner.ok("connections").contains("You have control"));
}

/// The count starts over when the owner deletes a damaged file.
#[test]
fn an_old_answer_says_nothing_about_a_new_take() {
    let owner = Owner::new();
    let store = Store::open(&owner.0).unwrap();
    let longest = Duration::from_millis(200);
    let serving = handover::serve(&store).unwrap();
    handover::answer(&store, 5, true);
    let take = handover::take(&store).unwrap();
    assert_eq!(take.count, 1);
    let wait = || handover::wait(&store, &take, longest);
    assert_eq!(wait(), handover::LetGo::NoAnswer, "from before");
    assert_eq!(handover::released(&store, take.count), None);
    handover::answer(&store, 1, false);
    assert_eq!(wait(), handover::LetGo::NotConfirmed);
    // A new server does not keep the answers of the last one.
    drop(serving);
    let _serving = handover::serve(&store).unwrap();
    assert_eq!(wait(), handover::LetGo::NoAnswer);
}

/// Answers like the server, and holds its lock.
#[test]
fn taking_control_says_what_the_server_did() {
    let owner = Owner::new();
    let store = Store::open(&owner.0).unwrap();
    let serving = handover::serve(&store).unwrap();
    assert!(handover::serve(&store).is_err(), "only one server");
    for (released, words) in [(true, "nothing is held down"), (false, "did not confirm")] {
        let takes = store.read().unwrap().takes();
        let take = owner
            .command("take")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        wait_while!(sync: store.read().unwrap().takes() == takes);
        handover::answer(&store, takes + 1, released);
        let output = take.unwrap().wait_with_output().unwrap();
        assert_eq!(output.status.success(), released);
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        assert!(
            text.contains("You have control") && text.contains(words),
            "{text}"
        );
    }
    drop(serving);
    assert!(handover::serve(&store).is_ok());
    // Nobody runs any more who could know it.
    let (ok, text) = owner.run("take");
    assert!(!ok && text.contains("take --checked"), "{text}");
    handover::checked(store.dir()).unwrap();
    // The background process of the commands gives no answer.
    let commands = std::fs::File::create(owner.0.join("phone.lock")).unwrap();
    commands.lock().unwrap();
    let take = handover::take(&store).unwrap();
    let wait = || handover::wait(&store, &take, Duration::from_millis(200));
    assert_eq!(wait(), handover::LetGo::NoAnswerFromCommands);
    // It ends without one.
    let mut take = owner
        .command("take")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // It says so once it has seen that the commands are used.
    let mut said = BufReader::new(take.stdout.take().unwrap()).lines();
    assert!(said.any(|line| line.unwrap().starts_with("Waiting")));
    commands.unlock().unwrap();
    let output = take.wait_with_output().unwrap();
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(
        !output.status.success() && text.contains("did not say") && text.contains("ohand stop"),
        "{text}"
    );
    assert!(owner.ok("take").contains("nothing had to stop"));
}

#[test]
fn lists_and_ends_connections() {
    let owner = Owner::new();
    let ids = ["One", "Two", "Three"].map(|name| owner.connect(name));
    let list = owner.ok("connections");
    assert!(ids.iter().all(|id| list.contains(id)) && list.contains("Two"));
    owner.ok(&format!("disconnect {}", ids[1]));
    let list = owner.ok("connections");
    assert!(!list.contains("Two") && list.contains("Three"));
    owner.refused(&format!("disconnect {}", ids[1]));
    owner.refused("disconnect");
    assert_eq!(owner.ok("disconnect --all").trim(), "Disconnected: 2");
    assert!(owner.ok("connections").contains("No agent"));
}

#[test]
fn ends_a_connection_by_its_short_number_and_says_whose_it_is() {
    let owner = Owner::new();
    let ids = ["One", "Two"].map(|name| owner.connect(name));
    let number_of = |id: &str| {
        let list = owner.ok("connections");
        let line = list.lines().find(|line| line.starts_with(id)).unwrap();
        line.rsplit("  number ").next().unwrap().to_owned()
    };
    let numbers = ids.each_ref().map(|id| number_of(id));
    assert!(numbers.contains(&"1".into()) && numbers.contains(&"2".into()));
    let output = owner
        .command(&format!("disconnect {}", numbers[1]))
        .output()
        .unwrap();
    assert!(output.status.success());
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(said.contains("Two") && !said.contains("One"), "{said}");
    let output = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.trim(), "Disconnected: 1");
    owner.refused(&format!("disconnect {}", numbers[1]));
    // Whoever comes next gets another one.
    let third = owner.connect("Three");
    assert_eq!(number_of(&third), "3");
    assert_eq!(number_of(&ids[0]), numbers[0]);
    owner.refused("disconnect 2x");
}

#[cfg(unix)]
#[test]
fn changes_the_protected_apps() {
    let owner = Owner::new();
    assert!(owner.ok("protected list").contains("com.apple.Passwords"));
    let said = owner.ok("protected add com.example.bank");
    assert!(
        said.contains("com.example.bank is protected now."),
        "{said}"
    );
    let said = owner.ok("protected remove com.apple.passwords");
    assert!(said.contains("is not protected any more."), "{said}");
    let list = owner.ok("protected list");
    assert!(list.contains("com.example.bank") && !list.contains("com.apple.Passwords"));
    owner.refused("protected remove com.apple.Passwords");
    owner.refused("protected add bank");
    for app in owner.ok("protected list").lines() {
        owner.ok(&format!("protected remove {app}"));
    }
    assert_eq!(owner.ok("protected list"), "No app is protected.\n");
}

#[test]
fn allows_links_of_one_kind_in_one_app() {
    let owner = Owner::new();
    assert!(owner.ok("links list").starts_with("You allow no links."));
    for (line, why) in [
        // Nobody is there who could answer the question.
        (
            "links allow com.example.notes notes-example://",
            "at a terminal",
        ),
        ("links allow notes notes-example", "bundle ID"),
        ("links allow com.example.notes no/scheme", "colon"),
        ("links allow com.example.notes tel", "tel cannot be allowed"),
        ("links allow com.example.notes https", "web addresses"),
        (
            "links allow com.google.chrome.ios notes-example",
            "browsers",
        ),
        ("links remove com.example.other notes-example", "links list"),
    ] {
        let (ok, text) = owner.run(line);
        assert!(!ok && text.contains(why), "{text}");
    }
    let file = owner.0.join("app-links.json");
    let one = r#"{"version":1,"allowed":[{"app":"com.example.notes","scheme":"notes-example"}]}"#;
    std::fs::write(&file, one).unwrap();
    let list = owner.ok("links list");
    assert!(list.contains("com.example.notes  notes-example"), "{list}");
    let said = owner.ok("links remove com.example.Notes notes-example");
    assert!(said.contains("no longer open these links"), "{said}");
    assert!(owner.ok("links list").starts_with("You allow no links."));
    std::fs::write(&file, "{").unwrap();
    let (ok, text) = owner.run("links list");
    assert!(!ok && text.contains("damaged"), "{text}");
    // Nothing else stops because of it.
    owner.ok("protected list");
}

/// So that setup never decides it again.
#[cfg(unix)]
#[test]
fn what_was_chosen_for_settings_is_remembered_apart_from_the_rules() {
    for command in ["add", "guide", "remove"] {
        let owner = Owner::new();
        let mark = owner.0.join("settings-decided");
        owner.ok("protected add com.example.bank");
        assert!(!mark.exists());
        owner.ok(&format!("protected {command} com.apple.preferences"));
        assert!(mark.exists(), "{command}");
        assert!(!Store::open(&owner.0).unwrap().settings_decided().unwrap());
    }
}

#[cfg(unix)]
#[test]
fn only_settings_can_be_protected_and_still_be_opened() {
    let owner = Owner::new();
    let line = |list: &str| {
        let line = list
            .lines()
            .find(|l| l.starts_with("com.apple.Preferences"));
        line.map(str::to_owned)
    };
    // Nobody can open it until the owner says so.
    let closed = Some("com.apple.Preferences".to_owned());
    assert_eq!(line(&owner.ok("protected list")), closed);
    owner.refused("protected guide com.apple.Passwords");
    owner.refused("protected guide com.example.bank");
    owner.ok("protected guide com.apple.preferences");
    let list = owner.ok("protected list");
    assert!(line(&list).unwrap().contains("may open"), "{list}");
    owner.ok("protected add com.apple.Preferences");
    assert_eq!(line(&owner.ok("protected list")), closed);
    owner.ok("protected guide com.apple.Preferences");
    owner.ok("protected remove com.apple.Preferences");
    assert_eq!(line(&owner.ok("protected list")), None);
    // Nothing is left of it.
    owner.ok("protected add com.apple.Preferences");
    assert_eq!(line(&owner.ok("protected list")), closed);
}

#[test]
fn a_shortcut_needs_the_shortcuts_app_to_be_protected() {
    let owner = Owner::new();
    let (ok, text) = owner.run("shortcut on");
    assert!(
        !ok && text.contains("protected add com.apple.shortcuts"),
        "{text}"
    );
    assert!(owner.ok("shortcut off").contains("no key"));
    owner.ok("protected add com.apple.shortcuts");
    let text = owner.ok("shortcut on");
    assert!(
        text.contains("/take") && text.contains("Authorization"),
        "{text}"
    );
    #[cfg(unix)]
    {
        let (ok, text) = owner.run("protected remove com.apple.Shortcuts");
        assert!(!ok && text.contains("shortcut off"), "{text}");
    }
    owner.ok("shortcut off");
    #[cfg(unix)]
    owner.ok("protected remove com.apple.shortcuts");
    let log = owner.ok("activity");
    assert!(
        log.contains("shortcut  on") && log.contains("shortcut  off"),
        "{log}"
    );
}

#[test]
fn asking_by_voice_needs_the_shortcuts_app_to_be_protected_and_a_server() {
    let owner = Owner::new();
    let (ok, text) = owner.run("ask on");
    assert!(
        !ok && text.contains("protected add com.apple.shortcuts"),
        "{text}"
    );
    owner.ok("protected add com.apple.shortcuts");
    let (ok, text) = owner.run("ask on");
    assert!(!ok && text.contains("not running"), "{text}");
    assert!(owner.ok("ask off").contains("no key"));
    for command in ["ask allow nobody", "ask deny nobody"] {
        assert!(!owner.run(command).0, "{command}");
    }
    #[cfg(unix)]
    owner.ok("protected remove com.apple.shortcuts");
}

fn device() -> IpAddr {
    IpAddr::from([100, 64, 0, 2])
}

impl Owner {
    /// What an app's approval page does. Returns the number on it.
    fn ask(&self) -> String {
        let store = Store::open(&self.0).unwrap();
        let asking = Asking {
            page: "page".into(),
            name: "Agent".into(),
            client_id: "https://app.example/client.json".into(),
            returns_to: "https://other.example/back".into(),
            rights: Rights::ALL,
            device: device(),
            until: store.now() + 60,
            given: None,
        };
        store
            .update(|s| s.ask(store.now(), asking))
            .unwrap()
            .unwrap()
    }

    /// What the page got.
    #[cfg(unix)]
    fn given(&self, number: &str) -> Rights {
        let store = Store::open(&self.0).unwrap();
        let collect = |s: &mut State| s.collect(store.now(), number, "page");
        store.update(collect).unwrap().unwrap().0
    }

    #[cfg(unix)]
    fn approve(&self, args: &str, answer: &str) -> (bool, String) {
        common::answer(self.command(&format!("approve {args}")), answer)
    }

    fn piped(&self, command: &str, answer: &str) -> (bool, String) {
        let mut command = self.command(command);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // It does not read when it refuses at once.
        let _ = child.stdin.take().unwrap().write_all(answer.as_bytes());
        let output = child.wait_with_output().unwrap();
        let text = [output.stdout, output.stderr].concat();
        (output.status.success(), String::from_utf8(text).unwrap())
    }
}

#[cfg(unix)]
#[test]
fn approves_the_app_with_this_number() {
    let owner = Owner::new();
    let number = owner.ask();
    let (ok, text) = owner.approve(&number, "y\n");
    assert!(ok, "{text}");
    for shown in [
        "Agent",
        "https://app.example/client.json",
        "https://other.example/back",
        "100.64.0.2",
        "see the screen, and control it",
        "Nobody has checked",
        "another website",
    ] {
        assert!(text.contains(shown), "{shown}: {text}");
    }
    assert!(!owner.approve(&number, "y\n").0, "twice");
    assert_eq!(owner.given(&number), Rights::ALL);
    assert!(!owner.approve(&number, "y\n").0, "gone");
    assert!(!owner.approve("000000x", "y\n").0);
}

#[cfg(unix)]
#[test]
fn gives_nothing_without_a_clear_yes() {
    let owner = Owner::new();
    for answer in ["n\n", "\n", "", "yess\n"] {
        let number = owner.ask();
        assert!(owner.approve(&number, answer).0);
        assert_eq!(owner.given(&number), Rights::default(), "{answer:?}");
    }
}

#[cfg(unix)]
#[test]
fn can_give_one_permission_only() {
    let owner = Owner::new();
    let number = owner.ask();
    let (_, text) = owner.approve(&format!("{number} --only see"), "y\n");
    assert!(!text.contains("control it"), "{text}");
    let see = Rights::parse(Rights::READ).unwrap();
    assert_eq!(owner.given(&number), see);
}

#[test]
fn disconnecting_everyone_forgets_the_numbers() {
    let owner = Owner::new();
    let number = owner.ask();
    assert_eq!(owner.ok("disconnect --all").trim(), "Disconnected: 0");
    let (ok, text) = owner.piped(&format!("approve {number}"), "y\n");
    assert!(!ok && !text.contains("at a terminal"), "{text}");
}

#[test]
fn owner_permissions_need_confirmation_at_a_terminal() {
    let owner = Owner::new();
    owner.ok("take");
    let number = owner.ask();
    for command in [
        "give",
        "resume",
        "protected remove com.apple.Passwords",
        "protected guide com.apple.Preferences",
        "protected remove com.apple.Preferences",
        &format!("approve {number} --only see"),
    ] {
        let (ok, text) = owner.piped(command, "y\n");
        assert!(!ok && text.contains("at a terminal"), "{command}: {text}");
    }
    let store = Store::open(&owner.0).unwrap();
    let state = store.read().unwrap();
    assert!(state.is_taken());
    assert!(state.is_protected("com.apple.Passwords"));
    assert!(!state.may_open("com.apple.Preferences"));
    assert!(!owner.0.join("settings-decided").exists());
    assert!(state.asking(store.now(), &number).unwrap().given.is_none());
}

#[test]
fn returning_control_applies_only_to_the_take_that_was_confirmed() {
    let owner = Owner::new();
    owner.ok("take");
    let (store, returns) = handover::returning(&owner.0).unwrap();
    owner.ok("take");
    assert!(returns.give(&store).is_err());
    assert!(store.read().unwrap().is_taken());
}

/// What all of them say at the same time, and that they end soon.
fn soon<'a>(owner: &Owner, commands: &[&'a str]) -> Vec<(&'a str, bool, String)> {
    let running: Vec<_> = commands
        .iter()
        .map(|command| {
            let mut program = owner.command(command);
            let program = program.stdout(Stdio::piped()).stderr(Stdio::piped());
            (*command, program.spawn().unwrap())
        })
        .collect();
    let until = Instant::now() + Duration::from_secs(20);
    let ended = running.into_iter().map(|(command, mut running)| {
        while running.try_wait().unwrap().is_none() {
            if Instant::now() > until {
                running.kill().unwrap();
                panic!("{command} does not end");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = running.wait_with_output().unwrap();
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        (command, output.status.success(), text)
    });
    ended.collect()
}

const COMMANDS: [&str; 4] = ["take", "give", "connections", "disconnect --all"];

#[test]
fn a_state_that_cannot_be_read_ends_every_command_and_says_what_to_do() {
    type Damage = fn(&std::path::Path);
    let breaks: [(&str, Damage); 3] = [
        ("damaged", |file| std::fs::write(file, "{").unwrap()),
        ("cannot read", |file| {
            std::fs::remove_file(file).unwrap();
            std::fs::create_dir(file).unwrap();
        }),
        #[cfg(unix)]
        ("cannot read", |file| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o0)).unwrap();
        }),
        #[cfg(not(unix))]
        ("damaged", |file| std::fs::write(file, "").unwrap()),
    ];
    for (why, damage) in breaks {
        let owner = Owner::new();
        owner.ok("connections");
        let file = owner.0.join("state.json");
        damage(&file);
        if std::fs::read(&file).is_ok_and(|data| data.len() > 5) {
            continue; // root can read everything
        }
        for (command, ok, text) in soon(&owner, &COMMANDS) {
            // It may be the start of a sentence.
            let has_why = text.to_lowercase().contains(why);
            assert!(!ok && has_why, "{command}: {text}");
            assert!(text.contains("state.json") && text.contains("delete it"));
            let is_told = text.contains("You have control") && text.contains("restart the iPhone");
            assert_eq!(is_told, command == "take", "{command}: {text}");
        }
        if file.is_dir() {
            std::fs::remove_dir(&file).unwrap();
        } else {
            std::fs::remove_file(&file).unwrap();
        }
        assert!(owner.ok("connections").contains("You have control"));
        assert!(handover::give_in(&owner.0).unwrap());
        assert!(!owner.ok("connections").contains("You have control"));
    }
}

#[test]
fn the_owner_takes_control_while_another_process_keeps_the_lock() {
    let owner = Owner::new();
    let store = Store::open(&owner.0).unwrap();
    let lock = store.lock(true).unwrap();
    for (command, ok, text) in soon(&owner, &COMMANDS) {
        assert!(text.contains("suspended"), "{command}: {text}");
        assert_eq!(ok, command == "take", "{command}: {text}");
        assert_eq!(text.contains("You have control"), ok, "{text}");
    }
    assert!(store.read().unwrap().is_taken());
    drop(lock);
    assert!(owner.ok("connections").contains("You have control"));
    assert!(handover::give(&store).unwrap());
    assert!(!store.read().unwrap().is_taken());
}

#[test]
fn an_invitation_needs_a_server_and_a_plain_name() {
    let owner = Owner::new();
    let (ok, text) = owner.run("invite");
    assert!(
        !ok && text.contains("`ohand serve` is not running"),
        "{text}"
    );
    for name in ["", "two\nlines", &"x".repeat(61)] {
        let output = owner.command("invite").args(["--name", name]).output();
        let output = output.unwrap();
        assert!(!output.status.success() && output.stdout.is_empty());
        let why = String::from_utf8(output.stderr).unwrap();
        assert!(why.contains("a name has"), "{why}");
    }
}

#[test]
fn the_certificate_is_shown_saved_and_replaced_without_its_key() {
    let owner = Owner::new();
    let (ok, text) = owner.run("certificate");
    assert!(!ok && text.contains("ohand serve"), "{text}");
    owner.ok("certificate replace");
    let shown = owner.ok("certificate");
    assert!(
        shown.contains("SHA-256: ") && shown.contains("Valid until: "),
        "{shown}"
    );
    assert_eq!(owner.ok("certificate"), shown);
    let file = owner.0.join("ca.pem");
    let save = || {
        let mut command = owner.command("certificate save");
        let output = command.arg(&file).output().unwrap();
        (
            output.status.success(),
            [output.stdout, output.stderr].concat(),
        )
    };
    assert!(save().0);
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.starts_with("-----BEGIN CERTIFICATE") && !saved.contains("PRIVATE"));
    assert!(!save().0, "it would replace a file");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);

    owner.connect("Agent");
    let replaced = owner.ok("certificate replace");
    assert!(replaced.contains("Disconnected: 1"), "{replaced}");
    assert!(owner.ok("connections").contains("No agent"));
    assert_ne!(owner.ok("certificate"), shown);
    let log = owner.ok("activity");
    assert!(log.contains("certificate  replaced"), "{log}");
    for text in [shown, replaced, log] {
        assert!(!text.contains("KEY"), "{text}");
    }
}
