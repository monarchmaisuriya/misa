use gpui::{point, prelude::*, px, size, App, Bounds, Menu, MenuItem, TitlebarOptions, WindowBounds, WindowOptions};
use misa_core::{TIMELINE_APP_NAME, WINDOW_KEY_FROM_INPUT};
use misa_window::shell::{Section, Shell};
use misa_window::{fonts, keys, microphone_in_use, reopen_with_key, Icons, Quit, Speakers, Timeline};
use std::path::PathBuf;
use std::sync::Arc;

/// What the window was started with.
struct Arguments {
    data_dir: PathBuf,
    section: Option<(String, Section)>,
    /// The recorder that started this window writes the data key to its input.
    key_from_input: bool,
}

/// `misa-timeline [--data-dir <folder>] [--section <name>] [--key-from-input]`, in any order.
fn arguments() -> anyhow::Result<Arguments> {
    const USAGE: &str = "usage: misa-timeline [--data-dir <folder>] [--section <name>] [--key-from-input]";
    let (mut data_dir, mut section, mut key_from_input) = (None, None, false);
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
            section = Some((value, found));
        } else {
            anyhow::bail!(USAGE);
        }
    }
    let data_dir = data_dir.unwrap_or_else(misa_core::paths::default_misa_data_dir);
    Ok(Arguments { data_dir, section, key_from_input })
}

/// How this window got the data key.
enum Unlocked {
    /// The key is set; open the window.
    Ready,
    /// The running Misa is starting a window with the key; this one quits.
    Reopening,
}

/// Gets the data key without asking the keychain whenever Misa is running:
/// from the recorder that started this window, or by asking the running
/// Misa to start the window again with the key. Only when Misa isn't
/// running does the window read the keychain itself. It never makes a key.
fn unlock_data(arguments: &Arguments, runtime: &tokio::runtime::Runtime) -> anyhow::Result<Unlocked> {
    if arguments.key_from_input {
        let key = misa_db::read_handed_data_key(&mut std::io::stdin().lock())?;
        return set_key(key, &arguments.data_dir).map(|()| Unlocked::Ready);
    }
    let section = arguments.section.as_ref().map(|(name, _)| name.as_str());
    match runtime.block_on(reopen_with_key(&arguments.data_dir, section, std::process::id())) {
        Ok(()) => return Ok(Unlocked::Reopening),
        Err(error) => eprintln!("reading the data key from the keychain: {error:#}"),
    }
    let keychain = misa_secrets::data_key::LoginKeychain::for_this_app()?;
    if let Some(key) = misa_secrets::data_key::load(&keychain)? {
        set_key(key, &arguments.data_dir)?;
    }
    Ok(Unlocked::Ready)
}

fn set_key(key: misa_db::DataKey, data_dir: &std::path::Path) -> anyhow::Result<()> {
    anyhow::ensure!(misa_db::set_data_key(key), "a different data key was already in use");
    misa_db::sealed::set_work_dir(data_dir.join("tmp"));
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let arguments = arguments()?;
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    if let Unlocked::Reopening = unlock_data(&arguments, &runtime)? {
        return Ok(());
    }
    let Arguments { data_dir, section, .. } = arguments;
    let section = section.map(|(_, section)| section);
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
