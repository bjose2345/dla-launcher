//! Where a Japanese subtitle line may break (ADR 0112), by the IPADIC
//! segmenter the name list already loads: a word that opens a phrase starts
//! one; suffixes, particles, auxiliaries and dependent words stay with the
//! word before them. The published packs break lines the same way.

use std::borrow::Cow;

use dla_application::made_subtitles::WordStarts;

use crate::NameList;

const OPENING_PARTS: [&str; 9] = [
    "名詞",
    "動詞",
    "形容詞",
    "副詞",
    "連体詞",
    "接続詞",
    "感動詞",
    "接頭詞",
    "UNK",
];

impl WordStarts for NameList {
    fn word_starts(&self, line: &str) -> Vec<usize> {
        let Some(segmenter) = self.segmenter() else {
            return Vec::new();
        };
        let Ok(mut tokens) = segmenter.segment(Cow::Borrowed(line)) else {
            return Vec::new();
        };
        let mut starts = Vec::new();
        let mut after_prefix = false;
        for token in tokens.iter_mut() {
            let at = line[..token.byte_start].chars().count();
            let details = token.details();
            let part = details.first().copied().unwrap_or_default();
            let sub = details.get(1).copied().unwrap_or_default();
            let opens =
                OPENING_PARTS.contains(&part) && !matches!(sub, "非自立" | "接尾") && !after_prefix;
            if opens && at > 0 {
                starts.push(at);
            }
            after_prefix = part == "接頭詞";
        }
        starts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaks_before_words_and_keeps_particles_with_them() {
        let names = NameList::new();
        let starts = names.word_starts("温かいお茶を淹れてきました");
        assert!(starts.contains(&3), "{starts:?}");
        assert!(!starts.contains(&5), "{starts:?}");
        assert!(starts.iter().all(|at| *at > 0));
        assert!(names.word_starts("").is_empty());
    }
}
