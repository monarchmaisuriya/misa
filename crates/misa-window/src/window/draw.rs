//! What the window looks like.

use super::*;
use crate::controls::{filled, pressable};
use crate::theme::{icon, Theme, ROW, TOP};
use gpui::{
    canvas, div, fill, img, point, px, size, uniform_list, AccessibleAction, AnyElement, AnyView, App, ClickEvent,
    CursorStyle, Div, Focusable, FontWeight, Hsla, ImageSource, MouseButton, MouseMoveEvent, ObjectFit, Render, Role,
    SharedString, Stateful,
};
use misa_db::CallSide;

/// Room for the close, minimise and zoom buttons.
const SIDE: Pixels = px(308.);
const RESULT: Pixels = px(56.);
const STRIP: Pixels = px(32.);
/// Digits differ in width, so a time has a column of its own.
const TIME: Pixels = px(40.);

fn clock(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local).format("%H:%M").to_string()
}

fn date_in_words(date: NaiveDate) -> String {
    match (today() - date).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => date.format("%A, %-d %B %Y").to_string(),
    }
}

fn number(n: usize) -> String {
    let digits = n.to_string();
    let groups: Vec<_> = digits.as_bytes().rchunks(3).rev().map(String::from_utf8_lossy).collect();
    groups.join(",")
}

struct Hint(SharedString);

impl Render for Hint {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        div().px_2().py_1().rounded_md().bg(theme.text).text_color(theme.background).text_xs().child(self.0.clone())
    }
}

fn icon_button(name: &'static str, picture: &'static str, keys: &'static str, theme: Theme) -> Stateful<Div> {
    with_icon(pressable(name, name, theme), name, picture, keys, theme.muted)
}

fn with_icon(
    button: Stateful<Div>,
    name: &'static str,
    picture: &'static str,
    keys: &'static str,
    color: Hsla,
) -> Stateful<Div> {
    button
        .aria_keyshortcuts(keys)
        .size_8()
        .flex_none()
        .justify_center()
        .child(icon(picture, color))
        .tooltip(move |_, cx| -> AnyView { cx.new(|_| Hint(format!("{name}  {keys}").into())).into() })
}

/// A press handler for the timeline.
fn press(
    cx: &Context<Timeline>,
    act: impl Fn(&mut Timeline, &mut Window, &mut Context<Timeline>) + 'static,
) -> Box<dyn Fn(&ClickEvent, &mut Window, &mut App)> {
    Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| act(this, window, cx)))
}

