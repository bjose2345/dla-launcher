//! The accent the launcher sends in `hello`, and the tone drawn on it. The launcher's accent is
//! oklch(72% 0.2 350) and its tone on the accent oklch(20% 0.05 350); for another accent the
//! tone keeps the accent's hue in OKLCH, so that it reads as the same colour family.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub fill: u32,
    pub on_fill: u32,
}

pub const DEFAULT: Palette = Palette {
    fill: 0xfc65b6,
    on_fill: 0x260b19,
};

/// The tone on a fill darker than this is light, so that the icon stays readable.
const DARK_FILL: f64 = 0.6;

/// `#rrggbb` only; anything else gives the default.
pub fn palette(accent: Option<&str>) -> Palette {
    match accent.and_then(parse_hex) {
        Some(fill) if fill == DEFAULT.fill => DEFAULT,
        Some(fill) => Palette {
            fill,
            on_fill: tone_on(fill),
        },
        None => DEFAULT,
    }
}

pub fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

fn tone_on(fill: u32) -> u32 {
    let (lightness, chroma, hue) = oklch_from_rgb(fill);
    if lightness < DARK_FILL {
        rgb_from_oklch(0.97, chroma.min(0.02), hue)
    } else {
        rgb_from_oklch(0.20, chroma.min(0.05), hue)
    }
}

fn to_linear(channel: f64) -> f64 {
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(channel: f64) -> f64 {
    if channel <= 0.003_130_8 {
        channel * 12.92
    } else {
        1.055 * channel.powf(1.0 / 2.4) - 0.055
    }
}

fn channels(color: u32) -> [f64; 3] {
    [16, 8, 0].map(|shift| f64::from((color >> shift) & 0xff) / 255.0)
}

fn pack(channels: [f64; 3]) -> u32 {
    channels.iter().fold(0, |color, channel| {
        (color << 8) | (from_linear(*channel).clamp(0.0, 1.0) * 255.0).round() as u32
    })
}

pub fn oklch_from_rgb(color: u32) -> (f64, f64, f64) {
    let [r, g, b] = channels(color).map(to_linear);
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    let lightness = 0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s;
    let a = 1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s;
    let b = 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s;
    (
        lightness,
        a.hypot(b),
        b.atan2(a).to_degrees().rem_euclid(360.0),
    )
}

pub fn rgb_from_oklch(lightness: f64, chroma: f64, hue: f64) -> u32 {
    let (a, b) = (
        chroma * hue.to_radians().cos(),
        chroma * hue.to_radians().sin(),
    );
    let l = (lightness + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let m = (lightness - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let s = (lightness - 0.089_484_177_5 * a - 1.291_485_548 * b).powi(3);
    pack([
        4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
        -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
        -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701 * s,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(left: u32, right: u32) -> bool {
        channels(left)
            .iter()
            .zip(channels(right))
            .all(|(a, b)| (a - b).abs() <= 1.5 / 255.0)
    }

    #[test]
    fn the_default_is_the_launchers_accent() {
        assert_eq!(rgb_from_oklch(0.72, 0.2, 350.0), DEFAULT.fill);
        assert_eq!(rgb_from_oklch(0.20, 0.05, 350.0), DEFAULT.on_fill);
        assert_eq!(palette(None), DEFAULT);
        assert_eq!(palette(Some("#fc65b6")), DEFAULT);
        assert_eq!(palette(Some("#FC65B6")), DEFAULT);
    }

    #[test]
    fn only_six_hex_digits_after_a_hash_count() {
        assert_eq!(parse_hex("#30c060"), Some(0x30c060));
        assert_eq!(parse_hex("#ABCDEF"), Some(0xabcdef));
        for wrong in [
            "30c060",
            "#fff",
            "#30c0601",
            "#30c06g",
            " #30c060",
            "#30c060 ",
            "",
            "#",
            "#+0c060",
            "oklch(72% 0.2 350)",
            "#３０c060",
        ] {
            assert_eq!(parse_hex(wrong), None, "{wrong}");
            assert_eq!(palette(Some(wrong)), DEFAULT, "{wrong}");
        }
    }

    #[test]
    fn the_tone_keeps_the_hue_of_another_accent() {
        let green = palette(Some("#30c060"));
        assert_eq!(green.fill, 0x30c060);
        let (fill_lightness, _, fill_hue) = oklch_from_rgb(green.fill);
        let (tone_lightness, tone_chroma, tone_hue) = oklch_from_rgb(green.on_fill);
        assert!(fill_lightness > DARK_FILL);
        assert!((tone_lightness - 0.20).abs() < 0.01);
        assert!(tone_chroma <= 0.051);
        assert!((tone_hue - fill_hue).abs() < 3.0);
    }

    #[test]
    fn a_dark_accent_gets_a_light_tone() {
        let dark = palette(Some("#203048"));
        let (lightness, _, _) = oklch_from_rgb(dark.on_fill);
        assert!(lightness > 0.95);
    }

    #[test]
    fn colours_survive_the_round_trip() {
        for color in [0xfc65b6, 0x30c060, 0x15171d, 0xffffff, 0x000000, 0x7aa2ff] {
            let (l, c, h) = oklch_from_rgb(color);
            assert!(close(rgb_from_oklch(l, c, h), color), "{color:06x}");
        }
    }
}
