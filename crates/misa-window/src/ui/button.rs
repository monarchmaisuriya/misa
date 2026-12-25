// Copied from Rust/UI (https://github.com/rust-ui/ui), MIT licence: app_crates/registry/src/ui/button.rs
// Changes: the `href` branch that drew a router link is removed; the window has no router; it
// transitions only the properties that change, not all of them.

use dioxus::prelude::*;
use tw_merge::tw_merge;

#[derive(Default, Clone, PartialEq, Eq)]
pub enum ButtonVariant {
    #[default]
    Default,
    Destructive,
    Warning,
    Success,
    Outline,
    Secondary,
    Ghost,
    Link,
}

#[allow(dead_code)]
#[derive(Default, Clone, PartialEq, Eq)]
pub enum ButtonSize {
    #[default]
    Default,
    Sm,
    Lg,
    Icon,
    IconSm,
    IconXs,
}

impl ButtonVariant {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Default => "bg-primary text-primary-foreground shadow-xs hover:bg-primary/90",
            Self::Destructive => {
                "bg-destructive text-white shadow-xs hover:bg-destructive/90 focus-visible:ring-destructive/20 dark:focus-visible:ring-destructive/40 dark:bg-destructive/60"
            }
            Self::Warning => "bg-warning text-warning-foreground hover:bg-warning/90",
            Self::Success => "bg-success text-success-foreground hover:bg-success/90",
            Self::Outline => {
                "border bg-background shadow-xs hover:bg-accent hover:text-accent-foreground dark:bg-input/30 dark:border-input dark:hover:bg-input/5"
            }
            Self::Secondary => "bg-secondary text-secondary-foreground shadow-xs hover:bg-secondary/80",
            Self::Ghost => "hover:bg-accent hover:text-accent-foreground dark:hover:bg-accent/50",
            Self::Link => "text-primary underline-offset-4 hover:underline",
        }
    }
}

impl ButtonSize {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Default => "h-9 px-4 py-2 has-[>svg]:px-3",
            Self::Sm => "h-8 rounded-md gap-1.5 px-3 has-[>svg]:px-2.5",
            Self::Lg => "h-10 rounded-md px-6 has-[>svg]:px-4",
            Self::Icon => "size-9",
            Self::IconSm => "size-8 rounded-md",
            Self::IconXs => "size-6 rounded-md",
        }
    }
}

#[component]
pub fn Button(
    #[props(into, optional)] class: Option<String>,
    #[props(into, optional)] id: Option<String>,
    #[props(default = ButtonVariant::default())] variant: ButtonVariant,
    #[props(default = ButtonSize::default())] size: ButtonSize,
    #[props(optional)] disabled: bool,
    #[props(into, optional)] href: Option<String>,
    // TODO: replace button_type with a proper ButtonType enum (e.g. ButtonType::Submit/Reset/Button)
    #[props(into, optional)] button_type: Option<String>,
    #[props(optional)] onclick: Option<EventHandler<MouseEvent>>,
    #[props(optional)] onpointerdown: Option<EventHandler<PointerEvent>>,
    #[props(optional)] onpointerup: Option<EventHandler<PointerEvent>>,
    #[props(optional)] onpointerleave: Option<EventHandler<PointerEvent>>,
    #[props(optional)] onpointercancel: Option<EventHandler<PointerEvent>>,
    #[props(into, optional)] aria_label: Option<String>,
    #[props(into, optional)] title: Option<String>,
    children: Element,
) -> Element {
    let icon_only = matches!(size, ButtonSize::Icon | ButtonSize::IconSm | ButtonSize::IconXs);
    let title = title.as_deref().or(aria_label.as_deref().filter(|_| icon_only));
    let merged_class = tw_merge!(
        "inline-flex items-center justify-center gap-2 whitespace-nowrap rounded-md text-sm font-medium transition disabled:opacity-50 [&_svg]:pointer-events-none [&_svg:not([class*='size-'])]:size-4 shrink-0 [&_svg]:shrink-0 outline-none focus-visible:border-ring focus-visible:ring-ring/50 focus-visible:ring-[3px] aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40 aria-invalid:border-destructive w-fit hover:cursor-pointer active:scale-[0.98] active:opacity-100 touch-manipulation [-webkit-tap-highlight-color:transparent] select-none [-webkit-touch-callout:none]",
        if icon_only && title.is_some() { "disabled:cursor-default" } else { "disabled:pointer-events-none" },
        variant.as_str(),
        size.as_str(),
        class.as_deref().unwrap_or("")
    );

    let _ = href;
    {
        rsx! {
            button {
                id: id.as_deref(),
                class: "{merged_class}",
                r#type: button_type.as_deref().unwrap_or("button"),
                disabled,
                "aria-label": aria_label.as_deref(),
                title,
                onclick: move |e| {
                    if let Some(handler) = &onclick {
                        handler.call(e);
                    }
                },
                onpointerdown: move |e| {
                    if let Some(handler) = &onpointerdown {
                        handler.call(e);
                    }
                },
                onpointerup: move |e| {
                    if let Some(handler) = &onpointerup {
                        handler.call(e);
                    }
                },
                onpointerleave: move |e| {
                    if let Some(handler) = &onpointerleave {
                        handler.call(e);
                    }
                },
                onpointercancel: move |e| {
                    if let Some(handler) = &onpointercancel {
                        handler.call(e);
                    }
                },
                {children}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_tooltips_use_the_accessible_name_unless_a_hint_is_supplied() {
        for size in [ButtonSize::Icon, ButtonSize::IconSm, ButtonSize::IconXs] {
            let html = dioxus_ssr::render_element(rsx! {
                Button { size, disabled: true, aria_label: "Decrease interval", icons::Minus {} }
            });
            assert!(html.contains("title=\"Decrease interval\""));
            assert!(html.contains(" disabled=true"));
            assert!(!html.contains("disabled:pointer-events-none"));
        }
        let explicit = dioxus_ssr::render_element(rsx! {
            Button { size: ButtonSize::Icon, aria_label: "Add", title: "Add an item", icons::Plus {} }
        });
        assert!(explicit.contains("title=\"Add an item\""));
        let labelled = dioxus_ssr::render_element(rsx! {
            Button { aria_label: "Add an item", icons::Plus {} "Add" }
        });
        assert!(!labelled.contains(" title="));
    }
}