impl Timeline {
    fn top(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let typing = self.question.focus_handle(cx).is_focused(window);
        let can_go_on = self.day.date < today();
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(TOP)
            .pl_3()
            .pr_3()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |event, window, _| match event.click_count {
                2 => window.titlebar_double_click(),
                _ => window.start_window_move(),
            })
            .child(
                icon_button("Day before", "back", "⌘[", theme)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(press(cx, |this, window, cx| this.move_day(false, window, cx))),
            )
            .child(
                div()
                    .id("date")
                    .role(Role::Heading)
                    .aria_label(date_in_words(self.day.date))
                    .px_1()
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .child(date_in_words(self.day.date)),
            )
            .when(can_go_on, |row| {
                row.child(
                    icon_button("Day after", "forward", "⌘]", theme)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(press(cx, |this, window, cx| this.move_day(true, window, cx))),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .w(px(232.))
                    .h_8()
                    .px_2()
                    .rounded_md()
                    .border_1()
                    .border_color(if typing { theme.focus } else { theme.line })
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.question.focus_handle(cx).focus(window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(icon("search", theme.muted))
                    .child(self.question.clone())
                    .when(self.question.read(cx).text().is_empty(), |field| {
                        field.child(div().flex_none().text_xs().text_color(theme.muted).child("⌘F"))
                    })
                    .when(!self.question.read(cx).text().trim().is_empty(), |field| {
                        let offer = ask_offer(self.ask_ready.as_ref());
                        let button = pressable("ask", format!("Ask, ⌘↵. {}", offer.line), theme)
                            .flex_none()
                            .h_6()
                            .px_1p5()
                            .gap_1()
                            .text_xs()
                            .child("Ask")
                            .child(div().text_color(theme.muted).child("⌘↵"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                        field.child(if offer.usable {
                            button.on_click(press(cx, |this, window, cx| this.ask_question(window, cx)))
                        } else {
                            // Pressing still says why, through ask_question.
                            button
                                .text_color(theme.muted)
                                .on_click(press(cx, |this, window, cx| this.ask_question(window, cx)))
                        })
                    }),
            )
            .child(
                icon_button("Moments", "list", "⌘L", theme)
                    .aria_expanded(matches!(self.side, Side::Moments | Side::Filters))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(press(cx, |this, _, cx| this.toggle_list(cx))),
            )
    }

    /// The picture, or why there is none.
    fn screen(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let area = || div().flex().flex_col().flex_1().min_h_0().min_w_0().items_center().justify_center();
        let says = |line: &'static str| {
            div().id("status").role(Role::Status).aria_label(line).text_color(theme.muted).child(line)
        };
        match self.loaded {
            Loaded::Loading => return area().into_any_element(),
            Loaded::NoRecordings => {
                return area().child(says("Nothing recorded yet. Start Misa from the menu bar.")).into_any_element()
            }
            Loaded::Failed => {
                return area()
                    .gap_3()
                    .child(says("This day could not be read."))
                    .child(self.link("Try again", theme).on_click(press(cx, |this, window, cx| {
                        this.load(this.day.date, None, window, cx);
                    })))
                    .into_any_element()
            }
            Loaded::Ready => {}
        }
        if self.day.is_empty() {
            return area()
                .gap_3()
                .child(says("Nothing recorded on this day."))
                .when_some(self.day_before, |area, date| {
                    area.child(self.link(format!("Go to {}", date_in_words(date)), theme).on_click(press(
                        cx,
                        move |this, window, cx| this.load(date, None, window, cx),
                    )))
                })
                .into_any_element();
        }
        let picture = match self.pictures.shown() {
            Some(Picture::Ready(image)) => area()
                .px_3()
                .child(
                    img(ImageSource::Render(image.clone()))
                        .id("picture")
                        .role(Role::Image)
                        .aria_label("The screen at this moment")
                        .size_full()
                        .rounded_md()
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
            Some(Picture::NotKept) => area().child(says("No picture was kept for this moment.")).into_any_element(),
            Some(Picture::DeletedByAge) => {
                area().child(says("This picture was deleted because of its age.")).into_any_element()
            }
            Some(Picture::Unreadable) => area().child(says("This picture could not be read.")).into_any_element(),
            None => match self.call {
                Some(_) => div().into_any_element(),
                None => area().into_any_element(),
            },
        };
        let alone = self.pictures.shown().is_none();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(picture)
            .when_some(self.call.as_ref(), |column, call| column.child(self.transcript(call, alone, theme)))
            .into_any_element()
    }

    fn transcript(&self, call: &Call, alone: bool, theme: Theme) -> impl IntoElement {
        let instead = match &call.lines {
            None => Some("This call could not be read."),
            Some(lines) if lines.is_empty() => Some("No words were heard."),
            Some(_) => None,
        };
        let mut last = None;
        let lines = call.lines.iter().flatten().map(|line| {
            let side = match line.side {
                CallSide::Microphone => "Microphone",
                CallSide::Computer => "Computer",
            };
            let turn = last.replace(side) != Some(side);
            let words = div().max_w(px(480.)).child(line.text.clone());
            div()
                .flex()
                .flex_col()
                .gap_1()
                .when(turn, |line| line.pt_2().child(div().text_xs().text_color(theme.muted).child(side)))
                // Like a chat: this side of the call on the right, the other on the left.
                .map(|area| match line.side {
                    CallSide::Microphone => area.items_end().child(words.px_3().py_1p5().rounded_xl().bg(theme.hover)),
                    CallSide::Computer => area.items_start().child(words),
                })
        });
        div()
            .id("transcript")
            .role(Role::Document)
            .aria_label("What was said")
            .flex()
            .flex_col()
            .items_center()
            .w_full()
            .px_3()
            .pt_3()
            .map(|area| if alone { area.flex_1().min_h_0() } else { area.flex_none().max_h(px(152.)) })
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap_2()
                    .w_full()
                    .max_w(px(640.))
                    .children(lines)
                    .children(instead.map(|line| div().text_center().text_color(theme.muted).child(line))),
            )
    }

    fn link(&self, text: impl Into<SharedString>, theme: Theme) -> Stateful<Div> {
        let text = text.into();
        filled("go", text.clone(), theme).h_8().px_3().font_weight(FontWeight::MEDIUM).child(text)
    }

    /// One line: when, where.
    fn caption(&self, theme: Theme) -> impl IntoElement {
        let words = self.day.open_moment().map(|moment| {
            let (place, title) = match &moment.kind {
                DayMomentKind::Screen { app, title, .. } => (app.clone(), title.clone()),
                DayMomentKind::Call { .. } => ("Call".into(), String::new()),
            };
            let into = misa_time::Duration::from_std(self.into_call).unwrap_or_default();
            ((moment.at + into).with_timezone(&Local).format("%H:%M:%S").to_string(), place, title)
        });
        div()
            .id("caption")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap_2()
            .h(px(40.))
            .px_4()
            .when_some(words, |line, (time, place, title)| {
                line.role(Role::Status)
                    .aria_label(format!("{time} {place} {title}"))
                    .child(div().flex_none().w(px(64.)).whitespace_nowrap().text_right().text_color(theme.muted).child(time))
                    .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(place))
                    .when(!title.is_empty(), |line| {
                        line.child(div().min_w_0().truncate().text_color(theme.muted).child(title))
                    })
            })
    }

    fn player(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let (name, picture) = if self.playing.is_some() { ("Pause", "pause") } else { ("Play", "play") };
        let speed = format!("{}×", self.speed());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .mx_3()
            .mb_3()
            .p_2()
            .rounded_xl()
            .border_1()
            .border_color(theme.line)
            .bg(theme.panel)
            .child(
                with_icon(filled(name, name, theme), name, picture, "Space", theme.background)
                    .rounded_full()
                    .on_click(press(cx, |this, window, cx| this.play_or_pause(window, cx))),
            )
            .child(self.strip(theme, cx))
            .when(self.quiet, |bar| {
                let line = "Sound off during a call";
                bar.child(
                    div()
                        .id("quiet")
                        .role(Role::Status)
                        .aria_label(line)
                        .flex_none()
                        .whitespace_nowrap()
                        .text_xs()
                        .text_color(theme.muted)
                        .child(line),
                )
            })
            .child(
                pressable("speed", format!("Speed {}", self.speed()), theme)
                    .h_8()
                    .w_10()
                    .justify_center()
                    .text_color(theme.muted)
                    .child(speed)
                    .on_click(press(cx, |this, _, cx| this.next_speed(cx))),
            )
    }

    /// The day from its first moment to its last. Calls stand taller.
    fn strip(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let marks: Vec<(f32, bool)> = self
            .day
            .shown()
            .map(|moment| (self.part_of_day(moment.at), matches!(moment.kind, DayMomentKind::Call { .. })))
            .collect();
        let open = self.day.open_moment().map(|moment| {
            let into = misa_time::Duration::from_std(self.into_call).unwrap_or_default();
            self.part_of_day(moment.at + into).min(1.0)
        });
        let (bounds, count, position) = (self.strip.clone(), self.day.len(), self.day.open_position());
        let step = |forward: bool| {
            let this = cx.weak_entity();
            move |_: Option<&_>, window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.step(forward, window, cx));
            }
        };
        let paint = canvas(
            move |area, _, _| bounds.set(area),
            move |area, (), window, _| {
                let mut mark = |part: f32, width: f32, height: f32, color: Hsla| {
                    let left = area.left() + (area.size.width - px(width)) * part;
                    let top = area.top() + (area.size.height - px(height)) / 2.;
                    // Whole pixels keep thin marks equally sharp.
                    let at = point(left.round(), top.round());
                    window.paint_quad(fill(Bounds::new(at, size(px(width), px(height))), color));
                };
                let mut last = None;
                for &(part, call) in &marks {
                    // Moments that fall on one pixel are one mark.
                    let pixel = (part * f32::from(area.size.width)).round() as i32;
                    if last.replace((pixel, call)) == Some((pixel, call)) {
                        continue;
                    }
                    match call {
                        true => mark(part, 3., 16., theme.muted),
                        false => mark(part, 1., 8., theme.muted.opacity(0.7)),
                    }
                }
                if let Some(part) = open {
                    mark(part, 2., f32::from(STRIP), theme.text);
                }
            },
        );
        div()
            .id("strip")
            .role(Role::Slider)
            .aria_label("Time of day")
            .aria_value(self.day.open_moment().map(|moment| clock(moment.at)).unwrap_or_default())
            .aria_min_numeric_value(1.)
            .aria_max_numeric_value(count.max(1) as f64)
            .aria_numeric_value((position + 1) as f64)
            .aria_numeric_value_step(1.)
            .on_a11y_action(AccessibleAction::Increment, step(true))
            .on_a11y_action(AccessibleAction::Decrement, step(false))
            .flex_1()
            .h(STRIP)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    this.stop(cx);
                    this.scrubbing = true;
                    this.scrub(event.position.x, window, cx);
                }),
            )
            .child(paint.size_full())
    }

    fn side(&self, theme: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let quiet = |line: SharedString| div().flex_none().px_2().py_2().text_color(theme.muted).child(line);
        let column = div()
            .id("side")
            .flex()
            .flex_col()
            .flex_none()
            .w(SIDE)
            .mr_3()
            .mb_3()
            .p_2()
            .rounded_xl()
            .border_1()
            .border_color(theme.line)
            .bg(theme.panel);
        // Under any search, the line that says where Ask sends the text.
        let column = column.when(
            self.side == Side::Results
                && self.asked == Asked::Idle
                && !self.question.read(cx).text().trim().is_empty(),
            |column| column.child(quiet(ask_offer(self.ask_ready.as_ref()).line.into()).text_xs()),
        );
        Some(match self.side {
            Side::Closed => return None,
            Side::Moments => column.child(self.filter_button(theme, cx)).child(self.moments(theme, cx)),
            Side::Filters => column.child(self.filter_button(theme, cx)).child(self.filters(theme, cx)),
            Side::Results if self.asked != Asked::Idle => column.child(self.reply(theme, cx)).when(
                matches!(self.asked, Asked::Answered { .. }),
                |column| match &self.search {
                    Search::Answered(answer) if !answer.found.is_empty() => column
                        .child(quiet("Sources".into()).text_xs())
                        .child(self.results(answer.found.len(), theme, cx)),
                    _ => column,
                },
            ),
            Side::Results => match &self.search {
                Search::Asking => column.child(quiet("Searching".into())),
                Search::MisaStopped => column.child(quiet("Start Misa to search.".into())),
                Search::Failed => column.child(quiet("Search did not work. Try again.".into())),
                Search::Answered(answer) if answer.found.is_empty() => {
                    column.child(quiet("Nothing found.".into()))
                }
                Search::Answered(answer) => column
                    .child(self.results(answer.found.len(), theme, cx))
                    .when_some(answer.note.clone(), |column, note| column.child(quiet(note.into()).text_xs())),
            },
        })
    }

    /// The answer to the asked question, or what holds it up.
    fn reply(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let (heading, says): (Option<String>, String) = match &self.asked {
            Asked::Idle => (None, String::new()),
            Asked::Waiting => (None, "Asking".into()),
            Asked::Confirm(service) => (
                None,
                format!(
                    "Ask sends your question and the raw, unredacted text of up to 20 moments to {service}. Press Ask again to send, or Cancel."
                ),
            ),
            Asked::Answered { question, text } => (Some(question.clone()), text.clone()),
            Asked::Failed(why) => (None, why.clone()),
        };
        div()
            .id("reply")
            .role(Role::Status)
            .aria_label(says.clone())
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .px_2()
            .py_2()
            .when_some(heading, |reply, question| reply.child(div().text_xs().text_color(theme.muted).child(question)))
            .child(div().text_color(if self.asked == Asked::Waiting { theme.muted } else { theme.text }).child(says))
            .when(matches!(self.asked, Asked::Confirm(_)), |reply| {
                reply.child(
                    pressable("cancel-ask", "Cancel", theme)
                        .self_start()
                        .h_6()
                        .px_2()
                        .text_xs()
                        .child("Cancel")
                        .on_click(press(cx, |this, _, cx| this.cancel_ask(cx))),
                )
            })
    }

    fn filter_button(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.day.filter().name().to_string();
        let choosing = self.side == Side::Filters;
        let count = (!choosing).then(|| number(self.day.len()));
        pressable("filter", format!("Show: {name}"), theme)
            .aria_expanded(choosing)
            .flex_none()
            .h(ROW)
            // With the border, the same inset as the rows.
            .px(px(6.))
            .gap_2()
            .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(if choosing { "Show".into() } else { name }))
            .child(div().flex_1())
            .children(count.map(|count| div().flex_none().text_color(theme.muted).child(count)))
            .on_click(press(cx, |this, _, cx| {
                this.side = if this.side == Side::Filters { Side::Moments } else { Side::Filters };
                cx.notify();
            }))
    }

    fn row(id: usize, open: bool, count: usize, theme: Theme) -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::ListItem)
            .aria_selected(open)
            .aria_position_in_set(id + 1)
            .aria_size_of_set(count)
            .w_full()
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .map(|row| match open {
                true => row.bg(theme.open),
                false => row.hover(|style| style.bg(theme.hover)),
            })
    }

    fn moments(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let draw = move |this: &mut Self, range: std::ops::Range<usize>, _: &mut Window, cx: &mut Context<Self>| {
            let (open, count) = (this.day.open_position(), this.day.len());
            range
                .filter_map(|position| {
                    let moment = this.day.moment(position)?;
                    let (place, title) = match &moment.kind {
                        DayMomentKind::Screen { app, title, .. } => (app.clone(), title.clone()),
                        DayMomentKind::Call { .. } => ("Call".into(), String::new()),
                    };
                    let row = Self::row(position, position == open, count, theme)
                        .aria_label(format!("{} {place} {title}", clock(moment.at)))
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(ROW)
                        .child(div().flex_none().w(TIME).whitespace_nowrap().text_color(theme.muted).child(clock(moment.at)))
                        .child(div().flex_none().max_w(px(120.)).truncate().child(place))
                        .child(div().flex_1().min_w_0().truncate().text_color(theme.muted).child(title))
                        .on_click(press(cx, move |this, window, cx| {
                            this.stop(cx);
                            this.open(position, window, cx);
                        }));
                    Some(row)
                })
                .collect::<Vec<_>>()
        };
        uniform_list("moments", self.day.len(), cx.processor(move |this, range, window, cx| draw(this, range, window, cx)))
            .track_scroll(&self.rows)
            .flex_1()
            .min_h_0()
            .pb_3()
    }

    fn filters(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let filters = self.day.filters();
        let count = filters.len();
        let rows = filters.into_iter().enumerate().map(|(ix, (filter, moments))| {
            let name = filter.name().to_string();
            Self::row(ix, filter == *self.day.filter(), count, theme)
                .aria_label(format!("{name}, {moments} moments"))
                .key_context("Button")
                .tab_index(0)
                .border_2()
                .border_color(theme.background.opacity(0.))
                .px(px(6.))
                .focus_visible(|style| style.border_color(theme.focus))
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .h(ROW)
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(div().flex_none().text_color(theme.muted).child(number(moments)))
                .on_click(press(cx, move |this, window, cx| this.set_filter(filter.clone(), window, cx)))
        });
        div().id("filters").role(Role::List).flex().flex_col().flex_1().min_h_0().overflow_y_scroll().children(rows)
    }

    fn results(&self, count: usize, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let draw = move |this: &mut Self, range: std::ops::Range<usize>, _: &mut Window, cx: &mut Context<Self>| {
            let Search::Answered(answer) = &this.search else { return Vec::new() };
            range
                .filter_map(|position| {
                    let found = answer.found.get(position)?;
                    let at = found.at.with_timezone(&Local);
                    let time = match date_of(found.at) == today() {
                        true => at.format("%H:%M").to_string(),
                        false => at.format("%-d %b %H:%M").to_string(),
                    };
                    let row = Self::row(position, this.result == Some(position), count, theme)
                        .aria_label(format!("{time} {} {}", found.place, found.passage))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .h(RESULT)
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(div().flex_none().text_color(theme.muted).child(time))
                                .child(div().min_w_0().truncate().child(found.place.clone())),
                        )
                        .child(div().truncate().text_color(theme.muted).child(found.passage.clone()))
                        .on_click(press(cx, move |this, window, cx| this.open_result(position, window, cx)));
                    Some(row)
                })
                .collect::<Vec<_>>()
        };
        uniform_list("results", count, cx.processor(move |this, range, window, cx| draw(this, range, window, cx)))
            .track_scroll(&self.rows)
            .flex_1()
            .min_h_0()
            .pb_3()
    }
}

