use dioxus::desktop::tao::dpi::LogicalSize;
use dioxus::desktop::tao::event::Event;
use dioxus::desktop::tao::platform::macos::WindowBuilderExtMacOS;
use dioxus::desktop::{Config, WindowBuilder};
use misa_core::{WINDOW_APP_NAME, WINDOW_KEY_FROM_INPUT};
use misa_window::app::{main_window, popup_window, Mode, Section, Start};
use misa_window::readers::Readers;
use misa_window::window_prefs::WindowPrefs;
use misa_window::{open, page, reopen_with_key};
use std::path::PathBuf;

/// What the window was started with.
struct Arguments {
    data_dir: PathBuf,
    section: Option<Section>,
    /// A popup instead of the main window. It needs no data key.
    popup: Option<Mode>,
    /// The recorder that started this window writes the data key to its input.
    key_from_input: bool,
}

/// `misa-timeline [--data-dir <folder>] [--section <name> | --popup <mode>] [--key-from-input]`, in any order.
fn arguments() -> anyhow::Result<Arguments> {
    const USAGE: &str =
        "usage: misa-timeline [--data-dir <folder>] [--section <name> | --popup <selection|snippets|palette|assist>] [--key-from-input]";
    let (mut data_dir, mut section, mut popup, mut key_from_input) = (None, None, None, false);
    let mut arguments = std::env::args_os().skip(1);
    while let Some(name) = arguments.next() {
        if name == WINDOW_KEY_FROM_INPUT && !key_from_input {
            key_from_input = true;
            continue;
        }
        let Some(value) = arguments.next() else { anyhow::bail!(USAGE) };
        if name == "--data-dir" && data_dir.is_none() {
            data_dir = Some(PathBuf::from(value));
        } else if name == "--section" && section.is_none() {
            let value = value.to_string_lossy().into_owned();
            let Some(found) = Section::from_argument(&value) else { anyhow::bail!("no section named {value:?}; {USAGE}") };
            section = Some(found);
        } else if name == "--popup" && popup.is_none() {
            let value = value.to_string_lossy().into_owned();
            let Some(found) = Mode::from_argument(&value) else { anyhow::bail!("no popup named {value:?}; {USAGE}") };
            popup = Some(found);
        } else {
            anyhow::bail!(USAGE);
        }
    }
    if section.is_some() && popup.is_some() {
        anyhow::bail!(USAGE);
    }
    let data_dir = data_dir.unwrap_or_else(misa_core::paths::default_misa_data_dir);
    Ok(Arguments { data_dir, section, popup, key_from_input })
}

/// How this window got the data key.
#[derive(Debug, PartialEq)]
enum Unlocked {
    /// Open the window with this key.
    Key(misa_db::DataKey),
    /// No key exists yet; open the window without one.
    NoKey,
    /// The running Misa is starting a window with the key; this one quits.
    Reopening,
}

/// Gets the data key without asking the keychain whenever Misa is running:
/// from the recorder that started this window (`input`), or by asking the
/// running Misa to start the window again with the key (`reopen`, given the
/// section's lowercase name). Only when Misa doesn't answer does the window
/// read the `keychain` itself. It never makes a key.
fn unlock_data(
    arguments: &Arguments,
    input: &mut impl std::io::Read,
    reopen: impl FnOnce(Option<String>) -> anyhow::Result<()>,
    keychain: impl FnOnce() -> anyhow::Result<Option<misa_db::DataKey>>,
) -> anyhow::Result<Unlocked> {
    if arguments.key_from_input {
        return Ok(Unlocked::Key(misa_db::read_handed_data_key(input)?));
    }
    match reopen(arguments.section.map(|section| section.argument().to_string())) {
        Ok(()) => return Ok(Unlocked::Reopening),
        Err(error) => eprintln!("reading the data key from the keychain: {error:#}"),
    }
    Ok(keychain()?.map_or(Unlocked::NoKey, Unlocked::Key))
}

fn set_key(key: misa_db::DataKey, data_dir: &std::path::Path) -> anyhow::Result<()> {
    anyhow::ensure!(misa_db::set_data_key(key), "a different data key was already in use");
    misa_db::sealed::set_work_dir(data_dir.join("tmp"));
    Ok(())
}

/// What every window gets: the styles and fonts, the appearance saved in
/// `data_dir`, no page but its own, and no web menu on right click.
fn window_config(window: WindowBuilder, data_dir: &std::path::Path) -> Config {
    Config::new()
        .with_custom_head(page::head(&WindowPrefs::load(data_dir)))
        .with_navigation_handler(open::is_own_page)
        .with_disable_context_menu(true)
        .with_window(window.with_title(WINDOW_APP_NAME))
}

