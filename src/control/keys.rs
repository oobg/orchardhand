//! Turns text into key presses for a phone with exactly two keyboards enabled:
//! Korean 2-set (두벌식) and English (US).
//!
//! The presses are played back through a model of the 2-set composer before any
//! of them may be sent. Text that the model would turn into something else, such
//! as the separate letters "ㄱㅏ" that would join into "가", is refused as a whole.

use std::fmt;

use zeroize::{DefaultIsZeroes, Zeroizing};

use super::{Method, Reason};

/// USB HID usages on the keyboard page. Apple lists them in `UIKeyboardHIDUsage`.
const KEY_A: u8 = 0x04;
const KEY_V: u8 = 0x19;
const KEY_RETURN: u8 = 0x28;
const KEY_BACKSPACE: u8 = 0x2A;
const KEY_SPACE: u8 = 0x2C;
pub const LEFT_CONTROL: u8 = 0xE0;
pub const LEFT_SHIFT: u8 = 0xE1;
pub const LEFT_COMMAND: u8 = 0xE3;

/// One key, pressed and let go while at most one modifier is held.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stroke {
    pub modifier: Option<u8>,
    pub key: u8,
}

impl Stroke {
    pub const SPACE: Self = Self::plain(KEY_SPACE);
    pub const RETURN: Self = Self::plain(KEY_RETURN);
    pub const BACKSPACE: Self = Self::plain(KEY_BACKSPACE);
    pub const TAB: Self = Self::plain(0x2B);
    pub const RIGHT: Self = Self::plain(0x4F);
    pub const LEFT: Self = Self::plain(0x50);
    pub const DOWN: Self = Self::plain(0x51);
    pub const UP: Self = Self::plain(0x52);
    /// Caps Lock moves to the other keyboard, unless that is turned off in Settings.
    pub const SWITCH: Self = Self::plain(0x39);
    /// Control-Space always does, but iOS then loses the spaces of the next moment.
    pub const SLOW_SWITCH: Self = Self::with(LEFT_CONTROL, KEY_SPACE);
    /// Alone it writes nothing, but it cancels the capital that iOS puts at the
    /// start of a sentence.
    pub const SHIFT: Self = Self::plain(LEFT_SHIFT);
    /// iOS corrects a word when the next one or Return comes, but not after the cursor has
    /// moved in between.
    const KEEP_WORD: [Self; 2] = [Self::LEFT, Self::RIGHT];
    pub const SELECT_ALL: Self = Self::with(LEFT_COMMAND, KEY_A);
    pub const PASTE: Self = Self::with(LEFT_COMMAND, KEY_V);

    /// Writes a character or changes the keyboard, and nothing else.
    pub fn is_text(self) -> bool {
        let is_key = self.key == KEY_SPACE || english_char(self.key, false).is_some();
        is_key && self.modifier.is_none_or(|m| m == LEFT_SHIFT)
            || self == Self::SWITCH
            || self == Self::SLOW_SWITCH
            || self == Self::SHIFT
    }

    const fn plain(key: u8) -> Self {
        Self {
            modifier: None,
            key,
        }
    }

    const fn with(modifier: u8, key: u8) -> Self {
        Self {
            modifier: Some(modifier),
            key,
        }
    }
}

/// The strokes of a password are the password.
impl DefaultIsZeroes for Stroke {}

/// Which of the two keyboards the phone is using.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Korean,
    English,
}

impl Layout {
    /// Goes by some letters that the keys on the screen show.
    pub(super) fn with_keys(has: impl Fn(&str) -> bool) -> Option<Self> {
        match (
            ["ㅁ", "ㄴ", "ㅇ"].into_iter().all(&has),
            ["a", "s", "d"].into_iter().all(&has),
        ) {
            (true, false) => Some(Self::Korean),
            (false, true) => Some(Self::English),
            _ => None,
        }
    }

    pub(super) fn other(self) -> Self {
        match self {
            Self::Korean => Self::English,
            Self::English => Self::Korean,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub strokes: Vec<Stroke>,
    /// The keyboard the phone is left on, when it is known.
    pub layout: Option<Layout>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// No keys make the characters at these places, for example emoji and 漢字. The first
    /// is 1. The text may be private, so this does not repeat any of it.
    Characters(Vec<usize>),
    /// Return can do more than insert a line break.
    LineBreak,
    /// The keys exist, but from this place on the letters would join into another text.
    WouldJoin(usize),
    /// The text has letters and the current keyboard is not known.
    LayoutUnknown,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Characters(chars) => {
                const MOST: usize = 5;
                let shown: Vec<_> = chars.iter().take(MOST).map(usize::to_string).collect();
                write!(f, "no key makes character {} of it", shown.join(", "))?;
                match chars.len().checked_sub(MOST) {
                    Some(more @ 1..) => write!(f, ", and {more} more"),
                    _ => Ok(()),
                }
            }
            Self::LineBreak => write!(
                f,
                "a line break needs permission to press Return, which can send a message"
            ),
            Self::WouldJoin(at) => write!(
                f,
                "from character {at} of it on, the letters would join into something else"
            ),
            Self::LayoutUnknown => write!(f, "the phone's current keyboard is not known"),
        }
    }
}

/// Plan the key presses for `text`, starting on the keyboard `start`.
pub fn plan(text: &str, start: Option<Layout>) -> Result<Plan, Refused> {
    plan_words(text, start, Method::Keys)
}

