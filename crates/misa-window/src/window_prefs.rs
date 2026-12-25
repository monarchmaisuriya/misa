//! How the window was left: kept in `window.json` in Misa's data folder, so
//! a reopened window looks the same. A missing or unreadable file means the
//! defaults; the window never refuses to open over it.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

/// One appearance choice: its lower-case `name` is what window.json stores and
/// what the styles read; a name this version does not know loads as the default.
macro_rules! choice {
    ($(#[$about:meta])* $kind:ident { $default:ident $(, $other:ident)* }) => {
        $(#[$about])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, strum::IntoStaticStr)]
        #[serde(rename_all = "lowercase")]
        #[strum(serialize_all = "lowercase")]
        pub enum $kind {
            $($other,)*
            // serde takes an unknown name only for the last variant.
            #[default]
            #[serde(other)]
            $default,
        }

        impl $kind {
            pub const ALL: &[$kind] = &[$kind::$default $(, $kind::$other)*];

            pub fn name(self) -> &'static str {
                self.into()
            }
        }
    };
}

choice!(
    /// Light or dark, or whichever the Mac shows.
    Theme { System, Light, Dark }
);
choice!(
    /// The colour of primary buttons, switches and focus rings.
    Accent { Neutral, Blue, Violet, Rose, Orange, Green, Teal }
);
choice!(TextSize { Default, Small, Large });
choice!(
    /// How much room rows and pages leave around their content.
    Density { Comfortable, Compact }
);
choice!(
    /// Whether transitions run; `System` follows the Mac's Reduce motion.
    Motion { System, On, Off }
);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPrefs {
    pub sidebar_collapsed: bool,
    pub theme: Theme,
    pub accent: Accent,
    pub text_size: TextSize,
    pub density: Density,
    pub motion: Motion,
}

fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("window.json")
}

impl WindowPrefs {
    /// What the page's root element carries for the styles to read.
    pub fn attributes(&self) -> [(&'static str, &'static str); 5] {
        [
            ("data-theme", self.theme.name()),
            ("data-accent", self.accent.name()),
            ("data-text-size", self.text_size.name()),
            ("data-density", self.density.name()),
            ("data-motion", self.motion.name()),
        ]
    }

    pub fn load(data_dir: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(file(data_dir)) else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_else(|e| {
            eprintln!("window.json could not be read, using the defaults: {e}");
            Self::default()
        })
    }

    /// Writes a temporary file, flushes it to disk, then renames it over the
    /// old one, so a crash leaves either the old or the new file, never half.
    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let target = file(data_dir);
        let temporary = data_dir.join(format!(".window.json.{}", std::process::id()));
        let mut out = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temporary)?;
        out.write_all(serde_json::to_string(self).map_err(std::io::Error::other)?.as_bytes())?;
        out.sync_all()?;
        std::fs::rename(&temporary, &target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_saved_choice_is_read_back() {
        let folder = tempfile::tempdir().unwrap();
        let chosen = WindowPrefs {
            sidebar_collapsed: true,
            theme: Theme::Dark,
            accent: Accent::Violet,
            text_size: TextSize::Large,
            density: Density::Compact,
            motion: Motion::Off,
        };
        chosen.save(folder.path()).unwrap();
        assert_eq!(WindowPrefs::load(folder.path()), chosen);
    }

    #[test]
    fn a_file_from_before_the_appearance_settings_keeps_its_choice() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("window.json"), r#"{"sidebar_collapsed":true}"#).unwrap();
        assert_eq!(WindowPrefs::load(folder.path()), WindowPrefs { sidebar_collapsed: true, ..WindowPrefs::default() });
    }

    #[test]
    fn a_name_this_version_does_not_know_loads_as_the_default_and_the_rest_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("window.json"), r#"{"sidebar_collapsed":true,"accent":"plaid","density":"compact"}"#).unwrap();
        let read = WindowPrefs::load(folder.path());
        assert_eq!(read, WindowPrefs { sidebar_collapsed: true, density: Density::Compact, ..WindowPrefs::default() });
    }

    #[test]
    fn each_setting_puts_its_own_attribute_on_the_page() {
        assert_eq!(
            WindowPrefs::default().attributes(),
            [
                ("data-theme", "system"),
                ("data-accent", "neutral"),
                ("data-text-size", "default"),
                ("data-density", "comfortable"),
                ("data-motion", "system"),
            ]
        );
        let chosen = WindowPrefs {
            theme: Theme::Light,
            accent: Accent::Teal,
            text_size: TextSize::Small,
            density: Density::Compact,
            motion: Motion::On,
            ..WindowPrefs::default()
        };
        let values: Vec<_> = chosen.attributes().iter().map(|(_, value)| *value).collect();
        assert_eq!(values, ["light", "teal", "small", "compact", "on"]);
        assert_eq!(Accent::ALL.len(), 7);
        // The stored name and the attribute are the same word.
        for accent in Accent::ALL {
            assert_eq!(serde_json::to_string(accent).unwrap(), format!("\"{}\"", accent.name()));
        }
    }

    #[test]
    fn a_missing_or_broken_file_gives_the_defaults() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(WindowPrefs::load(folder.path()), WindowPrefs::default());
        std::fs::write(folder.path().join("window.json"), "{not json").unwrap();
        assert_eq!(WindowPrefs::load(folder.path()), WindowPrefs::default());
    }

    #[test]
    fn the_file_is_owner_only_and_leaves_no_temporary_file() {
        let folder = tempfile::tempdir().unwrap();
        WindowPrefs { sidebar_collapsed: true, ..WindowPrefs::default() }.save(folder.path()).unwrap();
        let mode = std::fs::metadata(folder.path().join("window.json")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let names: Vec<_> = std::fs::read_dir(folder.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("window.json")]);
    }
}
