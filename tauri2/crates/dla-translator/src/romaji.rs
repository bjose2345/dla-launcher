//! Japanese lines in Latin letters for a learner (ADR 0110), read with the
//! name list's IPADIC.
//!
//! Each word is written from IPADIC's reading. Its pronunciation decides
//! only how a particle sounds (は wa, へ e, を o) and which vowel is held long
//! (Tōkyō), so a vowel is long only where it is said long; a written い after
//! e or i stays (sensei, oniisan). Words are spaced by their part of
//! speech: an inflecting word keeps its endings and auxiliaries (tabemashita,
//! ikanakatta), て, で, ば, たり and the contracted helpers (ちゃう, てる, とく)
//! join the verb before them, suffixes and counters join their word (with a
//! hyphen after a name: Tanaka-san), a prefix joins the word after it, and
//! particles, the copula (desu, da, ja) and every other word stand alone;
//! a helper verb joins a verb (koroshiatta) but stands alone after て (tabete
//! iru). A sound runs on across tokens IPADIC cuts it into: a small kana
//! after a sound (ちゅー), a sound after a small っ (えっと is etto), and one
//! kana said again and again (えへへ is ehehe, ふふ fufu), which reads by its
//! letters. A word IPADIC cannot read stays as written, unless it is all
//! kana. A name written in kanji starts with a capital (Tanaka-san).

use std::borrow::Cow;

use dla_application::media::Romanizer;
use dla_domain::kana::{hepburn, is_kana};

use crate::names::NameList;

const COPULAS: [&str; 5] = ["だ", "です", "じゃ", "らしい", "そうだ"];
const CONTRACTED_HELPERS: [&str; 10] = [
    "ちゃう",
    "じゃう",
    "ちまう",
    "じまう",
    "てる",
    "でる",
    "とく",
    "どく",
    "てく",
    "でく",
];
const VERB_ENDINGS: [&str; 7] = ["て", "で", "ば", "たり", "だり", "ちゃ", "じゃ"];
const INFLECTING: [&str; 3] = ["動詞", "形容詞", "助動詞"];

impl Romanizer for NameList {
    fn romaji(&self, text: &str) -> Option<String> {
        let segmenter = self.segmenter()?;
        let text = text.lines().map(str::trim).collect::<String>();
        let mut tokens = segmenter.segment(Cow::Borrowed(text.as_str())).ok()?;
        let morphemes = tokens
            .iter_mut()
            .map(|token| {
                let surface = text[token.byte_start..token.byte_end].to_owned();
                let details = token.details();
                let field = |index: usize| {
                    details
                        .get(index)
                        .copied()
                        .filter(|&value| value != "*")
                        .unwrap_or_default()
                        .to_owned()
                };
                Morpheme {
                    surface,
                    pos: field(0),
                    pos1: field(1),
                    pos2: field(2),
                    base: field(6),
                    written: field(7),
                    spoken: field(8),
                }
            })
            .collect::<Vec<_>>();
        write(&morphemes)
    }
}

struct Morpheme {
    surface: String,
    pos: String,
    pos1: String,
    pos2: String,
    base: String,
    /// The reading as written, in katakana.
    written: String,
    /// The reading as spoken, in katakana, ー for a long vowel.
    spoken: String,
}

impl Morpheme {
    fn read(&self) -> bool {
        !self.literal() && !self.spoken.is_empty() && self.spoken.chars().all(is_kana)
    }

