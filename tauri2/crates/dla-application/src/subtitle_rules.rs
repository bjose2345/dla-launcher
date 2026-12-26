//! The rules that turn what a speech server heard into subtitles, and the
//! checks on their English (ADR 0112). They are the rules the published
//! packs are made with, so that subtitles made on a player's PC read like
//! the published packs: a change to one is made to the other.

use std::collections::{HashMap, HashSet};

use dla_detection::full_width_kana;

/// The longest cue, in characters.
pub const CUE_LENGTH: usize = 26;
/// The longest Japanese line; a longer cue shows on two lines.
pub const LINE_LENGTH: usize = 13;
/// The widest English line; a cue has at most two.
pub const ENGLISH_WIDTH: usize = 42;
/// The step of the speech measure: 160 samples at 16 kHz.
pub const ACTIVITY_HOP: f64 = 160.0 / 16_000.0;

const SHORTEST: f64 = 0.8;
const LONGEST: f64 = 7.0;
const CHAIN: f64 = 0.3;
const SPOKEN_SHARE: f64 = 0.10;
const PUNCTUATION: [char; 6] = ['、', '。', '！', '？', '…', '」'];
const IDEOGRAPHIC_SPACE: char = '\u{3000}';
const SMALL_VOWELS: [(char, char); 5] = [
    ('ぁ', 'あ'),
    ('ぃ', 'い'),
    ('ぅ', 'う'),
    ('ぇ', 'え'),
    ('ぉ', 'お'),
];
const COMMON_WORDS: [&str; 28] = [
    "a", "an", "the", "i", "you", "me", "my", "your", "it", "is", "to", "of", "and", "so", "that",
    "this", "be", "will", "not", "do", "are", "was", "in", "on", "for", "with", "at", "just",
];

/// A cue in seconds, as the rules work on it.
#[derive(Clone, Debug, PartialEq)]
pub struct TimedText {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Where a track speaks: one flag per frame of [`Self::hop`] seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct SpeechActivity {
    pub hop: f64,
    pub frames: Vec<bool>,
}

impl SpeechActivity {
    /// From the speech-band level of each frame, in decibels: a frame
    /// speaks when it is 15 dB above the quietest tenth of the track, held
    /// over five frames.
    pub fn from_levels(levels: &[f64], hop: f64) -> Self {
        if levels.is_empty() {
            return Self {
                hop,
                frames: Vec::new(),
            };
        }
        let threshold = percentile(levels, 10.0) + 15.0;
        let loud = levels
            .iter()
            .map(|level| *level > threshold)
            .collect::<Vec<_>>();
        let frames = (0..loud.len())
            .map(|at| {
                let window = &loud[at.saturating_sub(2)..(at + 3).min(loud.len())];
                window.iter().filter(|loud| **loud).count() >= 3
            })
            .collect();
        Self { hop, frames }
    }

    /// The share of the frames of a cue that speak; none when the cue lies
    /// past the measured audio.
    fn share(&self, start: f64, end: f64) -> Option<f64> {
        let first = (start / self.hop) as usize;
        let last = ((end / self.hop) as usize)
            .max(first + 1)
            .min(self.frames.len());
        (first < last).then(|| {
            let spoken = self.frames[first..last]
                .iter()
                .filter(|spoken| **spoken)
                .count();
            spoken as f64 / (last - first) as f64
        })
    }
}

/// What each rule did to a track's cues.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CleanCounts {
    pub silence: u32,
    pub empty: u32,
    pub loops: u32,
    pub repeats: u32,
    pub merged: u32,
    pub split: u32,
    pub extended: u32,
    pub chained: u32,
    pub dotted: u32,
    pub line_breaks: u32,
    pub hard_breaks: u32,
}

