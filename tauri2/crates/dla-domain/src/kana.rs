//! Japanese kana written in Latin letters.

/// Kana in Hepburn without macrons, as the name list writes names: long
/// vowels as written (Satou, Ookubo), っ doubling the next consonant, the
/// first letter upper case. None when the text holds anything but kana.
pub fn romaji(kana: &str) -> Option<String> {
    let kana = kana
        .chars()
        .map(|c| match c {
            'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .collect::<Vec<_>>();
    let mut out = String::new();
    let mut double = false;
    let mut index = 0;
    while index < kana.len() {
        let syllable = if let Some(syllable) = kana
            .get(index + 1)
            .and_then(|&next| digraph(kana[index], next))
        {
            index += 2;
            syllable.to_owned()
        } else if kana[index] == 'っ' {
            double = true;
            index += 1;
            continue;
        } else if kana[index] == 'ー' {
            index += 1;
            out.chars().last()?.to_string()
        } else {
            index += 1;
            monograph(kana[index - 1])?.to_owned()
        };
        if double {
            let first = if syllable.starts_with("ch") {
                't'
            } else {
                syllable.chars().next()?
            };
            out.push(first);
            double = false;
        }
        out.push_str(&syllable);
    }
    let mut chars = out.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

/// Kana in modified Hepburn, lower case, as a learner reads a line: ー
/// lengthens the vowel before it with a macron (トーキョー is tōkyō), ん is
/// n' before a vowel or y (gen'in, kon'ya), っ doubles the next consonant
/// and is dropped at the end. Vowels written twice stay as written (sensei
/// for センセイ). None when the text holds anything but kana.
pub fn hepburn(kana: &str) -> Option<String> {
    let kana = kana.chars().map(hiragana).collect::<Vec<_>>();
    let mut out = String::new();
    let mut double = false;
    let mut after_n = false;
    let mut index = 0;
    while index < kana.len() {
        let syllable = if let Some(syllable) = kana
            .get(index + 1)
            .and_then(|&next| digraph(kana[index], next))
        {
            index += 2;
            syllable
        } else if kana[index] == 'っ' {
            double = true;
            index += 1;
            continue;
        } else if kana[index] == 'ー' {
            index += 1;
            if let Some(long) = out.pop().map(|vowel| (vowel, macron(vowel))) {
                out.push(long.1.unwrap_or(long.0));
            }
            continue;
        } else {
            index += 1;
            monograph(kana[index - 1])?
        };
        if after_n && syllable.starts_with(['a', 'i', 'u', 'e', 'o', 'y']) {
            out.push('\'');
        }
        after_n = syllable == "n";
        if double && !after_n {
            out.push(if syllable.starts_with("ch") {
                't'
            } else {
                syllable.chars().next()?
            });
        }
        double = false;
        out.push_str(syllable);
    }
    (!out.is_empty()).then_some(out)
}

fn hiragana(c: char) -> char {
    match c {
        'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    }
}

fn macron(vowel: char) -> Option<char> {
    Some(match vowel {
        'a' => 'ā',
        'i' => 'ī',
        'u' => 'ū',
        'e' => 'ē',
        'o' => 'ō',
        _ => return None,
    })
}

/// Whether the character is hiragana or katakana, the long-vowel mark
/// included.
pub fn is_kana(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{3096}' | '\u{30A1}'..='\u{30FA}' | 'ー')
}

fn digraph(first: char, second: char) -> Option<&'static str> {
    let row = match first {
        'き' => ["kya", "kyu", "kyo"],
        'し' => ["sha", "shu", "sho"],
        'ち' => ["cha", "chu", "cho"],
        'に' => ["nya", "nyu", "nyo"],
        'ひ' => ["hya", "hyu", "hyo"],
        'み' => ["mya", "myu", "myo"],
        'り' => ["rya", "ryu", "ryo"],
        'ぎ' => ["gya", "gyu", "gyo"],
        'じ' | 'ぢ' => ["ja", "ju", "jo"],
        'び' => ["bya", "byu", "byo"],
        'ぴ' => ["pya", "pyu", "pyo"],
        _ => return small_vowel_digraph(first, second),
    };
    match second {
        'ゃ' => Some(row[0]),
        'ゅ' => Some(row[1]),
        'ょ' => Some(row[2]),
        _ => small_vowel_digraph(first, second),
    }
}

/// The sounds katakana writes for words and names from other languages:
/// ティナ is Tina, ファナ Fana.
fn small_vowel_digraph(first: char, second: char) -> Option<&'static str> {
    Some(match (first, second) {
        ('う', 'ぃ') => "wi",
        ('う', 'ぇ') => "we",
        ('う', 'ぉ') => "wo",
        ('ゔ', 'ぁ') => "va",
        ('ゔ', 'ぃ') => "vi",
        ('ゔ', 'ぇ') => "ve",
        ('ゔ', 'ぉ') => "vo",
        ('し', 'ぇ') => "she",
        ('じ', 'ぇ') => "je",
        ('ち', 'ぇ') => "che",
        ('つ', 'ぁ') => "tsa",
        ('つ', 'ぃ') => "tsi",
        ('つ', 'ぇ') => "tse",
        ('つ', 'ぉ') => "tso",
        ('て', 'ぃ') => "ti",
        ('で', 'ぃ') => "di",
        ('と', 'ぅ') => "tu",
        ('ど', 'ぅ') => "du",
        ('ふ', 'ぁ') => "fa",
        ('ふ', 'ぃ') => "fi",
        ('ふ', 'ぇ') => "fe",
        ('ふ', 'ぉ') => "fo",
        _ => return None,
    })
}

fn monograph(c: char) -> Option<&'static str> {
    Some(match c {
        'あ' | 'ぁ' => "a",
        'い' | 'ぃ' | 'ゐ' => "i",
        'う' | 'ぅ' => "u",
        'え' | 'ぇ' | 'ゑ' => "e",
        'お' | 'ぉ' | 'を' => "o",
        'か' => "ka",
        'き' => "ki",
        'く' => "ku",
        'け' => "ke",
        'こ' => "ko",
        'さ' => "sa",
        'し' => "shi",
        'す' => "su",
        'せ' => "se",
        'そ' => "so",
        'た' => "ta",
        'ち' => "chi",
        'つ' => "tsu",
        'て' => "te",
        'と' => "to",
        'な' => "na",
        'に' => "ni",
        'ぬ' => "nu",
        'ね' => "ne",
        'の' => "no",
        'は' => "ha",
        'ひ' => "hi",
        'ふ' => "fu",
        'へ' => "he",
        'ほ' => "ho",
        'ま' => "ma",
        'み' => "mi",
        'む' => "mu",
        'め' => "me",
        'も' => "mo",
        'や' | 'ゃ' => "ya",
        'ゆ' | 'ゅ' => "yu",
        'よ' | 'ょ' => "yo",
        'ら' => "ra",
        'り' => "ri",
        'る' => "ru",
        'れ' => "re",
        'ろ' => "ro",
        'わ' | 'ゎ' => "wa",
        'ん' => "n",
        'が' => "ga",
        'ぎ' => "gi",
        'ぐ' => "gu",
        'げ' => "ge",
        'ご' => "go",
        'ざ' => "za",
        'じ' | 'ぢ' => "ji",
        'ず' | 'づ' => "zu",
        'ぜ' => "ze",
        'ぞ' => "zo",
        'だ' => "da",
        'で' => "de",
        'ど' => "do",
        'ば' => "ba",
        'び' => "bi",
        'ぶ' => "bu",
        'べ' => "be",
        'ぼ' => "bo",
        'ぱ' => "pa",
        'ぴ' => "pi",
        'ぷ' => "pu",
        'ぺ' => "pe",
        'ぽ' => "po",
        'ゔ' => "vu",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_kana_in_romaji() {
        for (kana, romaji_text) in [
            ("オノヅカ", "Onozuka"),
            ("イジュウイン", "Ijuuin"),
            ("サトウ", "Satou"),
            ("キッチョウ", "Kitchou"),
            ("ハットリ", "Hattori"),
            ("シンイチ", "Shinichi"),
            ("こやまはな", "Koyamahana"),
            ("モモ", "Momo"),
            ("ティナ", "Tina"),
            ("ファナ", "Fana"),
            ("ルーシー", "Ruushii"),
        ] {
            assert_eq!(romaji(kana).as_deref(), Some(romaji_text), "{kana}");
        }
        assert_eq!(romaji("A"), None);
        assert_eq!(romaji("智代"), None);
        assert_eq!(romaji(""), None);
    }

    #[test]
    fn writes_kana_in_modified_hepburn() {
        for (kana, hepburn_text) in [
            ("トーキョー", "tōkyō"),
            ("オネーサン", "onēsan"),
            ("センセイ", "sensei"),
            ("コーヒー", "kōhī"),
            ("ゲンイン", "gen'in"),
            ("コンヤ", "kon'ya"),
            ("シンブン", "shinbun"),
            ("キッチョウ", "kitchou"),
            ("マッチャ", "matcha"),
            ("ガッコー", "gakkō"),
            ("あっ", "a"),
            ("はぁ", "haa"),
            ("ンー", "n"),
            ("ティナ", "tina"),
        ] {
            assert_eq!(hepburn(kana).as_deref(), Some(hepburn_text), "{kana}");
        }
        assert_eq!(hepburn("智代"), None);
        assert_eq!(hepburn("A"), None);
        assert_eq!(hepburn(""), None);
    }

    #[test]
    fn tells_kana_from_other_characters() {
        assert!("こやまはなモモー".chars().all(is_kana));
        assert!(!is_kana('智'));
        assert!(!is_kana('a'));
        assert!(!is_kana('・'));
    }
}
