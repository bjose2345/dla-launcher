//! Latin keys for voice actor names, which the catalog holds only in
//! Japanese. The keys live only in the search index: they are never shown
//! and never stored in the catalog (ADR 0098).

use std::ops::Range;

use dla_domain::kana::{is_kana, romaji};

/// Readings that name dictionaries give for a Japanese name written with
/// kanji.
pub trait NameDictionary: Send + Sync {
    /// The romaji spellings a name list holds for exactly this text, a whole
    /// name or one part of one.
    fn spellings(&self, name: &str) -> Vec<String>;

    /// The text's usual reading in kana, word by word as a morphological
    /// dictionary reads it; none when a word has no reading.
    fn reading(&self, text: &str) -> Option<String>;
}

/// Joined keys of one credit, at most: a name's parts joined, in both
/// orders, likeliest pairs of readings first. A player needs one only to type
/// a full name without a space; with a space, the part keys, all of which are
/// kept, find it. 128 keys hold the 55 pairs whose places among their part's
/// readings, counted from 0, add up to 9 or less: the first reading of one
/// part with any of the first ten of the other, and any of the first four of
/// each.
const MOST_JOINED_KEYS: usize = 128;
/// A one-letter key would match every name that has the letter as a part.
const SHORTEST_KEY: usize = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Script {
    Latin,
    Kana,
    /// Kanji, alone or with kana.
    Japanese,
    Other,
}

/// A name's Latin keys, telling the keys that spell the whole name from those
/// that spell one part of it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct NameKeys {
    keys: Vec<String>,
    /// The keys of one part; those before read the whole name as one word,
    /// those after join its parts.
    parts: Range<usize>,
}

impl NameKeys {
    /// Every key, in the order [`voice_actor_keys`] gives them.
    pub fn all(&self) -> &[String] {
        &self.keys
    }

    /// The keys that spell the whole name: a reading of it as one word, or
    /// its parts joined in either order.
    pub fn whole(&self) -> impl Iterator<Item = &String> {
        self.keys[..self.parts.start]
            .iter()
            .chain(&self.keys[self.parts.end..])
    }

    /// The keys that spell one part of the name.
    pub fn parts(&self) -> &[String] {
        &self.keys[self.parts.clone()]
    }
}

/// The Latin keys a credit is found under, folded by [`fold_latin`]: each
/// reading of the whole name, each reading of each part, and then, up to
/// [`MOST_JOINED_KEYS`], the parts joined in both orders, likeliest first.
///
/// A name in kana or Latin letters reads by rule. A name with kanji reads
/// through the dictionary: the morphological reading of each part, then the
/// whole name when the name list knows it, else each split into two parts
/// whose kanji parts the name list knows (a kana part reads as itself), as
/// the DLA back office reads names.
pub fn voice_actor_keys(name: &str, dictionary: Option<&dyn NameDictionary>) -> Vec<String> {
    name_keys(name, dictionary).keys
}