/// The clean stage: cues heard in silence, empty cues, loops and
/// a third repeat go; short cues join a neighbour; long ones split; short
/// ones last 0.8 s and close gaps under 0.3 s; cues of dots alone go.
pub fn clean_cues(
    cues: &[TimedText],
    activity: Option<&SpeechActivity>,
    counts: &mut CleanCounts,
) -> Vec<TimedText> {
    let mut kept: Vec<TimedText> = Vec::new();
    for cue in cues {
        if let Some(share) = activity.and_then(|activity| activity.share(cue.start, cue.end))
            && share < SPOKEN_SHARE
        {
            counts.silence += 1;
            continue;
        }
        let mut text = full_width(&cue.text);
        if normalized(&text).is_empty() {
            counts.empty += 1;
            continue;
        }
        let collapsed = collapse_loops(&text);
        if collapsed != text {
            counts.loops += 1;
            text = collapsed;
        }
        if kept.len() > 1 {
            let same = normalized(&text);
            if same == normalized(&kept[kept.len() - 1].text)
                && same == normalized(&kept[kept.len() - 2].text)
            {
                counts.repeats += 1;
                continue;
            }
        }
        kept.push(TimedText {
            start: cue.start,
            end: cue.end,
            text,
        });
    }

    let fits = |first: &TimedText, second: &TimedText| {
        second.start - first.end <= CHAIN
            && length(&first.text) + length(&second.text) < CUE_LENGTH
            && second.end - first.start <= LONGEST
    };
    let mut at = 0;
    while at < kept.len() {
        let cue = &kept[at];
        if cue.end - cue.start < SHORTEST || length(&cue.text) <= 2 {
            if at > 0 && fits(&kept[at - 1], cue) {
                let cue = kept.remove(at);
                let previous = &mut kept[at - 1];
                previous.text.push(IDEOGRAPHIC_SPACE);
                previous.text.push_str(&cue.text);
                previous.end = cue.end;
                counts.merged += 1;
                continue;
            }
            if at + 1 < kept.len() && fits(cue, &kept[at + 1]) {
                let cue = kept.remove(at);
                let next = &mut kept[at];
                next.text = format!("{}{IDEOGRAPHIC_SPACE}{}", cue.text, next.text);
                next.start = cue.start;
                counts.merged += 1;
                continue;
            }
        }
        at += 1;
    }

    let mut split = Vec::with_capacity(kept.len());
    for cue in kept {
        let mut parts = vec![cue];
        while let Some(at) = parts
            .iter()
            .position(|part| length(&part.text) > CUE_LENGTH)
        {
            let part = parts.remove(at);
            let characters = part.text.chars().collect::<Vec<_>>();
            let cut = split_point(&characters, CUE_LENGTH, None, &mut 0);
            let first = characters[..cut].iter().collect::<String>();
            let second = characters[cut..].iter().collect::<String>();
            let middle =
                part.start + (part.end - part.start) * cut as f64 / characters.len() as f64;
            parts.insert(
                at,
                TimedText {
                    start: middle,
                    end: part.end,
                    text: second,
                },
            );
            parts.insert(
                at,
                TimedText {
                    start: part.start,
                    end: middle,
                    text: first,
                },
            );
            counts.split += 1;
        }
        split.extend(parts);
    }

    for at in 0..split.len() {
        let next = split
            .get(at + 1)
            .map_or(split[at].end + 10.0, |next| next.start);
        let cue = &mut split[at];
        if cue.end - cue.start < SHORTEST {
            cue.end = (cue.start + SHORTEST).min(next);
            counts.extended += 1;
        }
        if 0.0 < next - cue.end && next - cue.end < CHAIN {
            cue.end = next;
            counts.chained += 1;
        }
        cue.text = cue.text.trim_matches(IDEOGRAPHIC_SPACE).to_owned();
    }
    let before = split.len();
    split.retain(|cue| !normalized(&cue.text).is_empty());
    counts.dotted += (before - split.len()) as u32;
    split
}

