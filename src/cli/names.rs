//! Finds an app by the name that someone uses for it, also when they write an
//! English name the way it sounds in their language, such as 노션 for Notion.
//!
//! Nothing is saved to disk, and names from the Home Screen are not kept at all. A search looks at the apps that are installed now, but for
//! an exact name that an earlier list had. What an app may do depends on its bundle ID,
//! never on its name.

use crate::control::{App, AtHome};

#[derive(Debug, PartialEq)]
pub enum Found<'a> {
    One(&'a App),
    /// Only by its sound, so it can be another app after all.
    Heard(&'a App),
    /// Not sure enough to open one of them.
    Several(Vec<&'a App>),
}

/// A language that writes English names in its own letters.
trait Language: Sync {
    fn is_written_in(&self, name: &str) -> bool;
    /// Whether `name` could be `latin`, written as it sounds.
    fn sounds_like(&self, name: &str, latin: &str) -> bool;
    /// What Apple calls its own app of that name in English, because some iPhones
    /// list only that.
    fn apple_app(&self, name: &str) -> Option<&'static str>;
    /// Whether that is sure enough to open `latin`. If not, it is only shown.
    fn is_sure(&self, name: &str, latin: &str) -> bool;
}

const LANGUAGES: &[&dyn Language] = &[&Korean];

/// Case, spaces and marks do not matter.
fn plain(name: &str) -> String {
    let letters = name.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

/// Longer names are not compared, neither those that were asked for nor those that an
/// app chose. No real one is that long.
const LONGEST: usize = 60;

pub fn is_too_long(name: &str) -> bool {
    name.chars().nth(LONGEST).is_some()
}

/// The app with exactly this name in a list that may be old. Anything less sure needs a
/// new one.
pub fn known<'a>(apps: &'a [App], wanted: &str) -> Option<&'a App> {
    match exact(apps, wanted) {
        Some(Found::One(app)) => Some(app),
        _ => None,
    }
}

fn all(apps: &[App], fits: impl Fn(&App) -> bool) -> Vec<&App> {
    let short = apps.iter().filter(|app| !is_too_long(&app.name));
    short.filter(|app| fits(app)).collect()
}

fn apple_app(wanted: &str) -> Option<&'static str> {
    let word = plain(wanted);
    LANGUAGES.iter().find_map(|l| l.apple_app(&word))
}

/// By the name in the list, or by what Apple's own app is called. `None` when nothing has
/// exactly this name.
pub fn exact<'a>(apps: &'a [App], wanted: &str) -> Option<Found<'a>> {
    let word = plain(wanted);
    if is_too_long(wanted) || word.is_empty() {
        return Some(Found::Several(Vec::new()));
    }
    // A plain word such as 메모 always means Apple's app first.
    if let Some(name) = apple_app(wanted) {
        let own = all(apps, |app| {
            app.bundle_id.starts_with("com.apple.")
                && (app.name == name || plain(&app.name) == word)
        });
        if let [one] = own[..] {
            return Some(Found::One(one));
        }
    }
    // The first way that finds something decides.
    one_of(all(apps, |app| app.name == wanted))
        .or_else(|| one_of(all(apps, |app| plain(&app.name) == word)))
}

fn one_of(same: Vec<&App>) -> Option<Found<'_>> {
    match same[..] {
        [] => None,
        [one] => Some(Found::One(one)),
        _ => Some(Found::Several(same)),
    }
}

/// Whether to look for this name on the Home Screen at all. Not for a word that means
/// Apple's app: iOS leaves some of its own apps out of the list, and another app with that
/// name would be the wrong one.
pub fn may_be_at_home(wanted: &str) -> bool {
    apple_app(wanted).is_none()
}