/// The keys of [`voice_actor_keys`], each known as a key of the whole name or
/// of one part.
pub fn name_keys(name: &str, dictionary: Option<&dyn NameDictionary>) -> NameKeys {
    let parts = words(name);
    if parts.is_empty() {
        return NameKeys::default();
    }
    let mut readings = Vec::new();
    let mut splits = Vec::new();
    if parts
        .iter()
        .all(|part| matches!(script(part), Script::Latin | Script::Kana))
    {
        readings.extend(
            parts
                .iter()
                .map(|part| by_rule(part))
                .collect::<Option<Vec<_>>>(),
        );
    } else if let Some(dictionary) = dictionary {
        readings.extend(
            parts
                .iter()
                .map(|part| match script(part) {
                    Script::Japanese => dictionary
                        .reading(part)
                        .and_then(|reading| romaji(&reading)),
                    _ => by_rule(part),
                })
                .collect::<Option<Vec<_>>>(),
        );
        let compact = parts.concat();
        let whole = dictionary.spellings(&compact);
        if whole.is_empty() && matches!(script(&compact), Script::Japanese) {
            for (left, right) in name_splits(&parts) {
                let lefts = side_spellings(&left, dictionary);
                let rights = side_spellings(&right, dictionary);
                if !lefts.is_empty() && !rights.is_empty() {
                    splits.push((lefts, rights));
                }
            }
        }
        readings.extend(whole.into_iter().map(|spelling| vec![spelling]));
    }

    let mut keys = Vec::new();
    for reading in &readings {
        if let [whole] = reading.as_slice() {
            add_key(&mut keys, fold_latin(whole));
        }
    }
    let parts_start = keys.len();
    for reading in readings.iter().filter(|reading| reading.len() > 1) {
        for part in reading {
            add_key(&mut keys, fold_latin(part));
        }
    }
    for (lefts, rights) in &splits {
        for part in lefts.iter().chain(rights) {
            add_key(&mut keys, fold_latin(part));
        }
    }
    let mut name_keys = NameKeys {
        parts: parts_start..keys.len(),
        keys,
    };
    let keys = &mut name_keys.keys;

    let mut joined = 0;
    for reading in readings.iter().filter(|reading| reading.len() > 1) {
        let reading = reading.iter().map(String::as_str).collect::<Vec<_>>();
        if !add_joined(keys, &mut joined, &reading) {
            return name_keys;
        }
    }
    let deepest = splits
        .iter()
        .map(|(lefts, rights)| lefts.len() + rights.len())
        .max()
        .unwrap_or(0);
    for places in 0..deepest.saturating_sub(1) {
        for (lefts, rights) in &splits {
            for left_place in 0..=places {
                let (Some(left), Some(right)) =
                    (lefts.get(left_place), rights.get(places - left_place))
                else {
                    continue;
                };
                if !add_joined(keys, &mut joined, &[left, right]) {
                    return name_keys;
                }
            }
        }
    }
    name_keys
}

/// Adds a reading's parts joined, and for two parts swapped too; false once
/// [`MOST_JOINED_KEYS`] are in.
fn add_joined(keys: &mut Vec<String>, joined: &mut usize, parts: &[&str]) -> bool {
    let mut orders = vec![parts.concat()];
    if let [first, second] = parts {
        orders.push(format!("{second}{first}"));
    }
    for order in orders {
        if *joined == MOST_JOINED_KEYS {
            return false;
        }
        if add_key(keys, fold_latin(&order)) {
            *joined += 1;
        }
    }
    true
}

/// The Latin keys of what a player typed: each word in Latin letters or
/// kana, and the words joined when every word is one of those. Kanji words
/// have none; the Japanese name field finds them.
pub fn typed_keys(text: &str) -> Vec<String> {
    let parts = words(text);
    let spelled = parts.iter().map(|part| by_rule(part)).collect::<Vec<_>>();
    let mut keys = Vec::new();
    for spelling in spelled.iter().flatten() {
        add_key(&mut keys, fold_latin(spelling));
    }
    if parts.len() > 1
        && let Some(all) = spelled.into_iter().collect::<Option<Vec<_>>>()
    {
        add_key(&mut keys, fold_latin(&all.concat()));
    }
    keys
}

/// The typed words spelled in Latin letters, when every word is in Latin
/// letters or kana.
pub fn typed_spellings(text: &str) -> Option<Vec<String>> {
    let parts = words(text);
    if parts.is_empty() {
        return None;
    }
    parts.iter().map(|part| by_rule(part)).collect()
}

