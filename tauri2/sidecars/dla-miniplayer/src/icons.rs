//! The button icons, drawn from shapes rather than font glyphs so that every system shows the
//! same buttons. GPUI paints an SVG as a mask in the element's text colour.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

pub const PREVIOUS: &str = "icons/previous.svg";
pub const PLAY: &str = "icons/play.svg";
pub const PAUSE: &str = "icons/pause.svg";
pub const NEXT: &str = "icons/next.svg";
pub const RESTORE: &str = "icons/restore.svg";
pub const CLOSE: &str = "icons/close.svg";
pub const HEADPHONES: &str = "icons/headphones.svg";

const ICONS: &[(&str, &str)] = &[
    (
        PREVIOUS,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3 3h2v10H3zM13 3v10L6 8z"/></svg>"#,
    ),
    (
        PLAY,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M4.5 2.5v11L13.5 8z"/></svg>"#,
    ),
    (
        PAUSE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M4 3h3v10H4zM9 3h3v10H9z"/></svg>"#,
    ),
    (
        NEXT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3 3l7 5-7 5zM11 3h2v10h-2z"/></svg>"#,
    ),
    (
        RESTORE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill-rule="evenodd" d="M2 2.5h12v11H2zM3.5 5.5v6.5h9V5.5z"/></svg>"#,
    ),
    (
        CLOSE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.6 2.5 8 6.9l4.4-4.4 1.1 1.1L9.1 8l4.4 4.4-1.1 1.1L8 9.1l-4.4 4.4-1.1-1.1L6.9 8 2.5 3.6z"/></svg>"#,
    ),
    (
        HEADPHONES,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2 8.5a6 6 0 0 1 12 0V11h-1.5V8.5a4.5 4.5 0 0 0-9 0V11H2zM2.5 9h3v5h-3a1 1 0 0 1-1-1v-3a1 1 0 0 1 1-1zM10.5 9h3a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1h-3z"/></svg>"#,
    ),
];

pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, svg)| Cow::Borrowed(svg.as_bytes())))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}
