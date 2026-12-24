//! The window's root: which page is showing, and what the window was started with.

use crate::ui::card::{Card, CardContent, CardDescription, CardHeader, CardTitle};
use dioxus::prelude::*;
use std::path::PathBuf;

/// What the main window was started with.
#[derive(Clone, PartialEq)]
pub struct Start {
    pub data_dir: PathBuf,
    /// The page named on the command line, if any.
    pub section: Option<Section>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Chat,
    Timeline,
    Calls,
    Notes,
    Recording,
    CallsVoice,
    NotesMemory,
    App,
    Models,
    Agents,
    Plugins,
    Health,
}

impl Section {
    /// The pages used every day, in sidebar order, which is also Cmd+1 to Cmd+4.
    pub const DAILY: [Section; 4] = [Section::Chat, Section::Timeline, Section::Calls, Section::Notes];
    /// The pages under Settings, in the order its menu lists them.
    pub const SETTINGS: [Section; 8] = [
        Section::Recording,
        Section::CallsVoice,
        Section::NotesMemory,
        Section::App,
        Section::Models,
        Section::Agents,
        Section::Plugins,
        Section::Health,
    ];

    pub fn all() -> impl Iterator<Item = Section> {
        Section::DAILY.into_iter().chain(Section::SETTINGS)
    }

    /// The name people see.
    pub fn name(self) -> &'static str {
        match self {
            Section::Chat => "Chat",
            Section::Timeline => "Timeline",
            Section::Calls => "Calls",
            Section::Notes => "Notes",
            Section::Recording => "Recording",
            Section::CallsVoice => "Calls and voice",
            Section::NotesMemory => "Notes and memory",
            Section::App => "App",
            Section::Models => "AI models",
            Section::Agents => "Agents",
            Section::Plugins => "Plugins and jobs",
            Section::Health => "Maintenance",
        }
    }

    /// The name after `--section`. Only lowercase letters and hyphens,
    /// because the running Misa's window route accepts nothing else.
    pub fn argument(self) -> &'static str {
        match self {
            Section::Chat => "chat",
            Section::Timeline => "timeline",
            Section::Calls => "calls",
            Section::Notes => "notes",
            Section::Recording => "recording",
            Section::CallsVoice => "calls-and-voice",
            Section::NotesMemory => "notes-and-memory",
            Section::App => "app",
            Section::Models => "models",
            Section::Agents => "agents",
            Section::Plugins => "plugins",
            Section::Health => "maintenance",
        }
    }

    /// The section named on the command line (`--section notes`), any case.
    /// The names from before Settings was split still work.
    pub fn from_argument(argument: &str) -> Option<Section> {
        let argument = argument.to_ascii_lowercase();
        match argument.as_str() {
            "settings" => Some(Section::Recording),
            "health" => Some(Section::Health),
            _ => Section::all().find(|section| section.argument() == argument),
        }
    }

    /// True for the pages listed under Settings.
    pub fn is_settings(self) -> bool {
        !Section::DAILY.contains(&self)
    }

    /// The plugin that provides the section. While it is off, the sidebar
    /// hides the section.
    pub fn plugin(self) -> Option<&'static str> {
        match self {
            Section::Notes => Some("notes"),
            Section::Models => Some("models"),
            Section::Chat => Some("chat"),
            _ => None,
        }
    }
}

/// A popup's job, named after `--popup`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Selection,
    Snippets,
}

impl Mode {
    pub fn from_argument(value: &str) -> Option<Self> {
        match value {
            "selection" => Some(Self::Selection),
            "snippets" => Some(Self::Snippets),
            _ => None,
        }
    }
}

/// The main window's page.
pub fn main_window() -> Element {
    let start = use_context::<Start>();
    let section = start.section.unwrap_or(Section::Chat);
    rsx! {
        div { class: "flex h-full w-full items-center justify-center bg-background p-6",
            Card { class: "w-full max-w-sm",
                CardHeader {
                    CardTitle { "Misa" }
                    CardDescription { "{section.name()}" }
                }
                CardContent { class: "text-sm text-muted-foreground", "This page is being rebuilt." }
            }
        }
    }
}

/// A popup's page.
pub fn popup_window() -> Element {
    rsx! {
        div { class: "h-full w-full bg-popover p-3 text-sm text-popover-foreground", "Misa" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_section_is_named_by_its_own_argument() {
        assert_eq!(Section::all().count(), 12);
        for section in Section::all() {
            assert_eq!(Section::from_argument(section.argument()), Some(section));
            assert_eq!(Section::from_argument(&section.argument().to_uppercase()), Some(section));
            assert!(section.argument().bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-'));
            assert_eq!(section.is_settings(), Section::SETTINGS.contains(&section));
        }
    }

    #[test]
    fn the_names_from_before_settings_was_split_still_work() {
        assert_eq!(Section::from_argument("settings"), Some(Section::Recording));
        assert_eq!(Section::from_argument("health"), Some(Section::Health));
        assert_eq!(Section::from_argument("nowhere"), None);
    }

    #[test]
    fn chat_is_the_first_page() {
        assert_eq!(Section::DAILY[0], Section::Chat);
        assert_eq!(Section::DAILY[1], Section::Timeline);
    }

    #[test]
    fn the_window_opens_on_the_named_page_or_chat() {
        for (section, shown) in [(None, "Chat"), (Some(Section::Notes), "Notes")] {
            let mut dom = VirtualDom::new(main_window);
            dom.insert_any_root_context(Box::new(Start { data_dir: PathBuf::from("/data"), section }));
            dom.rebuild_in_place();
            let html = dioxus_ssr::render(&dom);
            assert!(html.contains(shown), "{html}");
        }
    }
}
