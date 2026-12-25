//! Reads one password from a password vault, for `ohand login`.
//!
//! Only the process that types it ever has it. Nothing here gives it a `Debug`, a copy
//! or a form that can be sent or saved, and no error repeats any of it.

use std::{
    ffi::OsStr,
    fs,
    future::Future,
    io,
    path::{Path, PathBuf},
    pin::Pin,
    process::Stdio,
    time::Duration,
};

use serde::Deserialize;
use tokio::{io::AsyncReadExt, process::Command, time::timeout};
use zeroize::Zeroizing;

use crate::{hooks, serve::state};

/// The owner may have to agree in 1Password first.
pub const PATIENCE: Duration = Duration::from_secs(60);
/// No password that is typed key by key is longer.
const LONGEST: usize = 256;
/// The list of all entries, without what is in them.
const LONGEST_LIST: u64 = 16 * 1024 * 1024;

/// Asks the system not to save the memory of this process when it crashes, from now on. That
/// needs no other rights, and nothing depends on whether it works.
pub(crate) fn leave_no_dump() {
    #[cfg(unix)]
    {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: both only use this one, which is valid.
        unsafe {
            if libc::getrlimit(libc::RLIMIT_CORE, &mut limit) == 0 {
                // The hooks of the owner start with the same limit, but they may raise it.
                limit.rlim_cur = 0;
                libc::setrlimit(libc::RLIMIT_CORE, &limit);
            }
        }
    }
    // The limit does not count where a program collects the dumps.
    #[cfg(target_os = "linux")]
    // SAFETY: this only changes a mark of this process.
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
    }
    #[cfg(windows)]
    // SAFETY: the same.
    unsafe {
        use windows_sys::Win32::System::ErrorReporting::{
            WER_FAULT_REPORTING_FLAG_NOHEAP, WerSetFlags,
        };
        WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP);
    }
}

/// A password. It is overwritten when it is dropped.
pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    /// Takes one line feed off the end, because a program may print one. Everything else
    /// has to be a character with a key, so that no key can send or leave the field.
    pub fn new(mut said: Zeroizing<Vec<u8>>) -> Result<Self, Failure> {
        if said.ends_with(b"\n") {
            said.pop();
            if said.ends_with(b"\r") {
                said.pop();
            }
        }
        let has_key = |c: &u8| (b' '..=b'~').contains(c);
        match said.len() {
            0 => Err(Failure::Nothing),
            1..=LONGEST if said.iter().all(has_key) => Ok(Self(said)),
            _ => Err(Failure::CannotType),
        }
    }

    pub(crate) fn chars(&self) -> impl ExactSizeIterator<Item = char> + '_ {
        self.0.iter().copied().map(char::from)
    }
}

/// Why there is no password. The words are always the same, because what the program of
/// the vault says may quote something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    #[error(
        "the 1Password command `op` was not found. If it moved, the owner allows the entry again with `ohand vault allow`"
    )]
    NotInstalled,
    #[error(
        "1Password gave nothing. It may be locked, nobody may have agreed, or the entry may be gone. The owner can see why with `op vault list` in a terminal"
    )]
    Refused,
    #[error("1Password did not answer in time, so nobody may have agreed there")]
    Late,
    #[error("this entry has no password")]
    Nothing,
    #[error(
        "the password is too long to type, or has a character that is not on an English keyboard"
    )]
    CannotType,
    #[error("the list of 1Password came in a form that ohand does not know")]
    BadList,
}

/// Where an entry is, by the IDs of the vault, so that another entry with the same name
/// never takes its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub vault: String,
    pub item: String,
}

/// An entry without what is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub place: Place,
    pub title: String,
    pub vault: String,
    pub sites: Vec<String>,
}

pub type Asked<'a, T> = Pin<Box<dyn Future<Output = Result<T, Failure>> + Send + 'a>>;

pub trait Vault: Send + Sync {
    /// The program that asks the vault. The owner allows an entry together with it, so that
    /// no other one is started later.
    fn program(&self) -> Result<PathBuf, Failure>;
    fn password<'a>(&'a self, program: &'a Path, place: &'a Place) -> Asked<'a, Secret>;
    fn entries<'a>(&'a self, program: &'a Path) -> Asked<'a, Vec<Entry>>;
}

/// 1Password through its own command, which asks the owner.
pub struct OnePassword;