/// A multiline plan is for checking the whole request and its length. Return
/// must still be sent separately, between checks of the field.
pub(super) fn plan_words(
    text: &str,
    start: Option<Layout>,
    method: Method,
) -> Result<Plan, Refused> {
    let text = compose(text);
    let mut strokes = Vec::new();
    let mut refused = Vec::new();
    let mut line_break = false;
    let mut layout = start;
    let mut unknown = false;
    let mut has_letter = false;
    let mut rest = text.chars();
    for (i, c) in text.chars().enumerate() {
        rest.next();
        let mut next = rest.clone();
        let is_end = match next.next() {
            None => false,
            // As in `don't`.
            Some('\'') if c.is_alphabetic() => !next.next().is_some_and(char::is_alphabetic),
            Some(next) => !next.is_alphanumeric(),
        };
        has_letter = c.is_alphabetic() || has_letter && c.is_alphanumeric();
        if c == '\n' {
            line_break = true;
            strokes.push(Stroke::RETURN);
            continue;
        }
        if layout == Some(Layout::English)
            && c.is_ascii_lowercase()
            && (i == 0 || strokes.last() == Some(&Stroke::RETURN))
        {
            strokes.push(Stroke::SHIFT);
        }
        let Some((needs, keys)) = keys_for(c) else {
            refused.push(i + 1);
            continue;
        };
        if let Some(needs) = needs {
            match layout {
                None => unknown = true,
                Some(now) if now != needs => {
                    strokes.push(Stroke::SWITCH);
                    layout = Some(needs);
                }
                Some(_) => {}
            }
        }
        strokes.extend(keys);
        if method == Method::KeepWords && has_letter && c.is_alphanumeric() && is_end {
            strokes.extend(Stroke::KEEP_WORD);
        }
    }
    if !refused.is_empty() {
        return Err(Refused::Characters(refused));
    }
    if line_break && method != Method::Multiline {
        return Err(Refused::LineBreak);
    }
    if unknown {
        return Err(Refused::LayoutUnknown);
    }
    // Without letters both keyboards give the same text, so either will do.
    let result = play(&strokes, start.unwrap_or(Layout::English));
    if result != text {
        let is_same = |(a, b): &(char, char)| a == b;
        let same = result.chars().zip(text.chars()).take_while(is_same).count();
        return Err(Refused::WouldJoin(same + 1));
    }
    Ok(Plan { strokes, layout })
}

/// Whether these only write characters. The cursor may move away and back after a word, but an
/// arrow key alone is no text.
pub(super) fn is_text(strokes: &[Stroke]) -> bool {
    let mut rest = strokes;
    while let Some((first, others)) = rest.split_first() {
        rest = match rest.strip_prefix(&Stroke::KEEP_WORD) {
            Some(rest) => rest,
            None if first.is_text() => others,
            None => return false,
        };
    }
    true
}

/// The keys for a password. The keyboard is never changed for it, because nobody could see
/// whether that worked. No error says which character is the reason.
pub(super) fn for_password(
    secret: impl ExactSizeIterator<Item = char>,
    keyboard: Option<Layout>,
) -> Result<Zeroizing<Vec<Stroke>>, Reason> {
    // With room for all, because a list that grows leaves a copy behind.
    let mut strokes = Zeroizing::new(Vec::with_capacity(secret.len()));
    let mut needs_english = false;
    for c in secret {
        let (key, shift) = english_key(c).ok_or(Reason::KeyboardUnknown)?;
        needs_english |= is_only_english(c);
        strokes.push(stroke(key, shift));
    }
    if needs_english && keyboard != Some(Layout::English) {
        return Err(Reason::KeyboardUnknown);
    }
    Ok(strokes)
}

/// Letters depend on the keyboard. So do these four: Korean keyboards put ₩ there.
fn is_only_english(c: char) -> bool {
    c.is_ascii_alphabetic() || "`~\\|".contains(c)
}

/// The keys for one character and the keyboard they need, if it matters.
fn keys_for(c: char) -> Option<(Option<Layout>, Vec<Stroke>)> {
    if let Some(letters) = split_syllable(c) {
        let keys = letters.into_iter().map(korean_key).collect::<Option<_>>()?;
        return Some((Some(Layout::Korean), keys));
    }
    if ('ㅏ'..='ㅣ').contains(&c)
        && let Some((a, b)) = split_vowel(c)
    {
        return Some((Some(Layout::Korean), vec![korean_key(a)?, korean_key(b)?]));
    }
    if let Some(key) = korean_key(c) {
        return Some((Some(Layout::Korean), vec![key]));
    }
    let (key, shift) = english_key(c)?;
    let needs = is_only_english(c).then_some(Layout::English);
    Some((needs, vec![stroke(key, shift)]))
}

fn stroke(key: u8, shift: bool) -> Stroke {
    Stroke {
        modifier: shift.then_some(LEFT_SHIFT),
        key,
    }
}

const DIGITS_SHIFTED: &str = "!@#$%^&*()";
const DIGITS: &str = "1234567890";
/// Usages 0x2D onward, plain and with Shift. 0x32 is not on a US keyboard.
const MARKS: [(u8, char, char); 11] = [
    (0x2D, '-', '_'),
    (0x2E, '=', '+'),
    (0x2F, '[', '{'),
    (0x30, ']', '}'),
    (0x31, '\\', '|'),
    (0x33, ';', ':'),
    (0x34, '\'', '"'),
    (0x35, '`', '~'),
    (0x36, ',', '<'),
    (0x37, '.', '>'),
    (0x38, '/', '?'),
];

