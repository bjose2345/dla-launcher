//! Names the search window suggests while a player types: voice actors,
//! sites, tags and circles, each with the number of works it has in the
//! catalog. The index holds them, built in the same pass as the works
//! (ADR 0099, ADR 0103).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::CatalogSearchDocument;
use super::latin::{NameKeys, fold_latin, typed_prefixes, typed_spellings};

/// Listed in the order the search window shows them.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchSuggestionKind {
    VoiceActor,
    Site,
    Tag,
    Circle,
}

/// One name as an index generation stores it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSuggestionRecord {
    pub kind: SearchSuggestionKind,
    /// The value a filter of this kind takes.
    pub key: String,
    pub label: String,
    pub label_english: String,
    /// Works in the whole catalog with this name.
    pub count: usize,
    /// Latin keys that spell the whole name, which the name is also found
    /// under; never shown (ADR 0098).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub whole_keys: Vec<String>,
    /// Latin keys that spell one part of the name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub part_keys: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchSuggestionRequest {
    pub text: String,
    /// Suggestions of each kind, at most.
    pub limit: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSuggestion {
    pub kind: SearchSuggestionKind,
    pub key: String,
    pub label: String,
    pub label_english: String,
    pub count: usize,
}

/// How closely a name meets the typed text; the closer sorts first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Closeness {
    Exact,
    Prefix,
    Contains,
}

/// Every name of one index generation, folded once for matching.
#[derive(Debug, Default)]
pub struct SearchSuggestions {
    names: Vec<FoldedName>,
    /// Each Latin key with the place of its name, in key order.
    keys: Vec<LatinKey>,
}

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
struct LatinKey {
    key: String,
    place: usize,
    /// Spells the whole name rather than one part.
    whole: bool,
}

#[derive(Debug)]
struct FoldedName {
    record: SearchSuggestionRecord,
    label: String,
    label_english: String,
}

impl SearchSuggestions {
    pub fn new(records: Vec<SearchSuggestionRecord>) -> Self {
        let mut keys = Vec::new();
        let names = records
            .into_iter()
            .enumerate()
            .map(|(place, record)| {
                let whole = record.whole_keys.iter().map(|key| (key, true));
                let parts = record.part_keys.iter().map(|key| (key, false));
                keys.extend(whole.chain(parts).map(|(key, whole)| LatinKey {
                    key: key.clone(),
                    place,
                    whole,
                }));
                FoldedName {
                    label: fold_name(&record.label),
                    label_english: fold_name(&record.label_english),
                    record,
                }
            })
            .collect();
        keys.sort_unstable();
        Self { names, keys }
    }

    /// The names that meet the typed text, at most `limit` of each kind:
    /// voice actors, then sites, then tags, then circles; inside a kind exact
    /// matches, then names that start with the text, then names that hold
    /// every typed word, each by work count. A site follows the website's
    /// rule instead (`site_closeness`).
    ///
    /// A name meets the text through its own or its English name, case,
    /// width and kana script aside. Voice actors and circles named in kana
    /// also meet it through their Latin keys, the last typed word as the
    /// beginning of one, so a name is found while it is still being typed.
    /// Only a key of the whole name makes an exact match: a key of one part
    /// is often one of many guessed readings, so it ranks with the names the
    /// text begins, by work count.
    pub fn find(&self, text: &str, limit: usize) -> Vec<SearchSuggestion> {
        let typed = fold_name(text);
        if typed.is_empty() || limit == 0 {
            return Vec::new();
        }
        let words = typed.split(' ').collect::<Vec<_>>();
        let mut closeness = self
            .names
            .iter()
            .map(|name| match name.record.kind {
                SearchSuggestionKind::Site => site_closeness(name, &typed),
                _ => name_closeness(name, &typed, &words),
            })
            .collect::<Vec<_>>();
        if let Some(spellings) = typed_spellings(text) {
            self.latin_closeness(&spellings, &mut closeness);
        }

        let mut found = closeness
            .into_iter()
            .enumerate()
            .filter_map(|(place, closeness)| {
                closeness.map(|closeness| (&self.names[place], closeness))
            })
            .collect::<Vec<_>>();
        found.sort_by(|(left, left_closeness), (right, right_closeness)| {
            left.record
                .kind
                .cmp(&right.record.kind)
                .then(left_closeness.cmp(right_closeness))
                .then(right.record.count.cmp(&left.record.count))
                .then_with(|| left.label.cmp(&right.label))
                .then_with(|| left.record.key.cmp(&right.record.key))
        });
        let mut shown = HashMap::<SearchSuggestionKind, usize>::new();
        found
            .into_iter()
            .filter(|(name, _)| {
                let count = shown.entry(name.record.kind).or_default();
                *count += 1;
                *count <= limit
            })
            .map(|(name, _)| SearchSuggestion {
                kind: name.record.kind,
                key: name.record.key.clone(),
                label: name.record.label.clone(),
                label_english: name.record.label_english.clone(),
                count: name.record.count,
            })
            .collect()
    }