/// Each cue as shown: a cue longer than one line on two lines of about
/// half each, cut after punctuation or where a word starts.
/// `word_starts` gives the character offsets where words start in a line.
pub fn break_lines(
    texts: &[String],
    word_starts: &dyn Fn(&str) -> Vec<usize>,
    counts: &mut CleanCounts,
) -> Vec<String> {
    texts
        .iter()
        .map(|text| {
            let plain = length_without_spaces(text);
            if plain <= LINE_LENGTH {
                return text.clone();
            }
            let characters = text.chars().collect::<Vec<_>>();
            let starts = word_starts(&text.replace('\n', " "));
            let cut = split_point(
                &characters,
                LINE_LENGTH.max(plain.div_ceil(2)),
                Some(&starts),
                &mut counts.hard_breaks,
            );
            counts.line_breaks += 1;
            let first = characters[..cut].iter().collect::<String>();
            let second = characters[cut..].iter().collect::<String>();
            format!(
                "{}\n{}",
                first.trim_end_matches(IDEOGRAPHIC_SPACE),
                second.trim_start_matches(IDEOGRAPHIC_SPACE)
            )
        })
        .collect()
}

/// Where to cut a text into two pieces of at most `limit` characters, the
/// ideographic space not counted: after punctuation, else where a word
/// starts (or, without word starts, where hiragana meets kanji or
/// katakana); the cut nearest the middle wins; else a hard cut, counted.
fn split_point(
    text: &[char],
    limit: usize,
    word_starts: Option<&[usize]>,
    hard_breaks: &mut u32,
) -> usize {
    let size = text.len();
    let mut spaces = Vec::with_capacity(size + 1);
    spaces.push(0);
    for character in text {
        spaces.push(spaces[spaces.len() - 1] + usize::from(*character == IDEOGRAPHIC_SPACE));
    }
    let plain = |from: usize, to: usize| (to - from) - (spaces[to] - spaces[from]);
    let fits = |at: usize| plain(0, at) <= limit && plain(at, size) <= limit;
    let inside = |at: usize| 2 <= at && at + 2 <= size;
    let nearest = |candidates: &mut dyn Iterator<Item = usize>| {
        candidates.min_by_key(|at| (2 * at).abs_diff(size))
    };
    let punctuation = (0..size.saturating_sub(1))
        .filter(|&at| PUNCTUATION.contains(&text[at]) || text[at] == IDEOGRAPHIC_SPACE)
        .map(|at| at + 1)
        .filter(|&at| inside(at))
        .collect::<Vec<_>>();
    let words = match word_starts {
        Some(starts) => starts
            .iter()
            .copied()
            .filter(|&at| inside(at))
            .collect::<Vec<_>>(),
        None => (2..size.saturating_sub(1))
            .filter(|&at| kind(text[at - 1]) == 'h' && matches!(kind(text[at]), 'K' | 'k'))
            .collect(),
    };
    for candidates in [&punctuation, &words] {
        if let Some(at) = nearest(&mut candidates.iter().copied().filter(|&at| fits(at))) {
            return at;
        }
    }
    *hard_breaks += 1;
    nearest(&mut (1..size).filter(|&at| fits(at)))
        .unwrap_or_else(|| limit.min(round_half_even(size as f64 / 2.0)).max(1))
}

fn kind(character: char) -> char {
    match character {
        '\u{3041}'..='\u{309f}' => 'h',
        '\u{30a1}'..='\u{30ff}' => 'k',
        '\u{4e00}'..='\u{9fff}' | '々' | '〆' => 'K',
        _ => 'o',
    }
}

fn round_half_even(value: f64) -> usize {
    let floor = value.floor();
    let rounded = if value - floor == 0.5 {
        if floor % 2.0 == 0.0 {
            floor
        } else {
            floor + 1.0
        }
    } else {
        value.round()
    };
    rounded as usize
}

fn length(text: &str) -> usize {
    text.chars().count()
}

fn length_without_spaces(text: &str) -> usize {
    text.chars()
        .filter(|character| *character != IDEOGRAPHIC_SPACE)
        .count()
}

/// Full-width punctuation and no spaces, as Japanese subtitles write it.
fn full_width(text: &str) -> String {
    text.replace("...", "…")
        .chars()
        .filter_map(|character| match character {
            '!' => Some('！'),
            '?' => Some('？'),
            ',' => Some('、'),
            character if is_space(character) => None,
            character => Some(character),
        })
        .collect()
}

