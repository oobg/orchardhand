//! Reads binary property lists from the iPhone with a limit on what comes out.
//!
//! The usual reader copies a value every time something points at it, before
//! anyone can look at the size. Here everything counts at the moment it is read.
//! The format is the one Apple describes in `CFBinaryPList.c`.

use std::time::{Duration, SystemTime};

use plist::{Dictionary, Uid, Value};

/// What every value counts for, however short it is. About what it takes in memory.
const VALUE: usize = 128;
const DEEPEST: usize = 64;
const TRAILER: usize = 32;

/// `None` when it is broken, too deep, or more than `most` bytes once it is read.
pub fn read(bytes: &[u8], most: usize) -> Option<Value> {
    let trailer = bytes.len().checked_sub(TRAILER)?;
    let (body, trailer) = bytes.split_at(trailer);
    let body = body.starts_with(b"bplist00").then_some(body)?;
    let whole = |at: usize| usize::try_from(number(&trailer[at..at + 8])?).ok();
    let mut list = List {
        body,
        offset: size(trailer[6])?,
        reference: size(trailer[7])?,
        objects: whole(8)?,
        table: whole(24)?,
        left: most,
    };
    list.object(whole(16)?, 0)
}

struct List<'a> {
    body: &'a [u8],
    /// Bytes of one entry in the table of offsets.
    offset: usize,
    /// Bytes of one reference to an object.
    reference: usize,
    objects: usize,
    table: usize,
    left: usize,
}

impl<'a> List<'a> {
    fn object(&mut self, object: usize, depth: usize) -> Option<Value> {
        if object >= self.objects || depth > DEEPEST {
            return None;
        }
        self.count(VALUE)?;
        let entry = self.table.checked_add(object.checked_mul(self.offset)?)?;
        let at = usize::try_from(number(self.bytes(entry, self.offset)?)?).ok()?;
        let marker = *self.body.get(at)?;
        let (kind, low) = (marker >> 4, usize::from(marker & 0xF));
        let at = at + 1;
        Some(match kind {
            0 => match low {
                8 => false.into(),
                9 => true.into(),
                _ => return None,
            },
            1 => integer(self.bytes(at, 1 << low.min(5))?)?,
            2 => Value::Real(real(self.bytes(at, 1 << low.min(5))?)?),
            3 => {
                let seconds = real(self.bytes(at, 8)?)?;
                Value::Date(date(seconds)?.into())
            }
            4 => {
                let (at, length) = self.length(at, low)?;
                self.count(length)?;
                Value::Data(self.bytes(at, length)?.to_vec())
            }
            5 => {
                let (at, length) = self.length(at, low)?;
                self.count(length)?;
                let text = std::str::from_utf8(self.bytes(at, length)?).ok()?;
                text.into()
            }
            6 => {
                let (at, length) = self.length(at, low)?;
                // The most that a unit can become in UTF-8.
                self.count(length.checked_mul(3)?)?;
                let units = self.bytes(at, length.checked_mul(2)?)?.as_chunks::<2>().0;
                let units = units.iter().map(|unit| u16::from_be_bytes(*unit));
                char::decode_utf16(units)
                    .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect::<String>()
                    .into()
            }
            8 => Value::Uid(Uid::new(number(self.bytes(at, low + 1)?)?)),
            0xA | 0xC => {
                let (at, length) = self.length(at, low)?;
                (length <= self.left / VALUE).then_some(())?;
                let mut items = Vec::with_capacity(length);
                for item in self.references(at, length)? {
                    items.push(self.object(item?, depth + 1)?);
                }
                Value::Array(items)
            }
            0xD => {
                let (at, length) = self.length(at, low)?;
                let keys = self.references(at, length)?;
                let after = at + length * self.reference;
                let values = self.references(after, length)?;
                let mut items = Dictionary::new();
                for (key, value) in keys.zip(values) {
                    let key = self.object(key?, depth + 1)?.into_string()?;
                    items.insert(key, self.object(value?, depth + 1)?);
                }
                Value::Dictionary(items)
            }
            _ => return None,
        })
    }

    fn count(&mut self, bytes: usize) -> Option<()> {
        self.left = self.left.checked_sub(bytes)?;
        Some(())
    }

    fn bytes(&self, at: usize, length: usize) -> Option<&'a [u8]> {
        self.body.get(at..at.checked_add(length)?)
    }

    /// Where the contents begin and how many there are. A long length is written
    /// as a number of its own.
    fn length(&self, at: usize, low: usize) -> Option<(usize, usize)> {
        if low < 15 {
            return Some((at, low));
        }
        let marker = *self.body.get(at)?;
        let size = 1 << (marker & 0xF).min(5);
        let length = number(self.bytes(at + 1, size)?)?;
        (marker >> 4 == 1).then_some(())?;
        Some((at + 1 + size, usize::try_from(length).ok()?))
    }

    fn references(
        &self,
        at: usize,
        length: usize,
    ) -> Option<impl Iterator<Item = Option<usize>> + use<'a>> {
        let bytes = self.bytes(at, length.checked_mul(self.reference)?)?;
        let items = bytes.chunks_exact(self.reference);
        Some(items.map(|item| usize::try_from(number(item)?).ok()))
    }
}