    /// The words joined are exact when they are a key of the whole name and
    /// a start when they begin any key; several words also meet a name when
    /// each earlier word is one of its keys and the last begins one.
    fn latin_closeness(&self, spellings: &[String], closeness: &mut [Option<Closeness>]) {
        let mut raise = |place: usize, to: Closeness| {
            let current = &mut closeness[place];
            if current.is_none_or(|current| to < current) {
                *current = Some(to);
            }
        };
        let whole = spellings.concat();
        for key in self.with_key(&fold_latin(&whole)) {
            if key.whole {
                raise(key.place, Closeness::Exact);
            }
        }
        for prefix in typed_prefixes(&whole) {
            for key in self.with_key_prefix(&prefix) {
                raise(key.place, Closeness::Prefix);
            }
        }
        let [earlier @ .., last] = spellings else {
            return;
        };
        if earlier.is_empty() {
            return;
        }
        let mut meeting = typed_prefixes(last)
            .iter()
            .flat_map(|prefix| self.with_key_prefix(prefix))
            .map(|key| key.place)
            .collect::<HashSet<_>>();
        for word in earlier {
            let with_word = self
                .with_key(&fold_latin(word))
                .map(|key| key.place)
                .collect::<HashSet<_>>();
            meeting.retain(|place| with_word.contains(place));
        }
        for place in meeting {
            raise(place, Closeness::Contains);
        }
    }

    fn with_key<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a LatinKey> + 'a {
        let start = self
            .keys
            .partition_point(|stored| stored.key.as_str() < key);
        self.keys[start..]
            .iter()
            .take_while(move |stored| !key.is_empty() && stored.key == key)
    }

    fn with_key_prefix<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a LatinKey> + 'a {
        let start = self
            .keys
            .partition_point(|stored| stored.key.as_str() < prefix);
        self.keys[start..]
            .iter()
            .take_while(move |stored| !prefix.is_empty() && stored.key.starts_with(prefix))
    }
}

fn name_closeness(name: &FoldedName, typed: &str, words: &[&str]) -> Option<Closeness> {
    let labels = [name.label.as_str(), name.label_english.as_str()];
    if labels.contains(&typed) {
        Some(Closeness::Exact)
    } else if labels.iter().any(|label| label.starts_with(typed)) {
        Some(Closeness::Prefix)
    } else if words
        .iter()
        .all(|word| labels.iter().any(|label| label.contains(word)))
    {
        Some(Closeness::Contains)
    } else {
        None
    }
}

/// A site meets the text as on the DLA website: its name holds the whole
/// typed text, and AIx also begins with it as "AI x" or "AI adult". The site
/// codes the website matches too are the names in lower case.
fn site_closeness(name: &FoldedName, typed: &str) -> Option<Closeness> {
    let aliases: &[&str] = if name.label == "aix" {
        &["ai x", "ai adult"]
    } else {
        &[]
    };
    if name.label == typed {
        Some(Closeness::Exact)
    } else if name.label.starts_with(typed) || aliases.iter().any(|alias| alias.starts_with(typed))
    {
        Some(Closeness::Prefix)
    } else if name.label.contains(typed) {
        Some(Closeness::Contains)
    } else {
        None
    }
}

