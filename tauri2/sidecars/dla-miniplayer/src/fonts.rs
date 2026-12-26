//! The bar names its fonts: GPUI's default family does not exist on Linux, and a kanji drawn by a
//! Chinese or Korean font has the wrong shape, so the Japanese row asks for a Japanese face first
//! whatever the system's language.

pub const JAPANESE: &[&str] = &[
    "Noto Sans CJK JP",
    "Noto Sans JP",
    "Source Han Sans JP",
    "Source Han Sans",
    "IPAexGothic",
    "IPAGothic",
    "TakaoGothic",
    "VL Gothic",
    "Yu Gothic UI",
    "Meiryo UI",
    "Meiryo",
    "MS UI Gothic",
];

pub const LATIN: &[&str] = &[
    "DejaVu Sans",
    "Noto Sans",
    "Cantarell",
    "Ubuntu Sans",
    "Ubuntu",
    "Liberation Sans",
    "Segoe UI",
    "Arial",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fonts {
    pub latin: String,
    pub japanese: Option<String>,
}

/// `None` when the system has no font at all.
pub fn choose(available: &[String]) -> Option<Fonts> {
    let find = |wanted: &[&str]| {
        wanted.iter().find_map(|name| {
            available
                .iter()
                .find(|family| family.eq_ignore_ascii_case(name))
                .cloned()
        })
    };
    let japanese = find(JAPANESE);
    let latin = find(LATIN).or_else(|| japanese.clone()).or_else(|| {
        available
            .iter()
            .find(|family| !family.is_empty() && !family.starts_with('.'))
            .cloned()
    })?;
    Some(Fonts { latin, japanese })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn prefers_the_listed_families_in_order() {
        let available = names(&[
            "Noto Sans CJK KR",
            "Noto Sans CJK JP",
            "IPAGothic",
            "Noto Sans",
            "DejaVu Sans",
        ]);
        assert_eq!(
            choose(&available),
            Some(Fonts {
                latin: "DejaVu Sans".into(),
                japanese: Some("Noto Sans CJK JP".into()),
            })
        );
    }

    #[test]
    fn never_takes_a_chinese_or_korean_face_for_japanese() {
        let available = names(&["Noto Sans CJK SC", "Noto Sans CJK KR", "DejaVu Sans"]);
        assert_eq!(choose(&available).unwrap().japanese, None);
    }

    #[test]
    fn matches_names_without_case() {
        let available = names(&["dejavu sans", "ipaexgothic"]);
        assert_eq!(
            choose(&available),
            Some(Fonts {
                latin: "dejavu sans".into(),
                japanese: Some("ipaexgothic".into()),
            })
        );
    }

    #[test]
    fn falls_back_to_the_japanese_face_then_any_face() {
        assert_eq!(
            choose(&names(&["VL Gothic"])),
            Some(Fonts {
                latin: "VL Gothic".into(),
                japanese: Some("VL Gothic".into()),
            })
        );
        assert_eq!(
            choose(&names(&[".Hidden", "Some Font"])),
            Some(Fonts {
                latin: "Some Font".into(),
                japanese: None,
            })
        );
        assert_eq!(choose(&[]), None);
        assert_eq!(choose(&names(&[".Hidden"])), None);
    }
}
