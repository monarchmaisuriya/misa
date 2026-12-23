//! What can be pressed, shared by every part of the window.

use crate::theme::Theme;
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
        .h(px(26.))
        .px_2()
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
