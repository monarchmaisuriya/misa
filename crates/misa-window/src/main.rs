use gpui::{point, prelude::*, px, size, App, Bounds, Menu, MenuItem, TitlebarOptions, WindowBounds, WindowOptions};
use misa_core::TIMELINE_APP_NAME;
use misa_window::shell::Shell;
use misa_window::{fonts, keys, microphone_in_use, Icons, Quit, Speakers, Timeline};
use std::path::PathBuf;
use std::sync::Arc;

fn data_dir() -> anyhow::Result<PathBuf> {
    let mut arguments = std::env::args_os().skip(1);
    match (arguments.next(), arguments.next()) {
        (None, _) => Ok(misa_core::paths::default_misa_data_dir()),
        (Some(name), Some(folder)) if name == "--data-dir" => Ok(folder.into()),
        _ => anyhow::bail!("usage: misa-timeline [--data-dir <folder>]"),
    }
}

fn main() -> anyhow::Result<()> {
    let data_dir = data_dir()?;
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
            window_min_size: Some(size(px(720.), px(480.))),
            titlebar: Some(TitlebarOptions {
                title: Some(TIMELINE_APP_NAME.into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(18.), px(18.))),
            }),
            ..Default::default()
        };
        let (state_dir, state_handle) = (data_dir.clone(), background.clone());
        let opening = cx.open_window(options, |window, cx| {
            let timeline = cx.new(|cx| {
                Timeline::new(data_dir, background, Box::<Speakers>::default(), Arc::new(microphone_in_use), window, cx)
            });
            cx.new(|cx| Shell::new(timeline, state_dir, state_handle, cx))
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