/// By the name on the Home Screen, for when nothing in the list has exactly this name.
pub fn at_home<'a>(apps: &'a [App], home: &[AtHome], wanted: &str) -> Option<Found<'a>> {
    let word = plain(wanted);
    if is_too_long(wanted) || word.is_empty() || !may_be_at_home(wanted) {
        return None;
    }
    let named = |fits: &dyn Fn(&str) -> bool| {
        one_of(
            apps.iter()
                .filter(|app| {
                    home.iter().any(|one| {
                        one.bundle_id == app.bundle_id && !is_too_long(&one.name) && fits(&one.name)
                    })
                })
                .collect(),
        )
    };
    named(&|name| name == wanted).or_else(|| named(&|name| plain(name) == word))
}

/// By how the name sounds, for when no app has exactly this name.
pub fn by_sound<'a>(apps: &'a [App], wanted: &str) -> Found<'a> {
    let word = plain(wanted);
    let sounds = |app: &App| {
        LANGUAGES.iter().find(|language| {
            let (own, other) = (
                language.is_written_in(wanted),
                language.is_written_in(&app.name),
            );
            match (own, other) {
                (true, false) => language.sounds_like(&word, &app.name),
                (false, true) => language.sounds_like(&plain(&app.name), wanted),
                _ => false,
            }
        })
    };
    let near = all(apps, |app| sounds(app).is_some());
    if apple_app(wanted).is_none()
        && let [one] = near[..]
        && let Some(language) = sounds(one)
        && if language.is_written_in(wanted) {
            language.is_sure(&word, &one.name)
        } else {
            language.is_sure(&plain(&one.name), wanted)
        }
    {
        return Found::Heard(one);
    }
    let mut near = near;
    // Only shown, never opened.
    for app in all(apps, |app| plain(&app.name).contains(&word)) {
        if !near.contains(&app) {
            near.push(app);
        }
    }
    Found::Several(near)
}

// --- Korean ---

/// Compares consonants, because everyone writes the vowels a little differently:
/// 메세지 and 메시지, 컨텐츠 and 콘텐츠. To open an app the vowels have to be close
/// too, or 메모 (notes) would open Momo.
struct Korean;

/// Consonants that stand for each other. `G` is the end of "sing".
type Sound = char;

/// What one spot of an English name can sound like.
#[derive(Clone, Copy)]
struct Spot {
    sounds: &'static str,
    may_be_silent: bool,
}

impl Korean {
    const FIRST: u32 = 0xAC00;
    const LAST: u32 = 0xD7A3;

    /// All ways to read the consonants. The end of a syllable can be unclear.
    fn sounds(name: &str) -> Vec<&'static str> {
        // In the order of Unicode. Nothing for the silent ㅇ.
        const START: [&str; 19] = [
            "K", "K", "N", "T", "T", "L", "M", "P", "P", "S", "S", "", "J", "J", "J", "K", "T",
            "P", "H",
        ];
        const END: [&str; 28] = [
            "", "K", "K", "K", "N", "N", "N", "T", "L", "L", "L", "L", "L", "L", "L", "L", "M",
            "P", "P", "ST", "T", "G", "T", "T", "K", "T", "P", "H",
        ];
        let mut sounds = Vec::new();
        let mut after_l = false;
        for c in name.chars() {
            let code = u32::from(c);
            if !(Self::FIRST..=Self::LAST).contains(&code) {
                after_l = false;
                continue;
            }
            let at = (code - Self::FIRST) as usize;
            let (start, end) = (START[at / 588], END[at % 28]);
            // One L between vowels is written twice: 멜론.
            if !(start.is_empty() || after_l && start == "L") {
                sounds.push(start);
            }
            if !end.is_empty() {
                sounds.push(end);
            }
            after_l = end == "L";
        }
        sounds
    }

    /// `A` ㅏ, `E` ㅐㅔ, `V` ㅓ, `O` ㅗ, `U` ㅜ, `I` ㅣ. Without ㅡ, which only
    /// separates consonants.
    fn vowels(name: &str) -> Vec<&'static str> {
        const VOWELS: [&[&str]; 21] = [
            &["A"],
            &["E"],
            &["A"],
            &["E"],
            &["V"],
            &["E"],
            &["V"],
            &["E"],
            &["O"],
            &["U", "A"],
            &["U", "E"],
            &["U", "E"],
            &["O"],
            &["U"],
            &["U", "V"],
            &["U", "E"],
            &["U", "I"],
            &["U"],
            &[],
            &["I"],
            &["I"],
        ];
        name.chars()
            .map(|c| u32::from(c).wrapping_sub(Self::FIRST) as usize)
            .filter(|at| *at <= (Self::LAST - Self::FIRST) as usize)
            .flat_map(|at| VOWELS[at % 588 / 28])
            .copied()
            .collect()
    }

    fn begins_with_a_vowel(name: &str) -> bool {
        name.chars()
            .next()
            .is_some_and(|c| (u32::from(c).wrapping_sub(Self::FIRST)) / 588 == 11)
    }

    /// Whether every sound has a spot in the same order, and only silent spots are
    /// left over. Goes through the spots once.
    fn fits(spots: &[Spot], sounds: &[&str]) -> bool {
        // Whether the spots so far can stand for that many sounds.
        let mut heard = vec![false; sounds.len() + 1];
        heard[0] = true;
        for spot in spots {
            for count in (0..heard.len()).rev() {
                let is_next = count > 0
                    && heard[count - 1]
                    && sounds[count - 1].contains(|s: Sound| spot.sounds.contains(s));
                heard[count] = is_next || spot.may_be_silent && heard[count];
            }
        }
        heard[sounds.len()]
    }
}