fn english_key(c: char) -> Option<(u8, bool)> {
    match c {
        ' ' => return Some((KEY_SPACE, false)),
        'a'..='z' => return Some((KEY_A + (c as u8 - b'a'), false)),
        'A'..='Z' => return Some((KEY_A + (c as u8 - b'A'), true)),
        _ => {}
    }
    for (row, shift) in [(DIGITS, false), (DIGITS_SHIFTED, true)] {
        if let Some(i) = row.find(c) {
            return Some((0x1E + i as u8, shift));
        }
    }
    MARKS.iter().find_map(|&(key, plain, shifted)| {
        (c == plain || c == shifted).then_some((key, c == shifted))
    })
}

fn english_char(key: u8, shift: bool) -> Option<char> {
    (' '..='~').find(|&c| english_key(c) == Some((key, shift)))
}

/// 2-set letters on the keys a to z.
const KOREAN: [char; 26] = [
    'ㅁ', 'ㅠ', 'ㅊ', 'ㅇ', 'ㄷ', 'ㄹ', 'ㅎ', 'ㅗ', 'ㅑ', 'ㅓ', 'ㅏ', 'ㅣ', 'ㅡ', 'ㅜ', 'ㅐ', 'ㅔ',
    'ㅂ', 'ㄱ', 'ㄴ', 'ㅅ', 'ㅕ', 'ㅍ', 'ㅈ', 'ㅌ', 'ㅛ', 'ㅋ',
];
/// The keys whose letter changes with Shift.
const KOREAN_SHIFTED: [(char, char); 7] = [
    ('ㅂ', 'ㅃ'),
    ('ㅈ', 'ㅉ'),
    ('ㄷ', 'ㄸ'),
    ('ㄱ', 'ㄲ'),
    ('ㅅ', 'ㅆ'),
    ('ㅐ', 'ㅒ'),
    ('ㅔ', 'ㅖ'),
];

fn korean_key(letter: char) -> Option<Stroke> {
    let shifted = KOREAN_SHIFTED.iter().find(|(_, s)| *s == letter);
    let base = shifted.map_or(letter, |(b, _)| *b);
    let i = KOREAN.iter().position(|&k| k == base)?;
    Some(stroke(KEY_A + i as u8, shifted.is_some()))
}

fn korean_letter(key: u8, shift: bool) -> Option<char> {
    let base = *KOREAN.get(usize::from(key.checked_sub(KEY_A)?))?;
    let shifted = KOREAN_SHIFTED.iter().find(|(b, _)| *b == base);
    Some(match shifted {
        Some((_, s)) if shift => *s,
        _ => base,
    })
}

const INITIALS: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ',
];
/// Index 0 means no final consonant.
const FINALS: [char; 28] = [
    '\0', 'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ',
    'ㅁ', 'ㅂ', 'ㅄ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];
const VOWEL_PAIRS: [(char, char, char); 7] = [
    ('ㅗ', 'ㅏ', 'ㅘ'),
    ('ㅗ', 'ㅐ', 'ㅙ'),
    ('ㅗ', 'ㅣ', 'ㅚ'),
    ('ㅜ', 'ㅓ', 'ㅝ'),
    ('ㅜ', 'ㅔ', 'ㅞ'),
    ('ㅜ', 'ㅣ', 'ㅟ'),
    ('ㅡ', 'ㅣ', 'ㅢ'),
];
const FINAL_PAIRS: [(char, char, char); 11] = [
    ('ㄱ', 'ㅅ', 'ㄳ'),
    ('ㄴ', 'ㅈ', 'ㄵ'),
    ('ㄴ', 'ㅎ', 'ㄶ'),
    ('ㄹ', 'ㄱ', 'ㄺ'),
    ('ㄹ', 'ㅁ', 'ㄻ'),
    ('ㄹ', 'ㅂ', 'ㄼ'),
    ('ㄹ', 'ㅅ', 'ㄽ'),
    ('ㄹ', 'ㅌ', 'ㄾ'),
    ('ㄹ', 'ㅍ', 'ㄿ'),
    ('ㄹ', 'ㅎ', 'ㅀ'),
    ('ㅂ', 'ㅅ', 'ㅄ'),
];
/// Hangul syllables are laid out as initial × vowel × final from here (Unicode 3.12).
const FIRST_SYLLABLE: u32 = 0xAC00;
const FIRST_VOWEL: u32 = 'ㅏ' as u32;

fn split(pairs: &[(char, char, char)], c: char) -> Option<(char, char)> {
    pairs
        .iter()
        .find(|(_, _, joined)| *joined == c)
        .map(|&(a, b, _)| (a, b))
}

fn join(pairs: &[(char, char, char)], a: char, b: char) -> Option<char> {
    pairs
        .iter()
        .find(|p| p.0 == a && p.1 == b)
        .map(|&(_, _, joined)| joined)
}

fn split_vowel(c: char) -> Option<(char, char)> {
    split(&VOWEL_PAIRS, c)
}

/// The letters of a syllable in the order they are typed.
fn split_syllable(c: char) -> Option<Vec<char>> {
    if !('가'..='힣').contains(&c) {
        return None;
    }
    let n = c as u32 - FIRST_SYLLABLE;
    let vowel = char::from_u32(FIRST_VOWEL + n / 28 % 21)?;
    let mut letters = vec![INITIALS[(n / 28 / 21) as usize]];
    match split_vowel(vowel) {
        Some((a, b)) => letters.extend([a, b]),
        None => letters.push(vowel),
    }
    let last = FINALS[(n % 28) as usize];
    match split(&FINAL_PAIRS, last) {
        Some((a, b)) => letters.extend([a, b]),
        None if last != '\0' => letters.push(last),
        None => {}
    }
    Some(letters)
}

fn syllable(initial: char, vowel: char, last: Option<char>) -> Option<char> {
    let i = INITIALS.iter().position(|&c| c == initial)? as u32;
    let v = (vowel as u32)
        .checked_sub(FIRST_VOWEL)
        .filter(|v| *v < 21)?;
    let f = match last {
        Some(last) => FINALS.iter().position(|&c| c == last)? as u32,
        None => 0,
    };
    char::from_u32(FIRST_SYLLABLE + (i * 21 + v) * 28 + f)
}

/// Join decomposed Hangul, which macOS file names use, into whole syllables.
pub fn compose(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let code = c as u32;
        let joined = match (out.chars().last(), code) {
            (Some(l @ '\u{1100}'..='\u{1112}'), 0x1161..=0x1175) => {
                char::from_u32(FIRST_SYLLABLE + ((l as u32 - 0x1100) * 21 + code - 0x1161) * 28)
            }
            (Some(s @ '가'..='힣'), 0x11A8..=0x11C2)
                if (s as u32 - FIRST_SYLLABLE).is_multiple_of(28) =>
            {
                char::from_u32(s as u32 + code - 0x11A7)
            }
            _ => None,
        };
        if let Some(joined) = joined {
            out.pop();
            out.push(joined);
        } else {
            out.push(c);
        }
    }
    out
}