/// The folded beginnings of keys that a word typed so far may grow into:
/// the word itself folded and, where finishing it would fold its last
/// letters differently, each way it can go on. An unfinished syllable takes
/// each vowel (hosh as hoshi, ch, ts, j, f as fu), a c also h and a vowel
/// (kitc and kicc as kitcho), and an m also b, p or m (hom as honma).
pub fn typed_prefixes(spelling: &str) -> Vec<String> {
    let mut prefixes = Vec::new();
    let mut add = |prefix: String| {
        if !prefix.is_empty() && !prefixes.contains(&prefix) {
            prefixes.push(prefix);
        }
    };
    add(fold_latin(spelling));
    let Some(last) = spelling.chars().rev().find_map(latin_letter) else {
        return prefixes;
    };
    if last.is_ascii_alphabetic() && !is_vowel(last) {
        for vowel in ["a", "e", "i", "o", "u"] {
            add(fold_latin(&format!("{spelling}{vowel}")));
        }
    }
    if last == b'c' {
        for vowel in ["a", "e", "i", "o", "u"] {
            add(fold_latin(&format!("{spelling}h{vowel}")));
        }
    }
    if last == b'm' {
        for next in ["b", "p", "m"] {
            add(fold_latin(&format!("{spelling}{next}")));
        }
    }
    prefixes
}

/// The Latin keys of a name written only in kana, read by rule; none for a
/// name with kanji or Latin letters.
pub fn kana_name_keys(name: &str) -> NameKeys {
    let parts = words(name);
    if parts.is_empty() || !parts.iter().all(|part| script(part) == Script::Kana) {
        return NameKeys::default();
    }
    name_keys(name, None)
}

/// A name in Latin letters folded so that the ways people write one
/// Japanese name meet: case, width, accents and macrons; spaces, hyphens and
/// apostrophes; Hepburn and Kunrei spellings (shi and si, chi and ti, tsu and
/// tu, fu and hu, ji and zi, sha and sya and the like); long vowels written
/// twice, as ou, or with h before a consonant (Satō, Satou, Satoo, Satoh);
/// nn and n; m and n before b, p and m (Homma, Honma). Anything that is not a
/// Latin letter or a digit is dropped.
pub fn fold_latin(text: &str) -> String {
    let letters = text.chars().filter_map(latin_letter).collect::<Vec<_>>();
    let kunrei = kunrei_consonants(&letters);
    let mut folded = Vec::with_capacity(kunrei.len());
    for (index, &letter) in kunrei.iter().enumerate() {
        let next = kunrei.get(index + 1).copied();
        let last = folded.last().copied();
        let long_vowel =
            is_vowel(letter) && (last == Some(letter) || (letter == b'u' && last == Some(b'o')));
        let long_o =
            letter == b'h' && last == Some(b'o') && next.is_none_or(|next| !is_vowel(next));
        if long_vowel || long_o || (letter == b'n' && last == Some(b'n')) {
            continue;
        }
        if letter == b'm' && next.is_some_and(|next| matches!(next, b'b' | b'p' | b'm')) {
            folded.push(b'n');
        } else {
            folded.push(letter);
        }
    }
    String::from_utf8(folded).expect("folded letters are ASCII")
}

fn add_key(keys: &mut Vec<String>, key: String) -> bool {
    let new = key.len() >= SHORTEST_KEY && !keys.contains(&key);
    if new {
        keys.push(key);
    }
    new
}

/// The text's words: runs of letters, kana and kanji between spaces, ・ and
/// other punctuation. Hyphens and apostrophes stay inside a word.
fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| !(c.is_alphanumeric() || is_kana(c) || is_kanji(c) || is_in_word_mark(c)))
        .filter(|word| word.chars().any(|c| !is_in_word_mark(c)))
        .collect()
}

fn script(word: &str) -> Script {
    if word.chars().all(is_kana) {
        Script::Kana
    } else if word
        .chars()
        .all(|c| latin_letter(c).is_some() || is_in_word_mark(c))
    {
        Script::Latin
    } else if word.chars().all(|c| is_kana(c) || is_kanji(c)) {
        Script::Japanese
    } else {
        Script::Other
    }
}

fn by_rule(word: &str) -> Option<String> {
    match script(word) {
        Script::Latin => Some(word.to_owned()),
        Script::Kana => romaji(word),
        Script::Japanese | Script::Other => None,
    }
}

