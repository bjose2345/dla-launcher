use serde::Serialize;

include!(concat!(env!("OUT_DIR"), "/license_files.rs"));

/// The heading `build-gamescope.sh` gives each notice in gamescope's
/// third-party file; the Picture looks ported from xBR and Anime4K have
/// theirs there (ADR 0086).
const THIRD_PARTY_SECTIONS: [(&str, &str); 2] = [
    ("xbr", "xBR (Rounded pixel art)"),
    ("anime4k", "Anime4K (Drawn art, clearer lines)"),
];

#[derive(Debug, Serialize)]
pub struct LicenseText {
    id: &'static str,
    text: String,
}

/// The license texts compiled into this build, by the id About's rows name.
#[tauri::command]
pub fn read_license_texts() -> Vec<LicenseText> {
    license_texts(LICENSE_FILES)
}

fn license_texts(files: &[(&'static str, &'static str)]) -> Vec<LicenseText> {
    let file = |name: &str| {
        files
            .iter()
            .find(|(file, _)| *file == name)
            .map(|(_, text)| text.replace("\r\n", "\n").trim().to_owned())
    };
    let mut texts: Vec<LicenseText> = ["7-zip", "cloudflared", "jmnedict"]
        .into_iter()
        .filter_map(|id| file(id).map(|text| LicenseText { id, text }))
        .collect();
    let third_party = file("gamescope-third-party");
    if let (Some(license), Some(third_party)) = (file("gamescope"), third_party.as_deref()) {
        texts.push(LicenseText {
            id: "gamescope",
            text: format!("{license}\n\n{third_party}"),
        });
    }
    for (id, heading) in THIRD_PARTY_SECTIONS {
        if let Some(section) = third_party
            .as_deref()
            .and_then(|text| section(text, heading))
        {
            texts.push(LicenseText {
                id,
                text: section.to_owned(),
            });
        }
    }
    texts
}

fn section<'a>(text: &'a str, heading: &str) -> Option<&'a str> {
    let marker = format!("==== {heading} ====\n");
    let rest = &text[text.find(&marker)? + marker.len()..];
    let end = rest.find("\n==== ").unwrap_or(rest.len());
    Some(rest[..end].trim()).filter(|section| !section.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{LICENSE_FILES, license_texts};

    const THIRD_PARTY: &str = "dla-gamescope contains the following software besides gamescope itself.\n\n\n==== wlroots ====\n\nwlroots terms\n\n\nTwo of them are ports of the following.\n\n\n==== xBR (Rounded pixel art) ====\n\n// xBR terms\n//   line two\n\n\n==== Anime4K (Drawn art, clearer lines) ====\n\n// Anime4K terms\n";

    fn ids(texts: &[super::LicenseText]) -> Vec<&str> {
        texts.iter().map(|text| text.id).collect()
    }

    #[test]
    fn texts_keep_their_lines_without_carriage_returns() {
        let texts = license_texts(&[
            ("7-zip", "7-Zip\r\n\r\n  terms\r\n"),
            ("jmnedict", "JMnedict\n"),
        ]);

        assert_eq!(ids(&texts), ["7-zip", "jmnedict"]);
        assert_eq!(texts[0].text, "7-Zip\n\n  terms");
        assert_eq!(texts[1].text, "JMnedict");
    }

    #[test]
    fn gamescope_shows_its_license_then_the_third_party_notices() {
        let texts = license_texts(&[
            ("gamescope", "gamescope terms\n"),
            ("gamescope-third-party", THIRD_PARTY),
        ]);

        assert_eq!(ids(&texts), ["gamescope", "xbr", "anime4k"]);
        assert!(
            texts[0]
                .text
                .starts_with("gamescope terms\n\ndla-gamescope contains")
        );
        assert!(texts[0].text.ends_with("// Anime4K terms"));
    }

    #[test]
    fn the_ported_picture_looks_show_only_their_own_notice() {
        let texts = license_texts(&[
            ("gamescope", "gamescope terms"),
            ("gamescope-third-party", THIRD_PARTY),
        ]);

        assert_eq!(texts[1].text, "// xBR terms\n//   line two");
        assert_eq!(texts[2].text, "// Anime4K terms");
    }

    #[test]
    fn a_missing_file_leaves_only_its_own_rows_out() {
        assert!(license_texts(&[]).is_empty());
        let texts = license_texts(&[
            ("gamescope-third-party", THIRD_PARTY),
            ("cloudflared", "Apache"),
        ]);
        assert_eq!(ids(&texts), ["cloudflared", "xbr", "anime4k"]);
    }

    #[test]
    fn this_build_shows_every_text_it_carries() {
        let carried = |name: &str| LICENSE_FILES.iter().any(|(file, _)| *file == name);
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        assert!(
            carried("jmnedict"),
            "the committed JMnedict notice was not compiled in"
        );

        let mut expected: Vec<&str> = ["7-zip", "cloudflared", "jmnedict"]
            .into_iter()
            .filter(|id| carried(id))
            .collect();
        if carried("gamescope") && carried("gamescope-third-party") {
            expected.push("gamescope");
        }
        if carried("gamescope-third-party") {
            expected.extend(["xbr", "anime4k"]);
        }
        assert_eq!(ids(&license_texts(LICENSE_FILES)), expected);
    }
}
