//! What can be pressed, shared by every part of the window.

use crate::theme::{icon, Theme, Type, CHIP, CONTROL};
use gpui::{div, prelude::*, px, Context, Div, ElementId, Role, SharedString, Stateful, Toggled, Window};

/// Everything that can be pressed: named, reachable by keyboard, with a ring
/// when the keyboard is on it. An element takes one hover colour, so the two
/// kinds of button below each add their own.
pub(crate) fn button(id: impl Into<ElementId>, name: impl Into<SharedString>, theme: Theme) -> Stateful<Div> {
    div()
        .id(id)
        .key_context("Button")
        .role(Role::Button)
        .aria_label(name)
        .tab_index(0)
        .flex()
        .items_center()
        .rounded_md()
        .border_2()
        .border_color(theme.background.opacity(0.))
        .focus_visible(|style| style.border_color(theme.focus))
}

pub(crate) fn pressable(id: impl Into<ElementId>, name: impl Into<SharedString>, theme: Theme) -> Stateful<Div> {
    button(id, name, theme).hover(|style| style.bg(theme.hover)).active(|style| style.bg(theme.open))
}

/// The one thing to press next.
pub(crate) fn filled(id: impl Into<ElementId>, name: impl Into<SharedString>, theme: Theme) -> Stateful<Div> {
    button(id, name, theme)
        .bg(theme.text)
        .text_color(theme.background)
        .hover(|style| style.bg(theme.text.opacity(0.85)))
        .active(|style| style.bg(theme.text.opacity(0.75)))
}

/// How an `action` button looks.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Look {
    /// The one thing to press next on a page.
    Primary,
    /// Any other action.
    Secondary,
    /// An action that deletes or rebuilds data.
    Danger,
}

/// A button with words and, before them, an optional icon. Every action in
/// the window is one of these, so they share one height and one shape. A
/// button that is not `allowed` is dimmed; the caller adds the click only to
/// allowed ones.
pub(crate) fn action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    glyph: Option<&'static str>,
    look: Look,
    allowed: bool,
    theme: Theme,
) -> Stateful<Div> {
    let label = label.into();
    let ink = match look {
        Look::Primary => theme.background,
        Look::Secondary => theme.text,
        Look::Danger => theme.danger,
    };
    let base = match look {
        Look::Primary => filled(id, label.clone(), theme),
        Look::Secondary => pressable(id, label.clone(), theme).border_1().border_color(theme.line),
        Look::Danger => pressable(id, label.clone(), theme).border_1().border_color(theme.danger).text_color(theme.danger),
    };
    base.flex_none()
        .h(CONTROL)
        .px_3()
        .gap_2()
        .justify_center()
        .label()
        .whitespace_nowrap()
        .when_some(glyph, |button, glyph| button.child(icon(glyph, ink)))
        .child(label)
        .when(!allowed, |button| button.opacity(0.4))
}

/// A square button that shows only an icon; `name` is what a screen reader says.
pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    glyph: &'static str,
    allowed: bool,
    theme: Theme,
) -> Stateful<Div> {
    pressable(id, name, theme)
        .flex_none()
        .size(CONTROL)
        .justify_center()
        .child(icon(glyph, theme.muted))
        .when(!allowed, |button| button.opacity(0.4))
}

/// A small rounded label: a tool Misa used, a plugin's kind.
pub(crate) fn chip(id: impl Into<ElementId>, glyph: Option<&'static str>, text: impl Into<SharedString>, theme: Theme) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .max_w_full()
        .h(CHIP)
        .px_2()
        .rounded_full()
        .border_1()
        .border_color(theme.line)
        .small()
        .text_color(theme.muted)
        .aria_label(text.clone())
        .when_some(glyph, |chip, glyph| chip.child(icon(glyph, theme.muted).size_3()))
        .child(div().min_w_0().truncate().child(text))
}

/// How serious a `notice` is.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Tone {
    /// Worth knowing.
    Info,
    /// Something failed or was refused.
    Error,
}

/// A line of news or a failure, in a box that wraps its words to fit.
pub(crate) fn notice(id: impl Into<ElementId>, text: impl Into<SharedString>, tone: Tone, theme: Theme) -> Stateful<Div> {
    let text = text.into();
    let (glyph, ink) = match tone {
        Tone::Info => ("info", theme.muted),
        Tone::Error => ("circle-x", theme.danger),
    };
    div()
        .id(id)
        .role(if tone == Tone::Error { Role::Alert } else { Role::Status })
        .aria_label(text.clone())
        .flex()
        .items_start()
        .gap_2()
        .w_full()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(if tone == Tone::Error { theme.danger.opacity(0.4) } else { theme.line })
        .bg(theme.panel)
        .child(div().flex_none().pt(px(1.)).child(icon(glyph, ink)))
        .child(div().flex_1().min_w_0().text_color(if tone == Tone::Error { theme.danger } else { theme.text }).child(text))
}

/// One short line saying what failed, placed beside or under what it is about.
pub(crate) fn failed_line(id: impl Into<ElementId>, text: impl Into<SharedString>, theme: Theme) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Alert)
        .aria_label(text.clone())
        .flex()
        .items_start()
        .gap_1()
        .min_w_0()
        .small()
        .text_color(theme.danger)
        .child(div().flex_none().pt(px(1.)).child(icon("circle-x", theme.danger).size_3()))
        .child(div().min_w_0().child(text))
}

/// The box around a one-line text field.
pub(crate) fn field_box(theme: Theme) -> Div {
    div().flex().items_center().min_w_0().h(CONTROL).px_2().rounded_md().border_1().border_color(theme.line).bg(theme.background)
}

/// An on/off switch. The caller adds the click.
pub(crate) fn switch(id: impl Into<ElementId>, name: impl Into<SharedString>, on: bool, theme: Theme) -> Stateful<Div> {
    let track = if on { theme.text } else { theme.line };
    button(id, name, theme)
        .role(Role::Switch)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .rounded_full()
        .child(
            div()
                .flex()
                .items_center()
                .w(px(32.))
                .h(px(18.))
                .p(px(2.))
                .rounded_full()
                .bg(track)
                .when(on, |track| track.justify_end())
                .child(div().size(px(14.)).rounded_full().bg(theme.background)),
        )
}

/// Choices of which exactly one is picked, side by side; wraps when narrow.
pub(crate) fn choices(name: impl Into<SharedString>, items: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    let name = name.into();
    div().flex().flex_wrap().gap_1().children(items.into_iter().map(move |item| item.aria_description(name.clone())))
}

/// One of `choices`. A choice that is not `allowed` cannot be pressed; the
/// caller adds the click only to allowed ones.
pub(crate) fn choice(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    picked: bool,
    allowed: bool,
    theme: Theme,
) -> Stateful<Div> {
    let label = label.into();
    let item = button(id, label.clone(), theme)
        .role(Role::RadioButton)
        .aria_toggled(if picked { Toggled::True } else { Toggled::False })
        .h(CONTROL)
        .px_3()
        .border_1()
        .border_color(if picked { theme.text } else { theme.line })
        .when(picked, |item| item.bg(theme.open))
        .child(label);
    if allowed {
        item.hover(|style| style.bg(theme.hover))
    } else {
        item.text_color(theme.muted.opacity(0.5))
    }
}

/// The small label shown while the pointer rests on a control.
pub(crate) struct Hint(pub SharedString);

impl Render for Hint {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        div().px_2().py_1().rounded_md().bg(theme.text).text_color(theme.background).text_xs().child(self.0.clone())
    }
}