impl Language for Korean {
    fn is_written_in(&self, name: &str) -> bool {
        name.chars()
            .any(|c| (Self::FIRST..=Self::LAST).contains(&u32::from(c)))
    }

    fn sounds_like(&self, name: &str, latin: &str) -> bool {
        // Numbers and Latin letters inside of a Korean name have to be the same.
        let rest = |text: &str| -> String { text.chars().filter(char::is_ascii_digit).collect() };
        let sounds = Self::sounds(name);
        if sounds.is_empty()
            || rest(name) != rest(latin)
            || name.chars().any(|c| c.is_ascii_alphabetic())
        {
            return false;
        }
        let first = latin.chars().find(|c| c.is_alphanumeric());
        let vowel = |c: char| "aeiou".contains(c.to_ascii_lowercase());
        let open = Self::begins_with_a_vowel(name);
        // W and Y count as vowels in Korean, and H can be silent.
        let first_fits = first.is_some_and(|c| match c.to_ascii_lowercase() {
            'h' => true,
            'w' | 'y' => open,
            c => vowel(c) == open,
        });
        first_fits && Self::fits(&english(latin), &sounds) || spelled(latin) == name
    }

    fn apple_app(&self, name: &str) -> Option<&'static str> {
        const APPS: &[(&str, &str)] = &[
            ("건강", "Health"),
            ("게임", "Games"),
            ("계산기", "Calculator"),
            ("나의찾기", "Find My"),
            ("나침반", "Compass"),
            ("날씨", "Weather"),
            ("뉴스", "News"),
            ("단축어", "Shortcuts"),
            ("도서", "Books"),
            ("메모", "Notes"),
            ("메시지", "Messages"),
            ("메일", "Mail"),
            ("미리알림", "Reminders"),
            ("번역", "Translate"),
            ("사진", "Photos"),
            ("설정", "Settings"),
            ("시계", "Clock"),
            ("암호", "Passwords"),
            ("연락처", "Contacts"),
            ("음성메모", "Voice Memos"),
            ("음악", "Music"),
            ("일기", "Journal"),
            ("전화", "Phone"),
            ("주식", "Stocks"),
            ("지갑", "Wallet"),
            ("지도", "Maps"),
            ("측정", "Measure"),
            ("카메라", "Camera"),
            ("캘린더", "Calendar"),
            ("파일", "Files"),
            ("팁", "Tips"),
            ("피트니스", "Fitness"),
            ("홈", "Home"),
            ("확대기", "Magnifier"),
        ];
        let app = APPS.iter().find(|(korean, _)| *korean == name);
        app.map(|(_, english)| *english)
    }

    fn is_sure(&self, name: &str, latin: &str) -> bool {
        Self::sounds(name).len() >= 2
            && (spelled(latin) == name || Self::fits(&english_vowels(latin), &Self::vowels(name)))
    }
}