/// What the presses should produce, according to our model of the 2-set
/// composer. iOS may differ, so typed text is still read back afterwards.
pub fn play(strokes: &[Stroke], start: Layout) -> String {
    let mut layout = start;
    let mut out = String::new();
    let mut now = Composing::default();
    for s in strokes {
        if *s == Stroke::SWITCH {
            now.finish(&mut out);
            layout = layout.other();
            continue;
        }
        let shift = s.modifier == Some(LEFT_SHIFT);
        match (layout, korean_letter(s.key, shift)) {
            (Layout::Korean, Some(letter)) => now.press(letter, &mut out),
            _ => {
                now.finish(&mut out);
                if *s == Stroke::RETURN {
                    out.push('\n');
                } else {
                    out.extend(english_char(s.key, shift));
                }
            }
        }
    }
    now.finish(&mut out);
    out
}

#[derive(Default)]
struct Composing {
    initial: Option<char>,
    vowel: Option<char>,
    last: Option<char>,
}

impl Composing {
    fn finish(&mut self, out: &mut String) {
        let Self {
            initial,
            vowel,
            last,
        } = std::mem::take(self);
        match (initial, vowel) {
            (Some(i), Some(v)) => out.extend(syllable(i, v, last)),
            (i, v) => out.extend(i.or(v)),
        }
    }

    fn press(&mut self, letter: char, out: &mut String) {
        if INITIALS.contains(&letter) {
            self.consonant(letter, out);
        } else {
            self.vowel(letter, out);
        }
    }

    fn consonant(&mut self, c: char, out: &mut String) {
        if self.initial.is_some() && self.vowel.is_some() {
            let last = match self.last {
                None => FINALS.contains(&c).then_some(c),
                Some(last) => join(&FINAL_PAIRS, last, c),
            };
            if last.is_some() {
                self.last = last;
                return;
            }
        }
        self.finish(out);
        self.initial = Some(c);
    }

    fn vowel(&mut self, v: char, out: &mut String) {
        if let Some(last) = self.last {
            // The last consonant moves on to start the next syllable.
            let (stays, moves) = match split(&FINAL_PAIRS, last) {
                Some((a, b)) => (Some(a), b),
                None => (None, last),
            };
            self.last = stays;
            self.finish(out);
            self.initial = Some(moves);
            self.vowel = Some(v);
        } else if let Some(vowel) = self.vowel {
            if let Some(joined) = join(&VOWEL_PAIRS, vowel, v) {
                self.vowel = Some(joined);
            } else {
                self.finish(out);
                self.vowel = Some(v);
            }
        } else {
            self.vowel = Some(v);
        }
    }
}

/// How the field compares with what was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The field holds exactly the text, next to whatever it held before.
    Exact,
    /// Only spaces are missing. Positions count characters of the typed text from 0.
    MissingSpaces(Vec<usize>),
    /// All there, but the iPhone or the app changed quotes, dots or dashes, or wrote the
    /// first letter of a sentence as a capital.
    Restyled,
    /// All there but for these words, which the iPhone or the app wrote in another way,
    /// as auto-correction does. The first word of the typed text is 1.
    OtherWords(Vec<usize>),
    /// The field changed, but to something else. Apps may format or hide text.
    Different,
    Unchanged,
    Empty,
    /// The field could not be read before or after.
    NotCompared,
}

impl Verdict {
    /// The field was read and does not hold the text.
    pub(super) fn is_other(&self) -> bool {
        matches!(self, Self::Different | Self::Unchanged | Self::Empty)
    }
}

