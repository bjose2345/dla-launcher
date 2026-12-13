use std::fmt;

use serde::{Deserialize, Serialize};

use crate::installation::{InstallationId, LaunchActionKind};

#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct LaunchActivityId(pub String);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchAdapter {
    WindowsNative,
    LinuxNative,
    LinuxWine,
}

/// How Linux shows a game's window through gamescope: full screen with the
/// picture fitted to the monitor, cropped to cover it or stretched over it,
/// full screen in whole multiples of its pixels, or a window of a chosen size
/// with the picture fitted into it. Without one the window stays as the game
/// made it. Stored and bound as `fit`, `fill`, `stretch`, `integer` or
/// `<width>x<height>`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(into = "String", try_from = "String")]
pub enum WindowScale {
    Fit,
    Fill,
    Stretch,
    Integer,
    Window { width: u32, height: u32 },
}

impl WindowScale {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "fit" => Some(Self::Fit),
            "fill" => Some(Self::Fill),
            "stretch" => Some(Self::Stretch),
            "integer" => Some(Self::Integer),
            _ => {
                let (width, height) = value.split_once('x')?;
                let (width, height) = (width.parse().ok()?, height.parse().ok()?);
                ((320..=7680).contains(&width) && (240..=4320).contains(&height))
                    .then_some(Self::Window { width, height })
            }
        }
    }
}

impl fmt::Display for WindowScale {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fit => formatter.write_str("fit"),
            Self::Fill => formatter.write_str("fill"),
            Self::Stretch => formatter.write_str("stretch"),
            Self::Integer => formatter.write_str("integer"),
            Self::Window { width, height } => write!(formatter, "{width}x{height}"),
        }
    }
}

impl From<WindowScale> for String {
    fn from(scale: WindowScale) -> Self {
        scale.to_string()
    }
}

impl TryFrom<String> for WindowScale {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value).ok_or_else(|| format!("unknown window scale {value:?}"))
    }
}

/// A runtime some games need on the system beside them. A game names the
/// one it needs and stops at once when the system does not have it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GameRuntime {
    RpgMakerXp,
    RpgMakerVx,
    RpgMakerVxAce,
}

/// A runtime a game needs that the system lacks.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingRuntime {
    pub runtime: GameRuntime,
    /// The size of the download that installs it.
    pub download_bytes: u64,
}

#[cfg(test)]
mod window_scale_tests {
    use super::WindowScale;

    #[test]
    fn reads_and_writes_every_shape() {
        for (text, scale) in [
            ("fit", WindowScale::Fit),
            ("fill", WindowScale::Fill),
            ("stretch", WindowScale::Stretch),
            ("integer", WindowScale::Integer),
            (
                "1920x1440",
                WindowScale::Window {
                    width: 1920,
                    height: 1440,
                },
            ),
        ] {
            assert_eq!(WindowScale::parse(text), Some(scale));
            assert_eq!(scale.to_string(), text);
            assert_eq!(
                serde_json::to_string(&scale).expect("json"),
                format!("\"{text}\"")
            );
        }
        for text in [
            "",
            "huge",
            "1920",
            "1920x",
            "100x100",
            "9000x9000",
            "1920 x 1440",
        ] {
            assert_eq!(WindowScale::parse(text), None, "{text:?}");
        }
    }
}

/// How an enlarged game's picture is drawn when the player wants something
/// other than hard pixels: evened out, smoothed, sharpened by one of
/// gamescope's two upscalers, or given one of the looks that the launcher's
/// own build of gamescope draws through an effect file (ADR 0086).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(into = "String", try_from = "String")]
pub enum PictureFilter {
    /// Sharp pixels evened out where the enlargement is not a whole number,
    /// which costs a weak graphics card most of its frames at full screen.
    EvenPixels,
    Smooth,
    Fsr(Strength),
    Nis(Strength),
    /// A tube screen: a bright line for every row of the game, colour stripes
    /// and a slight bend.
    OldTv(Strength),
    Scanlines(Strength),
    /// The stair steps of pixel art drawn as slopes.
    RoundedPixels,
    /// Drawn art with its outlines made thinner and clearer.
    ClearLines(Strength),
}

/// How much of a filter the player wants: the sharpening of an upscaler, or
/// the lines of a look.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Strength {
    Soft,
    Medium,
    Strong,
}

impl Strength {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "soft" => Some(Self::Soft),
            "medium" => Some(Self::Medium),
            "strong" => Some(Self::Strong),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Soft => "soft",
            Self::Medium => "medium",
            Self::Strong => "strong",
        }
    }
}

