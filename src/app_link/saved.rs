//! The links that the owner allows, in a file of their own.
//!
//! When it is damaged, no link is opened and everything else goes on. A version of `ohand`
//! that does not know the file opens no links.

use std::{collections::BTreeSet, fs, io, path::Path};

use serde::{Deserialize, Serialize};

use super::{Allowed, Refused};
use crate::{
    cli::{
        own::Person,
        saved,
        setup::words::Language::{self, English, Korean},
        why,
    },
    phone::Result,
};

pub const FILE: &str = "app-links.json";
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u32,
    allowed: BTreeSet<Allowed>,
}

/// What the owner allows. Read anew each time, so that a change counts at once.
pub fn read(dir: &Path) -> std::result::Result<BTreeSet<Allowed>, Refused> {
    let data = match fs::read(dir.join(FILE)) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(_) => return Err(Refused::Damaged),
    };
    match serde_json::from_slice(&data) {
        Ok(Saved { version, allowed }) if version == VERSION => Ok(allowed),
        _ => Err(Refused::Damaged),
    }
}

// --- For the owner ---

pub fn list(dir: &Path) -> Result<BTreeSet<Allowed>> {
    let file = dir.join(FILE).display().to_string();
    read(dir).map_err(|_| why::LINKS_DAMAGED.error(&[&file]))
}

fn change<T>(dir: &Path, change: impl FnOnce(&mut BTreeSet<Allowed>) -> T) -> Result<T> {
    let _lock = saved::lock(dir, FILE)?;
    let file = dir.join(FILE);
    saved::sweep(&file);
    let mut allowed = list(dir)?;
    let result = change(&mut allowed);
    let version = VERSION;
    saved::replace(&file, &Saved { version, allowed })?;
    Ok(result)
}

/// Lets agents open links of this kind in this app from now on. Only a person at a terminal
/// can say so.
pub async fn allow(
    dir: &Path,
    one: Allowed,
    person: Option<&Person>,
    language: Language,
) -> Result<()> {
    let person = person.ok_or_else(|| why::LINK_NEEDS_PERSON.error(&[]))?;
    // Not only after the question.
    list(dir)?;
    let answer = person(question(&one, language)).await;
    if answer.as_deref().map(str::trim) != Some("yes") {
        return Err(why::LINK_DECLINED.error(&[]));
    }
    change(dir, |allowed| {
        allowed.retain(|other| !other.is(&one));
        allowed.insert(one);
    })
}

/// Whether it was on the list. Taking one back needs no question.
pub fn remove(dir: &Path, one: &Allowed) -> Result<bool> {
    change(dir, |allowed| {
        let before = allowed.len();
        allowed.retain(|other| !other.is(one));
        allowed.len() < before
    })
}

