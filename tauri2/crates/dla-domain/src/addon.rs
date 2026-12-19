//! Works that need another work to be played: downloadable content, patches
//! and translation patches. The catalog's relations say which work is an
//! add-on and which is its base; nothing is guessed from titles or files.

/// Relation types whose child needs its parent, the base work, to be
/// played. Every other type, such as a store bonus, a translation, a side
/// story or another version, plays alone.
pub const RELATIONS_THAT_NEED_THE_BASE: [&str; 4] =
    ["dlc", "patch", "live2d_patch", "ai_translation"];

/// Whether the child of a relation of this type needs its parent to play.
pub fn needs_its_base(relation_type_code: &str) -> bool {
    base_relation_type(relation_type_code).is_some()
}

/// The relation type as [`RELATIONS_THAT_NEED_THE_BASE`] writes it, when its
/// child needs its parent; None for every other type.
pub fn base_relation_type(relation_type_code: &str) -> Option<&'static str> {
    let code = relation_type_code.trim();
    RELATIONS_THAT_NEED_THE_BASE
        .into_iter()
        .find(|kind| kind.eq_ignore_ascii_case(code))
}

const READ_FIRST_LATIN: [&str; 1] = ["readme"];
const READ_FIRST_WORDS: [&str; 4] = ["お読み", "必読", "はじめに", "初めに"];
const HOW_TO_LATIN: [&str; 4] = ["howto", "instruction", "guide", "quickstart"];
const HOW_TO_WORDS: [&str; 11] = [
    "結合方法",
    "結合手順",
    "適用方法",
    "適用の仕方",
    "導入方法",
    "使い方",
    "使用方法",
    "遊び方",
    "当て方",
    "手順",
    "如何",
];
const ABOUT_LATIN: [&str; 1] = ["manual"];
const ABOUT_WORDS: [&str; 3] = ["説明", "说明", "說明"];
const OTHER_LANGUAGE_TAGS: [&str; 9] = [
    "cn", "zh", "tw", "kr", "ko", "chinese", "korean", "hans", "hant",
];
const OTHER_LANGUAGE_WORDS: [&str; 4] = ["中文", "简体", "繁體", "한국어"];
const README_EXTENSIONS: [&str; 4] = ["txt", "htm", "html", "pdf"];

/// How well a file reads as the instructions that come with a work, as a
/// key that sorts the best first.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ReadmeRank {
    /// 0 for "read me first" names, 1 for "how to" names, 2 for manuals.
    kind: u8,
    /// A name tagged for a language other than English or Japanese comes
    /// after the others.
    other_language: bool,
    depth: usize,
    name_length: usize,
    path: String,
}

impl ReadmeRank {
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// The rank of `path` (with `/` between folders) as a readme: a text, web
/// page or PDF file whose name says it is to be read first, says how to use
/// or apply the work, or is a manual. None for any other file.
pub fn readme_rank(path: &str) -> Option<ReadmeRank> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (stem, extension) = name.rsplit_once('.')?;
    if !README_EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(extension))
    {
        return None;
    }
    let stem = narrow_ascii(stem).to_lowercase();
    let joined = stem
        .chars()
        .filter(|character| {
            !matches!(character, ' ' | '_' | '-' | '.') && !character.is_whitespace()
        })
        .collect::<String>();
    let named = |latin: &[&str], words: &[&str]| {
        latin.iter().any(|word| joined.contains(word))
            || words.iter().any(|word| stem.contains(word))
    };
    let kind = if named(&READ_FIRST_LATIN, &READ_FIRST_WORDS) {
        0
    } else if named(&HOW_TO_LATIN, &HOW_TO_WORDS) {
        1
    } else if named(&ABOUT_LATIN, &ABOUT_WORDS) {
        2
    } else {
        return None;
    };
    let other_language = stem
        .split(|character: char| !character.is_ascii_alphanumeric())
        .any(|token| OTHER_LANGUAGE_TAGS.contains(&token))
        || OTHER_LANGUAGE_WORDS.iter().any(|word| stem.contains(word));
    Some(ReadmeRank {
        kind,
        other_language,
        depth: path.matches('/').count(),
        name_length: name.chars().count(),
        path: path.to_owned(),
    })
}