/// Compare a field before and after typing `text` somewhere into it.
pub fn judge(before: Option<&str>, after: Option<&str>, text: &str) -> Verdict {
    let (Some(before), Some(after)) = (before, after) else {
        return Verdict::NotCompared;
    };
    let (before, after, text) = (compose(before), compose(after), compose(text));
    if after == before && !text.is_empty() {
        return if after == text {
            // Nobody can tell whether it was replaced by the same.
            Verdict::NotCompared
        } else if after.is_empty() {
            Verdict::Empty
        } else {
            Verdict::Unchanged
        };
    }
    if after.is_empty() && !text.is_empty() {
        return Verdict::Empty;
    }
    let mut all: Vec<_> = added(&before, &after).collect();
    if all.is_empty() {
        // A field like the address bar of a browser selects what it holds when it gets the
        // keyboard, and the first letter replaces that.
        all.push(&after);
    }
    let mut missing = None;
    let mut changed: Option<Vec<usize>> = None;
    for added in all {
        if added == text {
            return Verdict::Exact;
        }
        if is_restyled(added, &text) {
            return Verdict::Restyled;
        }
        missing = missing.or_else(|| missing_spaces(added, &text));
        if missing.is_none()
            && let Some(words) = other_words(added, &text)
            && changed.as_ref().is_none_or(|old| words.len() < old.len())
        {
            changed = Some(words);
        }
    }
    // It may have replaced what was there, or some of its letters got lost.
    if after == text {
        return Verdict::NotCompared;
    }
    let changed = changed.map_or(Verdict::Different, Verdict::OtherWords);
    missing.map_or(changed, Verdict::MissingSpaces)
}

/// Whether iOS made `got` out of `text` on its own: other quotes, dots or dashes, or
/// capitals where a sentence starts.
fn is_restyled(got: &str, text: &str) -> bool {
    let (got, text) = (unstyled(got), unstyled(text));
    let starts = sentence_starts(&text);
    let is_same = |((i, got), text): ((usize, char), char)| {
        got == text || starts.contains(&i) && got.to_lowercase().eq(text.to_lowercase())
    };
    got.chars().count() == text.chars().count()
        && got.chars().enumerate().zip(text.chars()).all(is_same)
}

/// Whether only capitals, quotes, dots and dashes differ. All letters in capitals mean
/// Caps Lock instead.
fn has_other_capitals(got: &str, text: &str) -> bool {
    let (got, text) = (unstyled(got), unstyled(text));
    got == text || got != got.to_uppercase() && got.to_lowercase() == text.to_lowercase()
}

/// Where a sentence starts, counted in characters.
fn sentence_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let (mut is_next, mut has_ended) = (true, false);
    for (i, c) in text.chars().enumerate() {
        if c.is_whitespace() {
            is_next |= has_ended || c == '\n';
        } else if is_next && c.is_alphanumeric() {
            starts.push(i);
            is_next = false;
        }
        has_ended = matches!(c, '.' | '!' | '?');
    }
    starts
}

/// More comparisons than this would take too long.
const MOST_COMPARED: usize = 1 << 22;

/// The words of `text` that `got` has in another way, counted from 1. `None` when it is
/// too different for that, or when words are missing or were added.
fn other_words(got: &str, text: &str) -> Option<Vec<usize>> {
    let (got, text) = (unstyled(got), unstyled(text));
    let words = |text: &str| -> Vec<String> { text.split_whitespace().map(Into::into).collect() };
    let mut wanted = words(&text);
    let got = words(&got);
    // A capital at the start of a sentence is no other word.
    let mut ended = true;
    for word in &mut wanted {
        let mut capital = word.chars();
        let first = capital.next().map(char::to_uppercase);
        let capital = first.into_iter().flatten().chain(capital).collect();
        let is_end = word.ends_with(['.', '!', '?']);
        if ended && got.contains(&capital) && !got.contains(word) {
            *word = capital;
        }
        ended = is_end;
    }
    let (rows, columns) = (wanted.len() + 1, got.len() + 1);
    if rows * columns > MOST_COMPARED {
        return None;
    }
    // How many words the rest of both has in common.
    let mut common = vec![0u32; rows * columns];
    let at = |i: usize, j: usize| i * columns + j;
    for i in (0..wanted.len()).rev() {
        for j in (0..got.len()).rev() {
            common[at(i, j)] = if wanted[i] == got[j] {
                common[at(i + 1, j + 1)] + 1
            } else {
                common[at(i + 1, j)].max(common[at(i, j + 1)])
            };
        }
    }
    let mut changed = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < wanted.len() || j < got.len() {
        let (from, got_from) = (i, j);
        while (i < wanted.len() || j < got.len())
            && !(i < wanted.len() && j < got.len() && wanted[i] == got[j])
        {
            let may_skip_got =
                i == wanted.len() || j < got.len() && common[at(i, j + 1)] >= common[at(i + 1, j)];
            if may_skip_got {
                j += 1;
            } else {
                i += 1;
            }
        }
        if (from, got_from) == (i, j) {
            (i, j) = (i + 1, j + 1);
            continue;
        }
        if !are_alike(&wanted[from..i].concat(), &got[got_from..j].concat())? {
            return None;
        }
        changed.extend(from + 1..=i);
    }
    (!changed.is_empty()).then_some(changed)
}

/// Whether one may be a correction of the other: at most about half of it differs. All
/// letters in capitals mean Caps Lock instead. `None` when there is too much to compare.
fn are_alike(wanted: &str, got: &str) -> Option<bool> {
    if wanted.is_empty() || got.is_empty() {
        return Some(false);
    }
    let is_capital = |text: &str| text.chars().count() > 1 && text == text.to_uppercase();
    if is_capital(got) && got != got.to_lowercase() && !is_capital(wanted) {
        return Some(false);
    }
    let chars = |text: &str| -> Vec<char> { text.to_lowercase().chars().collect() };
    let (wanted, got) = (chars(wanted), chars(got));
    if wanted.len() * got.len() > MOST_COMPARED {
        return None;
    }
    let mut last: Vec<usize> = (0..=got.len()).collect();
    for (i, a) in wanted.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, b) in got.iter().enumerate() {
            let same = last[j] + usize::from(a != b);
            row.push(same.min(last[j + 1] + 1).min(row[j] + 1));
        }
        last = row;
    }
    Some(last[got.len()] <= wanted.len().div_ceil(2))
}