fn size(byte: u8) -> Option<usize> {
    (1..=8).contains(&byte).then_some(byte.into())
}

/// Up to 8 bytes, the most important first.
fn number(bytes: &[u8]) -> Option<u64> {
    let add = |sum: u64, byte: &u8| sum << 8 | u64::from(*byte);
    (bytes.len() <= 8).then(|| bytes.iter().fold(0, add))
}

/// Only numbers of 8 bytes have a sign, and only larger ones need 16.
fn integer(bytes: &[u8]) -> Option<Value> {
    Some(match bytes.len() {
        8 => Value::from(number(bytes)?.cast_signed()),
        16 if number(&bytes[..8])? == 0 => Value::from(number(&bytes[8..])?),
        ..8 => Value::from(number(bytes)?),
        _ => return None,
    })
}

fn real(bytes: &[u8]) -> Option<f64> {
    match bytes.len() {
        4 => Some(f32::from_be_bytes(bytes.try_into().ok()?).into()),
        8 => Some(f64::from_be_bytes(bytes.try_into().ok()?)),
        _ => None,
    }
}

/// `seconds` since the start of 2001.
fn date(seconds: f64) -> Option<SystemTime> {
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(978_307_200);
    let away = Duration::try_from_secs_f64(seconds.abs()).ok()?;
    if seconds < 0.0 {
        start.checked_sub(away)
    } else {
        start.checked_add(away)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    const MOST: usize = 1024 * 1024;

    fn written(value: &Value) -> Vec<u8> {
        let mut bytes = Vec::new();
        value.to_writer_binary(&mut bytes).unwrap();
        bytes
    }

    /// `objects` one after another, the first one on top.
    fn made(objects: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = b"bplist00".to_vec();
        let mut table = Vec::new();
        for object in objects {
            table.extend(u16::try_from(bytes.len()).unwrap().to_be_bytes());
            bytes.extend(object);
        }
        let start = bytes.len() as u64;
        bytes.extend(table);
        bytes.extend([0, 0, 0, 0, 0, 0, 2, 1]);
        for number in [objects.len() as u64, 0, start] {
            bytes.extend(number.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn reads_the_same_as_the_usual_reader() {
        let long = "x".repeat(70_000);
        let mut value = Dictionary::new();
        for (key, item) in [
            ("yes", Value::from(true)),
            ("no", false.into()),
            ("small", 7.into()),
            ("large", u64::MAX.into()),
            ("negative", (-3).into()),
            ("medium", 70_000.into()),
            ("real", 1.5.into()),
            ("text", "plain".into()),
            ("other text", "사과 🍎".into()),
            ("long", long.into()),
            ("data", Value::Data(vec![0, 255, 3])),
            ("uid", Value::Uid(Uid::new(300))),
            ("list", vec![Value::from(1); 20].into()),
            ("nothing", Vec::new().into()),
            ("date", Value::Date(date(-5.5).unwrap().into())),
        ] {
            value.insert(key.into(), item);
        }
        let bytes = written(&value.into());
        let usual: Value = plist::from_bytes(&bytes).unwrap();
        assert_eq!(read(&bytes, MOST), Some(usual));
    }

    #[test]
    fn stops_at_the_limits() {
        let text = written(&Value::from("x".repeat(1000)));
        assert!(read(&text, 1000 + VALUE).is_some());
        assert_eq!(read(&text, 999 + VALUE), None);
        let mut names = Dictionary::new();
        names.insert("k".repeat(1000), 1.into());
        let names = written(&names.into());
        assert!(read(&names, 1000 + 3 * VALUE).is_some());
        assert_eq!(read(&names, 999 + 3 * VALUE), None);
        let nested = |n| (0..n).fold(Value::from(1), |inner, _| vec![inner].into());
        assert!(read(&written(&nested(DEEPEST)), MOST).is_some());
        assert_eq!(read(&written(&nested(DEEPEST + 1)), MOST), None);
    }

    #[test]
    fn a_large_result_does_not_take_long() {
        let began = Instant::now();
        let mut objects: Vec<_> = (1..60).map(|next| vec![0xA2, next, next]).collect();
        objects.push(vec![0x09]);
        assert_eq!(read(&made(&objects), MOST), None);
        assert_eq!(read(&made(&[vec![0xA1, 0]]), MOST), None);
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn broken_input_is_refused() {
        let good = written(&vec![Value::from("abc"), 5.into(), "사과".into()].into());
        assert!(read(&good, MOST).is_some());
        for length in 0..good.len() {
            assert_eq!(read(&good[..length], MOST), None);
        }
        // Whatever a changed byte does, it never panics.
        for at in 0..good.len() {
            for byte in [0, 1, 0x0F, 0x7F, 0x80, 0xDF, 0xFF] {
                let mut bad = good.clone();
                bad[at] = byte;
                let _ = read(&bad, MOST);
            }
        }
        for object in [
            vec![0x5F],
            vec![0x5F, 0x13, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            vec![0xDF, 0x13, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            vec![0x15],
            vec![0x51, 0xFF],
            vec![0xD1, 1, 1],
        ] {
            assert_eq!(read(&made(&[object, vec![0x09]]), MOST), None);
        }
    }
}