fn popup_window_builder(mode: Mode) -> WindowBuilder {
    let window = WindowBuilder::new().with_resizable(false);
    if mode == Mode::Assist {
        window.with_inner_size(LogicalSize::new(360.0, 560.0))
            .with_decorations(false).with_always_on_top(true).with_title("Desktop assist")
    } else if mode == Mode::Palette {
        window.with_inner_size(LogicalSize::new(336.0, 288.0))
            .with_titlebar_transparent(true)
            .with_fullsize_content_view(true)
            .with_title_hidden(true)
            .with_titlebar_buttons_hidden(true)
    } else {
        window.with_inner_size(LogicalSize::new(560.0, 420.0))
    }
}

fn main() -> anyhow::Result<()> {
    let arguments = arguments()?;
    if let Some(mode) = arguments.popup {
        // A popup is small, in front of the app the reader is in, and needs no data key.
        let window = popup_window_builder(mode);
        dioxus::LaunchBuilder::desktop()
            .with_cfg(window_config(window, &arguments.data_dir))
            .with_context(mode)
            .with_context(arguments.data_dir)
            .launch(popup_window);
        return Ok(());
    }
    let unlocked = {
        // Dioxus starts its own runtime; this one only asks the running Misa for the key.
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        unlock_data(
            &arguments,
            &mut std::io::stdin().lock(),
            |section| runtime.block_on(reopen_with_key(&arguments.data_dir, section.as_deref(), std::process::id())),
            || Ok(misa_secrets::data_key::load(&misa_secrets::data_key::LoginKeychain::for_this_app()?)?),
        )?
    };
    match unlocked {
        Unlocked::Reopening => return Ok(()),
        Unlocked::Key(key) => set_key(key, &arguments.data_dir)?,
        Unlocked::NoKey => {}
    }
    let Arguments { data_dir, section, .. } = arguments;
    // The page runs up to the window's top edge, under the window's own buttons:
    // the sidebar and the page each keep a strip there that moves the window.
    let window = WindowBuilder::new()
        .with_inner_size(LogicalSize::new(1200.0, 800.0))
        .with_min_inner_size(LogicalSize::new(720.0, 480.0))
        .with_titlebar_transparent(true)
        .with_fullsize_content_view(true)
        .with_title_hidden(true);
    let readers = Readers::default();
    let open = readers.clone();
    // The process ends right after this event, so the readers close inside it.
    let config = window_config(window, &data_dir).with_custom_event_handler(move |event, _| {
        if matches!(event, Event::LoopDestroyed) {
            open.close_before_exit();
        }
    });
    dioxus::LaunchBuilder::desktop()
        .with_cfg(config)
        .with_context(Start { data_dir, section, readers })
        .launch(main_window);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn only_the_action_palette_uses_a_compact_window() {
        let size = |mode| popup_window_builder(mode).window.inner_size;
        assert_eq!(size(Mode::Palette), Some(LogicalSize::new(336.0, 288.0).into()));
        assert_eq!(size(Mode::Selection), Some(LogicalSize::new(560.0, 420.0).into()));
        assert_eq!(size(Mode::Snippets), size(Mode::Selection));
    }

    fn arguments(key_from_input: bool) -> Arguments {
        Arguments { data_dir: PathBuf::from("/data"), section: Some(Section::Notes), popup: None, key_from_input }
    }

    #[test]
    fn a_window_started_by_misa_takes_the_key_from_its_input_only() {
        let key: misa_db::DataKey = [9; 32];
        let unlocked = unlock_data(
            &arguments(true),
            &mut &key[..],
            |_| panic!("a window that was handed the key asked to be started again"),
            || panic!("a window that was handed the key read the keychain"),
        );
        assert_eq!(unlocked.unwrap(), Unlocked::Key(key));
    }

    #[test]
    fn a_window_opened_directly_asks_misa_first_with_the_lowercase_section() {
        let asked = Cell::new(None);
        let unlocked = unlock_data(
            &arguments(false),
            &mut &[][..],
            |section| {
                asked.set(Some(section));
                Ok(())
            },
            || panic!("the keychain was read while Misa answered"),
        );
        assert_eq!(unlocked.unwrap(), Unlocked::Reopening);
        assert_eq!(asked.take(), Some(Some("notes".to_string())));
    }

    #[test]
    fn locked_assist_history_propagates_unlock_failure() {
        let args = Arguments { section: Some(Section::AssistHistory), ..arguments(false) };
        let result = unlock_data(&args, &mut &[][..], |section| {
            assert_eq!(section.as_deref(), Some("assist-history"));
            anyhow::bail!("offline")
        }, || anyhow::bail!("locked"));
        assert_eq!(result.unwrap_err().to_string(), "locked");
    }

    #[test]
    fn without_misa_the_window_reads_the_keychain() {
        let read = Cell::new(false);
        let unlocked = unlock_data(
            &arguments(false),
            &mut &[][..],
            |_| anyhow::bail!("Misa isn't running"),
            || {
                read.set(true);
                Ok(None)
            },
        );
        assert_eq!(unlocked.unwrap(), Unlocked::NoKey);
        assert!(read.get());
    }
}