/// A name or typed text folded for matching: lower case, full-width letters
/// and digits as ASCII, katakana as hiragana, and each run of spaces as one.
/// Every character folds to one, so the search window can mark the typed
/// words in a name by the same rule.
fn fold_name(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = !folded.is_empty();
            continue;
        }
        if space {
            folded.push(' ');
            space = false;
        }
        let c = match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        };
        folded.push(c.to_lowercase().next().unwrap_or(c));
    }
    folded
}

/// Counts the works of each name while a rebuild reads the catalog: one per
/// work, however often the work lists a name. Names that differ only in case
/// or surrounding spaces are one name, as a filter treats them.
#[derive(Debug, Default)]
pub(super) struct SuggestionCounter {
    names: HashMap<(SearchSuggestionKind, String), Counted>,
}

#[derive(Debug)]
struct Counted {
    key: String,
    label_english: String,
    count: usize,
}

impl SuggestionCounter {
    pub(super) fn add(&mut self, document: &CatalogSearchDocument) {
        let voice_actors = document.voice_actors.iter().map(|name| {
            (
                SearchSuggestionKind::VoiceActor,
                name.as_str(),
                name.as_str(),
            )
        });
        let tags = document.tags.iter().map(|tag| {
            (
                SearchSuggestionKind::Tag,
                tag.name.as_str(),
                tag.name_english.as_str(),
            )
        });
        let circles = document.circles.iter().map(|circle| {
            (
                SearchSuggestionKind::Circle,
                circle.name.as_str(),
                circle.name_english.as_str(),
            )
        });
        let site = (SearchSuggestionKind::Site, document.site.as_str(), "");
        let mut counted = HashSet::new();
        for (kind, name, english) in voice_actors
            .chain(std::iter::once(site))
            .chain(tags)
            .chain(circles)
        {
            let key = name.trim();
            if key.is_empty() {
                continue;
            }
            let grouped = (kind, key.to_lowercase());
            if !counted.insert(grouped.clone()) {
                continue;
            }
            let entry = self.names.entry(grouped).or_insert_with(|| Counted {
                key: key.to_owned(),
                label_english: String::new(),
                count: 0,
            });
            entry.count += 1;
            if entry.label_english.is_empty() {
                english.trim().clone_into(&mut entry.label_english);
            }
        }
    }

    /// The counted names in kind and key order, each with the Latin keys
    /// `latin_keys` gives it.
    pub(super) fn records(
        &self,
        mut latin_keys: impl FnMut(SearchSuggestionKind, &str) -> NameKeys,
    ) -> Vec<SearchSuggestionRecord> {
        let mut records = self
            .names
            .iter()
            .map(|(&(kind, _), counted)| {
                let keys = latin_keys(kind, &counted.key);
                SearchSuggestionRecord {
                    kind,
                    key: counted.key.clone(),
                    label: counted.key.clone(),
                    label_english: counted.label_english.clone(),
                    count: counted.count,
                    whole_keys: keys.whole().cloned().collect(),
                    part_keys: keys.parts().to_vec(),
                }
            })
            .collect::<Vec<_>>();
        records.sort_by(|left, right| (left.kind, &left.key).cmp(&(right.kind, &right.key)));
        records
    }
}

#[cfg(test)]
mod tests {
    use dla_domain::NamedReference;

    use super::super::latin::name_keys;
    use super::*;

    fn record(
        kind: SearchSuggestionKind,
        label: &str,
        label_english: &str,
        count: usize,
        whole_keys: &[&str],
        part_keys: &[&str],
    ) -> SearchSuggestionRecord {
        let owned = |keys: &[&str]| keys.iter().map(|&key| key.to_owned()).collect();
        SearchSuggestionRecord {
            kind,
            key: label.to_owned(),
            label: label.to_owned(),
            label_english: label_english.to_owned(),
            count,
            whole_keys: owned(whole_keys),
            part_keys: owned(part_keys),
        }
    }

