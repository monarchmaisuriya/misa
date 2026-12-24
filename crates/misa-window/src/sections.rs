//! The sections beside the timeline, and what they share.

pub mod agents;
pub mod calls;
pub mod chat;
pub mod health;
pub mod models;
pub mod notes;
pub mod plugins;
pub mod settings;

use crate::fonts::BODY;
use crate::controls::pressable;
use crate::theme::{icon, Theme, Type, BODY_SIZE, LABEL, LIST, LIST_MIN, ROW, TOP};
use gpui::{div, prelude::*, Div, ElementId, Role, SharedString, Stateful};
use misa_time::{Local, NaiveDate};

/// A section: its icon and title with at most one action beside it, a
/// line, then `body`. The icon is the one beside the section in the sidebar.
pub(crate) fn page(
    title: &'static str,
    glyph: &'static str,
    action: Option<impl IntoElement>,
    body: impl IntoElement,
    theme: Theme,
) -> Div {
    div()
        .size_full()
        .bg(theme.background)
        .text_color(theme.text)
        .font_family(BODY)
        .text_size(BODY_SIZE)
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap_4()
                .h(TOP)
                .px_6()
                .border_b_1()
                .border_color(theme.line)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(glyph, theme.muted))
                        .child(div().id("section-title").role(Role::Heading).title().child(title)),
                )
                .children(action),
        )
        .child(div().flex().flex_1().min_h_0().child(body))
}

/// One line that says why there is nothing to show, and what fills it.
pub(crate) fn says(line: impl Into<gpui::SharedString>, theme: Theme) -> Stateful<Div> {
    let line = line.into();
    div().id("status").px_6().role(Role::Status).aria_label(line.clone()).text_color(theme.muted).child(line)
}

/// The heading over a group of rows in a page of settings.
pub(crate) fn group(id: impl Into<ElementId>, title: impl Into<SharedString>, theme: Theme) -> Stateful<Div> {
    div().id(id).role(Role::Heading).aria_level(2).pb_2().label().text_color(theme.muted).child(title.into())
}

/// One row in a page of settings: the name and help on the left, at a fixed
/// width so every page lines up, and the control filling the rest.
pub(crate) fn setting_row(label: impl Into<SharedString>, hint: Option<SharedString>, control: impl IntoElement, theme: Theme) -> Div {
    div()
        .flex()
        .gap_6()
        .py_3()
        .border_t_1()
        .border_color(theme.line)
        .child(
            div()
                .flex_none()
                .w(LABEL)
                .flex()
                .flex_col()
                .gap_1()
                .child(div().label().child(label.into()))
                .children(hint.map(|hint| div().small().text_color(theme.muted).child(hint))),
        )
        .child(div().flex_1().min_w_0().flex().flex_col().items_start().gap_2().child(control))
}

/// The scrolling list beside a main pane.
pub(crate) fn list_pane(id: impl Into<ElementId>, theme: Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_1()
        .w(LIST)
        .min_w(LIST_MIN)
        .h_full()
        .overflow_y_scroll()
        .border_r_1()
        .border_color(theme.line)
        .flex()
        .flex_col()
        .gap_0p5()
        .p_2()
}

/// One row of a `list_pane`, opened when pressed.
pub(crate) fn list_row(id: impl Into<ElementId>, name: impl Into<SharedString>, open: bool, theme: Theme) -> Stateful<Div> {
    pressable(id, name, theme).flex_none().gap_2().h(ROW).px_2().min_w_0().when(open, |row| row.bg(theme.open).label())
}

/// The heading over a run of rows in a `list_pane`, such as a day.
pub(crate) fn list_heading(text: impl Into<SharedString>, theme: Theme) -> Div {
    div().px_2().pt_3().pb_1().small().label().text_color(theme.muted).child(text.into())
}

/// `text` with its first letter capitalised: "zoom" shows as "Zoom".
pub(crate) fn capitalised(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

pub(crate) fn date_in_words(date: NaiveDate) -> String {
    match (Local::now().date_naive() - date).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => date.format("%a %-d %b %Y").to_string(),
    }
}

#[cfg(test)]
pub(crate) mod harness {
    //! Opens one section in a window without a screen.

