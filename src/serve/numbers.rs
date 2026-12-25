//! A short number for every agent, for the owner to say which one to disconnect. An ID is
//! long to hear and to type.
//!
//! A number stays with its agent and is never given to another one, also not after that
//! agent is gone. They are in a file of their own, because older versions refuse a state
//! with something in it that they do not know.

use std::{collections::BTreeMap, fs, io};

use serde::{Deserialize, Serialize};

use super::state::Store;
use crate::phone::{Error, Result};

const FILE: &str = "numbers.json";

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Numbers {
    /// The highest one that was ever given.
    last: u64,
    /// By the ID of the connection.
    agents: BTreeMap<String, u64>,
}

impl Numbers {
    fn of(data: io::Result<Vec<u8>>) -> io::Result<Self> {
        match data {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            data => Ok(serde_json::from_slice(&data?)?),
        }
    }

    /// Those without a number get the next ones, oldest first. `all` has the IDs of every
    /// connection, and when each was made.
    fn give(&mut self, mut all: Vec<(u64, &String)>) {
        all.sort();
        self.agents
            .retain(|id, _| all.iter().any(|(_, known)| *known == id));
        for (_, id) in all {
            if !self.agents.contains_key(id) {
                self.last += 1;
                self.agents.insert(id.clone(), self.last);
            }
        }
    }
}

fn broken(store: &Store, why: &dyn std::fmt::Display) -> Error {
    let file = store.dir().join(FILE);
    Error::Invalid(format!(
        "cannot use the short numbers of agents in {}: {why}. Use the ID",
        file.display()
    ))
}

/// The number of every agent that is connected, by its ID. New ones get theirs now.
pub fn all(store: &Store) -> Result<BTreeMap<String, u64>> {
    let give = |lock: &fs::File| {
        let state = store.load_locked(lock)?;
        let before = Numbers::of(store.whole_locked(lock, FILE)).map_err(|e| broken(store, &e))?;
        let mut numbers = before.clone();
        numbers.give(
            state
                .all_connections()
                .map(|(id, c)| (c.created, id))
                .collect(),
        );
        if numbers != before {
            serde_json::to_vec(&numbers)
                .map_err(io::Error::from)
                .and_then(|data| store.replace(FILE, &data))
                .map_err(|e| broken(store, &e))?;
        }
        Ok(numbers.agents)
    };
    let mut known = known(store)?;
    let state = store.read()?;
    known.retain(|id, _| state.all_connections().any(|(there, _)| there == id));
    // Mostly nobody is new, and then nobody has to wait for the lock.
    if state
        .all_connections()
        .all(|(id, _)| known.contains_key(id))
    {
        return Ok(known);
    }
    give(&store.lock(true)?)
}

/// The numbers that were given so far.
pub fn known(store: &Store) -> Result<BTreeMap<String, u64>> {
    let numbers = Numbers::of(store.whole(FILE)).map_err(|e| broken(store, &e))?;
    Ok(numbers.agents)
}

/// The ID of the connection that the owner means with a number or an ID.
pub fn find(store: &Store, which: &str) -> Result<Option<String>> {
    let state = store.read()?;
    let is_there = |id: &str| state.all_connections().any(|(known, _)| known == id);
    if is_there(which) {
        return Ok(Some(which.to_owned()));
    }
    // An ID can also have only digits, but it has more than any number.
    let is_number = which.bytes().all(|b| b.is_ascii_digit());
    let Some(number) = which.parse::<u64>().ok().filter(|_| is_number) else {
        return Ok(None);
    };
    let known = known(store)?;
    let mut all = known.into_iter();
    let id = all.find_map(|(id, of)| (of == number).then_some(id));
    Ok(id.filter(|id| is_there(id)))
}

#[cfg(test)]
mod tests {
    use super::{
        super::state::{Rights, temporary},
        *,
    };

    fn connect(store: &Store, name: &str) -> String {
        let (now, at) = (store.now(), "https://here/mcp".to_owned());
        let connect = |s: &mut super::super::state::State| {
            s.connect(now, name.into(), "app".into(), Rights::ALL, at)
        };
        store.update(connect).unwrap().0
    }

    #[test]
    fn a_number_never_goes_to_another_agent() {
        let store = temporary();
        let first = connect(&store, "One");
        // Nobody has seen a number yet, so none means anything.
        assert_eq!(find(&store, "1").unwrap(), None);
        store.wait(1);
        let second = connect(&store, "Two");
        let numbers = all(&store).unwrap();
        assert_eq!((numbers[&first], numbers[&second]), (1, 2));
        assert_eq!(find(&store, "2").unwrap().as_ref(), Some(&second));
        assert_eq!(find(&store, &second).unwrap().as_ref(), Some(&second));

        // The last one goes, and its number with it.
        assert!(store.update(|s| s.disconnect(&second)).unwrap());
        assert_eq!(find(&store, "2").unwrap(), None);
        let third = connect(&store, "Two");
        assert_eq!(find(&store, "2").unwrap(), None);
        let numbers = all(&store).unwrap();
        assert_eq!((numbers[&first], numbers[&third]), (1, 3));
        assert_eq!(numbers.len(), 2);

        // Also when everyone goes.
        store.update(|s| s.disconnect_all()).unwrap();
        assert!(all(&store).unwrap().is_empty());
        let fourth = connect(&store, "One");
        assert_eq!(all(&store).unwrap()[&fourth], 4);
        for wrong in ["", "1", "3", "+4", " 4", "4x", "99999999999999999999999"] {
            assert_eq!(find(&store, wrong).unwrap(), None, "{wrong:?}");
        }
    }

    #[test]
    fn an_agent_of_another_iphone_keeps_its_number() {
        let store = temporary();
        store.update(|s| s.serves("one")).unwrap();
        let first = connect(&store, "One");
        assert_eq!(all(&store).unwrap()[&first], 1);
        store.update(|s| s.serves("two")).unwrap();
        let second = connect(&store, "Two");
        let numbers = all(&store).unwrap();
        assert_eq!((numbers[&first], numbers[&second]), (1, 2));
        assert_eq!(find(&store, "1").unwrap(), Some(first));
    }

    #[test]
    fn a_damaged_file_gives_no_numbers_but_the_id_works() {
        let store = temporary();
        let id = connect(&store, "One");
        fs::write(store.dir().join(FILE), "{").unwrap();
        assert!(all(&store).unwrap_err().to_string().contains("Use the ID"));
        assert!(find(&store, "1").is_err());
        assert_eq!(find(&store, &id).unwrap(), Some(id));
        assert_eq!(fs::read(store.dir().join(FILE)).unwrap(), b"{");
    }
}
