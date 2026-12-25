//! Names that say nothing, such as `ic_close` or "Button 3".
//!
//! Only what is almost never a good name is found. A single word such as "Image" can
//! be a fine name for a button that adds one, so it is left alone.

use unicode_normalization::UnicodeNormalization;

use super::is_hidden;

/// Characters of the longest name that is looked at. A sentence is no file name.
const LONGEST: usize = 100;
/// They only say what a thing is, which a screen reader says anyway.
const KINDS: [&str; 6] = ["button", "btn", "icon", "img", "버튼", "아이콘"];
/// They say nothing with a number behind them.
const NUMBERED: [&str; 2] = ["image", "이미지"];
/// The first or last part of a file name for a picture, as in `btnClose`.
const PARTS: [&str; 3] = ["btn", "img", "ico"];
/// The same, but they are part of ordinary names too, so only between underscores.
const PARTS_WITH_UNDERSCORE: [&str; 6] = ["ic", "icon", "button", "image", "bg", "tab"];
const FILES: [&str; 6] = [".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp"];

pub(super) fn says_nothing(name: &str) -> bool {
    if name.chars().nth(LONGEST).is_some() {
        return false;
    }
    let name: String = name.chars().filter(|c| !is_hidden(*c)).nfkc().collect();
    let name = name.trim();
    let words = words(name);
    let is_number = |word: &String| word.chars().all(|c| c.is_ascii_digit());
    let is_one_of = |word: &String, list: &[&str]| list.contains(&word.as_str());

    let (numbers, rest): (Vec<_>, Vec<_>) = words.iter().partition(|word| is_number(word));
    if let [only] = rest[..] {
        let has_number = !numbers.is_empty();
        if is_one_of(only, &KINDS) || has_number && is_one_of(only, &NUMBERED) {
            return true;
        }
    }
    if name.contains(char::is_whitespace) {
        return false;
    }
    let lower = name.to_lowercase();
    if FILES.iter().any(|end| lower.ends_with(end)) {
        return true;
    }
    rest.len() > 1
        && [words.first(), words.last()]
            .into_iter()
            .flatten()
            .any(|word| {
                is_one_of(word, &PARTS)
                    || name.contains('_') && is_one_of(word, &PARTS_WITH_UNDERSCORE)
            })
}

/// `btnClose2` has three: `btn`, `close` and `2`.
fn words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut last = ' ';
    for c in name.chars() {
        let is_new = !c.is_alphanumeric()
            || last.is_lowercase() && c.is_uppercase()
            || last.is_ascii_digit() != c.is_ascii_digit();
        if is_new {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut().filter(|_| c.is_alphanumeric()) {
            word.extend(c.to_lowercase());
        }
        last = c;
    }
    words.retain(|word| !word.is_empty());
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_names_of_files_and_of_kinds() {
        for name in [
            "button",
            "Button",
            " BUTTON 3 ",
            "button1",
            "Button (2)",
            "버튼",
            "버튼 3",
            "아이콘2",
            "icon",
            "img_02",
            "IMG_1234",
            "Image 3",
            "이미지 12",
            "ic_close",
            "ic_close_24",
            "nav_back_icon",
            "btnClose",
            "btn-close",
            "closeBtn",
            "bg_header",
            "tab_home",
            "home@2x.png",
            "photo.JPG",
            "but\u{200b}ton",
        ] {
            assert!(says_nothing(name), "{name}");
        }
    }

    /// A finding that is wrong costs a person more than one that is missing.
    #[test]
    fn leaves_ordinary_names_alone() {
        for name in [
            "Close",
            "Image",
            "Images",
            "이미지",
            "Link",
            "Add button",
            "Button color",
            "App icon",
            "Icon 3 of 5",
            "Tab 1",
            "Switch 2",
            "7",
            "1+2",
            "",
            "+",
            "LinkedIn",
            "GitHub",
            "ImageMagick",
            "button-down",
            "example.com",
            "report.pdf",
            "mina_kim",
            "mic_on",
            "Save photo.png as",
            "버튼 색",
            "Iconic",
        ] {
            assert!(!says_nothing(name), "{name}");
        }
        assert!(!says_nothing(&format!("ic_{}", "a".repeat(200))));
    }
}