    fn suggestions() -> SearchSuggestions {
        use SearchSuggestionKind::{Circle, Tag, VoiceActor};
        SearchSuggestions::new(vec![
            record(
                VoiceActor,
                "星野さき",
                "星野さき",
                26,
                &["hosinosaki", "sakihosino"],
                &["hosino", "saki"],
            ),
            record(
                VoiceActor,
                "星野るり",
                "星野るり",
                4,
                &["hosinoruri", "rurihosino"],
                &["hosino", "ruri"],
            ),
            record(
                VoiceActor,
                "星宮ゆず",
                "星宮ゆず",
                40,
                &["hosimiyayuzu", "yuzuhosimiya"],
                &["hosimiya", "yuzu"],
            ),
            record(VoiceActor, "ほしのや", "ほしのや", 1, &["hosinoya"], &[]),
            record(VoiceActor, "モモ", "モモ", 3, &["momo"], &[]),
            record(Tag, "ファンタジー", "Fantasy", 900, &[], &[]),
            record(Tag, "ダークファンタジー", "Dark Fantasy", 120, &[], &[]),
            record(Tag, "Fantasy", "", 5, &[], &[]),
            record(Circle, "FANTASY KILN", "", 6, &[], &[]),
            record(Circle, "PuniPuniFantasy", "", 5, &[], &[]),
            record(Circle, "Velvet Fantasy Lanterns", "", 5, &[], &[]),
            record(Circle, "FantasyMoss", "", 1, &[], &[]),
            record(Circle, "ほしのや", "", 2, &["hosinoya"], &[]),
            record(Circle, "GOOD COMPASS", "", 9, &[], &[]),
        ])
    }

    fn labels(found: &[SearchSuggestion], kind: SearchSuggestionKind) -> Vec<&str> {
        found
            .iter()
            .filter(|suggestion| suggestion.kind == kind)
            .map(|suggestion| suggestion.label.as_str())
            .collect()
    }

    #[test]
    fn kinds_come_in_order_and_names_by_closeness_then_work_count() {
        let found = suggestions().find("fantasy", 8);

        let kinds = found
            .iter()
            .map(|suggestion| suggestion.kind)
            .collect::<Vec<_>>();
        let mut ordered = kinds.clone();
        ordered.sort();
        assert_eq!(kinds, ordered);
        assert_eq!(
            labels(&found, SearchSuggestionKind::Tag),
            ["ファンタジー", "Fantasy", "ダークファンタジー"],
            "exact names first, by work count, then names that hold the word"
        );
        assert_eq!(
            labels(&found, SearchSuggestionKind::Circle),
            [
                "FANTASY KILN",
                "FantasyMoss",
                "PuniPuniFantasy",
                "Velvet Fantasy Lanterns"
            ]
        );
        assert!(labels(&found, SearchSuggestionKind::VoiceActor).is_empty());
        assert_eq!(found[0].label_english, "Fantasy");
        assert_eq!(found[0].count, 900);
    }

    #[test]
    fn every_typed_word_must_meet_the_name() {
        let found = suggestions().find("fantasy  lante", 8);
        assert_eq!(
            labels(&found, SearchSuggestionKind::Circle),
            ["Velvet Fantasy Lanterns"]
        );
        assert!(suggestions().find("fantasy nothing", 8).is_empty());
        assert_eq!(
            labels(
                &suggestions().find("ＧＯＯＤ　ｃｏｍｐ", 8),
                SearchSuggestionKind::Circle
            ),
            ["GOOD COMPASS"]
        );
    }

    #[test]
    fn kana_scripts_meet_each_other() {
        assert_eq!(
            labels(
                &suggestions().find("ふぁんたじー", 8),
                SearchSuggestionKind::Tag
            ),
            ["ファンタジー", "ダークファンタジー"]
        );
        assert_eq!(
            labels(
                &suggestions().find("もも", 8),
                SearchSuggestionKind::VoiceActor
            ),
            ["モモ"]
        );
    }

