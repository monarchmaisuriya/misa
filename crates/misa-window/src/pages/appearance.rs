//! How the window looks: theme, accent colour, text size, density and motion.
//! These are the window's own choices, kept in window.json, so they work
//! whether or not Misa is running, and each one shows the moment it is picked.

use dioxus::prelude::*;
use icons::Check;

use crate::parts::{capitalised, Group, IconType, Row, TOGGLE};
use crate::window_prefs::{Accent, Density, Motion, TextSize, Theme, WindowPrefs};

/// One thing to pick: its name, whether it is picked now, and the choices as
/// they would be after picking it.
#[derive(Debug, Clone, PartialEq)]
pub struct Option_ {
    pub name: &'static str,
    pub picked: bool,
    pub then: WindowPrefs,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    pub label: &'static str,
    pub hint: &'static str,
    pub icon: IconType,
    /// The attribute this setting puts on the page, which also names its buttons.
    pub attribute: &'static str,
    pub options: Vec<Option_>,
}

/// Every appearance setting with its options, in the order shown.
pub fn settings(prefs: WindowPrefs) -> Vec<Setting> {
    macro_rules! options {
        ($field:ident: $($value:expr),+) => {
            vec![$(Option_ { name: $value.name(), picked: prefs.$field == $value, then: WindowPrefs { $field: $value, ..prefs } }),+]
        };
    }
    vec![
        Setting {
            label: "Theme",
            hint: "System follows the Mac's light or dark setting.",
            icon: IconType::SunMoon,
            attribute: "data-theme",
            options: options!(theme: Theme::System, Theme::Light, Theme::Dark),
        },
        Setting {
            label: "Accent colour",
            hint: "The colour of main buttons, switches and focus rings.",
            icon: IconType::Palette,
            attribute: "data-accent",
            options: options!(accent: Accent::Neutral, Accent::Blue, Accent::Violet, Accent::Rose, Accent::Orange, Accent::Green, Accent::Teal),
        },
        Setting {
            label: "Text size",
            hint: "Makes all text and controls smaller or larger.",
            icon: IconType::ALargeSmall,
            attribute: "data-text-size",
            options: options!(text_size: TextSize::Small, TextSize::Default, TextSize::Large),
        },
        Setting {
            label: "Density",
            hint: "Compact leaves less room around rows, so more fits in the window.",
            icon: IconType::Rows3,
            attribute: "data-density",
            options: options!(density: Density::Comfortable, Density::Compact),
        },
        Setting {
            label: "Motion",
            hint: "System follows the Mac's Reduce motion setting.",
            icon: IconType::Zap,
            attribute: "data-motion",
            options: options!(motion: Motion::System, Motion::On, Motion::Off),
        },
    ]
}

/// The Appearance group, drawn from `prefs`; `on` gets the choices after a press.
#[component]
pub fn AppearanceView(prefs: WindowPrefs, on: EventHandler<WindowPrefs>) -> Element {
    rsx! {
        Group { title: "Appearance", icon: IconType::Paintbrush,
            for setting in settings(prefs) {
                Row { key: "{setting.label}", label: setting.label, hint: setting.hint, icon: setting.icon,
                    div { role: "group", "aria-label": setting.label, class: "flex flex-wrap justify-end gap-2",
                        for option in setting.options {
                            button {
                                key: "{option.name}",
                                r#type: "button",
                                class: TOGGLE,
                                "data-pick": "{setting.attribute}:{option.name}",
                                "data-state": if option.picked { "on" } else { "off" },
                                "aria-pressed": "{option.picked}",
                                onclick: move |_| on.call(option.then),
                                if option.picked {
                                    Check { class: "size-3.5" }
                                }
                                if setting.attribute == "data-accent" {
                                    // The swatch takes the colour its own accent gives the primary token.
                                    span {
                                        "data-accent": option.name,
                                        class: if option.name == "neutral" { "size-3 rounded-full bg-foreground" } else { "size-3 rounded-full bg-primary" },
                                    }
                                }
                                "{capitalised(option.name)}"
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The Appearance group over the window's saved choices.
#[component]
pub fn Appearance() -> Element {
    let mut prefs = use_context::<Signal<WindowPrefs>>();
    rsx! { AppearanceView { prefs: prefs(), on: move |chosen| prefs.set(chosen) } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking_an_option_changes_only_its_own_setting() {
        let prefs = WindowPrefs { sidebar_collapsed: true, accent: Accent::Rose, ..WindowPrefs::default() };
        let all = settings(prefs);
        assert_eq!(all.iter().map(|setting| setting.attribute).collect::<Vec<_>>(), prefs.attributes().map(|(name, _)| name));
        for (setting, (_, now)) in all.iter().zip(prefs.attributes()) {
            assert_eq!(setting.options.iter().filter(|option| option.picked).map(|option| option.name).collect::<Vec<_>>(), [now]);
            for option in &setting.options {
                let after = option.then.attributes();
                for (before, after) in prefs.attributes().iter().zip(after) {
                    let expected = if before.0 == setting.attribute { option.name } else { before.1 };
                    assert_eq!(after.1, expected, "{} after picking {}", after.0, option.name);
                }
                assert!(option.then.sidebar_collapsed);
            }
        }
        assert_eq!(all[1].options.len(), Accent::ALL.len());
    }

    #[test]
    fn every_setting_is_a_row_with_an_icon_and_a_button_per_option() {
        #[component]
        fn Shown() -> Element {
            rsx! { AppearanceView { prefs: WindowPrefs { theme: Theme::Dark, ..WindowPrefs::default() }, on: |_| {} } }
        }
        let mut dom = VirtualDom::new(Shown);
        dom.rebuild_in_place();
        let html = crate::page::keep_sample(dioxus_ssr::render(&dom));
        assert!(html.contains("aria-label=\"Appearance\"") && html.contains("data-name=\"Paintbrush\""), "{html}");
        for icon in ["SunMoon", "Palette", "ALargeSmall", "Rows3", "Zap"] {
            assert!(html.contains(&format!("data-name=\"{icon}\"")), "{icon}");
        }
        assert!(html.contains("data-pick=\"data-theme:dark\" data-state=\"on\" aria-pressed=\"true\""), "{html}");
        assert!(html.contains("data-pick=\"data-theme:system\" data-state=\"off\" aria-pressed=\"false\""));
        assert_eq!(html.matches("data-pick=").count(), 3 + 7 + 3 + 2 + 3);
        assert!(html.contains("<span data-accent=\"teal\"") && html.contains(">Compact</button>"), "{html}");
    }
}
