// Copied from Rust/UI (https://github.com/rust-ui/ui), MIT licence: app_crates/registry/src/ui/skeleton.rs
// Changes: none.

use dioxus::prelude::*;
use tw_merge::tw_merge;

#[component]
pub fn Skeleton(#[props(into, optional)] class: Option<String>) -> Element {
    let merged_class = tw_merge!("animate-pulse rounded-md bg-muted", class.as_deref().unwrap_or(""));

    rsx! {
        div { class: "{merged_class}" }
    }
}