    #[test]
    fn a_voice_actor_is_found_by_latin_keys_while_the_name_is_typed() {
        for typed in ["hoshino", "Hoshino", "ほしの", "hoshin"] {
            let found = suggestions().find(typed, 8);
            let voice_actors = labels(&found, SearchSuggestionKind::VoiceActor);
            assert_eq!(
                voice_actors.first(),
                Some(&"星野さき"),
                "{typed}: {voice_actors:?}"
            );
            assert!(voice_actors.contains(&"星野るり"), "{typed}");
        }
        let exact = suggestions().find("hoshino", 8);
        assert!(
            !labels(&exact, SearchSuggestionKind::VoiceActor).contains(&"星宮ゆず"),
            "hoshino is no beginning of hoshimiya"
        );
        let typing = suggestions().find("hosh", 8);
        assert_eq!(
            labels(&typing, SearchSuggestionKind::VoiceActor),
            ["星宮ゆず", "星野さき", "星野るり", "ほしのや"],
            "every name that hosh begins, by work count"
        );
        for typed in ["hoshino s", "hoshino sa", "saki hoshino", "hoshinosaki"] {
            assert_eq!(
                labels(
                    &suggestions().find(typed, 8),
                    SearchSuggestionKind::VoiceActor
                ),
                ["星野さき"],
                "{typed}"
            );
        }
        assert!(suggestions().find("hoshino x", 8).is_empty());
    }

    #[test]
    fn only_a_key_of_the_whole_name_is_an_exact_match() {
        use SearchSuggestionKind::VoiceActor;
        let suggestions = SearchSuggestions::new(vec![
            record(
                VoiceActor,
                "桃園みく",
                "桃園みく",
                7,
                &["momozonomiku", "mikumomozono"],
                &["momo", "momozono", "miku"],
            ),
            record(
                VoiceActor,
                "桃井れな",
                "桃井れな",
                123,
                &["momoirena", "renamomoi"],
                &["momoi", "rena"],
            ),
            record(VoiceActor, "モモ", "モモ", 1, &["momo"], &[]),
            record(VoiceActor, "百瀬", "百瀬", 2, &["momose"], &[]),
        ]);
        let voice_actors = |typed: &str| {
            suggestions
                .find(typed, 8)
                .into_iter()
                .map(|suggestion| suggestion.label)
                .collect::<Vec<_>>()
        };

        assert_eq!(
            voice_actors("momo"),
            ["モモ", "桃井れな", "桃園みく", "百瀬"],
            "the one-part name exactly, then every other by work count, a part key too"
        );
        for typed in ["momozono miku", "miku momozono", "momozonomiku"] {
            assert_eq!(voice_actors(typed)[0], "桃園みく", "{typed}");
        }
        assert_eq!(voice_actors("momose"), ["百瀬"]);
    }

    #[test]
    fn a_circle_named_in_kana_is_found_by_latin_letters() {
        let found = suggestions().find("hoshinoya", 8);
        assert_eq!(labels(&found, SearchSuggestionKind::Circle), ["ほしのや"]);
        assert_eq!(
            labels(&found, SearchSuggestionKind::VoiceActor),
            ["ほしのや"]
        );
    }

    #[test]
    fn each_kind_is_limited_and_a_kind_without_matches_is_absent() {
        let found = suggestions().find("fantasy", 2);
        assert_eq!(labels(&found, SearchSuggestionKind::Tag).len(), 2);
        assert_eq!(labels(&found, SearchSuggestionKind::Circle).len(), 2);
        assert!(suggestions().find("星野", 0).is_empty());
        assert!(suggestions().find("   ", 8).is_empty());
        let found = suggestions().find("星野", 8);
        assert_eq!(
            labels(&found, SearchSuggestionKind::VoiceActor),
            ["星野さき", "星野るり"]
        );
        assert!(labels(&found, SearchSuggestionKind::Tag).is_empty());
    }

    fn document(
        voice_actors: &[&str],
        tags: &[(&str, &str)],
        circles: &[(&str, &str)],
    ) -> CatalogSearchDocument {
        let named = |names: &[(&str, &str)]| {
            names
                .iter()
                .map(|&(name, name_english)| NamedReference {
                    name: name.to_owned(),
                    name_english: name_english.to_owned(),
                })
                .collect()
        };
        CatalogSearchDocument {
            work_code: String::new(),
            source_code: String::new(),
            title: String::new(),
            title_english: String::new(),
            added_date: String::new(),
            release_date: String::new(),
            updated_date: String::new(),
            age_rating: String::new(),
            circles: named(circles),
            categories: Vec::new(),
            tags: named(tags),
            file_formats: Vec::new(),
            supported_languages: Vec::new(),
            miscellanies: Vec::new(),
            voice_actors: voice_actors.iter().map(|&name| name.to_owned()).collect(),
            voice_actor_keys: Vec::new(),
            synthetic: false,
            favorites: None,
            drm: None,
            site: String::new(),
            drms: Vec::new(),
        }
    }