/// Every line is a sentence of its own, because it may be read aloud.
fn question(Allowed { app, scheme }: &Allowed, language: Language) -> String {
    let lines = match language {
        English => [
            format!("This lets agents open every link that begins with {scheme}: in one app."),
            format!("The app is {app}."),
            "It counts for all connected agents, and for everyone who can run ohand here.".into(),
            "An app can do something by itself when it gets a link, and the iPhone does not ask \
             first."
                .into(),
            "Known links that sign in are refused, but ohand cannot know all of them.".into(),
            "To allow it, type yes: ".into(),
        ],
        Korean => [
            format!(
                "에이전트가 앱 하나에서 {scheme}: 으로 시작하는 링크를 모두 열도록 허락하는 질문입니다."
            ),
            format!("앱은 {app}입니다."),
            "연결된 모든 에이전트와, 이 컴퓨터에서 ohand를 실행할 수 있는 모두에게 적용됩니다."
                .into(),
            "앱은 링크를 받으면 저절로 무언가를 할 수 있고, 아이폰은 먼저 묻지 않습니다.".into(),
            "알려진 로그인 링크는 거절하지만, ohand가 모든 로그인 링크를 알 수는 없습니다.".into(),
            "허락하려면 영어로 yes를 입력하고 Return 키를 누르세요. ".into(),
        ],
    };
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    const NOTES: &str = "com.example.notes";

    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new() -> Self {
            let name = format!("ohand-app-links-{}", uuid::Uuid::new_v4());
            Self(std::env::temp_dir().join(name))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn notes(app: &str) -> Allowed {
        Allowed::new(app, "notes-example").unwrap()
    }

    fn says(answer: Option<&'static str>) -> (Box<Person>, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let heard = asked.clone();
        let person: Box<Person> = Box::new(move |question| {
            heard.lock().unwrap().push(question);
            Box::pin(async move { answer.map(str::to_owned) })
        });
        (person, asked)
    }

    #[tokio::test]
    async fn only_a_person_who_types_yes_allows_a_link() {
        let folder = Folder::new();
        let dir = &folder.0;
        assert!(allow(dir, notes(NOTES), None, English).await.is_err());
        for answer in [None, Some(""), Some("y"), Some("no"), Some("네")] {
            let (person, asked) = says(answer);
            let done = allow(dir, notes(NOTES), Some(&person), English).await;
            assert!(done.is_err(), "{answer:?}");
            assert_eq!(asked.lock().unwrap().len(), 1);
        }
        assert!(list(dir).unwrap().is_empty());
        for (language, words) in [
            (English, ["all connected agents", "by itself"]),
            (Korean, ["모든 에이전트", "저절로"]),
        ] {
            let (person, asked) = says(Some(" yes "));
            allow(dir, notes(NOTES), Some(&person), language)
                .await
                .unwrap();
            let asked = asked.lock().unwrap().join("\n");
            for word in words.iter().chain(&[NOTES, "notes-example:"]) {
                assert!(asked.contains(word), "{asked}");
            }
        }
        assert_eq!(list(dir).unwrap(), BTreeSet::from([notes(NOTES)]));
    }

    #[tokio::test]
    async fn capital_letters_make_no_other_app() {
        let folder = Folder::new();
        let dir = &folder.0;
        let (person, _) = says(Some("yes"));
        for app in [NOTES, "com.example.Notes"] {
            allow(dir, notes(app), Some(&person), English)
                .await
                .unwrap();
        }
        assert_eq!(list(dir).unwrap().len(), 1);
        assert!(remove(dir, &notes("COM.example.notes")).unwrap());
        assert!(list(dir).unwrap().is_empty());
        assert!(!remove(dir, &notes(NOTES)).unwrap());
        // Two of them, written by hand.
        let by_hand = r#"{"version":1,"allowed":[
            {"app":"com.example.notes","scheme":"notes-example"},
            {"app":"com.example.Notes","scheme":"notes-example"}]}"#;
        fs::write(dir.join(FILE), by_hand).unwrap();
        assert_eq!(list(dir).unwrap().len(), 2);
        assert!(remove(dir, &notes(NOTES)).unwrap());
        assert!(list(dir).unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_file_that_is_not_understood_allows_nothing() {
        let folder = Folder::new();
        let dir = &folder.0;
        fs::create_dir_all(dir).unwrap();
        let (person, asked) = says(Some("yes"));
        for data in [
            "",
            "{}",
            r#"{"version":2,"allowed":[]}"#,
            r#"{"version":1,"allowed":[],"more":1}"#,
            r#"{"version":1,"allowed":[{"app":"com.example.notes","scheme":"a","path":"/x"}]}"#,
        ] {
            fs::write(dir.join(FILE), data).unwrap();
            assert_eq!(read(dir), Err(Refused::Damaged), "{data}");
            let said = list(dir).unwrap_err().to_string();
            assert!(said.contains(FILE) && said.contains("no links"), "{said}");
            let done = allow(dir, notes(NOTES), Some(&person), English).await;
            assert!(done.is_err() && remove(dir, &notes(NOTES)).is_err());
            // It stays as it is, for the owner to repair.
            assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), data);
        }
        assert!(asked.lock().unwrap().is_empty());
    }
}