/// The settings of `op` that say how it signs in. Others could make it say more.
const FOR_OP: &[&str] = &[
    "OP_ACCOUNT",
    "OP_BIOMETRIC_UNLOCK_ENABLED",
    "OP_CONFIG_DIR",
    "OP_CONNECT_HOST",
    "OP_CONNECT_TOKEN",
    "OP_SERVICE_ACCOUNT_TOKEN",
    "OP_SESSION",
];

/// Looks for it as a shell does, but only in folders with a whole path. Another one depends on
/// where the command runs.
fn find_op(folders: &OsStr) -> Option<PathBuf> {
    let name = if cfg!(windows) { "op.exe" } else { "op" };
    let folders = std::env::split_paths(folders).filter(|folder| folder.is_absolute());
    let mut programs = folders.map(|folder| folder.join(name));
    programs.find(|program| is_program(program))
}

fn is_program(file: &Path) -> bool {
    let Ok(about) = fs::metadata(file) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        about.is_file() && about.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    about.is_file()
}

impl OnePassword {
    /// Runs it, and gives what it printed.
    async fn run(
        program: &Path,
        arguments: &[&str],
        longest: usize,
    ) -> Result<Zeroizing<Vec<u8>>, Failure> {
        if !program.is_absolute() {
            return Err(Failure::NotInstalled);
        }
        let is_for_op = |name: &str| FOR_OP.contains(&name) || name.starts_with("OP_SESSION_");
        let passed = std::env::vars_os()
            .filter(|(name, _)| hooks::is_passed(name) || name.to_str().is_some_and(is_for_op));
        let mut command = Command::new(program);
        command
            .args(arguments)
            .env_clear()
            .envs(passed)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            // It may quote something, so nobody gets to see it.
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(NO_WINDOW);
        }
        let work = async {
            let mut child = command.spawn().map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => Failure::NotInstalled,
                _ => Failure::Refused,
            })?;
            let out = child.stdout.take().ok_or(Failure::Refused)?;
            let said = read_all(out, longest).await?;
            let ended = child.wait().await.map_err(|_| Failure::Refused)?;
            ended.success().then_some(said).ok_or(Failure::Refused)
        };
        timeout(PATIENCE, work).await.unwrap_or(Err(Failure::Late))
    }
}

/// A buffer that grows leaves copies behind, so this one takes over what it held before.
async fn read_all(
    mut from: impl tokio::io::AsyncRead + Unpin,
    longest: usize,
) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let mut said = Zeroizing::new(Vec::with_capacity(longest.min(4096) + 1));
    loop {
        if said.len() == said.capacity() {
            let mut larger = Zeroizing::new(Vec::with_capacity(said.capacity() * 2));
            larger.extend_from_slice(&said);
            said = larger;
        }
        let read = from.read_buf(&mut *said).await;
        if read.map_err(|_| Failure::Refused)? == 0 {
            return Ok(said);
        }
        if said.len() > longest {
            return Err(Failure::CannotType);
        }
    }
}

/// Only these, because an ID is a part of the address that `op` gets.
fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Vault for OnePassword {
    fn program(&self) -> Result<PathBuf, Failure> {
        let folders = std::env::var_os("PATH").unwrap_or_default();
        find_op(&folders).ok_or(Failure::NotInstalled)
    }

    fn password<'a>(&'a self, program: &'a Path, place: &'a Place) -> Asked<'a, Secret> {
        Box::pin(async move {
            if !is_id(&place.vault) || !is_id(&place.item) {
                return Err(Failure::Refused);
            }
            let address = format!("op://{}/{}/password", place.vault, place.item);
            // Room for the end of a line.
            let arguments = ["read", "--no-newline", &address];
            Secret::new(Self::run(program, &arguments, LONGEST + 2).await?)
        })
    }

    fn entries<'a>(&'a self, program: &'a Path) -> Asked<'a, Vec<Entry>> {
        Box::pin(async move {
            let arguments = ["item", "list", "--categories", "Login,Password"];
            let arguments = [&arguments[..], &["--format", "json"]].concat();
            let said = Self::run(program, &arguments, LONGEST_LIST as usize).await;
            let said = said.map_err(|e| match e {
                Failure::CannotType => Failure::BadList,
                e => e,
            })?;
            entries(&said)
        })
    }
}