impl Render for Timeline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        div()
            .id("timeline")
            .key_context("Timeline")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &Close, window, _| window.remove_window()))
            .on_action(cx.listener(|this, _: &Back, window, cx| this.step(false, window, cx)))
            .on_action(cx.listener(|this, _: &Forward, window, cx| this.step(true, window, cx)))
            .on_action(cx.listener(|this, _: &Up, window, cx| this.up_or_down(false, window, cx)))
            .on_action(cx.listener(|this, _: &Down, window, cx| this.up_or_down(true, window, cx)))
            .on_action(cx.listener(|this, _: &PlayOrPause, window, cx| this.play_or_pause(window, cx)))
            .on_action(cx.listener(|this, _: &Find, window, cx| this.question.focus_handle(cx).focus(window, cx)))
            .on_action(cx.listener(|this, _: &AskQuestion, window, cx| this.ask_question(window, cx)))
            .on_action(cx.listener(|this, _: &Leave, window, cx| this.leave(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleList, _, cx| this.toggle_list(cx)))
            .on_action(cx.listener(|this, _: &DayBefore, window, cx| this.move_day(false, window, cx)))
            .on_action(cx.listener(|this, _: &DayAfter, window, cx| this.move_day(true, window, cx)))
            .on_action(cx.listener(|this, _: &Today, window, cx| this.load(today(), None, window, cx)))
            .on_action(cx.listener(|_, _: &NextControl, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &PreviousControl, window, cx| window.focus_prev(cx)))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if this.scrubbing && event.pressed_button == Some(MouseButton::Left) {
                    this.scrub(event.position.x, window, cx);
                } else {
                    this.scrubbing = false;
                }
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(crate::fonts::BODY)
            .text_size(px(13.))
            .child(self.top(theme, window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(self.screen(theme, cx))
                            .child(self.caption(theme)),
                    )
                    .children(self.side(theme, cx)),
            )
            .when(!self.day.is_empty(), |window| window.child(self.player(theme, cx)))
    }
}
