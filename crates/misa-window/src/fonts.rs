//! Geist and Geist Mono, built into the program so the window never depends
//! on fonts installed on the Mac. SIL Open Font License 1.1 (fonts/OFL.txt).

use gpui::App;
use std::borrow::Cow;

const FILES: [&[u8]; 6] = [
    include_bytes!("../fonts/Geist-Regular.otf"),
    include_bytes!("../fonts/Geist-Medium.otf"),
    include_bytes!("../fonts/Geist-SemiBold.otf"),
    include_bytes!("../fonts/GeistMono-Regular.otf"),
    include_bytes!("../fonts/GeistMono-Medium.otf"),
    include_bytes!("../fonts/GeistMono-SemiBold.otf"),
];

/// The body text family.
pub const BODY: &str = "Geist";
/// The family for command output, ids and times.
pub const MONO: &str = "Geist Mono";

/// Makes both families available to every window of `cx`.
pub fn register(cx: &App) -> anyhow::Result<()> {
    cx.text_system().add_fonts(FILES.iter().map(|bytes| Cow::Borrowed(*bytes)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Icons;
    use gpui::HeadlessAppContext;
    use std::sync::Arc;

    #[test]
    fn both_families_are_available_after_registering() {
        let text = Arc::new(gpui_platform_apple::AppleTextSystem::new());
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(Icons), gpui_platform::current_headless_renderer);
        let names = cx.update(|cx| {
            register(cx).unwrap();
            cx.text_system().all_font_names()
        });
        for family in [BODY, MONO] {
            assert!(names.iter().any(|name| name == family), "{family} missing after registering");
        }
    }

    #[test]
    fn text_still_gets_a_font_when_registering_failed() {
        let text = Arc::new(gpui_platform_apple::AppleTextSystem::new());
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(Icons), gpui_platform::current_headless_renderer);
        cx.update(|cx| {
            for family in [BODY, MONO] {
                cx.text_system().resolve_font(&gpui::font(family));
            }
        });
    }
}