fn entries(said: &[u8]) -> Result<Vec<Entry>, Failure> {
    #[derive(Deserialize)]
    struct Listed {
        id: String,
        #[serde(default)]
        title: String,
        vault: In,
        #[serde(default)]
        urls: Vec<Site>,
    }
    #[derive(Deserialize)]
    struct In {
        id: String,
        #[serde(default)]
        name: String,
    }
    #[derive(Deserialize)]
    struct Site {
        #[serde(default)]
        href: String,
    }
    let listed: Vec<Listed> = serde_json::from_slice(said).map_err(|_| Failure::BadList)?;
    let entry = |listed: Listed| Entry {
        place: Place {
            vault: listed.vault.id,
            item: listed.id,
        },
        title: listed.title,
        vault: listed.vault.name,
        sites: listed.urls.into_iter().map(|site| site.href).collect(),
    };
    Ok(listed.into_iter().map(entry).collect())
}

// --- Where no password is ever typed ---

const BROWSERS: &[&str] = &[
    "com.brave.ios.browser",
    "com.duckduckgo.mobile.ios",
    "com.ecosia.ecosiaapp",
    "com.google.GoogleMobile",
    "com.google.chrome.ios",
    "com.kagi.kagiOS",
    "com.microsoft.msedge",
    "com.naver.whale",
    "com.naver.whale.ios",
    "com.opera.OperaTouch",
    "com.opera.gx",
    "com.opera.ios.OperaMini",
    "com.sec.android.app.sbrowser",
    "com.vivaldi.browser",
    "com.vivaldi.vivaldi",
    "company.thebrowser.ArcMobile2",
    "org.mozilla.ios.Firefox",
    "org.mozilla.ios.Focus",
    "org.torproject.onionbrowser",
];

/// More apps for money and passwords, besides those that are protected from the start. Each ID was
/// in the App Store.
const MONEY_AND_PASSWORDS: &[&str] = &[
    // Passwords and sign-in codes
    "com.finnwea.Raivo",
    "com.lamantine.stickypassword",
    "com.lguplus.auth.ios",
    "com.LogmeOnce.LogmeOnceApp",
    "com.markmcguill.strongbox",
    "com.nordpass.ios.app.password.manager",
    "com.okta.mobile",
    "com.psono.app",
    "com.sibersystems.RoboForm",
    "com.tuluobo.ios.OTPAuth",
    "com.twofas.org",
    "com.yubico.Authenticator",
    "D4D2433BGC",
    "de.cooperrs.Authenticator",
    "de.pixel-paws.KeePass-Touch",
    "in.sinew.Walletx",
    "io.ente.auth",
    // Exchanges, brokers and wallets
    "app.phantom",
    "co.mona.Monaco",
    "com.acorns.investor",
    "com.avuscapital.trading212",
    "com.bitget.exchange.global",
    "com.bitkeep.os",
    "com.btckorea.bithumb",
    "com.bybit.app",
    "com.czzhao.binance",
    "com.dunamu.upbit",
    "com.etoro.openbook",
    "com.etrade.mobileproiphone",
    "com.fidelity.watchlist",
    "com.gemini.ios",
    "com.goodi.nsmts",
    "com.interactivebrokers.globaltrader",
    "com.interactivebrokers.mobiletws4iphone",
    "com.kiwoom.heromts",
    "com.Kiwoom.HeroSGlobal",
    "com.korbit.exchange",
    "com.kraken.invest.app",
    "com.kraken.superwallet.app",
    "com.kraken.trade.app",
    "com.ledger.live",
    "com.miraeasset.trade",
    "com.moomoo.mm",
    "com.okex.OKExAppstoreFull",
    "com.okx.wallet",
    "com.robinhood.release.Money",
    "com.robinhood.release.Robinhood",
    "com.samsungpop.ios.mpop",
    "com.schwab.schwabmobile",
    "com.sixdays.trust",
    "com.stash.stash-invest",
    "com.thinkorswim.iSwim",
    "com.vanguard.app",
    "com.webull.trade",
    "crypto.com.exchange",
    "exodus-movement.exodus",
    "io.metamask.MetaMask",
    "kr.co.coinone.officialapp",
    "kr.co.gopax",
    "net.bitstamp",
    "org.toshi.distribution",
    "us.binance.fiat",
    // Banks, cards and money transfer
    "co.uk.Nationwide.MobileBanking",
    "com.1debit.ChimeProdApp",
    "com.affirm.recharge",
    "com.afterpay.afterpay-consumer-us",
    "com.ally.MobileBanking",
    "com.americanexpress.amexservice",
    "com.bunq.ios",
    "com.capitalone.enterprisemobilebanking",
    "com.citigroup.citimobile",
    "com.creditkarma.mobile",
    "com.crossenf.cross-real",
    "com.discoverfinancial.mobile",
    "com.gmoneytrans",
    "com.google.gwallet",
    "com.hana.hanamembers",
    "com.hanaskcard.paycli",
    "com.hanpass.remit",
    "com.hyundaicard.hcappcard",
    "com.kbcard.cxh.appcard",
    "com.kfcc.banking",
    "com.klarna.app",
    "com.kvp.mobileisp",
    "com.lloydstsb.LloydsTSB",
    "com.lottecard.appcard",
    "com.mobiletoong.TravelWallet",
    "com.moneygram.us",
    "com.monitise.matm.Monitise-iPhone-NatWest-EN-GB",
    "com.nhnent.TOASTPAY",
    "com.okx.money",
    "com.Payoneer.PayoneerDevAdHoc",
    "com.paypal.merchant",
    "com.pnc.pncmobile",
    "com.remitly.remitly",
    "com.ria.RIAMoneyTransfer",
    "com.samsungCard.samsungCard",
    "com.sentbe.ionic",
    "com.shinhancard.MobilePay",
    "com.skrill.ios.SkrillPayments",
    "com.skrill.NETELLER",
    "com.sofi.mobile",
    "com.suhyup.pesmb",
    "com.suhyup.psmb",
    "com.taptapsend.TaptapSend",
    "com.transferwise.Transferwise",
    "com.usbank.icmobilebanking",
    "com.westernunion.mtapp",
    "com.wirebarley.ios",
    "com.wooricard.wcard",
    "com.worldremit.ios",
    "com.xoom.app",
    "de.no26.Number26",
    "io.b2a.BankProd",
    "kr.co.cu.onbank",
    "uk.co.barclays.bmbappstore",
    "uk.co.barclays.mybarclaycard",
    "uk.co.hsbc.hsbcukmobilebanking",
    "uk.co.santander.santanderUK",
    "uk.co.starlingbank.Starling",
];