/// Undoes what iOS does to quotes, dots and dashes on its own.
fn unstyled(text: &str) -> String {
    let text = text.replace('…', "...").replace('—', "--");
    let plain = |c| match c {
        '‘' | '’' => '\'',
        '“' | '”' => '"',
        c => c,
    };
    text.chars().map(plain).collect()
}

/// What typing put into a field, if all that was there before is still around it.
fn added<'a>(before: &str, after: &'a str) -> impl Iterator<Item = &'a str> {
    let cuts = before.char_indices().map(|(i, _)| i).chain([before.len()]);
    let all: Vec<_> = cuts
        .filter_map(|at| {
            after
                .strip_prefix(&before[..at])
                .and_then(|rest| rest.strip_suffix(&before[at..]))
        })
        .collect();
    all.into_iter()
}

/// What the letters after the first switch say about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Switched {
    Yes,
    /// The field holds exactly what comes out when the switch did nothing or locked the
    /// capitals. The first of these is that, and the others are what may be left after
    /// some presses of Backspace. The last one is the text before the switch.
    No(Vec<String>),
}

/// Whether the first switch, at `first`, changed the keyboard. `None` when the letters
/// fit neither.
pub(super) fn did_switch(
    before: &str,
    after: &str,
    strokes: &[Stroke],
    first: usize,
    start: Layout,
) -> Option<Switched> {
    let (before, after) = (compose(before), compose(after));
    let text = play(strokes, start);
    let is_there = |added: &str| {
        // An app may already add the rest of a word.
        unstyled(added).starts_with(&unstyled(&text))
            || has_other_capitals(added, &text)
            || missing_spaces(added, &text).is_some()
    };
    // The letters are right too when they replaced everything that was there.
    if after == text || added(&before, &after).any(is_there) {
        return Some(Switched::Yes);
    }
    let right = play(&strokes[..first], start);
    let locked = |all: &str| match all.strip_prefix(&*right) {
        Some(rest) => right.clone() + &rest.to_uppercase(),
        None => all.to_owned(),
    };
    let lost = |until: usize| {
        let kept = strokes[first + 1..until].iter();
        let kept: Vec<_> = strokes[..first].iter().chain(kept).copied().collect();
        play(&kept, start)
    };
    let changed = |until: usize| play(&strokes[..until], start);
    let steps = || (first + 1..=strokes.len()).rev();
    // iOS starts a sentence with a capital on its own.
    let begun = |all: String| match all.strip_prefix(&*right) {
        Some(rest) => {
            let mut rest = rest.chars();
            let first = rest.next().map(|c| c.to_ascii_uppercase());
            right.chars().chain(first).chain(rest).collect()
        }
        None => all,
    };
    let ways: [Vec<String>; 4] = [
        steps().map(lost).collect(),
        steps().map(|until| begun(lost(until))).collect(),
        steps().map(|until| locked(&lost(until))).collect(),
        steps().map(|until| locked(&changed(until))).collect(),
    ];
    let is_this = |way: &Vec<String>| added(&before, &after).any(|added| added == way[0]);
    ways.into_iter().find(is_this).map(Switched::No)
}

/// Whether a field holds exactly `text` more than `before`.
pub(super) fn holds(before: &str, after: &str, text: &str) -> bool {
    added(&compose(before), &compose(after)).any(|added| added == text)
}