    #[test]
    fn a_counter_counts_each_name_once_per_work() {
        let mut counter = SuggestionCounter::default();
        let mut first = document(
            &["モモ", "智代", "モモ"],
            &[("ファンタジー", ""), ("ファンタジー", "Fantasy")],
            &[("GOOD COMPASS", "")],
        );
        first.site = "AIx".to_owned();
        counter.add(&first);
        let mut second = document(
            &["モモ", " "],
            &[("ファンタジー", "Fantasy")],
            &[("Good Compass ", "")],
        );
        second.site = " AIx".to_owned();
        counter.add(&second);
        counter.add(&document(&[], &[], &[]));

        let records = counter.records(|kind, name| match (kind, name) {
            (SearchSuggestionKind::VoiceActor, "モモ") => name_keys(name, None),
            _ => NameKeys::default(),
        });

        let summary = records
            .iter()
            .map(|record| {
                (
                    record.kind,
                    record.key.as_str(),
                    record.label_english.as_str(),
                    record.count,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            [
                (SearchSuggestionKind::VoiceActor, "モモ", "モモ", 2),
                (SearchSuggestionKind::VoiceActor, "智代", "智代", 1),
                (SearchSuggestionKind::Site, "AIx", "", 2),
                (SearchSuggestionKind::Tag, "ファンタジー", "Fantasy", 2),
                (SearchSuggestionKind::Circle, "GOOD COMPASS", "", 2),
            ]
        );
        assert_eq!(records[0].whole_keys, ["momo"]);
        assert!(records[0].part_keys.is_empty());
        assert!(records[1].whole_keys.is_empty());
    }

    #[test]
    fn sites_meet_the_text_as_on_the_website_in_a_row_of_their_own() {
        use SearchSuggestionKind::{Site, Tag};
        let mut records = vec![
            record(Site, "Maniax", "", 21344, &[], &[]),
            record(Site, "Home", "", 792, &[], &[]),
            record(Site, "AIx", "", 439, &[], &[]),
            record(Site, "AI", "", 2, &[], &[]),
        ];
        records.extend((0..10).map(|place| {
            record(
                Tag,
                &format!("AI作品{place}"),
                &format!("AI work {place}"),
                100 - place,
                &[],
                &[],
            )
        }));
        let suggestions = SearchSuggestions::new(records);
        let sites = |typed: &str| {
            labels(&suggestions.find(typed, 8), Site)
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };

        let found = suggestions.find("AI", 8);
        assert_eq!(labels(&found, Site), ["AI", "AIx"]);
        assert_eq!(labels(&found, Tag).len(), 8);
        for typed in ["ai x", "AI X", "ai a", "ai adult", "ＡＩ　ａｄ"] {
            assert_eq!(sites(typed), ["AIx"], "{typed}");
        }
        assert!(sites("adult").is_empty());
        assert!(sites("ai adults").is_empty());
        assert_eq!(sites("maniax"), ["Maniax"]);
        assert_eq!(sites("ANIA"), ["Maniax"]);
        assert_eq!(sites("ix"), ["AIx"]);
        assert_eq!(sites("ho"), ["Home"]);
        assert!(sites("ai work").is_empty());
    }

    #[test]
    fn folding_keeps_one_character_for_each() {
        assert_eq!(fold_name("  ＧＯＯＤ　ＣＯＭＰＡＳＳ "), "good compass");
        assert_eq!(fold_name("ファンタジー"), "ふぁんたじー");
        assert_eq!(fold_name("ヴィヵヶ"), "ゔぃゕゖ");
        assert_eq!(fold_name("星野\t空"), "星野 空");
    }
}