/// Whole words of an ID or a name that say that it is about money.
const MONEY: &[&str] = &[
    "bank",
    "banking",
    "bitcoin",
    "brokerage",
    "crypto",
    "exchange",
    "finance",
    "financial",
    "invest",
    "pay",
    "payment",
    "payments",
    "securities",
    "stocks",
    "trading",
    "wallet",
];
/// The same at the start or the end of a word, as in "mybank" and "payapp".
const MONEY_PARTS: &[&str] = &["bank", "pay", "wallet"];
const MONEY_KOREAN: &[&str] = &[
    "결제", "금융", "뱅크", "뱅킹", "은행", "증권", "지갑", "카드", "코인", "투자", "페이",
];
/// Words with such a part that are about something else.
const NO_MONEY: &[&str] = &["repay", "spay", "embank", "페이지", "페이스"];

fn is_about_money(text: &str) -> bool {
    // "MobileBank" is two words.
    let mut spaced = String::new();
    let mut before = ' ';
    for c in text.chars() {
        if c.is_uppercase() && before.is_lowercase() {
            spaced.push(' ');
        }
        spaced.push(c);
        before = c;
    }
    let spaced = spaced.to_lowercase();
    let mut korean = spaced.clone();
    for word in NO_MONEY {
        korean = korean.replace(word, " ");
    }
    let mut words = spaced.split(|c: char| !c.is_alphanumeric());
    MONEY_KOREAN.iter().any(|part| korean.contains(part))
        || words.any(|word| {
            let has_part = |part: &&str| word.starts_with(*part) || word.ends_with(*part);
            MONEY.contains(&word) || !NO_MONEY.contains(&word) && MONEY_PARTS.iter().any(has_part)
        })
}

pub(crate) fn is_browser(id: &str) -> bool {
    let is = |known: &&str| known.eq_ignore_ascii_case(id);
    BROWSERS.iter().chain(&["com.apple.mobilesafari"]).any(is)
}

/// Why no password goes into this app, whatever the owner allows. By its bundle ID.
pub fn refuses_app(id: &str) -> Option<&'static str> {
    let is = |known: &&str| known.eq_ignore_ascii_case(id);
    if id.to_ascii_lowercase().starts_with("com.apple.") {
        // Among them are Settings, Safari, the App Store and Wallet, which ask for the
        // Apple account.
        return Some("`ohand login` never types into an app from Apple");
    }
    if is_browser(id) {
        return Some(
            "`ohand login` never types into a browser, because nobody can tell for certain which site asks",
        );
    }
    let mut known = state::RECOMMENDED.iter().chain(MONEY_AND_PASSWORDS);
    if known.any(is) || is_about_money(id) {
        return Some(MONEY_REFUSED);
    }
    None
}

