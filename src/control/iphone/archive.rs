//! Walks through an `NSKeyedArchiver` property list.
//!
//! The library turns such a list into plain values, but it loses number keys and
//! the insides of classes it does not know.

use std::io::Cursor;

use plist::{Dictionary, Value};

/// References and texts inside texts are followed this far, so a list that
/// points back at itself ends too.
const DEEPEST: usize = 8;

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

impl Archive {
    pub fn open(bytes: &[u8]) -> Option<Self> {
        let mut list = Value::from_reader(Cursor::new(bytes))
            .ok()?
            .into_dictionary()?;
        let objects = list.remove("$objects")?.into_array()?;
        let root = list.get("$top")?.as_dictionary()?.get("root")?.clone();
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

    fn field(self, name: &str) -> Option<Self> {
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

    pub fn number(self) -> Option<i64> {
        self.value.as_signed_integer()
    }

    /// Keys and values. A value is `None` when the phone sent nothing there.
    fn entries(self) -> Option<Vec<(Self, Option<Self>)>> {
        let object = self.object()?;
        let keys = object.get("NS.keys")?.as_array()?;
        let values = object.get("NS.objects")?.as_array()?;
        keys.iter()
            .zip(values)
            .map(|(k, v)| Some((follow(self.objects, k)?, follow(self.objects, v))))
            .collect()
    }

    /// The value for a key that is a text.
    pub fn entry(self, key: &str) -> Option<Self> {
        let mut entries = self.entries()?.into_iter();
        entries.find(|(k, _)| k.text() == Some(key))?.1
    }
}