/// How English letters can sound, consonants only.
fn english(name: &str) -> Vec<Spot> {
    /// Longer ones first. `^` is the beginning and `$` the end of a word, and a
    /// `?` after a sound means that it can be silent.
    const RULES: &[(&str, &[&str])] = &[
        ("^kn", &["N"]),
        ("^wr", &["L"]),
        ("^ps", &["S"]),
        ("^gn", &["N"]),
        ("tion", &["SJ", "N"]),
        ("ssion", &["S", "N"]),
        ("ss", &["S"]),
        ("sion", &["SJ", "N"]),
        ("tch", &["J"]),
        ("sch", &["S", "K"]),
        ("dge", &["J"]),
        ("ch", &["JKS"]),
        ("ck", &["K"]),
        ("sh", &["S"]),
        ("ph", &["P"]),
        ("th", &["ST"]),
        ("gh", &["KP?"]),
        ("wh", &[]),
        ("ng$", &["G"]),
        ("ngs$", &["G", "SJ?"]),
        ("ng", &["GN", "KJ?"]),
        ("nk", &["GN", "K"]),
        ("nc", &["GN", "KS"]),
        ("mb$", &["M"]),
        ("lk", &["L?", "K"]),
        ("xc", &["K", "S"]),
        ("x", &["K", "SJ"]),
        ("sce", &["S"]),
        ("sci", &["S"]),
        ("ce", &["S"]),
        ("ci", &["S"]),
        ("cy", &["S"]),
        ("cc", &["K"]),
        ("ge", &["JK"]),
        ("gi", &["JK"]),
        ("gy", &["JK"]),
        ("tes$", &["TJ", "SJ?"]),
        ("ts$", &["TJ", "SJ?"]),
        // Plurals often lose it.
        ("ds$", &["T", "SJ?"]),
        ("s$", &["SJ?"]),
        ("b", &["P"]),
        ("c", &["K"]),
        ("d", &["TJ"]),
        ("f", &["PH"]),
        ("g", &["K"]),
        ("h", &["H?"]),
        ("j", &["J"]),
        ("k", &["K"]),
        ("l", &["L"]),
        ("m", &["M"]),
        ("n", &["N"]),
        ("p", &["P"]),
        ("q", &["K"]),
        ("s", &["SJ"]),
        ("t", &["T"]),
        ("v", &["P"]),
        ("z", &["JS"]),
    ];
    let mut spots = Vec::new();
    let mut add = |sounds: &'static str| {
        spots.push(Spot {
            sounds: sounds.trim_end_matches('?'),
            may_be_silent: sounds.ends_with('?'),
        });
    };
    for word in name
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphabetic())
    {
        let mut at = 0;
        while at < word.len() {
            let rest = &word[at..];
            let next = rest[1..].chars().next();
            if rest.starts_with('r') {
                // Not heard before a consonant or at the end: 우버, 트위터.
                let heard = next.is_some_and(|c| "aeiouyr".contains(c));
                add(if heard { "L" } else { "L?" });
                at += if next == Some('r') { 2 } else { 1 };
                continue;
            }
            let rule = RULES.iter().find(|(letters, _)| {
                let begins = letters.strip_prefix('^');
                let letters = begins.unwrap_or(letters);
                let ends = letters.strip_suffix('$');
                let letters = ends.unwrap_or(letters);
                rest.starts_with(letters)
                    && (begins.is_none() || at == 0)
                    && (ends.is_none() || rest.len() == letters.len())
            });
            let Some((letters, sounds)) = rule else {
                at += 1;
                continue;
            };
            sounds.iter().for_each(|sound| add(sound));
            at += letters.trim_matches(['^', '$']).len();
            // Doubled letters are one sound.
            if letters.len() == 1 && next == rest.chars().next() {
                at += 1;
            }
        }
    }
    spots
}