const MONEY_REFUSED: &str =
    "`ohand login` never types into apps for money, passwords or sign-in codes";

/// The same by the name that the app has on the screen.
pub(crate) fn refuses_name(name: &str) -> Option<&'static str> {
    is_about_money(name).then_some(MONEY_REFUSED)
}

const APPLE: &[&str] = &["apple account", "apple id", "apple 계정", "icloud"];

/// Whether a text on the screen is about the Apple account. "Sign in with Apple" alone is
/// a button of many apps.
pub(crate) fn names_apple_account(text: &str) -> bool {
    let text: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect::<String>()
        .to_lowercase();
    APPLE.iter().any(|words| text.contains(words))
}

/// Only the names of the sites of an entry. The rest of an address can hold a secret.
pub fn hosts(sites: &[String]) -> Vec<String> {
    let host = |site: &String| {
        let whole = match site.contains("://") {
            true => site.clone(),
            false => format!("https://{site}"),
        };
        let url = url::Url::parse(&whole).ok()?;
        url.host_str().map(str::to_ascii_lowercase)
    };
    let mut hosts: Vec<String> = Vec::new();
    for host in sites.iter().filter_map(host) {
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts
}

/// Whether an entry is for the Apple account, by its sites.
pub fn is_for_apple(sites: &[String]) -> bool {
    hosts(sites).iter().any(|host| {
        ["apple.com", "icloud.com"]
            .iter()
            .any(|own| host == own || host.strip_suffix(own).is_some_and(|h| h.ends_with('.')))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(text: &str) -> Result<Secret, Failure> {
        Secret::new(Zeroizing::new(text.as_bytes().to_vec()))
    }

    #[test]
    fn only_what_has_a_key_is_a_password() {
        for (text, wanted) in [
            ("correct horse", "correct horse"),
            ("a\n", "a"),
            ("a\r\n", "a"),
            (" ~", " ~"),
        ] {
            let secret = secret(text).ok().unwrap();
            assert_eq!(secret.chars().collect::<String>(), wanted);
        }
        for text in ["", "\n", "\r\n"] {
            assert_eq!(secret(text).err(), Some(Failure::Nothing));
        }
        // Return would send it, and Tab would leave the field.
        for text in [
            "a\n\n",
            "a\nb",
            "a\tb",
            "\u{8}",
            "é",
            "비밀",
            &"a".repeat(257),
        ] {
            assert_eq!(secret(text).err(), Some(Failure::CannotType));
        }
    }

    #[test]
    fn some_apps_never_get_a_password() {
        for id in [
            "com.apple.Preferences",
            "COM.apple.mobilesafari",
            "com.google.chrome.ios",
            "com.1password.1password",
            "com.chase",
            "com.dunamu.upbit",
            "com.transferwise.transferwise",
            "com.markmcguill.strongbox",
            "com.example.mybank",
            "com.example.MobileBanking",
            "com.example.payapp",
        ] {
            assert!(refuses_app(id).is_some(), "{id}");
        }
        for id in [
            "com.example.notes",
            "com.example.display",
            "com.example.repay.x",
        ] {
            assert_eq!(refuses_app(id), None, "{id}");
        }
        for name in [
            "My Bank",
            "토스증권",
            "우리은행",
            "네이버페이",
            "Trust Wallet",
        ] {
            assert!(refuses_name(name).is_some(), "{name}");
        }
        for name in ["Notes", "페이지", "페이스타임", "Display"] {
            assert_eq!(refuses_name(name), None, "{name}");
        }
    }

    #[test]
    fn the_apple_account_is_known_by_its_words_and_sites() {
        for text in [
            "Sign in to your Apple\u{a0}Account",
            "Apple ID",
            "Apple 계정 암호",
            "iCloud",
        ] {
            assert!(names_apple_account(text), "{text}");
        }
        assert!(!names_apple_account("Sign in with Apple"));
        let is = |site: &str| is_for_apple(&[site.to_owned()]);
        assert!(is("https://appleid.apple.com/sign-in") && is("icloud.com"));
        let sites = [
            "https://me:word@Shop.example/reset?token=1",
            "shop.example",
            "b.example#x",
            "",
        ];
        assert_eq!(
            hosts(&sites.map(String::from)),
            ["shop.example", "b.example"]
        );
        assert!(!is("https://pineapple.com") && !is("https://apple.com.example.org") && !is(""));
    }

    #[test]
    fn a_list_has_no_more_than_titles_and_places() {
        let said = br#"[{"id":"i1","title":"Shop","version":3,"category":"LOGIN",
            "vault":{"id":"v1","name":"Private"},"urls":[{"primary":true,"href":"https://shop.example"}]},
            {"id":"i2","title":"Wifi","vault":{"id":"v1","name":"Private"}}]"#;
        let all = entries(said).unwrap();
        assert_eq!(all[0].title, "Shop");
        assert_eq!((&*all[0].place.vault, &*all[0].place.item), ("v1", "i1"));
        assert_eq!((all[0].sites.len(), all[1].sites.len()), (1, 0));
        assert_eq!(entries(b"{}").err(), Some(Failure::BadList));
    }

    #[cfg(unix)]
    mod with_a_program {
        use std::os::unix::fs::PermissionsExt;

        use super::*;

        struct Stand(PathBuf);

        impl Stand {
            /// A script in place of `op`, which notes how it was called.
            fn that(does: &str) -> Self {
                let name = format!("ohand-op-{}", uuid::Uuid::new_v4());
                let dir = std::env::temp_dir().join(name);
                std::fs::create_dir(&dir).unwrap();
                let program = dir.join("op");
                let script = format!(
                    "#!/bin/sh\necho \"$@\" > '{}/args'\n{does}\n",
                    dir.display()
                );
                std::fs::write(&program, script).unwrap();
                let mode = std::fs::Permissions::from_mode(0o700);
                std::fs::set_permissions(&program, mode).unwrap();
                Self(dir)
            }

            async fn password(&self, item: &str) -> Result<Secret, Failure> {
                let program = self.0.join("op");
                OnePassword.password(&program, &place(item)).await
            }

            fn arguments(&self) -> String {
                std::fs::read_to_string(self.0.join("args")).unwrap()
            }
        }

        impl Drop for Stand {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn place(item: &str) -> Place {
            Place {
                vault: "v1".into(),
                item: item.into(),
            }
        }

        #[tokio::test]
        async fn it_reads_one_password_by_its_ids() {
            let op = Stand::that("printf 'open sesame'");
            let secret = op.password("i1").await.ok().unwrap();
            assert_eq!(secret.chars().collect::<String>(), "open sesame");
            assert_eq!(op.arguments(), "read --no-newline op://v1/i1/password\n");
        }

        #[tokio::test]
        async fn a_failure_never_says_what_the_program_said() {
            let op = Stand::that("echo 'open sesame'; echo 'open sesame' >&2; exit 1");
            let failure = op.password("i1").await.err().unwrap();
            assert_eq!(failure, Failure::Refused);
            assert!(!failure.to_string().contains("sesame"));
            let long = Stand::that("head -c 5000 /dev/zero | tr '\\0' a");
            let failure = long.password("i1").await.err();
            assert_eq!(failure, Some(Failure::CannotType));
            for program in ["/nowhere/op", "op", "./op", ""] {
                let none = OnePassword.password(Path::new(program), &place("i1")).await;
                assert_eq!(none.err(), Some(Failure::NotInstalled), "{program}");
            }
            // Not another entry, and not another field.
            let op = Stand::that("printf x");
            for item in ["", "../i2", "i1/username", "i1?attribute=otp"] {
                let failure = op.password(item).await.err();
                assert_eq!(failure, Some(Failure::Refused), "{item}");
            }
            assert!(!op.0.join("args").exists(), "it was not even asked");
        }

        #[test]
        fn the_program_is_only_looked_for_in_folders_with_a_whole_path() {
            let (op, other) = (Stand::that(""), Stand::that(""));
            let no_program = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(other.0.join("op"), no_program).unwrap();
            let here = std::env::current_dir().unwrap();
            let up = "../".repeat(here.components().count());
            let relative = Path::new(&up).join(op.0.strip_prefix("/").unwrap());
            assert!(relative.join("op").exists());
            let find = |folders: &[&Path]| find_op(&std::env::join_paths(folders).unwrap());
            assert_eq!(find(&[&relative, Path::new(""), Path::new(".")]), None);
            let found = find(&[&relative, &other.0, &op.0]);
            assert_eq!(found, Some(op.0.join("op")));
        }
    }
}