fn is_space(character: char) -> bool {
    character.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&character)
}

/// A run of one to eight characters said four times or more, kept three
/// times: a speech model that loops repeats a piece without end.
fn collapse_loops(text: &str) -> String {
    let characters = text.chars().collect::<Vec<_>>();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < characters.len() {
        let looped = (1..=8)
            .take_while(|unit| at + unit <= characters.len())
            .find_map(|unit| {
                let piece = &characters[at..at + unit];
                let mut end = at + unit;
                let mut repeats = 0;
                while end + unit <= characters.len() && characters[end..end + unit] == *piece {
                    repeats += 1;
                    end += unit;
                }
                (repeats >= 3).then_some((unit, end))
            });
        match looped {
            Some((unit, end)) => {
                for _ in 0..3 {
                    out.extend(&characters[at..at + unit]);
                }
                at = end;
            }
            None => {
                out.push(characters[at]);
                at += 1;
            }
        }
    }
    out
}

/// The form two cues are compared in: no brackets' contents, hiragana for
/// katakana, large vowels for small ones, letters and digits only.
pub fn normalized(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0_usize;
    for character in text.chars() {
        match character {
            '（' | '(' => {
                depth += 1;
                continue;
            }
            '）' | ')' => {
                depth = depth.saturating_sub(1);
                continue;
            }
            _ if depth > 0 => continue,
            _ => {}
        }
        let mut character = compatible(character);
        if ('ァ'..='ヶ').contains(&character) {
            character = char::from_u32(character as u32 - 0x60).unwrap_or(character);
        }
        if let Some((_, large)) = SMALL_VOWELS.iter().find(|(small, _)| *small == character) {
            character = *large;
        }
        if character.is_alphanumeric() && !matches!(character, 'ー' | '〜' | '~') {
            out.push(character);
        }
    }
    out
}

/// The compatibility form of a character as far as cues use them:
/// full-width Latin letters, digits and signs, and half-width katakana.
fn compatible(character: char) -> char {
    match character {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(character as u32 - 0xFEE0).unwrap_or(character),
        '\u{3000}' => ' ',
        _ => full_width_kana(character).unwrap_or(character),
    }
}

/// An English cue in lines: one if it fits, else two cut at the space
/// nearest the middle that keeps both within the width, else as many as
/// the words need.
pub fn wrap_english(text: &str) -> Vec<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let characters = text.chars().collect::<Vec<_>>();
    if characters.len() <= ENGLISH_WIDTH {
        return vec![text];
    }
    let middle = characters.len() / 2;
    let best = (0..characters.len())
        .filter(|&at| {
            characters[at] == ' '
                && at <= ENGLISH_WIDTH
                && characters.len() - at - 1 <= ENGLISH_WIDTH
        })
        .min_by_key(|at| at.abs_diff(middle));
    if let Some(at) = best {
        return vec![
            characters[..at].iter().collect(),
            characters[at + 1..].iter().collect(),
        ];
    }
    let mut lines: Vec<String> = Vec::new();
    for word in text.split(' ') {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= ENGLISH_WIDTH => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

/// Cues whose English in a batch belongs to the cue beside them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShiftRun {
    /// The first and last cue of the run, as numbered in the track.
    pub first: usize,
    pub last: usize,
    /// `1` when the cues carry the next cue's English, `-1` the one before.
    pub offset: i8,
}

/// The cue numbers that take the English made one cue at a time: every cue
/// of a shifted run, with one cue either side.
pub fn shifted_cues(runs: &[ShiftRun]) -> HashSet<usize> {
    runs.iter()
        .flat_map(|run| run.first.saturating_sub(1)..=run.last + 1)
        .collect()
}