impl PictureFilter {
    /// A text this launcher does not know reads as no filter, which is sharp
    /// pixels: a library a newer launcher wrote stays usable. A new filter
    /// therefore gets a text no older launcher reads as another filter.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "even" => return Some(Self::EvenPixels),
            "smooth" => return Some(Self::Smooth),
            "rounded" => return Some(Self::RoundedPixels),
            _ => {}
        }
        let (kind, strength) = value.split_once('-')?;
        let strength = Strength::parse(strength)?;
        match kind {
            "fsr" => Some(Self::Fsr(strength)),
            "nis" => Some(Self::Nis(strength)),
            "tv" => Some(Self::OldTv(strength)),
            "scanlines" => Some(Self::Scanlines(strength)),
            "lines" => Some(Self::ClearLines(strength)),
            _ => None,
        }
    }
}

impl fmt::Display for PictureFilter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, strength) = match self {
            Self::EvenPixels => return formatter.write_str("even"),
            Self::Smooth => return formatter.write_str("smooth"),
            Self::RoundedPixels => return formatter.write_str("rounded"),
            Self::Fsr(strength) => ("fsr", strength),
            Self::Nis(strength) => ("nis", strength),
            Self::OldTv(strength) => ("tv", strength),
            Self::Scanlines(strength) => ("scanlines", strength),
            Self::ClearLines(strength) => ("lines", strength),
        };
        write!(formatter, "{kind}-{}", strength.as_str())
    }
}

impl From<PictureFilter> for String {
    fn from(filter: PictureFilter) -> Self {
        filter.to_string()
    }
}

impl TryFrom<String> for PictureFilter {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value).ok_or_else(|| format!("unknown picture filter {value:?}"))
    }
}

#[cfg(test)]
mod picture_filter_tests {
    use super::{PictureFilter, Strength};

    #[test]
    fn reads_and_writes_every_filter() {
        for (text, filter) in [
            ("even", PictureFilter::EvenPixels),
            ("smooth", PictureFilter::Smooth),
            ("fsr-soft", PictureFilter::Fsr(Strength::Soft)),
            ("fsr-medium", PictureFilter::Fsr(Strength::Medium)),
            ("nis-strong", PictureFilter::Nis(Strength::Strong)),
            ("tv-soft", PictureFilter::OldTv(Strength::Soft)),
            (
                "scanlines-medium",
                PictureFilter::Scanlines(Strength::Medium),
            ),
            ("rounded", PictureFilter::RoundedPixels),
            ("lines-strong", PictureFilter::ClearLines(Strength::Strong)),
        ] {
            assert_eq!(PictureFilter::parse(text), Some(filter));
            assert_eq!(filter.to_string(), text);
            assert_eq!(
                serde_json::to_string(&filter).expect("json"),
                format!("\"{text}\"")
            );
        }
        for text in [
            "",
            "sharp",
            "fsr",
            "fsr-",
            "fsr-max",
            "bicubic-soft",
            "tv",
            "rounded-soft",
            "lines-",
        ] {
            assert_eq!(PictureFilter::parse(text), None, "{text:?}");
        }
    }

    // What the launchers before the looks did with a stored text, which is
    // how they read a library that a launcher with the looks wrote.
    fn parsed_before_the_looks(value: &str) -> Option<&'static str> {
        match value {
            "even" => return Some("even"),
            "smooth" => return Some("smooth"),
            _ => {}
        }
        let (upscaler, sharpness) = value.split_once('-')?;
        Strength::parse(sharpness)?;
        match upscaler {
            "fsr" => Some("fsr"),
            "nis" => Some("nis"),
            _ => None,
        }
    }

    #[test]
    fn an_older_launcher_reads_every_look_as_sharp_pixels() {
        for strength in [Strength::Soft, Strength::Medium, Strength::Strong] {
            for look in [
                PictureFilter::OldTv(strength),
                PictureFilter::Scanlines(strength),
                PictureFilter::RoundedPixels,
                PictureFilter::ClearLines(strength),
            ] {
                assert_eq!(parsed_before_the_looks(&look.to_string()), None, "{look}");
            }
        }
        assert_eq!(parsed_before_the_looks("fsr-soft"), Some("fsr"));
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchActivityStatus {
    Starting,
    Running,
    Stopping,
    Exited,
    Failed,
    Stopped,
    Interrupted,
}

impl LaunchActivityStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Stopping)
    }

    pub fn is_terminal(self) -> bool {
        !self.is_active()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchActivity {
    pub id: LaunchActivityId,
    pub installation_id: InstallationId,
    pub action: Option<LaunchActionKind>,
    pub target_path: Option<String>,
    pub adapter: Option<LaunchAdapter>,
    pub status: LaunchActivityStatus,
    pub process_id: Option<u32>,
    pub error: Option<String>,
    pub attempted_at: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub duration_ms: Option<u64>,
    pub exit_code: Option<i32>,
    pub stop_requested_at: Option<String>,
}