    use crate::theme::{tests::DARK, Icons};
    use gpui::{px, size, AppContext, Context, HeadlessAppContext, Pixels, Render, Size, Window, WindowHandle};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    pub struct Shown<V: 'static> {
        pub cx: HeadlessAppContext,
        pub window: WindowHandle<V>,
    }

    impl<V: Render + 'static> Shown<V> {
        pub fn new(build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static) -> Self {
            Self::sized(size(px(980.), px(700.)), build)
        }

        pub fn sized(area: Size<Pixels>, build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static) -> Self {
            let text = Arc::new(gpui_platform_apple::AppleTextSystem::new());
            let mut cx =
                HeadlessAppContext::with_platform(text, Arc::new(Icons), gpui_platform::current_headless_renderer);
            cx.allow_parking();
            cx.update(|cx| crate::fonts::register(cx).unwrap());
            let window = cx.open_window(area, move |window, cx| cx.new(|cx| build(window, cx))).unwrap();
            Self { cx, window }
        }

        pub fn act<R>(&mut self, act: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> R) -> R {
            let view = self.window;
            let done = self.cx.update(|cx| view.update(cx, act)).unwrap();
            self.cx.run_until_parked();
            done
        }

        /// Waits for `ready`, moving GPUI's test clock 50 ms per try so timed reads run.
        pub fn until(&mut self, what: &str, ready: impl Fn(&V) -> bool) {
            let started = Instant::now();
            loop {
                self.cx.advance_clock(Duration::from_millis(50));
                self.cx.run_until_parked();
                if self.act(|this, _, _| ready(this)) {
                    return;
                }
                assert!(started.elapsed() < Duration::from_secs(20), "waited too long for {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// Draws in the light look and returns what the window shows.
        pub fn picture(&mut self) -> image::RgbaImage {
            DARK.set(false);
            self.cx
                .update_window(self.window.into(), |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                })
                .unwrap();
            self.cx.capture_screenshot(self.window.into()).unwrap()
        }

        /// Draws in both looks, and keeps the pictures when `MISA_WINDOW_SHOTS` names a folder.
        pub fn draw(&mut self, name: &str) {
            for (dark, look) in [(false, "light"), (true, "dark")] {
                DARK.set(dark);
                self.cx
                    .update_window(self.window.into(), |_, window, cx| {
                        window.refresh();
                        window.draw(cx).clear(cx);
                    })
                    .unwrap();
                if let Some(folder) = std::env::var_os("MISA_WINDOW_SHOTS") {
                    let image = self.cx.capture_screenshot(self.window.into()).unwrap();
                    image.save(std::path::Path::new(&folder).join(format!("{name}-{look}.png"))).unwrap();
                }
            }
            DARK.set(false);
        }
    }

    /// Counts the rows of pixels that are not one flat colour between `from` and `to`,
    /// measured from the window's left edge in a window `width` wide. The background, a
    /// row highlight or a line that spans the band keeps a row flat; a glyph or a
    /// control edge makes it uneven.
    pub fn uneven_rows(image: &image::RgbaImage, width: Pixels, from: Pixels, to: Pixels) -> usize {
        let scale = image.width() as f32 / f32::from(width);
        let (from, to) = ((f32::from(from) * scale) as u32, (f32::from(to) * scale) as u32);
        (0..image.height())
            .filter(|&y| {
                let first = image.get_pixel(from, y);
                (from..to).any(|x| image.get_pixel(x, y) != first)
            })
            .count()
    }

    /// A temporary Misa folder, and a runtime for the work a section sends away.
    pub struct Folder {
        folder: tempfile::TempDir,
        pub runtime: tokio::runtime::Runtime,
    }

    impl Folder {
        pub fn new() -> Self {
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
            Self { folder: tempfile::tempdir().unwrap(), runtime }
        }

        pub fn path(&self) -> &std::path::Path {
            self.folder.path()
        }
    }

    /// A stand-in for `misa` in `folder` that runs the shell `body` there.
    pub fn fake_misa_program(folder: &std::path::Path, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let program = folder.join("misa");
        std::fs::write(&program, format!("#!/bin/sh\ncd '{}'\n{body}\n", folder.display())).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// Makes `folder` look like a running Misa: a control token, and a port
    /// that answers `/control/state` as recording.
    pub fn running_misa(folder: &std::path::Path) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(folder.join("config.toml"), format!("api_port = {port}\n")).unwrap();
        std::fs::write(folder.join("control-token"), "control\n").unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
                    head.push(byte[0]);
                }
                let body = r#"{"paused":false,"status":null,"login_item":null,"last_note_failure":null}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
    }
}

/// Closes a section's database reader when the window quits, and waits for
/// it within GPUI's quit timeout. A keyed connection still closing when the
/// process exits crashes it, because SQLCipher frees its state at exit.
pub(crate) fn close_reader_on_quit<T: 'static>(
    cx: &mut gpui::Context<T>,
    reader: impl Fn(&mut T) -> Option<std::sync::Arc<misa_db::DayReader>> + 'static,
    background: tokio::runtime::Handle,
) -> gpui::Subscription {
    cx.on_app_quit(move |this, _| {
        let closing = reader(this).map(|reader| background.spawn(async move { reader.close().await }));
        async move {
            if let Some(closing) = closing {
                let _ = closing.await;
            }
        }
    })
}
