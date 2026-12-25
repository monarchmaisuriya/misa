// Copied from Rust/UI (https://github.com/rust-ui/ui), MIT licence: app_crates/registry/src/ui/textarea.rs
// Changes: `value`, `oninput` and `aria_label` added, so a page can own the text,
// and `oncommit`, called when the field loses focus.

use dioxus::prelude::*;
use tw_merge::tw_merge;

#[component]
pub fn Textarea(
    #[props(into, default)] class: Option<String>,
    #[props(into, optional)] id: Option<String>,
    #[props(into, default)] placeholder: Option<String>,
    #[props(default = false)] disabled: bool,
    #[props(default = 4)] rows: i64,
    #[props(into, optional)] value: Option<String>,
    #[props(into, optional)] aria_label: Option<String>,
    #[props(optional)] oninput: Option<EventHandler<FormEvent>>,
    #[props(into, optional)] oncommit: Option<EventHandler<()>>,
) -> Element {
    let class = tw_merge!(
        "border-input placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-ring/50 aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40 aria-invalid:border-destructive dark:bg-input/30 flex field-sizing-content min-h-16 w-full rounded-md border bg-transparent px-3 py-2 text-base shadow-xs transition-[color,box-shadow] outline-none focus-visible:ring-2 disabled:cursor-not-allowed disabled:opacity-50 md:text-sm",
        class.as_deref().unwrap_or("")
    );
    rsx! {
        textarea {
            class: "{class}",
            id: id.as_deref(),
            placeholder: placeholder.as_deref().unwrap_or(""),
            disabled,
            rows,
            value: value.as_deref(),
            "aria-label": aria_label.as_deref(),
            oninput: move |event| {
                if let Some(handler) = &oninput {
                    handler.call(event);
                }
            },
            onblur: move |_| {
                if let Some(handler) = &oncommit {
                    handler.call(());
                }
            },
        }
    }
}