/// The shift guard: `sent` holds, in track order, each cue sent in a batch
/// with its number, its English from the batch and its English made alone.
/// A run is three or more of five neighbouring cues whose batch English
/// reads like the lone English of the cue beside them, all on one side;
/// reflows that trade halves of a sentence point both ways and are left.
pub fn shift_runs(sent: &[(usize, String, String)]) -> Vec<ShiftRun> {
    let offsets = (0..sent.len())
        .map(|at| {
            let batch = &sent[at].1;
            let own = similar(batch, &sent[at].2);
            let mut best = 0_i8;
            for offset in [1_i8, -1] {
                let Some(other) = at.checked_add_signed(isize::from(offset)) else {
                    continue;
                };
                if other >= sent.len() {
                    continue;
                }
                let other = similar(batch, &sent[other].2);
                if other >= own + 0.15 && other >= 0.3 {
                    best = offset;
                }
            }
            best
        })
        .collect::<Vec<_>>();
    let mut runs = Vec::new();
    let mut at = 0;
    while at < offsets.len() {
        let offset = offsets[at];
        let window = &offsets[at..(at + 5).min(offsets.len())];
        if offset != 0 && window.iter().filter(|other| **other == offset).count() >= 3 {
            let mut end = at;
            while end + 1 < offsets.len()
                && (offsets[end + 1] == offset
                    || (end + 2 < offsets.len() && offsets[end + 2] == offset))
            {
                end += if offsets[end + 1] == offset { 1 } else { 2 };
            }
            runs.push(ShiftRun {
                first: sent[at].0,
                last: sent[end].0,
                offset,
            });
            at = end + 1;
        } else {
            at += 1;
        }
    }
    runs
}

/// How alike two English lines read: the share of their words in common
/// (common words left out), or their letters' likeness less 0.2.
fn similar(first: &str, second: &str) -> f64 {
    let words = |text: &str| {
        let lower = text.to_lowercase();
        lower
            .split(|character: char| !(character.is_ascii_lowercase() || character == '\''))
            .filter(|word| !word.is_empty() && !COMMON_WORDS.contains(word))
            .map(str::to_owned)
            .collect::<HashSet<_>>()
    };
    let (first_words, second_words) = (words(first), words(second));
    let union = first_words.union(&second_words).count();
    let shared = if union == 0 {
        0.0
    } else {
        first_words.intersection(&second_words).count() as f64 / union as f64
    };
    let letters = |text: &str| {
        text.to_lowercase()
            .chars()
            .filter(|character| character.is_ascii_lowercase() || *character == ' ')
            .collect::<String>()
            .trim()
            .chars()
            .collect::<Vec<_>>()
    };
    shared.max(matching_ratio(&letters(first), &letters(second)) - 0.2)
}

/// Twice the characters two texts have in common in order, over their
/// length: the measure of Python's `difflib.SequenceMatcher.ratio`.
fn matching_ratio(first: &[char], second: &[char]) -> f64 {
    let total = first.len() + second.len();
    if total == 0 {
        return 1.0;
    }
    let mut places: HashMap<char, Vec<usize>> = HashMap::new();
    for (at, character) in second.iter().enumerate() {
        places.entry(*character).or_default().push(at);
    }
    if second.len() >= 200 {
        let popular = second.len() / 100 + 1;
        places.retain(|_, at| at.len() <= popular);
    }
    let mut matched = 0;
    let mut pending = vec![(0, first.len(), 0, second.len())];
    while let Some((first_low, first_high, second_low, second_high)) = pending.pop() {
        let (at_first, at_second, size) = longest_match(
            first,
            second,
            &places,
            (first_low, first_high),
            (second_low, second_high),
        );
        if size == 0 {
            continue;
        }
        matched += size;
        if first_low < at_first && second_low < at_second {
            pending.push((first_low, at_first, second_low, at_second));
        }
        if at_first + size < first_high && at_second + size < second_high {
            pending.push((at_first + size, first_high, at_second + size, second_high));
        }
    }
    2.0 * matched as f64 / total as f64
}