    /// A name IPADIC knows, written with a kanji. Its guesses for a sound
    /// word or an unknown katakana word are proper nouns too, and those are
    /// written in kana.
    fn named(&self) -> bool {
        self.pos1 == "固有名詞"
            && self.read()
            && self
                .surface
                .chars()
                .any(|c| matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '々'))
    }

    /// Latin letters or digits, which IPADIC would spell out (Ｏ as オー).
    fn literal(&self) -> bool {
        self.surface.chars().any(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '０'..='９' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ')
        })
    }

    fn mark(&self) -> bool {
        !self.literal()
            && (self.pos == "記号"
                || (!self.read()
                    && self
                        .surface
                        .chars()
                        .all(|c| !is_kana(c) && !c.is_alphanumeric())))
    }

    /// The written reading, with only two things taken from the spoken one:
    /// a vowel said long (トウキョウ is Tōkyō, but センセイ stays sensei and
    /// こういう kōiu, never kōyū) and a particle's sound (は wa, へ e).
    fn kana(&self) -> String {
        let written = self.written.chars().collect::<Vec<_>>();
        let spoken = self.spoken.chars().collect::<Vec<_>>();
        if written.len() != spoken.len() {
            return self.spoken.clone();
        }
        written
            .iter()
            .zip(&spoken)
            .enumerate()
            .map(|(index, (&letter, &sound))| {
                let held =
                    sound == 'ー' && index > 0 && lengthens(vowel(written[index - 1]), letter);
                let particle = matches!((letter, sound), ('ハ', 'ワ') | ('ヘ', 'エ'));
                if held || particle { sound } else { letter }
            })
            .collect()
    }

    /// Starts with a small kana or a long mark, which no word but the
    /// particle って does: the rest of the sound before it (ふ + ぅ, ち + ゅー).
    fn continues_sound(&self) -> bool {
        self.pos != "助詞"
            && self.surface.chars().next().is_some_and(|c| {
                matches!(
                    c,
                    'ぁ' | 'ぃ'
                        | 'ぅ'
                        | 'ぇ'
                        | 'ぉ'
                        | 'ゃ'
                        | 'ゅ'
                        | 'ょ'
                        | 'ゎ'
                        | 'っ'
                        | 'ァ'
                        | 'ィ'
                        | 'ゥ'
                        | 'ェ'
                        | 'ォ'
                        | 'ャ'
                        | 'ュ'
                        | 'ョ'
                        | 'ヮ'
                        | 'ッ'
                        | 'ー'
                )
            })
    }

    /// One kana, perhaps cut short by っ: a piece of a laugh or a sound when
    /// it comes again (へ へ, ふ ふ, わ わっ).
    fn one_kana(&self) -> bool {
        let mut letters = self.surface.chars();
        letters.next().is_some_and(is_kana)
            && letters.next().is_none_or(|c| matches!(c, 'っ' | 'ッ'))
            && letters.next().is_none()
    }

    /// Whether this joins the word before it, `before` being that word's
    /// last morpheme.
    fn joins(&self, before: &Morpheme) -> bool {
        if self.continues_sound()
            || before.pos == "接頭詞"
            || before.surface.ends_with(['っ', 'ッ'])
        {
            return true;
        }
        let after_inflecting = INFLECTING.contains(&before.pos.as_str());
        match self.pos.as_str() {
            "助動詞" => after_inflecting && !COPULAS.contains(&self.base.as_str()),
            "動詞" => {
                self.pos1 == "接尾"
                    || (self.pos1 == "非自立"
                        && (before.pos == "動詞"
                            || CONTRACTED_HELPERS.contains(&self.base.as_str())))
            }
            "形容詞" => self.pos1 == "接尾" || (self.pos1 == "非自立" && before.pos == "動詞"),
            "名詞" => {
                self.pos1 == "接尾"
                    || (self.pos1 == "数" && before.pos1 == "数")
                    || (self.pos1 == "非自立" && self.surface == "ん")
            }
            "助詞" => after_inflecting && VERB_ENDINGS.contains(&self.surface.as_str()),
            _ => false,
        }
    }
}

enum Piece {
    Word(Word),
    /// A mark that opens: a space before it, none after.
    Open(char),
    /// A mark that closes or follows a word: no space before it.
    Close(String),
    /// A space a word needs before the next one (・, a blank).
    Gap,
}

#[derive(Default)]
struct Word {
    text: String,
    /// The kana not yet written, so a sound reads across the word's parts
    /// (言っ + た is itta, 行こ + う ikō).
    kana: String,
    read: bool,
    proper: bool,
}

impl Word {
    fn flush(&mut self) {
        if self.kana.is_empty() {
            return;
        }
        match hepburn(&self.kana) {
            Some(latin) => {
                self.text.push_str(&latin);
                self.read = true;
            }
            None => self.text.push_str(&self.kana),
        }
        self.kana.clear();
    }

    fn push_kana(&mut self, kana: &str) {
        self.kana.push_str(kana);
    }

    fn push_written(&mut self, text: &str) {
        self.flush();
        self.text.push_str(text);
    }

    fn ends_in_o(&self) -> bool {
        self.kana.chars().last().and_then(vowel) == Some('o')
    }
}

/// Which morphemes are one kana said again: each of them and the one after
/// it, when the one after starts with the same kana.
fn repeated_kana(morphemes: &[Morpheme]) -> Vec<bool> {
    let mut repeated = vec![false; morphemes.len()];
    for (index, pair) in morphemes.windows(2).enumerate() {
        if pair[0].one_kana() && pair[1].one_kana() && pair[1].surface.starts_with(&pair[0].surface)
        {
            repeated[index] = true;
            repeated[index + 1] = true;
        }
    }
    repeated
}

