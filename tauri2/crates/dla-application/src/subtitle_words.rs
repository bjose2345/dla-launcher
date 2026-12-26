//! The player's word list of a work (ADR 0119): how names and words are
//! written in the subtitles his AI makes. His own state, beside his
//! corrections and apart from the subtitles.

use dla_domain::installation::InstallationId;
use serde::{Deserialize, Serialize};

use crate::media::MediaError;

pub const MOST_WORDS: usize = 100;
pub const LONGEST_WORD: usize = 60;
/// Speech models read only the last few hundred tokens of a prompt, and a
/// Japanese character takes one or two.
const LONGEST_HINT: usize = 120;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleWord {
    pub japanese: String,
    pub english: String,
}

pub trait SubtitleWordStore: Send + Sync {
    fn read_subtitle_words(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<SubtitleWord>, MediaError>;
    /// Keeps exactly these for the work, in this order: all or nothing.
    fn save_subtitle_words(
        &self,
        installation_id: &InstallationId,
        words: &[SubtitleWord],
    ) -> Result<(), MediaError>;
}

/// The list as it is kept: one line and no outer spaces in each word, both
/// sides filled, and a Japanese word once, where it first stood and written
/// as it was last.
pub fn tidy(words: &[SubtitleWord]) -> Vec<SubtitleWord> {
    let mut kept = Vec::<SubtitleWord>::new();
    for word in words {
        let word = SubtitleWord {
            japanese: one_line(&word.japanese),
            english: one_line(&word.english),
        };
        if word.japanese.is_empty() || word.english.is_empty() {
            continue;
        }
        if let Some(earlier) = kept.iter_mut().find(|kept| kept.japanese == word.japanese) {
            earlier.english = word.english;
        } else if kept.len() < MOST_WORDS {
            kept.push(word);
        }
    }
    kept
}

/// The Japanese words as the speech server is told them, whole words from
/// the top of the list; none for an empty list.
pub fn hint(words: &[SubtitleWord]) -> Option<String> {
    let mut hint = String::new();
    for word in words {
        let length = hint.chars().count() + word.japanese.chars().count() + 1;
        if length > LONGEST_HINT {
            break;
        }
        if !hint.is_empty() {
            hint.push('、');
        }
        hint.push_str(&word.japanese);
    }
    (!hint.is_empty()).then_some(hint)
}

fn one_line(text: &str) -> String {
    let spaced = text
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect::<String>();
    let line = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let short = line.chars().take(LONGEST_WORD).collect::<String>();
    short.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(japanese: &str, english: &str) -> SubtitleWord {
        SubtitleWord {
            japanese: japanese.to_owned(),
            english: english.to_owned(),
        }
    }

    #[test]
    fn keeps_both_sides_trimmed_and_a_japanese_word_once() {
        assert_eq!(
            tidy(&[
                word("  星見亭\u{3000}", " Hoshimi\r\n  Inn "),
                word("鈴", ""),
                word("", "Bell"),
                word("茶葉", "tea leaves"),
                word("星見亭", "Stargazer Inn"),
            ]),
            [word("星見亭", "Stargazer Inn"), word("茶葉", "tea leaves")]
        );
    }

    #[test]
    fn stops_at_the_longest_word_and_the_most_words() {
        let many = (0..MOST_WORDS + 5)
            .map(|at| word(&format!("語{at}"), "word"))
            .chain([word("語0", "first")])
            .collect::<Vec<_>>();
        let kept = tidy(&many);
        assert_eq!(kept.len(), MOST_WORDS);
        assert_eq!(kept[0], word("語0", "first"));

        let long = tidy(&[word(&"あ".repeat(80), &"a".repeat(80))]);
        assert_eq!(long[0].japanese.chars().count(), LONGEST_WORD);
        assert_eq!(long[0].english.chars().count(), LONGEST_WORD);
    }

    #[test]
    fn hints_whole_words_from_the_top_of_the_list() {
        assert_eq!(hint(&[]), None);
        assert_eq!(
            hint(&[word("星見亭", "Hoshimi Inn"), word("鈴", "Suzu")]).as_deref(),
            Some("星見亭、鈴")
        );
        let long = (0..10)
            .map(|at| word(&format!("{at}{}", "あ".repeat(29)), "a"))
            .collect::<Vec<_>>();
        let hint = hint(&long).unwrap();
        assert!(hint.chars().count() <= LONGEST_HINT);
        assert_eq!(hint.split('、').count(), 3);
    }
}