/// Two-part splits of a name: at the spaces when it has them, else at every
/// character.
fn name_splits(parts: &[&str]) -> Vec<(String, String)> {
    if parts.len() > 1 {
        return (1..parts.len())
            .map(|cut| (parts[..cut].concat(), parts[cut..].concat()))
            .collect();
    }
    let name = parts[0];
    name.char_indices()
        .skip(1)
        .map(|(cut, _)| (name[..cut].to_owned(), name[cut..].to_owned()))
        .collect()
}

fn side_spellings(side: &str, dictionary: &dyn NameDictionary) -> Vec<String> {
    match script(side) {
        Script::Kana => romaji(side).into_iter().collect(),
        _ => dictionary.spellings(side),
    }
}

/// The letter in lower-case ASCII: full-width letters and digits, and Latin
/// letters with accents or macrons, become plain ones.
fn latin_letter(c: char) -> Option<u8> {
    let c = match c {
        '\u{FF10}'..='\u{FF19}' | '\u{FF21}'..='\u{FF3A}' | '\u{FF41}'..='\u{FF5A}' => {
            char::from_u32(c as u32 - 0xFEE0)?
        }
        _ => c,
    };
    if c.is_ascii_alphanumeric() {
        return Some(c.to_ascii_lowercase() as u8);
    }
    Some(match c.to_lowercase().next()? {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' => b'a',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ě' => b'e',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ĭ' => b'i',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' => b'o',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ŭ' => b'u',
        'ç' => b'c',
        'ñ' => b'n',
        'ý' | 'ÿ' => b'y',
        _ => return None,
    })
}

fn is_in_word_mark(c: char) -> bool {
    matches!(c, '\'' | '’' | '‘' | 'ʼ' | '-' | '‐' | '－')
}

fn is_kanji(c: char) -> bool {
    matches!(
        c,
        '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}' | '々' | '〆' | 'ヶ'
    )
}

fn is_vowel(letter: u8) -> bool {
    matches!(letter, b'a' | b'e' | b'i' | b'o' | b'u')
}