fn write(morphemes: &[Morpheme]) -> Option<String> {
    let repeated = repeated_kana(morphemes);
    let mut pieces: Vec<Piece> = Vec::new();
    let mut before: Option<(usize, &Morpheme)> = None;
    let mut quote_open = false;
    for (index, morpheme) in morphemes.iter().enumerate() {
        if morpheme.mark() {
            push_marks(&mut pieces, &morpheme.surface, &mut quote_open);
            before = None;
            continue;
        }
        let joined = before.is_some_and(|(at, before)| {
            morpheme.joins(before)
                || (repeated[index]
                    && (repeated[at] || matches!(before.pos.as_str(), "フィラー" | "感動詞")))
        });
        let suffix_after_name =
            joined && morpheme.pos == "名詞" && morpheme.pos1 == "接尾" && morpheme.pos2 == "人名";
        if !joined || !matches!(pieces.last(), Some(Piece::Word(_))) {
            pieces.push(Piece::Word(Word {
                proper: morpheme.named(),
                ..Word::default()
            }));
        }
        let Some(Piece::Word(word)) = pieces.last_mut() else {
            unreachable!("a word was pushed");
        };
        if suffix_after_name {
            word.push_written("-");
        }
        if morpheme.read() && !repeated[index] {
            // The volitional う after an o sound is that vowel held long:
            // 行こう is ikō, でしょう deshō.
            let kana = if morpheme.pos == "助動詞" && morpheme.surface == "う" && word.ends_in_o()
            {
                "ー".to_owned()
            } else {
                morpheme.kana()
            };
            word.push_kana(&kana);
        } else {
            push_unread(word, &morpheme.surface);
        }
        before = Some((index, morpheme));
    }
    render(pieces)
}

/// A word IPADIC has no reading for: kana from its letters, anything else as
/// written.
fn push_unread(word: &mut Word, surface: &str) {
    for c in surface.chars() {
        if is_kana(c) {
            word.push_kana(&c.to_string());
        } else {
            word.push_written(&plain(c).to_string());
        }
    }
}

/// The marks of a text; a double quote opens and closes in turn, as ” and "
/// are written for both.
fn push_marks(pieces: &mut Vec<Piece>, surface: &str, quote_open: &mut bool) {
    for c in surface.chars() {
        if matches!(c, '"' | '“' | '”' | '＂') {
            pieces.push(if *quote_open {
                Piece::Close("\"".to_owned())
            } else {
                Piece::Open('"')
            });
            *quote_open = !*quote_open;
            continue;
        }
        match mark(c) {
            Some(Mark::Open(open)) => pieces.push(Piece::Open(open)),
            Some(Mark::Close(close)) => pieces.push(Piece::Close(close.to_owned())),
            Some(Mark::Gap) => pieces.push(Piece::Gap),
            None => pieces.push(Piece::Close(plain(c).to_string())),
        }
    }
}

fn render(pieces: Vec<Piece>) -> Option<String> {
    let mut out = String::new();
    let mut read = false;
    let mut after_open = false;
    for piece in pieces {
        match piece {
            Piece::Word(mut word) => {
                word.flush();
                if word.text.is_empty() {
                    continue;
                }
                read |= word.read;
                if !out.is_empty() && !after_open && !out.ends_with(' ') {
                    out.push(' ');
                }
                if word.proper {
                    let mut letters = word.text.chars();
                    if let Some(first) = letters.next() {
                        out.extend(first.to_uppercase());
                        out.push_str(letters.as_str());
                    }
                } else {
                    out.push_str(&word.text);
                }
                after_open = false;
            }
            Piece::Open(open) => {
                if !out.is_empty() && !after_open && !out.ends_with(' ') {
                    out.push(' ');
                }
                out.push(open);
                after_open = true;
            }
            Piece::Close(close) => {
                out.push_str(&close);
                after_open = false;
            }
            Piece::Gap => {
                if !out.is_empty() && !after_open && !out.ends_with(' ') {
                    out.push(' ');
                }
            }
        }
    }
    read.then(|| out.trim().to_owned())
}

