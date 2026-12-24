//! Colours, sizes and icons.

use crate::fonts::MONO;
use gpui::{px, rgb, svg, AssetSource, FontWeight, Hsla, Pixels, Result, SharedString, Styled, Svg, Window, WindowAppearance};
use std::borrow::Cow;

/// The height of the bar at the top of the window, level with the window buttons.
pub const TOP: Pixels = px(52.);
/// The smallest window macOS lets the person drag the window down to.
pub const WINDOW_MIN_WIDTH: Pixels = px(720.);
pub const WINDOW_MIN_HEIGHT: Pixels = px(480.);
/// Where macOS draws the close button, from the window's top-left corner.
/// The minimise and zoom buttons follow it to the right.
pub const WINDOW_BUTTONS_LEFT: Pixels = px(18.);
pub const WINDOW_BUTTONS_TOP: Pixels = px(18.);
/// The right edge of the zoom button, measured on a Mac. Inside the top bar,
/// nothing may be drawn left of this, because the buttons cover it.
pub const WINDOW_BUTTONS_END: Pixels = px(WINDOW_BUTTONS_END_POINTS);
pub(crate) const WINDOW_BUTTONS_END_POINTS: f32 = 78.;
/// The narrowest a list beside a main pane may get. Lists shrink to this
/// in a small window, so the main pane always keeps room.
pub const LIST_MIN: Pixels = px(200.);
/// The narrowest a main pane beside a list may get. With the sidebar open
/// at the smallest window size, a list at `LIST_MIN`, a gap and this fit.
pub const MAIN_MIN: Pixels = px(260.);
/// The height of one row in a list.
pub const ROW: Pixels = px(32.);
/// The height of every button, field and choice.
pub const CONTROL: Pixels = px(28.);
/// The height of a small chip, such as a tool Misa used.
pub const CHIP: Pixels = px(24.);
/// The width of a list beside a main pane, when the window has room.
pub const LIST: Pixels = px(240.);
/// The width of the label column in a page of settings.
pub const LABEL: Pixels = px(200.);
/// The widest a line of text to read gets.
pub const READING: Pixels = px(640.);
/// The widest a bubble of speech in a chat or call gets.
pub const BUBBLE: Pixels = px(520.);
/// The size of text everywhere, unless one of `Type`'s styles says otherwise.
pub const BODY_SIZE: Pixels = px(13.);

/// The window's few text styles. Pages use these instead of picking sizes
/// and weights, so the same kind of text looks the same on every page.
pub trait Type: Styled + Sized {
    /// The text every window starts from.
    fn body(self) -> Self {
        self.font_family(crate::fonts::BODY).text_size(BODY_SIZE)
    }
    /// A page's name, at the top.
    fn title(self) -> Self {
        self.text_size(px(18.)).font_weight(FontWeight::SEMIBOLD)
    }
    /// The name of what a pane shows: a call, a note's first heading.
    fn heading(self) -> Self {
        self.text_size(px(15.)).font_weight(FontWeight::SEMIBOLD)
    }
    /// The name of a row or setting.
    fn label(self) -> Self {
        self.font_weight(FontWeight::MEDIUM)
    }
    /// Help, times and other second-place text.
    fn small(self) -> Self {
        self.text_size(px(12.))
    }
    /// Text that is typed or read as code: a model name, a path, a token.
    fn code(self) -> Self {
        self.font_family(MONO).text_size(px(12.))
    }
}

impl<T: Styled> Type for T {}

#[derive(Clone, Copy)]
pub struct Theme {
    pub background: Hsla,
    /// Behind the list and the player.
    pub panel: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    /// Behind something the pointer is on.
    pub hover: Hsla,
    /// Behind the open row, or a button being pressed.
    pub open: Hsla,
    /// The thin line around a surface.
    pub line: Hsla,
    /// Around what the keyboard is on.
    pub focus: Hsla,
    /// Something that failed or was refused.
    pub danger: Hsla,
}

impl Theme {
    pub const LIGHT: fn() -> Self = || Self {
        background: rgb(0xffffff).into(),
        panel: rgb(0xfafafa).into(),
        text: rgb(0x171717).into(),
        muted: rgb(0x4d4d4d).into(),
        hover: rgb(0xf2f2f2).into(),
        open: rgb(0xebebeb).into(),
        line: rgb(0xebebeb).into(),
        focus: rgb(0x0070f7).into(),
        danger: rgb(0xcb2a2f).into(),
    };
    pub const DARK: fn() -> Self = || Self {
        background: rgb(0x0a0a0a).into(),
        panel: rgb(0x000000).into(),
        text: rgb(0xededed).into(),
        muted: rgb(0xa1a1a1).into(),
        hover: rgb(0x1a1a1a).into(),
        open: rgb(0x1f1f1f).into(),
        line: rgb(0x2e2e2e).into(),
        focus: rgb(0x50a8ff).into(),
        danger: rgb(0xff6166).into(),
    };

