use gpui::{point, prelude::*, px, size, App, Bounds, Menu, MenuItem, TitlebarOptions, WindowBounds, WindowOptions};
use misa_core::TIMELINE_APP_NAME;
use misa_window::shell::{Section, Shell};
use misa_window::{fonts, keys, microphone_in_use, Icons, Quit, Speakers, Timeline};
use std::path::PathBuf;
use std::sync::Arc;

/// `misa-timeline [--data-dir <folder>] [--section <name>]`, in either order.
fn arguments() -> anyhow::Result<(PathBuf, Option<Section>)> {
    const USAGE: &str = "usage: misa-timeline [--data-dir <folder>] [--section <name>]";
    let (mut data_dir, mut section) = (None, None);
    let mut arguments = std::env::args_os().skip(1);
    while let Some(name) = arguments.next() {
        let Some(value) = arguments.next() else { anyhow::bail!(USAGE) };
        if name == "--data-dir" && data_dir.is_none() {
            data_dir = Some(PathBuf::from(value));
        } else if name == "--section" && section.is_none() {
            let value = value.to_string_lossy();
            let Some(found) = Section::from_argument(&value) else { anyhow::bail!("no section named {value:?}; {USAGE}") };
            section = Some(found);
        } else {
            anyhow::bail!(USAGE);
        }
    }
    Ok((data_dir.unwrap_or_else(misa_core::paths::default_misa_data_dir), section))
}

/// The window only reads: it uses the data key if one exists and never makes one.
fn unlock_data(data_dir: &std::path::Path) -> anyhow::Result<()> {
    let keychain = misa_secrets::data_key::LoginKeychain::for_this_app()?;
    if let Some(key) = misa_secrets::data_key::load(&keychain)? {
        anyhow::ensure!(misa_db::set_data_key(key), "a different data key was already in use");
        misa_db::sealed::set_work_dir(data_dir.join("tmp"));
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let (data_dir, section) = arguments()?;
    unlock_data(&data_dir)?;
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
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