fn longest_match(
    first: &[char],
    second: &[char],
    places: &HashMap<char, Vec<usize>>,
    (first_low, first_high): (usize, usize),
    (second_low, second_high): (usize, usize),
) -> (usize, usize, usize) {
    let (mut best_first, mut best_second, mut best_size) = (first_low, second_low, 0);
    let mut lengths: HashMap<usize, usize> = HashMap::new();
    for (at, character) in first.iter().enumerate().take(first_high).skip(first_low) {
        let mut next = HashMap::new();
        for &place in places.get(character).map_or(&[][..], Vec::as_slice) {
            if place < second_low {
                continue;
            }
            if place >= second_high {
                break;
            }
            let size = place
                .checked_sub(1)
                .and_then(|before| lengths.get(&before))
                .copied()
                .unwrap_or(0)
                + 1;
            next.insert(place, size);
            if size > best_size {
                best_first = at + 1 - size;
                best_second = place + 1 - size;
                best_size = size;
            }
        }
        lengths = next;
    }
    while best_first > first_low
        && best_second > second_low
        && first[best_first - 1] == second[best_second - 1]
    {
        best_first -= 1;
        best_second -= 1;
        best_size += 1;
    }
    while best_first + best_size < first_high
        && best_second + best_size < second_high
        && first[best_first + best_size] == second[best_second + best_size]
    {
        best_size += 1;
    }
    (best_first, best_second, best_size)
}

/// The cues of an SRT or WebVTT text, in the order written; a cue without
/// text or with times that cannot be read is left out.
pub fn read_timed_text(text: &str) -> Vec<TimedText> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut cues = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    for line in text.trim().split('\n').chain(std::iter::once("")) {
        if !line.trim().is_empty() {
            block.push(line);
            continue;
        }
        if let Some(at) = block.iter().position(|line| line.contains("-->"))
            && let Some(cue) = timed_block(block[at], &block[at + 1..])
        {
            cues.push(cue);
        }
        block.clear();
    }
    cues
}

fn timed_block(timing: &str, lines: &[&str]) -> Option<TimedText> {
    let (start, end) = timing.split_once("-->")?;
    let start = seconds(start.trim().split(' ').next()?)?;
    let end = seconds(end.trim().split(' ').next()?)?;
    let text = lines.join("\n").trim().to_owned();
    (!text.is_empty()).then_some(TimedText { start, end, text })
}

fn seconds(stamp: &str) -> Option<f64> {
    let parts = stamp.trim().split(':').collect::<Vec<_>>();
    let (hours, minutes, rest) = match parts.as_slice() {
        [hours, minutes, rest] => (
            hours.parse::<u64>().ok()?,
            minutes.parse::<u64>().ok()?,
            *rest,
        ),
        [minutes, rest] => (0, minutes.parse::<u64>().ok()?, *rest),
        _ => return None,
    };
    let rest = rest.replace(',', ".").parse::<f64>().ok()?;
    Some((hours * 3600 + minutes * 60) as f64 + rest)
}

/// A time as WebVTT writes it, `HH:MM:SS.mmm`.
pub fn stamp(seconds: f64) -> String {
    let hours = (seconds / 3600.0).floor() as u64;
    let minutes = ((seconds % 3600.0) / 60.0).floor() as u64;
    format!("{hours:02}:{minutes:02}:{:06.3}", seconds % 60.0)
}

/// A WebVTT file of the cues.
pub fn web_vtt(cues: &[TimedText]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for cue in cues {
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            stamp(cue.start),
            stamp(cue.end),
            cue.text
        ));
    }
    out
}