    pub fn of(window: &Window) -> Self {
        #[cfg(test)]
        if tests::DARK.get() {
            return Self::DARK();
        }
        match window.appearance() {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::DARK(),
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::LIGHT(),
        }
    }
}

pub struct Icons;

macro_rules! icons {
    ($($name:literal),*) => {
        impl AssetSource for Icons {
            fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
                Ok(match path {
                    $($name => Some(Cow::Borrowed(include_bytes!(concat!("../icons/", $name, ".svg")).as_slice())),)*
                    _ => None,
                })
            }

            fn list(&self, _: &str) -> Result<Vec<SharedString>> {
                Ok(vec![$($name.into()),*])
            }
        }
    };
}
icons!("back", "forward", "search", "list", "play", "pause", "bot", "chevron-down", "chevron-right", "circle-dot", "circle-x", "clock", "cpu", "heart-pulse", "info", "list-checks", "mic", "minus", "message-square", "notebook-pen", "panel-left", "phone", "plus", "puzzle", "refresh-cw", "send-horizontal", "settings", "square", "trash", "wrench", "x");

pub fn icon(name: &'static str, color: Hsla) -> Svg {
    svg().path(name).size_4().flex_none().text_color(color)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use gpui::Rgba;

    thread_local! {
        /// A test window is always light, so tests choose the dark look here.
        pub static DARK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn contrast(front: Hsla, back: Hsla) -> f32 {
        let brightness = |color: Hsla| {
            let color = Rgba::from(color);
            let linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
        };
        let (a, b) = (brightness(front) + 0.05, brightness(back) + 0.05);
        a.max(b) / a.min(b)
    }

    /// Pages build with the sizes, text styles and parts in `theme.rs`,
    /// `controls.rs` and `sections.rs`. A page that picks its own size,
    /// weight, corner or colour drifts from the others, so this fails.
    #[test]
    fn pages_use_the_shared_sizes_and_styles() {
        let pages = [
            ("shell.rs", include_str!("shell.rs")),
            ("popup.rs", include_str!("popup.rs")),
            ("search.rs", include_str!("search.rs")),
            ("window/draw.rs", include_str!("window/draw.rs")),
            ("sections/agents.rs", include_str!("sections/agents.rs")),
            ("sections/calls.rs", include_str!("sections/calls.rs")),
            ("sections/chat.rs", include_str!("sections/chat.rs")),
            ("sections/health.rs", include_str!("sections/health.rs")),
            ("sections/models.rs", include_str!("sections/models.rs")),
            ("sections/notes.rs", include_str!("sections/notes.rs")),
            ("markdown.rs", include_str!("markdown.rs")),
            ("sections/plugins.rs", include_str!("sections/plugins.rs")),
            ("sections/settings.rs", include_str!("sections/settings.rs")),
        ];
        let banned = [
            "text_size(", "text_xs(", "text_sm(", "text_base(", "text_lg(", "text_xl(", "font_weight(",
            "font_family(MONO)", "rounded_sm(", "rounded_xl(", "hsla(", "rgb(",
            ".h(px(", ".w(px(", ".size(px(", "max_w(px(", "min_h(px(", ".h_8(",
        ];
        let mut found = Vec::new();
        for (name, text) in pages {
            let shipped = text.split("\n#[cfg(test)]\nmod tests").next().unwrap();
            for (number, line) in shipped.lines().enumerate() {
                let code = line.split("//").next().unwrap();
                for word in banned {
                    if code.contains(word) {
                        found.push(format!("{name}:{}: {word}", number + 1));
                    }
                }
            }
        }
        assert!(found.is_empty(), "pages pick their own styles:\n{}", found.join("\n"));
    }

    #[test]
    fn text_stays_readable_on_every_surface() {
        for theme in [Theme::LIGHT(), Theme::DARK()] {
            for back in [theme.background, theme.panel, theme.hover, theme.open] {
                assert!(contrast(theme.text, back) >= 7.0);
                assert!(contrast(theme.muted, back) >= 4.5, "{}", contrast(theme.muted, back));
                assert!(contrast(theme.focus, back) >= 3.0, "{}", contrast(theme.focus, back));
                assert!(contrast(theme.danger, back) >= 4.5, "{}", contrast(theme.danger, back));
            }
        }
    }
}
