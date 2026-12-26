//! File names compared as people read them.

use std::cmp::Ordering;

/// A name as two copies of one file may differ in it: case, and the width
/// forms NFKC folds in file names (full-width Latin letters, digits and
/// signs, the ideographic space, half-width katakana).
pub fn folded_name(name: &str) -> String {
    let mut folded = String::with_capacity(name.len());
    for character in name.chars() {
        match character {
            '\u{FF01}'..='\u{FF5E}' => {
                folded.push(char::from_u32(character as u32 - 0xFEE0).unwrap_or(character));
            }
            '\u{3000}' => folded.push(' '),
            '\u{FF9E}' | '\u{FF9F}' => {
                match folded
                    .chars()
                    .last()
                    .and_then(|last| sound_mark(last, character))
                {
                    Some(marked) => {
                        folded.pop();
                        folded.push(marked);
                    }
                    None if character == '\u{FF9E}' => folded.push('\u{3099}'),
                    None => folded.push('\u{309A}'),
                }
            }
            _ => folded.push(full_width_kana(character).unwrap_or(character)),
        }
    }
    folded.to_lowercase()
}

const HALF_WIDTH_KANA: &str = "｡｢｣､･ｦｧｨｩｪｫｬｭｮｯｰｱｲｳｴｵｶｷｸｹｺｻｼｽｾｿﾀﾁﾂﾃﾄﾅﾆﾇﾈﾉﾊﾋﾌﾍﾎﾏﾐﾑﾒﾓﾔﾕﾖﾗﾘﾙﾚﾛﾜﾝ";
const FULL_WIDTH_KANA: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";

pub fn full_width_kana(character: char) -> Option<char> {
    let at = HALF_WIDTH_KANA.chars().position(|kana| kana == character)?;
    FULL_WIDTH_KANA.chars().nth(at)
}

/// A kana and the sound mark after it as one letter (カ and ﾞ as ガ), when
/// they make one.
fn sound_mark(kana: char, mark: char) -> Option<char> {
    let voiced = mark == '\u{FF9E}';
    if kana == 'ウ' && voiced {
        return Some('ヴ');
    }
    let step = if "ハヒフヘホ".contains(kana) {
        if voiced { 1 } else { 2 }
    } else if voiced && "カキクケコサシスセソタチツテト".contains(kana) {
        1
    } else {
        return None;
    };
    char::from_u32(kana as u32 + step)
}

/// Numbers inside names compare by value: 2 comes before 10.
pub fn natural_cmp(left: &str, right: &str) -> Ordering {
    let left = left.to_lowercase();
    let right = right.to_lowercase();
    let mut left_index = 0;
    let mut right_index = 0;
    while left_index < left.len() && right_index < right.len() {
        let left_digit = left.as_bytes()[left_index].is_ascii_digit();
        let right_digit = right.as_bytes()[right_index].is_ascii_digit();
        if left_digit && right_digit {
            let left_end = digit_run_end(&left, left_index);
            let right_end = digit_run_end(&right, right_index);
            let left_number = left[left_index..left_end]
                .parse::<u64>()
                .unwrap_or(u64::MAX);
            let right_number = right[right_index..right_end]
                .parse::<u64>()
                .unwrap_or(u64::MAX);
            let ordering = left_number
                .cmp(&right_number)
                .then_with(|| (left_end - left_index).cmp(&(right_end - right_index)));
            if ordering != Ordering::Equal {
                return ordering;
            }
            left_index = left_end;
            right_index = right_end;
            continue;
        }
        let left_character = left[left_index..].chars().next().expect("left character");
        let right_character = right[right_index..]
            .chars()
            .next()
            .expect("right character");
        let ordering = left_character.cmp(&right_character);
        if ordering != Ordering::Equal {
            return ordering;
        }
        left_index += left_character.len_utf8();
        right_index += right_character.len_utf8();
    }
    left.len().cmp(&right.len())
}

fn digit_run_end(value: &str, start: usize) -> usize {
    value[start..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count()
        + start
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_case_and_the_width_forms_of_file_names() {
        assert_eq!(folded_name("ﾄﾗｯｸ０２"), folded_name("トラック02"));
        assert_eq!(folded_name("ﾊﾟｰﾄ　ｶﾞｲﾄﾞ"), "パート ガイド");
        assert_eq!(folded_name("ﾂﾞﾃﾞﾄﾞｳﾞ"), "ヅデドヴ");
        assert_eq!(folded_name("Ｔｒａｃｋ_A"), "track_a");
        assert_eq!(folded_name("ﾞa"), "\u{3099}a");
        assert_ne!(folded_name("トラック02"), folded_name("とらっく02"));
    }
}
