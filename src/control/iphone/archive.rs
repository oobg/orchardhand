//! Walks through an `NSKeyedArchiver` property list.
//!
//! The library turns such a list into plain values, but it loses number keys and
//! the insides of classes it does not know, and the screen has both.

use plist::{Dictionary, Value};

use crate::bounded;

/// References and texts inside texts are followed this far, so a list that
/// points back at itself ends too.
const DEEPEST: usize = 8;
/// What a list may take in memory once it is read, in bytes.
const LARGEST: usize = 64 << 20;

pub struct Archive {
    objects: Vec<Value>,
    root: Value,
}

/// A value somewhere in an [`Archive`], with references already followed.
#[derive(Clone, Copy)]
pub struct Item<'a> {
    objects: &'a [Value],
    value: &'a Value,
}

/// A key and its value, which is `None` when the phone sent nothing there.
type Entry<'a> = (Item<'a>, Option<Item<'a>>);

impl Archive {
    pub fn open(bytes: &[u8]) -> Option<Self> {
        let mut list = bounded::read(bytes, LARGEST)?.into_dictionary()?;
        let objects = list.remove("$objects")?.into_array()?;
        let root = list.remove("$top")?.into_dictionary()?.remove("root")?;
        Some(Self { objects, root })
    }

    pub fn root(&self) -> Option<Item<'_>> {
        follow(&self.objects, &self.root)
    }
}

fn follow<'a>(objects: &'a [Value], mut value: &'a Value) -> Option<Item<'a>> {
    for _ in 0..DEEPEST {
        match value {
            Value::Uid(at) => value = objects.get(usize::try_from(at.get()).ok()?)?,
            Value::String(text) if text == "$null" => return None,
            value => return Some(Item { objects, value }),
        }
    }
    None
}

impl<'a> Item<'a> {
    fn object(self) -> Option<&'a Dictionary> {
        self.value.as_dictionary()
    }

    pub fn field(self, name: &str) -> Option<Self> {
        follow(self.objects, self.object()?.get(name)?)
    }

    pub fn text(self) -> Option<&'a str> {
        let mut item = self;
        for _ in 0..DEEPEST {
            if let Some(text) = item.value.as_string() {
                return Some(text);
            }
            // A changeable text, or one with styles.
            item = item.field("NS.string").or_else(|| item.field("NSString"))?;
        }
        None
    }

    pub fn bytes(self) -> Option<&'a [u8]> {
        self.value.as_data().or_else(|| {
            let inner = self.field("NS.data")?;
            inner.value.as_data()
        })
    }

    pub fn number(self) -> Option<i64> {
        self.value.as_signed_integer()
    }

    /// A phone gave some values as a number instead of a text.
    pub fn written_number(self) -> Option<String> {
        match self.value {
            Value::Integer(n) => Some(n.to_string()),
            Value::Real(n) if n.is_finite() => Some(n.to_string()),
            _ => None,
        }
    }

    /// A number that is a set of bits. The highest one makes it negative.
    pub fn bits(self) -> Option<u64> {
        let unsigned = self.value.as_unsigned_integer();
        unsigned.or_else(|| self.number().map(i64::cast_unsigned))
    }

    /// The members of a list. A missing one stays out.
    pub fn members(self) -> Option<impl Iterator<Item = Self>> {
        let members = self.object()?.get("NS.objects")?.as_array()?;
        Some(members.iter().filter_map(move |m| follow(self.objects, m)))
    }

    // Require the caller to consume even trailing keys. A broken reference
    // invalidates the entire table, including a match earlier in the list.
    pub fn visit(self, mut visit: impl FnMut(Self, Option<Self>) -> Option<()>) -> Option<()> {
        let object = self.object()?;
        let keys = object.get("NS.keys")?.as_array()?;
        let values = object.get("NS.objects")?.as_array()?;
        for (key, value) in keys.iter().zip(values) {
            visit(follow(self.objects, key)?, follow(self.objects, value))?;
        }
        Some(())
    }

    /// A list with at most `most` members, all of which must be present.
    pub fn members_up_to(self, most: usize) -> Option<Vec<Self>> {
        let members = self.object()?.get("NS.objects")?.as_array()?;
        if !self.is_list() || members.len() > most {
            return None;
        }
        members.iter().map(|m| follow(self.objects, m)).collect()
    }

    /// The outer `None` means invalid or too large, the inner one means no keys.
    pub fn entries_up_to(self, most: usize) -> Option<Option<Vec<Entry<'a>>>> {
        let Some(keys) = self.object().and_then(|object| object.get("NS.keys")) else {
            return Some(None);
        };
        let many = keys.as_array()?.len();
        if many > most || many != self.object()?.get("NS.objects")?.as_array()?.len() {
            return None;
        }
        let mut entries = Vec::with_capacity(many);
        self.visit(|k, v| {
            entries.push((k, v));
            Some(())
        })?;
        Some(Some(entries))
    }

    /// A list has members and no keys.
    pub fn is_list(self) -> bool {
        let object = self.object();
        object.is_some_and(|o| o.contains_key("NS.objects") && !o.contains_key("NS.keys"))
    }

    pub fn number_or_flag(self) -> Option<Value> {
        let is_plain = matches!(
            self.value,
            Value::Integer(_) | Value::Real(_) | Value::Boolean(_)
        );
        is_plain.then(|| self.value.clone())
    }

    /// What it is, without what it says, which may be private.
    pub fn is_flag(self) -> bool {
        matches!(self.value, Value::Boolean(_))
    }

    /// The value for a key that is a text.
    pub fn entry(self, key: &str) -> Option<Self> {
        let mut found = None;
        self.visit(|k, v| {
            if found.is_none() && k.text() == Some(key) {
                found = Some(v);
            }
            Some(())
        })?;
        found.flatten()
    }

    pub fn shape(self) -> String {
        let class = self.field("$class").and_then(|c| c.field("$classname"));
        if let Some(class) = class.and_then(Self::text) {
            return class.into();
        }
        match self.value {
            Value::String(_) => "text",
            Value::Integer(_) => "number",
            Value::Data(_) => "bytes",
            Value::Dictionary(_) => "object",
            _ => "something else",
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_with_lists_far_inside_each_other_is_refused() {
        let archive = |depth| {
            let mut inner = Value::Boolean(true);
            for _ in 0..depth {
                inner = Value::Array(vec![inner]);
            }
            let top: Dictionary = [("root".to_owned(), Value::Boolean(true))]
                .into_iter()
                .collect();
            let list: Dictionary = [
                ("$objects".to_owned(), Value::Array(vec![inner])),
                ("$top".to_owned(), Value::Dictionary(top)),
            ]
            .into_iter()
            .collect();
            let mut bytes = Vec::new();
            plist::to_writer_binary(&mut bytes, &Value::Dictionary(list)).unwrap();
            Archive::open(&bytes).is_some()
        };
        assert!(archive(8));
        assert!(!archive(1000));
    }

    #[test]
    fn a_late_broken_key_invalidates_an_earlier_match() {
        let table = |keys: Vec<Value>| {
            Value::Dictionary(Dictionary::from_iter([
                ("NS.keys", Value::Array(keys)),
                ("NS.objects", Value::Array(vec![1.into(), 2.into()])),
            ]))
        };
        for key in [Value::Uid(plist::Uid::new(42)), "$null".into()] {
            let value = table(vec!["a".into(), key]);
            assert!(follow(&[], &value).unwrap().entry("a").is_none());
        }
        let value = table(vec!["a".into(), "a".into()]);
        assert_eq!(
            follow(&[], &value).unwrap().entry("a").unwrap().number(),
            Some(1)
        );
    }
}
