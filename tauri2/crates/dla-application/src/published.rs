//! What the launcher's small published files have in common: the start
//! programs, the cheat sheets and the places of add-ons (ADR 0095, 0073,
//! 0121). Each is one file with a list of entries, one line an entry, that
//! the launcher is built with and fetches again. Of the two files the later
//! revision of an entry counts.

use std::{collections::HashMap, sync::RwLock};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

pub trait PublishedEntry: Clone + PartialEq + Serialize + DeserializeOwned {
    const FORMAT: u32;
    /// The name of the list in the file.
    const LIST: &'static str;
    /// What a message calls two entries of one work.
    const TWO: &'static str;

    /// The work the entry is for; one entry a work.
    fn work(&self) -> &str;

    fn revision(&self) -> u32;

    fn check(&self) -> Result<(), String>;

    /// The entry of a fetched file, as far as this launcher can use it. A
    /// newer launcher's file may hold what this one does not know.
    fn usable(value: Value) -> Option<Self> {
        let entry = serde_json::from_value::<Self>(value).ok()?;
        entry.check().is_ok().then_some(entry)
    }
}

/// The published file for `entries`: one line a work, in the order of the
/// work codes, so a change to one work changes one line.
pub fn publish<T: PublishedEntry>(entries: &[T]) -> Result<String, String> {
    let mut by_work = entries.iter().collect::<Vec<_>>();
    by_work.sort_by(|a, b| a.work().cmp(b.work()));
    if let Some(pair) = by_work
        .windows(2)
        .find(|pair| pair[0].work() == pair[1].work())
    {
        return Err(two(pair[0]));
    }
    let mut lines = Vec::new();
    for entry in by_work {
        checked(entry)?;
        lines.push(serde_json::to_string(entry).map_err(|error| error.to_string())?);
    }
    let list = match lines.is_empty() {
        true => String::new(),
        false => format!("\n{}\n", lines.join(",\n")),
    };
    Ok(format!(
        "{{\"format\":{},\"{}\":[{list}]}}\n",
        T::FORMAT,
        T::LIST
    ))
}

/// Every entry of a published file, each read exactly. For the file the
/// launcher is built with and for the tool that writes it.
pub fn read_exact<T: PublishedEntry>(published: &str) -> Result<Vec<T>, String> {
    let mut entries = Vec::<T>::new();
    for value in parts::<T>(published)? {
        let entry = serde_json::from_value::<T>(value).map_err(|error| error.to_string())?;
        checked(&entry)?;
        if entries.iter().any(|other| other.work() == entry.work()) {
            return Err(two(&entry));
        }
        entries.push(entry);
    }
    Ok(entries)
}

/// The entries of a fetched file this launcher can use, by work. One it
/// cannot use is left out, and the others are kept.
fn read_usable<T: PublishedEntry>(published: &str) -> Result<HashMap<String, T>, String> {
    let mut entries = HashMap::<String, T>::new();
    for entry in parts::<T>(published)?.into_iter().filter_map(T::usable) {
        let newest = entries
            .get(entry.work())
            .is_none_or(|other| other.revision() < entry.revision());
        if newest {
            entries.insert(entry.work().to_owned(), entry);
        }
    }
    Ok(entries)
}

fn parts<T: PublishedEntry>(published: &str) -> Result<Vec<Value>, String> {
    let mut published = serde_json::from_str::<serde_json::Map<String, Value>>(published)
        .map_err(|error| error.to_string())?;
    match published.get("format").and_then(Value::as_u64) {
        Some(format) if format == u64::from(T::FORMAT) => {}
        Some(format) => return Err(format!("format {format} is not known")),
        None => return Err("the file states no format".to_owned()),
    }
    match published.remove(T::LIST) {
        Some(Value::Array(entries)) => Ok(entries),
        _ => Err(format!("the file has no list {:?}", T::LIST)),
    }
}

fn checked<T: PublishedEntry>(entry: &T) -> Result<(), String> {
    entry
        .check()
        .map_err(|problem| format!("{}: {problem}", entry.work()))
}

fn two<T: PublishedEntry>(entry: &T) -> String {
    format!("{} has two {}", entry.work(), T::TWO)
}

/// What a look at a published file brought.
pub(crate) struct Look {
    /// The entries of the file this launcher can use.
    pub entries: usize,
    /// The works whose entry is now other than before the look.
    pub changed: Vec<String>,
}

/// The entries the launcher was built with and those it fetched last.
pub(crate) struct Newest<T> {
    built_in: HashMap<String, T>,
    fetched: RwLock<HashMap<String, T>>,
}

impl<T: PublishedEntry> Newest<T> {
    /// `kept` is the launcher's copy of the file it last fetched. A copy
    /// that cannot be read is as good as none: the next look at the
    /// published file replaces it.
    pub fn new(built_in: &str, kept: Option<String>) -> Result<Self, String> {
        Ok(Self {
            built_in: read_exact::<T>(built_in)?
                .into_iter()
                .map(|entry| (entry.work().to_owned(), entry))
                .collect(),
            fetched: RwLock::new(
                kept.and_then(|published| read_usable(&published).ok())
                    .unwrap_or_default(),
            ),
        })
    }

    /// Takes a fetched file, once `keep` has written it for the next start.
    pub fn take<E>(
        &self,
        published: &str,
        unusable: impl FnOnce(String) -> E,
        keep: impl FnOnce(&str) -> Result<(), E>,
    ) -> Result<Look, E> {
        let entries = read_usable::<T>(published).map_err(unusable)?;
        let mut changed = {
            let fetched = self.fetched.read().expect("published entries lock");
            entries
                .keys()
                .chain(fetched.keys())
                .filter(|work| {
                    self.newest(work, entries.get(*work)) != self.newest(work, fetched.get(*work))
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        changed.sort();
        changed.dedup();
        keep(published)?;
        let look = Look {
            entries: entries.len(),
            changed,
        };
        *self.fetched.write().expect("published entries lock") = entries;
        Ok(look)
    }

    pub fn entry(&self, work: &str) -> Option<T> {
        let fetched = self.fetched.read().expect("published entries lock");
        self.newest(work, fetched.get(work)).cloned()
    }

    /// Of the entry built in and a fetched one, the later revision; the
    /// built-in one when they are the same.
    fn newest<'a>(&'a self, work: &str, fetched: Option<&'a T>) -> Option<&'a T> {
        match (self.built_in.get(work), fetched) {
            (Some(built_in), Some(fetched)) if fetched.revision() > built_in.revision() => {
                Some(fetched)
            }
            (Some(built_in), _) => Some(built_in),
            (None, fetched) => fetched,
        }
    }
}
