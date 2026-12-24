use gpui::{point, prelude::*, px, size, App, Bounds, Menu, MenuItem, TitlebarOptions, WindowBounds, WindowOptions};
use misa_core::{TIMELINE_APP_NAME, WINDOW_KEY_FROM_INPUT};
use misa_window::popup::{self, Mode, Popup};
use misa_window::shell::{Section, Shell};
use misa_window::{fonts, keys, microphone_in_use, reopen_with_key, Icons, Quit, Speakers, Timeline};
use std::path::PathBuf;
use std::sync::Arc;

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
        "usage: misa-timeline [--data-dir <folder>] [--section <name> | --popup <selection|snippets>] [--key-from-input]";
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
    match reopen(arguments.section.map(|section| section.name().to_ascii_lowercase())) {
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

fn main() -> anyhow::Result<()> {
    let arguments = arguments()?;
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    if let Some(mode) = arguments.popup {
        open_popup(mode, arguments.data_dir, runtime.handle().clone());
        return Ok(());
    }
    let unlocked = unlock_data(
        &arguments,
        &mut std::io::stdin().lock(),
        |section| runtime.block_on(reopen_with_key(&arguments.data_dir, section.as_deref(), std::process::id())),
        || Ok(misa_secrets::data_key::load(&misa_secrets::data_key::LoginKeychain::for_this_app()?)?),
    )?;
    match unlocked {
        Unlocked::Reopening => return Ok(()),
        Unlocked::Key(key) => set_key(key, &arguments.data_dir)?,
        Unlocked::NoKey => {}
    }
    let Arguments { data_dir, section, .. } = arguments;
    let background = runtime.handle().clone();
    gpui_platform::application().with_assets(Icons).run(move |cx: &mut App| {
        cx.bind_keys(keys());
        // Without Geist, GPUI draws the same text in its fallback font, so the window stays usable.
        if let Err(error) = fonts::register(cx) {
            eprintln!("could not load the window's fonts, using the system font: {error:#}");
        }
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.set_menus(vec![Menu {
            name: TIMELINE_APP_NAME.into(),
            items: vec![MenuItem::action(format!("Quit {TIMELINE_APP_NAME}"), Quit)],
            disabled: false,
        }]);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1200.), px(800.)), cx))),
            window_min_size: Some(size(misa_window::WINDOW_MIN_WIDTH, misa_window::WINDOW_MIN_HEIGHT)),
            titlebar: Some(TitlebarOptions {
                title: Some(TIMELINE_APP_NAME.into()),
                appears_transparent: true,
                traffic_light_position: Some(point(misa_window::WINDOW_BUTTONS_LEFT, misa_window::WINDOW_BUTTONS_TOP)),
            }),
            ..Default::default()
        };
        let (state_dir, state_handle) = (data_dir.clone(), background.clone());
        let opening = cx.open_window(options, move |window, cx| {
            let timeline = cx.new(|cx| {
                Timeline::new(data_dir, background, Box::<Speakers>::default(), Arc::new(microphone_in_use), window, cx)
            });
            let shell = cx.new(|cx| Shell::new(timeline, state_dir, state_handle, cx));
            if let Some(section) = section {
                shell.update(cx, |shell, cx| shell.show(section, window, cx));
            }
            shell
        });
        cx.spawn(async move |cx| match opening.await {
            Ok(_) => cx.update(|cx| cx.activate(true)),
            Err(error) => {
                eprintln!("could not open the window: {error:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}

/// Opens a popup: a small window in front of the app the reader is in,
/// that quits once it closes or loses focus.
fn open_popup(mode: Mode, data_dir: PathBuf, background: tokio::runtime::Handle) {
    gpui_platform::application().with_assets(Icons).run(move |cx: &mut App| {
        cx.bind_keys(keys());
        cx.bind_keys(popup::keys());
        if let Err(error) = fonts::register(cx) {
            eprintln!("could not load the window's fonts, using the system font: {error:#}");
        }
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(560.), px(420.)), cx))),
            titlebar: Some(TitlebarOptions { title: Some(TIMELINE_APP_NAME.into()), ..Default::default() }),
            is_resizable: false,
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| cx.new(|cx| Popup::new(mode, data_dir, background, window, cx)));
        cx.spawn(async move |cx| match opening.await {
            Ok(_) => cx.update(|cx| cx.activate(true)),
            Err(error) => {
                eprintln!("could not open the popup: {error:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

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