/// How English vowels can sound, roughly.
fn english_vowels(name: &str) -> Vec<Spot> {
    /// Longer ones first. A `?` means that it can be silent.
    const RULES: &[(&str, &[&str])] = &[
        ("tion", &["VO"]),
        ("sion", &["VO"]),
        ("ee", &["I"]),
        ("ea", &["IE", "VA?"]),
        ("oo", &["U"]),
        ("ou", &["AOUV", "U?"]),
        ("ow", &["AO", "U?"]),
        ("au", &["OA", "U?"]),
        ("aw", &["O"]),
        ("ai", &["EA", "I?"]),
        ("ay", &["EA", "I?"]),
        ("ey", &["IE", "I?"]),
        ("ew", &["U"]),
        ("al", &["AEVO"]),
        ("a", &["AEV", "I?"]),
        ("e", &["EIV?", "I?"]),
        ("i", &["IA", "I?"]),
        ("o", &["OAVU", "U?"]),
        ("u", &["UVA"]),
        ("w", &["U?"]),
        ("y", &["IA?", "I?"]),
    ];
    let name = name.to_ascii_lowercase();
    let mut rest = name.as_str();
    let mut spots: Vec<Spot> = Vec::new();
    while let Some(c) = rest.chars().next() {
        let Some((letters, sounds)) = RULES.iter().find(|(l, _)| rest.starts_with(l)) else {
            rest = &rest[c.len_utf8()..];
            continue;
        };
        rest = &rest[letters.len()..];
        // Before the last consonant of a word it is often not heard: Season.
        let weak = !spots.is_empty()
            && matches!(*letters, "a" | "i" | "o")
            && rest.starts_with(['n', 'l', 'm']);
        spots.extend(sounds.iter().map(|sound| Spot {
            sounds: sound.trim_end_matches('?'),
            may_be_silent: weak || sound.ends_with('?'),
        }));
    }
    spots
}