fn missing_spaces(got: &str, wanted: &str) -> Option<Vec<usize>> {
    let mut got = got.chars().peekable();
    let mut missing = Vec::new();
    for (i, c) in wanted.chars().enumerate() {
        if got.peek() == Some(&c) {
            got.next();
        } else if c == ' ' {
            missing.push(i);
        } else {
            return None;
        }
    }
    (got.next().is_none() && !missing.is_empty()).then_some(missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Presses written as US key names. Capitals hold Shift, `^` switches.
    fn typed(text: &str, start: Layout) -> String {
        plan(text, Some(start))
            .unwrap()
            .strokes
            .iter()
            .filter(|s| **s != Stroke::SHIFT)
            .map(|s| match *s {
                Stroke::SWITCH => '^',
                s => english_char(s.key, s.modifier == Some(LEFT_SHIFT)).unwrap(),
            })
            .collect()
    }

    #[test]
    fn matches_the_presses_seen_working_on_a_phone() {
        assert_eq!(typed("안녕 wifi", Layout::Korean), "dkssud ^wifi");
        let wrong = plan("wifi", Some(Layout::English)).unwrap().strokes;
        assert_eq!(play(&wrong, Layout::Korean), "쟈랴");
    }

    #[test]
    fn double_letters_clusters_and_joined_vowels() {
        for (text, keys) in [
            ("까치", "Rkcl"),
            ("닭값", "ekfrrkqt"),
            ("앉아", "dkswdk"),
            ("읽었다", "dlfrdjTek"),
            ("의외", "dmldhl"),
            ("얘기", "dOrl"),
            ("ㅋㅋㅋ", "zzz"),
            ("ㅠㅠ", "bb"),
        ] {
            assert_eq!(typed(text, Layout::Korean), keys, "{text}");
        }
    }

    #[test]
    fn separate_letters_that_would_join_are_refused() {
        for (text, at) in [("ㅋㅋㅠㅠ", 2), ("ㄲㅘ", 1), ("가ㄱ", 1)] {
            let refused = plan(text, Some(Layout::Korean)).unwrap_err();
            assert_eq!(refused, Refused::WouldJoin(at));
            assert!(!text.chars().any(|c| refused.to_string().contains(c)));
        }
    }

    #[test]
    fn every_syllable_survives_the_model_next_to_a_vowel_and_a_consonant() {
        for c in '가'..='힣' {
            for text in [format!("{c}아"), format!("{c}가"), format!("{c} {c}")] {
                assert!(plan(&text, Some(Layout::Korean)).is_ok(), "{text}");
            }
        }
    }

    /// iOS wrote "Https" for "https" at the start of a note. After a change of
    /// keyboard it did not.
    #[test]
    fn a_small_letter_at_the_start_stays_small() {
        let first = |text, start| plan(text, Some(start)).unwrap().strokes[0];
        assert_eq!(first("https", Layout::English), Stroke::SHIFT);
        for (text, start) in [
            ("Https", Layout::English),
            ("1a", Layout::English),
            ("https", Layout::Korean),
        ] {
            assert_ne!(first(text, start), Stroke::SHIFT, "{text}");
        }
    }

    #[test]
    fn the_cursor_moves_back_and_forth_after_each_word_with_letters() {
        let keys = |text| {
            let plan = plan_words(text, Some(Layout::English), Method::KeepWords).unwrap();
            let shown = plan.strokes.iter().filter_map(|s| match *s {
                Stroke::SHIFT => None,
                Stroke::LEFT => Some('<'),
                Stroke::RIGHT => Some('>'),
                Stroke::SWITCH => Some('^'),
                s => english_char(s.key, false),
            });
            assert_eq!(play(&plan.strokes, Layout::English), text);
            assert!(is_text(&plan.strokes));
            shown.collect::<String>()
        };
        assert_eq!(keys("use grep, now"), "use<> grep<>, now");
        assert_eq!(keys("7 a1 가b."), "7 a1<> ^rk^b<>.");
        assert_eq!(keys("don't 'a' go "), "don't<> 'a<>' go<> ");
        assert_eq!(keys("a-b -- 12. 3"), "a<>-b<> -- 12. 3");
        assert!(!is_text(&[Stroke::LEFT]));
        assert!(!is_text(&[Stroke::RIGHT, Stroke::LEFT]));
    }

    #[test]
    fn switches_only_when_letters_need_it() {
        assert_eq!(typed("1 더하기 2는?", Layout::English), "1 ^ejgkrl 2sms?");
        assert_eq!(typed("a1, b2! 가", Layout::English), "a1, b2! ^rk");
        assert_eq!(typed("가`나", Layout::Korean), "rk^`^sk");
        let every: String = (' '..='~').collect();
        assert!(plan(&every, Some(Layout::Korean)).is_ok());
    }

    #[test]
    fn numbers_and_marks_need_no_known_keyboard() {
        let p = plan("010-1234", None).unwrap();
        assert_eq!((p.strokes.len(), p.layout), (8, None));
        assert_eq!(plan("a", None), Err(Refused::LayoutUnknown));
    }

    #[test]
    fn refuses_the_whole_text_when_one_character_has_no_key() {
        assert_eq!(
            plan("좋아요 👍 漢字\n", Some(Layout::Korean)),
            Err(Refused::Characters(vec![5, 7, 8]))
        );
        // A cluster on its own has no single key, and typing its parts is ambiguous.
        assert!(plan("ㄳ", Some(Layout::Korean)).is_err());
    }

    #[test]
    fn only_a_multiline_plan_can_contain_return() {
        let start = Some(Layout::English);
        for method in [Method::Keys, Method::KeepWords] {
            assert_eq!(plan_words("a\nb", start, method), Err(Refused::LineBreak));
        }
        let text = "a\nb\nㄱ\nㅏ\n";
        let planned = plan_words(text, start, Method::Multiline).unwrap();
        assert_eq!(play(&planned.strokes, Layout::English), text);
        assert_eq!(planned.layout, Some(Layout::Korean));
        assert_eq!(planned.strokes[2..4], [Stroke::RETURN, Stroke::SHIFT]);
        assert!(!is_text(&planned.strokes));
        assert!(!Stroke::RETURN.is_text());
        assert!(english_key('\n').is_none());
        assert!(for_password(['a', '\n'].into_iter(), start).is_err());
        assert_eq!(typed(r"a\nb", Layout::English), r"a\nb");
    }

    #[test]
    fn unsupported_symbols_and_controls_only_report_positions() {
        let refused =
            plan_words("a\n→\t\r🚀", Some(Layout::English), Method::Multiline).unwrap_err();
        assert_eq!(refused, Refused::Characters(vec![3, 4, 5, 6]));
        assert!(!refused.to_string().contains(['→', '🚀']));
    }

    #[test]
    fn decomposed_text_is_typed_like_composed_text() {
        let decomposed = "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}";
        assert_eq!(compose(decomposed), "한글");
        assert_eq!(typed(decomposed, Layout::Korean), "gksrmf");
    }

    #[test]
    fn finds_the_spaces_that_went_missing() {
        let text = "1 더하기 2는?";
        assert_eq!(judge(Some(""), Some(text), text), Verdict::Exact);
        assert_eq!(
            judge(Some(""), Some("1 더하기2는?"), text),
            Verdict::MissingSpaces(vec![5])
        );
        assert_eq!(judge(Some("앞뒤"), Some("앞 가뒤"), " 가"), Verdict::Exact);
        assert_eq!(
            judge(Some(""), Some("1 더하기 3"), text),
            Verdict::Different
        );
        assert_eq!(judge(Some(""), Some(""), text), Verdict::Empty);
        assert_eq!(judge(Some("a"), Some("a"), text), Verdict::Unchanged);
        assert_eq!(judge(None, Some(text), text), Verdict::NotCompared);
        // A selected address goes with the first letter.
        let old = Some("example.com");
        assert_eq!(judge(old, Some(text), text), Verdict::Exact);
        assert_eq!(
            judge(old, Some("1 더하기2는?"), text),
            Verdict::MissingSpaces(vec![5])
        );
        assert_eq!(judge(old, Some("example.com 1"), text), Verdict::Different);
        assert_eq!(judge(old, Some("example.org"), text), Verdict::Different);
        // Replaced, or a letter that got lost.
        assert_eq!(judge(Some("1"), Some(text), text), Verdict::NotCompared);
        assert_eq!(judge(Some(text), Some(text), text), Verdict::NotCompared);
    }

    #[test]
    fn the_first_letters_tell_whether_the_keyboard_changed() {
        let strokes = plan("가 ab", Some(Layout::Korean)).unwrap().strokes;
        let first = strokes.iter().position(|s| *s == Stroke::SWITCH).unwrap();
        let see = |before, after| did_switch(before, after, &strokes, first, Layout::Korean);
        let no = |steps: &[&str]| {
            let steps = steps.iter().map(|s| (*s).to_owned()).collect();
            Some(Switched::No(steps))
        };
        assert_eq!(see("앞", "앞가 ab"), Some(Switched::Yes));
        assert_eq!(see("", "가 about"), Some(Switched::Yes), "the app went on");
        assert_eq!(see("", "가 Ab"), Some(Switched::Yes), "iOS likes capitals");
        assert_eq!(
            see("", "가ab"),
            Some(Switched::Yes),
            "only a space is missing"
        );
        assert_eq!(see("앞 뒤", "앞 가 뮤뒤"), no(&["가 뮤", "가 ㅁ", "가 "]));
        let korean = plan("오늘", Some(Layout::English)).unwrap().strokes;
        let seen = did_switch("", "Dhsmf", &korean, 0, Layout::English);
        assert_eq!(seen, no(&["Dhsmf", "Dhsm", "Dhs", "Dh", "D", ""]));
        assert_eq!(see("앞", "앞가 AB"), no(&["가 AB", "가 A", "가 "]));
    }

    #[test]
    fn letters_next_to_a_text_that_changed_may_not_be_ours() {
        let strokes = plan("가 ab", Some(Layout::Korean)).unwrap().strokes;
        let first = strokes.iter().position(|s| *s == Stroke::SWITCH).unwrap();
        for (before, after) in [
            ("안녕 세상", "안녕 가 뮤"),
            ("teh ", "the 가 뮤"),
            ("앞", "다른 글 가 뮤"),
            ("앞", "가 뮤"),
            ("앞", "앞가 뮤 뒤"),
            ("", "가 뮤 뒤"),
            ("", "다른 글"),
        ] {
            let seen = did_switch(before, after, &strokes, first, Layout::Korean);
            assert_eq!(seen, None, "{before} {after}");
        }
    }

    #[test]
    fn quotes_and_dots_that_the_app_changed_are_not_wrong() {
        let judge = |after| judge(Some(""), Some(after), "\"a\" -- it's...");
        assert_eq!(judge("“a” — it’s…"), Verdict::Restyled);
        assert_eq!(judge("“a” — its…"), Verdict::OtherWords(vec![3]));
    }

    #[test]
    fn words_that_were_corrected_are_counted() {
        let words = |words: &[usize]| Verdict::OtherWords(words.to_vec());
        for (text, got, verdict) in [
            ("run ohand now", "run oh and now", words(&[2])),
            ("use grep here", "use Greg here", words(&[2])),
            ("and perl too", "and Perl too", words(&[2])),
            ("use wifi", "use WiFi", words(&[2])),
            ("ohand grep perl", "oh and Greg Perl", words(&[1, 2, 3])),
            ("a teh b teh", "a the b teh", words(&[2])),
            ("grep", "Greg", words(&[1])),
            ("go. teh end", "Go. The end", words(&[2])),
            // As iOS starts a sentence.
            ("hello. how is it", "Hello. How is it", Verdict::Restyled),
            ("hello grep", "Hello Greg", words(&[2])),
            // Something is missing, was added, or is not a correction.
            ("one two three", "one three", Verdict::Different),
            ("one three", "one two three", Verdict::Different),
            ("hello", "ㅗ디ㅣㅐ", Verdict::Different),
            ("say hello", "say HELLO", Verdict::Different),
            ("hello", "HELLO", Verdict::Different),
            ("오늘 날씨", "오늘 날시", words(&[2])),
        ] {
            assert_eq!(judge(Some(""), Some(got), text), verdict, "{text}");
            let around = |t: &str| format!("앞 {t} 뒤");
            let seen = judge(Some("앞  뒤"), Some(&around(got)), text);
            assert_eq!(seen, verdict, "{text} in the middle");
        }
        let long = "word ".repeat(3000);
        assert_eq!(judge(Some(""), Some("other"), &long), Verdict::Different);
    }
}