enum Mark {
    Open(char),
    Close(&'static str),
    Gap,
}

/// Japanese marks as their plain equivalents.
fn mark(c: char) -> Option<Mark> {
    Some(match c {
        '「' | '『' => Mark::Open('"'),
        '（' | '(' => Mark::Open('('),
        '【' | '［' | '[' | '〔' => Mark::Open('['),
        '」' | '』' => Mark::Close("\""),
        '）' | ')' => Mark::Close(")"),
        '】' | '］' | ']' | '〕' => Mark::Close("]"),
        '、' | '，' | ',' => Mark::Close(","),
        '。' | '．' | '.' => Mark::Close("."),
        '？' | '?' => Mark::Close("?"),
        '！' | '!' => Mark::Close("!"),
        '…' | '‥' => Mark::Close("…"),
        '〜' | '～' | '~' => Mark::Close("~"),
        '：' | ':' => Mark::Close(":"),
        '；' | ';' => Mark::Close(";"),
        '・' | '　' | ' ' => Mark::Gap,
        _ => return None,
    })
}

/// A full-width letter, digit or sign as its plain one.
fn plain(c: char) -> char {
    match c {
        '！'..='～' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        _ => c,
    }
}

/// Whether a written vowel is the one before it held long. A written い
/// after e or i stays as written, as Hepburn writes it (sensei, oniisan).
fn lengthens(before: Option<char>, letter: char) -> bool {
    matches!(
        (before, letter),
        (Some('a'), 'ア' | 'ァ')
            | (Some('u' | 'o'), 'ウ' | 'ゥ')
            | (Some('e'), 'エ' | 'ェ')
            | (Some('o'), 'オ' | 'ォ')
    )
}

fn vowel(kana: char) -> Option<char> {
    hepburn(&kana.to_string()).and_then(|latin| latin.chars().last())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn romaji(text: &str) -> Option<String> {
        NameList::new().romaji(text)
    }

    #[test]
    fn reads_particles_and_long_vowels_as_spoken() {
        for (text, expected) in [
            (
                "先生は東京へ行こうと言った。",
                "sensei wa Tōkyō e ikō to itta.",
            ),
            (
                "お姉さんとお兄さんに大きいコーヒーを。",
                "onēsan to oniisan ni ōkii kōhī o.",
            ),
            ("原因は今夜、新聞。", "gen'in wa kon'ya, shinbun."),
        ] {
            assert_eq!(romaji(text).as_deref(), Some(expected), "{text}");
        }
    }

    #[test]
    fn keeps_endings_with_their_word_and_particles_apart() {
        for (text, expected) in [
            (
                "これは本当に綺麗でしたね！",
                "kore wa hontōni kirei deshita ne!",
            ),
            ("行かなかったんだよ。", "ikanakattan da yo."),
            (
                "食べちゃう。食べてる。見とく。",
                "tabechau. tabeteru. mitoku.",
            ),
            ("食べてほしい。読みやすい。", "tabete hoshii. yomiyasui."),
            (
                "食べればいい。食べたり飲んだり。",
                "tabereba ii. tabetari nondari.",
            ),
            ("掃除してもいいですか？", "sōji shite mo ii desu ka?"),
            ("でしょう、だろう。", "deshō, darō."),
            ("二十回くらい、3回目。", "nijūkai kurai, 3kaime."),
        ] {
            assert_eq!(romaji(text).as_deref(), Some(expected), "{text}");
        }
    }

    #[test]
    fn joins_prefixes_and_name_suffixes_and_capitalizes_names() {
        assert_eq!(
            romaji("ご主人様のお部屋から。").as_deref(),
            Some("goshujin-sama no oheya kara.")
        );
        assert_eq!(romaji("田中さん").as_deref(), Some("Tanaka-san"));
    }

    #[test]
    fn writes_marks_plainly_and_reads_a_cue_as_one_text() {
        assert_eq!(
            romaji("「大丈夫？」って\n聞いたのに…").as_deref(),
            Some("\"daijōbu?\" tte kiita noni…")
        );
        assert_eq!(romaji("はぁ…ふぅ。").as_deref(), Some("hā… fuu."));
        assert_eq!(
            romaji("これは”見本”って言うの").as_deref(),
            Some("kore wa \"mihon\" tte iu no")
        );
        assert_eq!(romaji("ＯＫ、１回だけ♪").as_deref(), Some("OK, 1kai dake♪"));
    }

    #[test]
    fn runs_a_sound_on_across_the_pieces_ipadic_cuts_it_into() {
        for (text, expected) in [
            ("えへへ、楽しい。", "ehehe, tanoshii."),
            ("ふふ…あはは", "fufu… ahaha"),
            ("わわっ、大変", "wawa, taihen"),
            ("そっか、えっと", "sokka, etto"),
            ("ちゅーだよ", "chū da yo"),
            ("話し合った", "hanashiatta"),
            ("いいじゃろう", "ii jarō"),
            ("行くならって", "iku nara tte"),
            ("寒いじゃろ？", "samui jaro?"),
            ("こういう本、ゆうべ", "kōiu hon, yūbe"),
            ("ドキッ、ペコペコ", "doki, pekopeko"),
        ] {
            assert_eq!(romaji(text).as_deref(), Some(expected), "{text}");
        }
    }

    #[test]
    fn leaves_what_it_cannot_read_as_written() {
        assert_eq!(romaji("♪"), None);
        assert_eq!(romaji(""), None);
        assert_eq!(romaji("Hello"), None);
    }
}