/// Short names in capitals are read letter by letter, such as 케이비에스.
fn spelled(name: &str) -> String {
    const LETTERS: [&str; 26] = [
        "에이",
        "비",
        "씨",
        "디",
        "이",
        "에프",
        "지",
        "에이치",
        "아이",
        "제이",
        "케이",
        "엘",
        "엠",
        "엔",
        "오",
        "피",
        "큐",
        "알",
        "에스",
        "티",
        "유",
        "브이",
        "더블유",
        "엑스",
        "와이",
        "제트",
    ];
    if name.len() > 5 || !name.chars().all(|c| c.is_ascii_uppercase()) {
        return String::new();
    }
    name.bytes()
        .map(|c| LETTERS[usize::from(c - b'A')])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find<'a>(apps: &'a [App], wanted: &str) -> Found<'a> {
        exact(apps, wanted).unwrap_or_else(|| by_sound(apps, wanted))
    }

    fn app(name: &str) -> App {
        App {
            name: name.into(),
            bundle_id: format!("com.example.{}", plain(name)),
            ..App::default()
        }
    }

    #[test]
    fn an_old_list_only_serves_for_the_exact_name() {
        let mut apps = ["Maps", "Notion", "Twin", "twin", "Foo Bar"]
            .map(app)
            .to_vec();
        apps.push(App {
            name: "Notes".into(),
            bundle_id: "com.apple.mobilenotes".into(),
            ..App::default()
        });
        let known = |name| known(&apps, name).map(|app| app.name.as_str());
        assert_eq!(known("maps"), Some("Maps"));
        assert_eq!(known("메모"), Some("Notes"));
        for unsure in ["노션", "Foo", "TWIN", "Other", ""] {
            assert_eq!(known(unsure), None, "{unsure}");
        }
    }

    /// How Korean speakers write these names. Not used to find anything.
    const KNOWN: &[(&str, &str)] = &[
        ("노션", "Notion"),
        ("슬랙", "Slack"),
        ("인스타그램", "Instagram"),
        ("넷플릭스", "Netflix"),
        ("유튜브", "YouTube"),
        ("페이스북", "Facebook"),
        ("트위터", "Twitter"),
        ("텔레그램", "Telegram"),
        ("디스코드", "Discord"),
        ("스포티파이", "Spotify"),
        ("크롬", "Chrome"),
        ("왓츠앱", "WhatsApp"),
        ("핀터레스트", "Pinterest"),
        ("드롭박스", "Dropbox"),
        ("에버노트", "Evernote"),
        ("링크드인", "LinkedIn"),
        ("듀오링고", "Duolingo"),
        ("틱톡", "TikTok"),
        ("스냅챗", "Snapchat"),
        ("레딧", "Reddit"),
        ("스레드", "Threads"),
        ("줌", "Zoom"),
        ("팀즈", "Teams"),
        ("아마존", "Amazon"),
        ("쿠팡", "Coupang"),
        ("토스", "Toss"),
        ("카카오톡", "KakaoTalk"),
        ("네이버", "Naver"),
        ("멜론", "Melon"),
        ("디즈니", "Disney+"),
        ("엑셀", "Excel"),
        ("아웃룩", "Outlook"),
        ("원드라이브", "OneDrive"),
        ("시그널", "Signal"),
        ("샤잠", "Shazam"),
        ("트위치", "Twitch"),
        ("스타벅스", "Starbucks"),
        ("케이비에스", "KBS"),
        ("구글 맵스", "Google Maps"),
        ("노츠", "Notes"),
    ];

    #[test]
    fn names_written_as_they_sound_find_the_app_among_many() {
        let apps: Vec<App> = KNOWN.iter().map(|(_, name)| app(name)).collect();
        for (korean, name) in KNOWN {
            match find(&apps, korean) {
                Found::Heard(one) => assert_eq!(one.name, *name, "{korean}"),
                other => panic!("{korean}: {other:?}"),
            }
        }
        // Other spellings of the same.
        for (korean, name) in [
            ("넥플릭스", ""),
            ("인스타 그램", "Instagram"),
            ("슬렉", "Slack"),
        ] {
            let found = match find(&apps, korean) {
                Found::Heard(one) => one.name.as_str(),
                _ => "",
            };
            assert_eq!(found, name, "{korean}");
        }
    }

    #[test]
    fn a_plain_word_means_the_app_of_apple() {
        let mut apps = ["Momo", "Season", "사진", "Jade", "Notes"]
            .map(app)
            .to_vec();
        for (name, id) in [
            ("Notes", "com.apple.mobilenotes"),
            ("Photos", "com.apple.mobileslideshow"),
        ] {
            apps.push(App {
                name: name.into(),
                bundle_id: id.into(),
                ..App::default()
            });
        }
        assert_eq!(find(&apps, "메모"), Found::One(&apps[5]));
        assert_eq!(find(&apps, "사진"), Found::One(&apps[6]));
        // Without the app of Apple, nothing is guessed in its place.
        assert_eq!(
            find(&[app("Camry")], "카메라"),
            Found::Several(vec![&app("Camry")])
        );
        assert_eq!(find(&apps, "지도"), Found::Several(vec![&apps[3]]));
        // Someone else's app of the same name is no app of Apple.
        assert_eq!(find(&apps[..5], "사진"), Found::One(&apps[2]));
    }

    #[test]
    fn when_it_is_not_clear_none_is_chosen() {
        let apps = ["Notion", "Nation", "Uber", "Notes", "notes", "멜론", "Bank"].map(app);
        let names = |wanted: &str| match find(&apps, wanted) {
            Found::One(one) | Found::Heard(one) => panic!("{wanted} opened {}", one.name),
            Found::Several(apps) => apps.iter().map(|a| a.name.clone()).collect::<Vec<_>>(),
        };
        assert_eq!(names("노션"), ["Notion", "Nation"]);
        assert_eq!(names("NOTES"), ["Notes", "notes"]);
        // Close consonants, but another word: photos, notes, map and payment.
        for (korean, name) in [
            ("사진", "Season"),
            ("메모", "Momo"),
            ("지도", "Jade"),
            ("결제", "Claude"),
        ] {
            assert_eq!(
                find(&[app(name)], korean),
                Found::Several(vec![&app(name)]),
                "{korean}"
            );
        }
        // One consonant is too little to go by.
        assert_eq!(names("우버"), ["Uber"]);
        assert_eq!(names("not"), ["Notion", "Notes", "notes"]);
        for nothing in ["당근", "", "…", "ㅋㅋ"] {
            assert!(names(nothing).is_empty(), "{nothing}");
        }
        // The exact name comes first, and the other way around works too.
        assert_eq!(find(&apps, "Notes"), Found::One(&apps[3]));
        assert_eq!(find(&apps, "Melon"), Found::Heard(&apps[5]));
    }

    #[test]
    fn long_names_are_compared_at_once_or_not_at_all() {
        let began = std::time::Instant::now();
        for (letter, syllable) in ('a'..='z').zip("가나다라마바사아자차카타파하".chars().cycle())
        {
            for count in [LONGEST, LONGEST + 1, 20_000] {
                let mixed: String = [letter, 'r'].iter().cycle().take(count).collect();
                let apps = [
                    app(&mixed),
                    app(&String::from(syllable).repeat(count)),
                    app("Notes"),
                ];
                for wanted in [&apps[0].name, &apps[1].name] {
                    match find(&apps, wanted) {
                        Found::Several(near) if count > LONGEST => assert!(near.is_empty()),
                        Found::One(_) if count <= LONGEST => {}
                        other => panic!("{letter} {syllable} {count}: {other:?}"),
                    }
                }
                // This one is compared with all of them.
                let half = &apps[1].name[..syllable.len_utf8() * LONGEST / 2];
                let _ = find(&apps, half);
                assert_eq!(find(&apps, "Notes"), Found::One(&apps[2]));
            }
        }
        assert!(began.elapsed() < std::time::Duration::from_secs(5));
    }

    /// The table has to say the same as trying every way.
    #[test]
    fn the_table_agrees_with_trying_every_way() {
        fn tries(spots: &[Spot], sounds: &[&str]) -> bool {
            let Some((spot, spots)) = spots.split_first() else {
                return sounds.is_empty();
            };
            spot.may_be_silent && tries(spots, sounds)
                || sounds.split_first().is_some_and(|(sound, sounds)| {
                    sound.contains(|s: Sound| spot.sounds.contains(s)) && tries(spots, sounds)
                })
        }
        let mut fitting = 0;
        for (korean, _) in KNOWN {
            for (_, latin) in KNOWN {
                for (spots, sounds) in [
                    (english(latin), Korean::sounds(korean)),
                    (english_vowels(latin), Korean::vowels(korean)),
                ] {
                    let fits = Korean::fits(&spots, &sounds);
                    assert_eq!(fits, tries(&spots, &sounds), "{korean} {latin}");
                    fitting += usize::from(fits);
                }
            }
        }
        assert!(fitting > KNOWN.len());
    }

    #[test]
    fn marks_that_nobody_sees_do_not_matter() {
        let apps = [app("\u{200e}WhatsApp"), app("Notes\u{feff}")];
        for (name, id) in [
            ("WhatsApp", "whatsapp"),
            ("\u{200e}WhatsApp", "whatsapp"),
            ("Notes", "notes"),
        ] {
            match find(&apps, name) {
                Found::One(app) => assert_eq!(app.bundle_id, format!("com.example.{id}")),
                _ => panic!("{name:?}"),
            }
        }
        assert!(
            matches!(find(&apps, "왓츠앱"), Found::Heard(app) if app.name.ends_with("WhatsApp"))
        );
    }
}