/// Full-width Latin letters, digits and signs as their ASCII forms, as
/// Japanese file names often write them.
fn narrow_ascii(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '\u{FF01}'..='\u{FF5E}' => {
                char::from_u32(u32::from(character) - 0xFEE0).unwrap_or(character)
            }
            '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_downloadable_content_and_patches_need_their_base() {
        for kind in ["dlc", "patch", "live2d_patch", "ai_translation", " DLC "] {
            assert!(needs_its_base(kind), "{kind}");
        }
        for kind in [
            "bonus",
            "translation",
            "side_ver",
            "complete_ver",
            "cg_ver",
            "video_ver",
            "game_ver",
            "soundtrack",
            "demo",
            "",
            "dlc_ver",
        ] {
            assert!(!needs_its_base(kind), "{kind}");
        }
    }

    #[test]
    fn a_relation_type_that_needs_the_base_is_named_as_the_list_writes_it() {
        assert_eq!(base_relation_type(" DLC "), Some("dlc"));
        assert_eq!(base_relation_type("Live2D_Patch"), Some("live2d_patch"));
        assert_eq!(base_relation_type("AI_TRANSLATION"), Some("ai_translation"));
        assert_eq!(base_relation_type("bonus"), None);
    }

    #[test]
    fn readmes_are_known_by_their_names_and_kinds_of_file() {
        for path in [
            "readme.txt",
            "Pack/README_DLC.txt",
            "Pack/Read Me DLC  EN.txt",
            "Pack/read_me.txt",
            "Pack/ＲＥＡＤＭＥ.txt",
            "Pack/お読みください.txt",
            "Pack/【必読】パッチの当て方.txt",
            "Pack/はじめにお読み下さい.txt",
            "Pack/結合方法_追加データ.txt",
            "Pack/DLCの適用方法.pdf",
            "Pack/How to apply the patch.pdf",
            "Pack/quickstart.pdf",
            "Pack/MANUAL.txt",
            "Pack/説明書.txt",
            "Pack/説明書（適用方法）.html",
        ] {
            assert!(readme_rank(path).is_some(), "{path}");
        }
        for path in [
            "readme.exe",
            "readme",
            "Pack/index.html",
            "Pack/credits.html",
            "Pack/更新履歴.txt",
            "Pack/data/Map001.txt",
            "Pack/readme.png",
            "Pack/manual.docx",
        ] {
            assert!(readme_rank(path).is_none(), "{path}");
        }
    }

    #[test]
    fn the_best_readme_comes_first() {
        let best = |paths: &[&str]| {
            paths
                .iter()
                .filter_map(|path| readme_rank(path))
                .min()
                .map(|rank| rank.path().to_owned())
        };
        assert_eq!(
            best(&[
                "Pack/manual.txt",
                "Pack/sub/readme.txt",
                "Pack/How to install.txt"
            ]),
            Some("Pack/sub/readme.txt".to_owned()),
        );
        assert_eq!(
            best(&[
                "Pack/readme_cn.txt",
                "Pack/readme_kr.txt",
                "Pack/readme_en.txt"
            ]),
            Some("Pack/readme_en.txt".to_owned()),
        );
        assert_eq!(
            best(&["Pack/Docs/readme.txt", "Pack/readme.txt"]),
            Some("Pack/readme.txt".to_owned()),
        );
        assert_eq!(
            best(&[
                "Pack/DLC安装说明_简体中文.txt",
                "Pack/DLCインストール手順_日本語.txt"
            ]),
            Some("Pack/DLCインストール手順_日本語.txt".to_owned()),
        );
    }
}