/// Hepburn consonants written the Kunrei way: shi as si, sha as sya, chi as
/// ti, cha as tya, tsu as tu, ji as zi, ja as zya, fu as hu; a doubled ch
/// (tch or cch) as tt.
fn kunrei_consonants(letters: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(letters.len());
    let mut index = 0;
    while index < letters.len() {
        let rest = &letters[index..];
        let vowel_at = |at: usize| rest.get(at).copied().is_some_and(is_vowel);
        let (written, read): (&[u8], usize) = if rest.starts_with(b"cch") {
            (b"t", 1)
        } else if rest.starts_with(b"shi") {
            (b"si", 3)
        } else if rest.starts_with(b"sh") && vowel_at(2) {
            (b"sy", 2)
        } else if rest.starts_with(b"chi") {
            (b"ti", 3)
        } else if rest.starts_with(b"ch") && vowel_at(2) {
            (b"ty", 2)
        } else if rest.starts_with(b"tsu") {
            (b"tu", 3)
        } else if rest.starts_with(b"ji") {
            (b"zi", 2)
        } else if rest.starts_with(b"jy") && vowel_at(2) {
            (b"zy", 2)
        } else if rest[0] == b'j' && vowel_at(1) {
            (b"zy", 1)
        } else if rest.starts_with(b"fu") {
            (b"hu", 2)
        } else {
            (&rest[..1], 1)
        };
        out.extend_from_slice(written);
        index += read;
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    struct Dictionary {
        spellings: HashMap<String, Vec<String>>,
        readings: HashMap<&'static str, &'static str>,
    }

    impl NameDictionary for Dictionary {
        fn spellings(&self, name: &str) -> Vec<String> {
            self.spellings.get(name).cloned().unwrap_or_default()
        }

        fn reading(&self, text: &str) -> Option<String> {
            self.readings.get(text).map(|&reading| reading.to_owned())
        }
    }

    fn dictionary() -> Dictionary {
        let listed = |spellings: &[&str]| {
            spellings
                .iter()
                .map(|&spelling| spelling.to_owned())
                .collect()
        };
        let numbered = |stem: &str, count: usize| {
            (0..count)
                .map(|place| format!("{stem}{place:02}"))
                .collect()
        };
        Dictionary {
            spellings: HashMap::from([
                (
                    "智代".to_owned(),
                    listed(&["Tomoyo", "Chiyo", "Satoyo", "Teruyo"]),
                ),
                ("高橋".to_owned(), listed(&["Takahashi", "Takabashi"])),
                ("智".to_owned(), listed(&["Satoru"])),
                (
                    "彩".to_owned(),
                    listed(&[
                        "Sai", "Sayaka", "Ayaka", "Akari", "Ayami", "Sae", "Hikari", "Aya", "Saya",
                        "Midori", "Ayano", "Hikaru",
                    ]),
                ),
                ("甲".to_owned(), numbered("Hi", 56)),
                ("乙".to_owned(), numbered("Mi", 53)),
            ]),
            readings: HashMap::from([
                ("智代", "トモヨ"),
                ("高橋", "タカハシ"),
                ("高橋智代", "タカハシトモヨ"),
                ("智子", "トモコ"),
            ]),
        }
    }

    fn keys(name: &str) -> Vec<String> {
        voice_actor_keys(name, Some(&dictionary()))
    }

    fn finds(name: &str, typed: &str) -> bool {
        let indexed = keys(name);
        typed_keys(typed).iter().any(|key| indexed.contains(key))
    }

    #[test]
    fn a_kana_name_reads_by_rule_in_either_script() {
        assert_eq!(keys("モモ"), vec!["momo"]);
        assert_eq!(keys("こやまはな"), vec!["koyamahana"]);
        for typed in ["momo", "Momo", "ＭＯＭＯ", "もも", "モモ"] {
            assert!(finds("モモ", typed), "{typed}");
        }
        assert!(finds("こやまはな", "コヤマハナ"));
        assert!(finds("こやまはな", "koyamahana"));
        assert!(finds("こやまはな", "koyama hana"));
        assert!(!finds("モモ", "momoka"));
    }

    #[test]
    fn a_kanji_name_is_found_under_each_reading() {
        for typed in ["tomoyo", "chiyo", "satoyo", "teruyo", "Chiyo", "tiyo"] {
            assert!(finds("智代", typed), "{typed}");
        }
        assert!(!finds("智代", "tomoko"));
        assert_eq!(
            voice_actor_keys("智子", Some(&dictionary())),
            vec!["tomoko"],
            "the morphological reading where the name list has none"
        );
        assert_eq!(voice_actor_keys("智代", None), Vec::<String>::new());
    }

    #[test]
    fn a_name_in_two_parts_matches_either_order_and_joined() {
        for name in ["高橋 ひなた", "高橋　ひなた", "高橋智代"] {
            let given = if name.ends_with("智代") {
                "tomoyo"
            } else {
                "hinata"
            };
            for typed in [
                format!("takahashi {given}"),
                format!("{given} takahashi"),
                format!("takahashi{given}"),
                format!("{given}takahashi"),
                "takahashi".to_owned(),
                given.to_owned(),
            ] {
                assert!(finds(name, &typed), "{name}: {typed}");
            }
        }
        assert!(finds("高橋 ひなた", "takabashi hinata"));
        assert!(finds("高橋 ひなた", "たかはし ひなた"));
    }

    #[test]
    fn a_usual_reading_past_the_fourth_is_found() {
        assert!(finds("彩", "aya"), "the eighth reading");
        for typed in [
            "takahashi aya",
            "aya takahashi",
            "takahashiaya",
            "ayatakahashi",
        ] {
            assert!(finds("高橋 彩", typed), "{typed}");
        }
    }

    #[test]
    fn every_part_reading_survives_the_cap_and_joined_keys_come_likeliest_first() {
        let keys = keys("甲 乙");

        assert_eq!(keys.len(), 56 + 53 + MOST_JOINED_KEYS);
        for place in 0..56 {
            assert!(keys.contains(&format!("hi{place:02}")), "hi{place:02}");
        }
        for place in 0..53 {
            assert!(keys.contains(&format!("mi{place:02}")), "mi{place:02}");
        }
        for joined in [
            "hi00mi00", "mi00hi00", "hi00mi09", "mi09hi00", "hi09mi00", "hi03mi03",
        ] {
            assert!(keys.contains(&joined.to_owned()), "{joined}");
        }
        assert!(!keys.contains(&"hi55mi52".to_owned()));
        assert!(!keys.contains(&"hi00mi11".to_owned()));
    }

    #[test]
    fn a_latin_name_is_itself_folded() {
        assert!(finds("Ｋ Ａ Ｎ Ａ Ｋ Ｏ", "kanako"));
        assert!(finds("Hinata Takahashi", "takahashi hinata"));
        assert!(finds("Hinata Takahashi", "hinatatakahashi"));
        assert!(!keys("Ｋ Ａ Ｎ Ａ Ｋ Ｏ").contains(&"k".to_owned()));
    }

    #[test]
    fn spelling_pairs_meet() {
        for (written, typed) in [
            ("shiori", "siori"),
            ("chiyo", "tiyo"),
            ("tsubasa", "tubasa"),
            ("fuyu", "huyu"),
            ("junko", "zyunko"),
            ("jiro", "ziro"),
            ("shouta", "syota"),
            ("shuu", "syu"),
            ("chako", "tyako"),
            ("jyun", "jun"),
            ("shinnichi", "shinichi"),
            ("shin'ichi", "shinichi"),
            ("homma", "honma"),
            ("namba", "nanba"),
            ("sempai", "senpai"),
            ("satō", "sato"),
            ("satou", "sato"),
            ("satoo", "sato"),
            ("satoh", "sato"),
            ("yūka", "yuuka"),
            ("ryouko", "ryoko"),
            ("kitchou", "kittyo"),
            ("kicchou", "kitchou"),
            ("Takahashi-Hinata", "takahashi hinata"),
            ("ＫＡＮＡＫＯ", "kanako"),
        ] {
            assert_eq!(
                fold_latin(written),
                fold_latin(typed),
                "{written} / {typed}"
            );
        }
        assert_eq!(fold_latin("ruushii"), fold_latin("rushi"));
        assert_ne!(fold_latin("ohara"), fold_latin("oara"));
        assert_ne!(fold_latin("hattori"), fold_latin("hatori"));
    }

    #[test]
    fn the_long_vowel_mark_folds_like_a_doubled_vowel() {
        assert!(finds("ルーシー", "rushi"));
        assert!(finds("ルーシー", "ruushii"));
        assert!(!finds("ルーシー", "lucy"));
    }

    fn grows_into(typed: &str, name: &str) -> bool {
        let key = fold_latin(name);
        typed_prefixes(typed)
            .iter()
            .any(|prefix| key.starts_with(prefix.as_str()))
    }

    #[test]
    fn a_word_typed_so_far_finds_the_names_it_grows_into() {
        for (typed, name) in [
            ("hos", "hoshino"),
            ("hosh", "hoshino"),
            ("hoshi", "hoshino"),
            ("c", "chiyo"),
            ("ch", "chiyo"),
            ("ch", "chako"),
            ("kitc", "kitchou"),
            ("kitch", "kitchou"),
            ("kicc", "kicchou"),
            ("kicc", "kitchou"),
            ("ts", "tsubasa"),
            ("mats", "matsumoto"),
            ("j", "junko"),
            ("j", "jiro"),
            ("jy", "jyun"),
            ("jy", "junko"),
            ("f", "fuyu"),
            ("fuy", "fuyu"),
            ("f", "huyu"),
            ("hom", "homma"),
            ("hom", "honma"),
            ("nam", "namba"),
            ("sem", "sempai"),
            ("hon", "homma"),
            ("shin", "shinnichi"),
            ("shinn", "shin'ichi"),
            ("hatt", "hattori"),
            ("kitt", "kitchou"),
            ("satou", "satomi"),
            ("ＨＯＳＨ", "hoshino"),
        ] {
            assert!(grows_into(typed, name), "{typed} / {name}");
        }
        for (typed, name) in [
            ("hosh", "hosaka"),
            ("kitc", "kita"),
            ("mats", "masaki"),
            ("hatt", "hatori"),
            ("j", "yuki"),
            ("hom", "hoka"),
        ] {
            assert!(!grows_into(typed, name), "{typed} / {name}");
        }
        assert!(typed_prefixes("'").is_empty());
        assert_eq!(typed_prefixes("momo"), ["momo"]);
    }

    #[test]
    fn typed_words_are_spelled_only_when_each_is_latin_or_kana() {
        let folded = |text: &str| {
            typed_spellings(text)
                .map(|spellings| spellings.iter().map(|word| fold_latin(word)).collect())
        };
        assert_eq!(
            folded("hoshino s"),
            Some(vec!["hosino".to_owned(), "s".to_owned()])
        );
        assert_eq!(folded("ほしの"), Some(vec!["hosino".to_owned()]));
        assert_eq!(folded("星野"), None);
        assert_eq!(folded("hoshino 天"), None);
        assert_eq!(folded("  "), None);
    }

    #[test]
    fn only_a_name_in_kana_gets_keys_by_rule() {
        assert_eq!(kana_name_keys("ほしのや").all(), ["hosinoya"]);
        assert_eq!(
            kana_name_keys("ほしの やかた").all(),
            ["hosino", "yakata", "hosinoyakata", "yakatahosino"]
        );
        assert!(kana_name_keys("星野屋").all().is_empty());
        assert!(kana_name_keys("FANTASY KILN").all().is_empty());
        assert!(kana_name_keys("ほしの Lab").all().is_empty());
    }

    #[test]
    fn keys_of_the_whole_name_are_told_from_keys_of_one_part() {
        let whole = |keys: &NameKeys| keys.whole().cloned().collect::<Vec<_>>();

        let one_part = name_keys("モモ", None);
        assert_eq!(whole(&one_part), ["momo"]);
        assert!(one_part.parts().is_empty());

        let spaced = name_keys("ほしの やかた", None);
        assert_eq!(whole(&spaced), ["hosinoyakata", "yakatahosino"]);
        assert_eq!(spaced.parts(), ["hosino", "yakata"]);

        let listed = name_keys("高橋智代", Some(&dictionary()));
        assert_eq!(
            listed.all(),
            voice_actor_keys("高橋智代", Some(&dictionary())),
            "the same keys in the same order"
        );
        assert!(whole(&listed).contains(&"takahasitomoyo".to_owned()));
        assert!(whole(&listed).contains(&"tomoyotakahasi".to_owned()));
        assert!(listed.parts().contains(&"tomoyo".to_owned()));
        assert!(listed.parts().contains(&"takahasi".to_owned()));
        assert!(!whole(&listed).contains(&"tomoyo".to_owned()));
        assert_eq!(
            whole(&listed).len() + listed.parts().len(),
            listed.all().len()
        );
    }

    #[test]
    fn typed_kanji_has_no_latin_key() {
        assert_eq!(typed_keys("智代"), Vec::<String>::new());
        assert_eq!(typed_keys("高橋 ひなた"), vec!["hinata"]);
        assert_eq!(
            typed_keys("takahashi hinata"),
            vec!["takahasi", "hinata", "takahasihinata"]
        );
        assert_eq!(typed_keys("  "), Vec::<String>::new());
    }
}