fn percentile(values: &[f64], percent: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let index = percent / 100.0 * (sorted.len() - 1) as f64;
    let low = index.floor() as usize;
    let high = (low + 1).min(sorted.len() - 1);
    let fraction = index - low as f64;
    let (below, above) = (sorted[low], sorted[high]);
    if fraction >= 0.5 {
        above - (above - below) * (1.0 - fraction)
    } else {
        below + (above - below) * fraction
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(start: f64, end: f64, text: &str) -> TimedText {
        TimedText {
            start,
            end,
            text: text.to_owned(),
        }
    }

    fn texts(cues: &[TimedText]) -> Vec<&str> {
        cues.iter().map(|cue| cue.text.as_str()).collect()
    }

    #[test]
    fn writes_punctuation_full_width_and_drops_spaces() {
        let mut counts = CleanCounts::default();
        let cleaned = clean_cues(&[cue(0.0, 2.0, "ねえ, 聞いて... 本当?")], None, &mut counts);
        assert_eq!(texts(&cleaned), ["ねえ、聞いて…本当？"]);
    }

    #[test]
    fn drops_cues_heard_in_silence_and_cues_without_letters() {
        let mut levels = vec![-80.0; 400];
        for level in &mut levels[100..200] {
            *level = -20.0;
        }
        let activity = SpeechActivity::from_levels(&levels, 0.01);
        let mut counts = CleanCounts::default();
        let cleaned = clean_cues(
            &[
                cue(1.0, 2.0, "こんにちは"),
                cue(2.5, 3.5, "ありがとう"),
                cue(10.0, 11.0, "……。"),
            ],
            Some(&activity),
            &mut counts,
        );
        assert_eq!(texts(&cleaned), ["こんにちは"]);
        assert_eq!((counts.silence, counts.empty), (1, 1));
    }

    #[test]
    fn keeps_a_loop_three_times_and_drops_a_third_repeat() {
        let mut counts = CleanCounts::default();
        let cleaned = clean_cues(
            &[
                cue(0.0, 2.0, "すきすきすきすきすきだよ"),
                cue(3.0, 5.0, "おやすみなさい"),
                cue(6.0, 8.0, "おやすみなさい。"),
                cue(9.0, 11.0, "オヤスミナサイ"),
            ],
            None,
            &mut counts,
        );
        assert_eq!(
            texts(&cleaned),
            ["すきすきすきだよ", "おやすみなさい", "おやすみなさい。"]
        );
        assert_eq!((counts.loops, counts.repeats), (1, 1));
    }

    #[test]
    fn joins_a_short_cue_to_its_neighbour_and_lengthens_short_ones() {
        let mut counts = CleanCounts::default();
        let cleaned = clean_cues(
            &[
                cue(0.0, 1.5, "ふふっ"),
                cue(1.6, 1.9, "ねえ"),
                cue(5.0, 5.3, "うん、そうだよね"),
                cue(9.0, 11.0, "次は耳かきをしますね"),
            ],
            None,
            &mut counts,
        );
        assert_eq!(cleaned[0], cue(0.0, 1.9, "ふふっ\u{3000}ねえ"));
        assert_eq!(cleaned[1], cue(5.0, 5.8, "うん、そうだよね"));
        assert_eq!((counts.merged, counts.extended), (1, 1));
    }

    #[test]
    fn closes_a_short_gap_to_the_next_cue() {
        let mut counts = CleanCounts::default();
        let cleaned = clean_cues(
            &[
                cue(0.0, 2.0, "今日はお疲れさまでした"),
                cue(2.2, 4.0, "ゆっくり休んでくださいね"),
            ],
            None,
            &mut counts,
        );
        assert_eq!(cleaned[0].end, 2.2);
        assert_eq!(counts.chained, 1);
    }

    #[test]
    fn splits_a_long_cue_after_punctuation_and_shares_its_time() {
        let mut counts = CleanCounts::default();
        let text = "今日はとても寒いので、温かいお茶を淹れてきましたよ、一緒に飲みましょう";
        let cleaned = clean_cues(&[cue(0.0, 7.0, text)], None, &mut counts);
        assert_eq!(
            texts(&cleaned),
            [
                "今日はとても寒いので、",
                "温かいお茶を淹れてきましたよ、一緒に飲みましょう"
            ]
        );
        let cut = 11.0 / text.chars().count() as f64;
        assert!((cleaned[0].end - 7.0 * cut).abs() < 1e-9);
        assert_eq!(counts.split, 1);
    }

    #[test]
    fn breaks_a_long_cue_into_two_lines_where_a_word_starts() {
        let mut counts = CleanCounts::default();
        let shown = break_lines(
            &[
                "短いです".to_owned(),
                "ゆっくり休んでくださいね明日も".to_owned(),
                "今日はお疲れさまでした、ゆっくり".to_owned(),
            ],
            &|line: &str| {
                if line.starts_with("ゆっくり") {
                    vec![4, 7, 12]
                } else {
                    Vec::new()
                }
            },
            &mut counts,
        );
        assert_eq!(shown[0], "短いです");
        assert_eq!(shown[1], "ゆっくり休んで\nくださいね明日も");
        assert_eq!(shown[2], "今日はお疲れさまでした、\nゆっくり");
        assert_eq!((counts.line_breaks, counts.hard_breaks), (2, 0));
    }

    #[test]
    fn wraps_english_at_the_space_nearest_the_middle() {
        assert_eq!(wrap_english("Short line."), ["Short line."]);
        assert_eq!(
            wrap_english("I made some warm tea for you, so let's drink it together slowly."),
            [
                "I made some warm tea for you, so",
                "let's drink it together slowly."
            ]
        );
    }

    #[test]
    fn finds_a_run_of_english_shifted_by_one_cue() {
        let lines = [
            "Welcome home, you must be tired.",
            "Let me take your coat for you.",
            "Sit down on the sofa and rest.",
            "I will make some warm tea now.",
            "Here, drink it while it is hot.",
            "Good night, sleep well tonight.",
        ];
        let sent = (0..lines.len())
            .map(|at| {
                let batch = lines.get(at + 1).copied().unwrap_or(lines[at]);
                (at + 10, batch.to_owned(), lines[at].to_owned())
            })
            .collect::<Vec<_>>();
        let runs = shift_runs(&sent);
        assert_eq!(
            runs,
            [ShiftRun {
                first: 10,
                last: 14,
                offset: 1
            }]
        );
        assert_eq!(shifted_cues(&runs).len(), 7);
        let steady = (0..lines.len())
            .map(|at| (at, lines[at].to_owned(), lines[at].to_owned()))
            .collect::<Vec<_>>();
        assert!(shift_runs(&steady).is_empty());
    }

    #[test]
    fn measures_likeness_as_python_difflib_does() {
        let ratio = |first: &str, second: &str| {
            matching_ratio(
                &first.chars().collect::<Vec<_>>(),
                &second.chars().collect::<Vec<_>>(),
            )
        };
        assert!((ratio("abcd", "bcde") - 0.75).abs() < 1e-12);
        assert!((ratio("private thread", "private threat") - 13.0 / 14.0).abs() < 1e-12);
        assert_eq!(ratio("", ""), 1.0);
    }

    #[test]
    fn reads_srt_and_webvtt_and_writes_webvtt() {
        let srt = "\u{feff}1\r\n00:00:01,500 --> 00:00:03,250\r\nこんにちは\r\n\r\n2\r\n00:01:02,000 --> 00:01:04,000\r\n\r\n";
        assert_eq!(read_timed_text(srt), [cue(1.5, 3.25, "こんにちは")]);
        let vtt = "WEBVTT\n\n00:05.000 --> 00:06.500 align:start\nおはよう\nございます\n\n";
        let cues = read_timed_text(vtt);
        assert_eq!(cues, [cue(5.0, 6.5, "おはよう\nございます")]);
        assert_eq!(
            web_vtt(&[cue(3725.25, 3726.0, "はい")]),
            "WEBVTT\n\n01:02:05.250 --> 01:02:06.000\nはい\n\n"
        );
    }

    #[test]
    fn holds_speech_over_five_frames_above_the_quiet_tenth() {
        let mut levels = vec![-60.0; 20];
        levels[5] = -30.0;
        levels[10..13].fill(-30.0);
        let activity = SpeechActivity::from_levels(&levels, 0.01);
        assert!(!activity.frames[5]);
        assert_eq!(
            activity.frames[8..15],
            [false, false, true, true, true, false, false]
        );
    }
}
