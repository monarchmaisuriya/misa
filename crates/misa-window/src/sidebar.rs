//! The window's one sidebar: the pages, the saved chats, the settings pages,
//! and Misa's recording state with its Start or Stop button.

use crate::app::{hidden, Chats, FooterAction, Nav, Section};
use crate::recorder::ChatSummary;
use crate::ui::sidenav::{
    Sidenav, SidenavCollapsible, SidenavContent, SidenavFooter, SidenavGroup, SidenavGroupContent,
    SidenavGroupLabel, SidenavHeader, SidenavMenu, SidenavMenuAction, SidenavMenuButton, SidenavMenuItem,
    SidenavMenuSub, SidenavMenuSubButton, SidenavMenuSubItem, SidenavTrigger,
};
use dioxus::prelude::*;

const NEW_CHAT: &str = "New chat";

/// Everything the sidebar shows.
#[derive(Clone, Debug, PartialEq)]
pub struct SidebarState {
    pub nav: Nav,
    /// True while the settings pages are listed under Settings.
    pub settings_menu: bool,
    pub plugins_off: Vec<String>,
    pub recording: bool,
    pub footer_text: String,
    pub footer_action: Option<FooterAction>,
    pub chats: Chats,
    pub open_chat: Option<String>,
    pub new_chat_asked: u32,
}

#[derive(Clone, PartialEq)]
pub struct ChatRemoval {
    ticket: uuid::Uuid,
    pub chat: ChatSummary,
    nav: Nav,
    selected: Option<String>,
    new_chat_asked: u32,
}

impl ChatRemoval {
    pub fn valid(&self, nav: Nav, new_chat_asked: u32, selected: &Option<String>, chats: &Chats) -> bool {
        let Chats::List(list) = chats else { return false };
        let mut matching = list.chats.iter().filter(|item| item.id == self.chat.id);
        nav == self.nav && new_chat_asked == self.new_chat_asked && selected == &self.selected && self.chat.objective_status.is_none()
            && !self.chat.id.starts_with("goal-")
            && matching.next() == Some(&self.chat) && matching.next().is_none()
    }
}

/// The Cmd key that opens a daily page.
fn key(section: Section) -> usize {
    Section::DAILY.iter().position(|daily| *daily == section).map_or(0, |at| at + 1)
}

#[component]
fn SectionIcon(section: Section) -> Element {
    let class = "size-4 shrink-0";
    match section {
        Section::Chat => rsx! { icons::MessageSquare { class } },
        Section::Timeline => rsx! { icons::Clock { class } },
        Section::Calls => rsx! { icons::Phone { class } },
        Section::Goals => rsx! { icons::ListChecks { class } },
        Section::Notes => rsx! { icons::NotebookPen { class } },
        Section::Recording => rsx! { icons::CircleDot { class } },
        Section::CallsVoice => rsx! { icons::Mic { class } },
        Section::NotesMemory => rsx! { icons::ListChecks { class } },
        Section::App => rsx! { icons::Settings { class } },
        Section::Models => rsx! { icons::Cpu { class } },
        Section::Agents => rsx! { icons::Bot { class } },
        Section::Writing => rsx! { icons::PenLine { class } },
        Section::Plugins => rsx! { icons::Puzzle { class } },
        Section::Health => rsx! { icons::Wrench { class } },
        Section::AssistHistory => rsx! { icons::Clock { class } },
        Section::AssistSettings => rsx! { icons::Bot { class } },
        Section::AssistOnboarding => rsx! { icons::ListChecks { class } },
        Section::About => rsx! { icons::Info { class } },
    }
}

/// What the Chats group says in place of a list.
fn chats_note(chats: &Chats) -> Option<String> {
    match chats {
        Chats::Reading => Some("Reading chats".into()),
        Chats::NotRunning => None,
        Chats::Failed(why) => Some(format!("Couldn't read chats: {why}")),
        Chats::List(list) if list.chats.is_empty() && list.unreadable == 0 => Some("No chats yet.".into()),
        Chats::List(_) => None,
    }
}

/// How many chat files Misa could not read, in words.
fn unreadable_note(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 chat file couldn't be read.".into()),
        many => Some(format!("{many} chat files couldn't be read.")),
    }
}

#[component]
pub fn Sidebar(
    state: SidebarState,
    on_show: EventHandler<Section>,
    on_settings: EventHandler<()>,
    on_new_chat: EventHandler<()>,
    on_open_chat: EventHandler<String>,
    on_delete_chat: EventHandler<ChatRemoval>,
    #[props(default)] deleting: bool,
    on_footer: EventHandler<FooterAction>,
) -> Element {
    let sidenav = use_context::<crate::ui::sidenav::SidenavContext>();
    let open = (sidenav.open)();
    let chat_on = !hidden(Section::Chat, &state.plugins_off);
    let on_chat_page = state.nav.open == Section::Chat;
    let daily = Section::DAILY.into_iter().filter(|section| !hidden(*section, &state.plugins_off));
    let settings = Section::SETTINGS.into_iter().filter(|section| !hidden(*section, &state.plugins_off));
    let (chat_rows, unreadable): (Vec<ChatSummary>, usize) = match &state.chats {
        Chats::List(list) => (list.chats.clone(), list.unreadable),
        _ => (Vec::new(), 0),
    };
    let mut pending = use_signal(|| None::<ChatRemoval>);
    let nav = state.nav;
    let new_chat_asked = state.new_chat_asked;
    if pending.peek().as_ref().is_some_and(|review| {
        deleting || !chat_on || !open || !review.valid(nav, new_chat_asked, &state.open_chat, &state.chats)
    }) {
        pending.set(None);
    }
    let review = pending();
    let note = chats_note(&state.chats);
    let footer_action = state.footer_action;
    let dot = if state.recording { "bg-red-500" } else { "bg-muted-foreground/40" };

    rsx! {
        Sidenav { data_collapsible: SidenavCollapsible::Icon,
            // The top padding keeps the window's own buttons clear; the strip also moves the window.
            SidenavHeader { class: "pt-9",
                div {
                    class: "absolute inset-x-0 top-0 h-9",
                    onmousedown: move |_| dioxus::desktop::window().drag(),
                    ondoubleclick: move |_| dioxus::desktop::window().toggle_maximized(),
                }
                div { class: "flex items-center gap-1 group-data-[collapsible=Icon]:flex-col",
                    span { class: "flex-1 truncate px-2 text-sm font-semibold group-data-[collapsible=Icon]:hidden",
                        "Misa"
                    }
                    if chat_on {
                        button {
                            class: "inline-flex size-7 shrink-0 items-center justify-center rounded-md hover:bg-sidenav-accent hover:text-sidenav-accent-foreground focus-visible:ring-2 focus-visible:ring-sidenav-ring outline-hidden",
                            "aria-label": NEW_CHAT,
                            title: NEW_CHAT,
                            onclick: move |_| {
                                pending.set(None);
                                on_new_chat.call(());
                            },
                            icons::Plus { class: "size-4" }
                        }
                    }
                    SidenavTrigger {
                        aria_label: if open { "Collapse sidebar" } else { "Open sidebar" },
                        title: if open { "Collapse sidebar  ⌘\\" } else { "Open sidebar  ⌘\\" },
                        icons::PanelLeft { class: "size-4" }
                    }
                }
            }
            SidenavContent {
                SidenavGroup {
                    SidenavGroupContent {
                        SidenavMenu {
                            for section in daily {
                                SidenavMenuItem { key: "{section.argument()}",
                                    SidenavMenuButton {
                                        title: format!("{}  ⌘{}", section.name(), key(section)),
                                        aria_current: if state.nav.open == section { "page" } else { "false" },
                                        onclick: move |_| on_show.call(section),
                                        SectionIcon { section }
                                        span { class: "truncate", "{section.name()}" }
                                    }
                                }
                            }
                            SidenavMenuItem {
                                SidenavMenuButton {
                                    title: "Settings  ⌘,",
                                    aria_current: if state.nav.open.is_settings() && !(open && state.settings_menu) { "page" } else { "false" },
                                    onclick: move |_| on_settings.call(()),
                                    icons::Settings { class: "size-4 shrink-0" }
                                    span { class: "flex-1 truncate", "Settings" }
                                    icons::ChevronRight {
                                        class: if state.settings_menu { "size-4 shrink-0 rotate-90 transition-transform" } else { "size-4 shrink-0 transition-transform" },
                                    }
                                }
                                // Collapsed to icons there is no room for the list.
                                if state.settings_menu && open {
                                    SidenavMenuSub {
                                        for section in settings {
                                            SidenavMenuSubItem { key: "{section.argument()}",
                                                SidenavMenuSubButton {
                                                    aria_current: if state.nav.open == section { "page" } else { "false" },
                                                    onclick: move |_| on_show.call(section),
                                                    SectionIcon { section }
                                                    span { class: "truncate", "{section.name()}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if chat_on && !matches!(state.chats, Chats::NotRunning) {
                    SidenavGroup { class: "group-data-[collapsible=Icon]:hidden",
                        SidenavGroupLabel { "Chats" }
                        if deleting {
                            p { role: "status", class: "px-2 text-sm", "Deleting chat…" }
                        }
                        for request in review.into_iter() {
                            div { key: "{request.ticket}", class: "min-w-0 text-sm [overflow-wrap:anywhere]",
                                crate::parts::Confirm {
                                    question: "Delete “{request.chat.title}” and its messages? This cannot be undone.",
                                    return_focus: "delete-chat-{request.chat.id}",
                                    yes: "Delete chat", yes_name: "Confirm deletion of {request.chat.title}",
                                    destructive: true,
                                    on_cancel: {
                                        let ticket=request.ticket;
                                        move |_| {
                                            if pending.peek().as_ref().is_some_and(|r|r.ticket==ticket) { pending.set(None); }
                                        }
                                    },
                                    on_yes: move |_| {
                                        if pending.peek().as_ref() == Some(&request) {
                                            pending.set(None);
                                            on_delete_chat.call(request.clone());
                                        }
                                    }
                                }
                            }
                        }
                        SidenavGroupContent {
                            if let Some(note) = note {
                                p { class: "px-2 py-1 text-xs text-muted-foreground", "{note}" }
                            }
                            SidenavMenu {
                                for chat in chat_rows {
                                    SidenavMenuItem { key: "{chat.id}",
                                        SidenavMenuButton {
                                            class: "pr-8",
                                            title: chat.title.clone(),
                                            aria_current: if on_chat_page && state.open_chat.as_deref() == Some(chat.id.as_str()) { "page" } else { "false" },
                                            onclick: {
                                                let id = chat.id.clone();
                                                move |_| on_open_chat.call(id.clone())
                                            },
                                            icons::MessageSquare { class: "size-4 shrink-0" }
                                            span { class: "flex-1 truncate", "{chat.title}" }
                                            if let Some(status) = &chat.objective_status {
                                                span { class: "shrink-0 text-xs text-muted-foreground", "Goal · {status}" }
                                            }
                                            if chat.answering {
                                                span { class: "shrink-0 text-xs text-muted-foreground", "Answering" }
                                            }
                                        }
                                        if !deleting && chat.objective_status.is_none() && !chat.id.starts_with("goal-") {
                                            SidenavMenuAction {
                                                id: "delete-chat-{chat.id}",
                                                show_on_hover: true,
                                                aria_label: format!("Delete chat {}", chat.title),
                                                onclick: {
                                                    let selected=state.open_chat.clone();
                                                    let chat=chat.clone();
                                                    move |_| pending.set(Some(ChatRemoval {
                                                        ticket:uuid::Uuid::new_v4(),chat:chat.clone(),nav,new_chat_asked,selected:selected.clone()
                                                    }))
                                                },
                                                icons::Trash2 { class: "size-4" }
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(note) = unreadable_note(unreadable) {
                                p { class: "px-2 py-1 text-xs text-muted-foreground", "{note}" }
                            }
                        }
                    }
                }
            }
            SidenavFooter {
                div {
                    class: "flex items-center gap-2 px-2 group-data-[collapsible=Icon]:flex-col group-data-[collapsible=Icon]:px-0",
                    "data-recording": "{state.recording}",
                    span {
                        class: "size-2 shrink-0 rounded-full {dot}",
                        "aria-hidden": "true",
                        title: (!open).then_some(state.footer_text.as_str()),
                    }
                    span {
                        class: "min-w-0 flex-1 truncate text-xs text-muted-foreground group-data-[collapsible=Icon]:hidden",
                        role: "status",
                        title: "{state.footer_text}",
                        "{state.footer_text}"
                    }
                    if let Some(action) = footer_action {
                        button {
                            class: "inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md border border-sidenav-border bg-background px-2 text-xs font-medium shadow-xs hover:bg-sidenav-accent hover:text-sidenav-accent-foreground focus-visible:ring-2 focus-visible:ring-sidenav-ring outline-hidden group-data-[collapsible=Icon]:size-7 group-data-[collapsible=Icon]:justify-center group-data-[collapsible=Icon]:px-0",
                            "aria-label": action.name(),
                            title: action.name(),
                            onclick: move |_| on_footer.call(action),
                            match action {
                                FooterAction::Start => rsx! { icons::Play { class: "size-3.5" } },
                                FooterAction::Stop => rsx! { icons::Square { class: "size-3.5" } },
                                FooterAction::OpenMisa => rsx! { icons::Forward { class: "size-3.5" } },
                            }
                            span { class: "group-data-[collapsible=Icon]:hidden", "{action.name()}" }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn deleting_a_saved_chat_requires_a_named_review() {
        use crate::app::shared_sample::{activate, click, target};
        use dioxus::html::{set_event_converter, SerializedHtmlEventConverter};
        use std::{cell::RefCell, rc::Rc};
        type Removed = Rc<RefCell<Vec<String>>>;
        fn fixture() -> Element {
            let removed = use_context::<Removed>();
            rsx! {
                SidenavWrapper { default_open: true,
                    Sidebar {
                        state: state(),
                        on_show: |_| {}, on_settings: |_| {}, on_open_chat: |_| {},
                        on_new_chat: |_| {}, on_footer: |_| {},
                        on_delete_chat: move |request: ChatRemoval| removed.borrow_mut().push(request.chat.id)
                    }
                }
            }
        }
        set_event_converter(Box::new(SerializedHtmlEventConverter));
        let removed = Removed::default();
        let mut dom = VirtualDom::new(fixture);
        dom.insert_any_root_context(Box::new(removed.clone()));
        let first = dom.rebuild_to_vec();
        crate::app::shared_sample::preview("sidebar-saved", &dioxus_ssr::render(&dom));
        let prompt = activate(&mut dom, target(&first, "Delete chat Plan the week"));
        assert!(removed.borrow().is_empty(), "delete fired before review");
        let body = dioxus_ssr::render(&dom);
        assert!(body.contains("Delete “Plan the week” and its messages? This cannot be undone."));
        assert_eq!(body.matches("id=\"delete-chat-a1\"").count(),1);
        assert!(body.contains("data-misa-review=\"delete-chat-a1\""));
        crate::app::shared_sample::preview("sidebar-confirm", &body);
        activate(&mut dom, target(&prompt, "Cancel"));
        assert!(removed.borrow().is_empty());
        let prompt = activate(&mut dom, target(&first, "Delete chat Plan the week"));
        click(&dom, target(&prompt, "Cancel"));
        click(&dom, target(&first, "Delete chat Plan the week"));
        click(&dom, target(&prompt, "Cancel"));
        let prompt = activate(&mut dom, target(&prompt, "Confirm deletion of Plan the week"));
        assert!(removed.borrow().is_empty(), "old approval accepted a reopened review");
        assert!(dioxus_ssr::render(&dom).contains("Delete “Plan the week”"));
        click(&dom, target(&first, "Delete chat Budget"));
        let next = activate(&mut dom, target(&prompt, "Confirm deletion of Plan the week"));
        assert!(removed.borrow().is_empty());
        let replaced = dioxus_ssr::render(&dom);
        assert!(replaced.contains("Delete “Budget”"));
        assert!(replaced.contains("data-misa-review=\"delete-chat-b2\""));
        crate::app::shared_sample::preview("sidebar-replaced", &replaced);
        activate(&mut dom, target(&next, "Cancel"));
        let prompt = activate(&mut dom, target(&first, "Delete chat Plan the week"));
        click(&dom, target(&first, "New chat"));
        activate(&mut dom, target(&prompt, "Confirm deletion of Plan the week"));
        assert!(removed.borrow().is_empty());
        let prompt = activate(&mut dom, target(&first, "Delete chat Plan the week"));
        let confirm = target(&prompt, "Confirm deletion of Plan the week");
        click(&dom, confirm);
        activate(&mut dom, confirm);
        assert_eq!(&*removed.borrow(), &["a1"]);
    }

    use super::*;
    use crate::recorder::ChatList;
    use crate::ui::sidenav::SidenavWrapper;

    fn state() -> SidebarState {
        SidebarState {
            nav: Nav::starting(None),
            settings_menu: false,
            plugins_off: Vec::new(),
            recording: true,
            footer_text: "Recording".into(),
            footer_action: Some(FooterAction::Stop),
            chats: Chats::List(ChatList {
                chats: vec![
                    ChatSummary { id: "a1".into(), title: "Plan the week".into(), messages: 4, answering: false, objective_status: None },
                    ChatSummary { id: "b2".into(), title: "Budget".into(), messages: 2, answering: true, objective_status: None },
                ],
                unreadable: 0,
            }),
            open_chat: Some("a1".into()),
            new_chat_asked: 0,
        }
    }

    #[derive(Clone, PartialEq, Props)]
    struct Shown {
        state: SidebarState,
        open: bool,
    }

    fn shown(props: Shown) -> Element {
        rsx! {
            SidenavWrapper { default_open: props.open,
                Sidebar {
                    state: props.state,
                    on_show: |_| {},
                    on_settings: |_| {},
                    on_new_chat: |_| {},
                    on_open_chat: |_| {},
                    on_delete_chat: |_| {},
                    on_footer: |_| {},
                }
            }
        }
    }

    fn html(state: SidebarState, open: bool) -> String {
        let mut dom = VirtualDom::new_with_props(shown, Shown { state, open });
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    /// The text of every row marked as the open page.
    fn current(html: &str) -> Vec<String> {
        html.split("aria-current=\"page\"")
            .skip(1)
            .map(|rest| {
                // An icon carries its own name in a title element, which is not the row's text.
                let button: String = rest
                    .split("</button>")
                    .next()
                    .unwrap_or("")
                    .split("<title>")
                    .map(|part| part.split_once("</title>").map_or(part, |(_, after)| after))
                    .collect();
                let mut text = String::new();
                let mut in_tag = false;
                for ch in button.chars().skip_while(|ch| *ch != '>') {
                    match ch {
                        '<' => in_tag = true,
                        '>' => in_tag = false,
                        _ if !in_tag => text.push(ch),
                        _ => {}
                    }
                }
                text.trim().to_string()
            })
            .collect()
    }

    #[test]
    fn chat_is_first_and_there_is_one_list_of_pages() {
        let html = html(state(), true);
        let at = |name: &str| html.find(&format!(">{name}</span>")).unwrap_or_else(|| panic!("{name} is missing"));
        assert!(at("Chat") < at("Timeline") && at("Timeline") < at("Calls") && at("Calls") < at("Notes"));
        assert!(at("Notes") < at("Settings"));
        assert_eq!(html.matches("data-name=\"Sidenav\"").count(), 1);
        for (name, key) in [("Chat", 1), ("Timeline", 2), ("Calls", 3), ("Notes", 4)] {
            assert!(html.contains(&format!("title=\"{name}  ⌘{key}\"")), "{name}");
        }
        assert_eq!(current(&html), ["Chat", "Plan the week"]);
    }

    #[test]
    fn sidebar_tooltips_name_the_chat_and_the_collapsed_recording_dot() {
        let expanded = html(state(), true);
        assert!(expanded.contains("title=\"Delete chat Budget\""));
        let dot = |html: String| html.split("data-recording=").nth(1).unwrap().split("</span>").next().unwrap().to_string();
        assert!(!dot(expanded).contains("title="));
        assert!(dot(html(state(), false)).contains("title=\"Recording\""));
    }

    #[test]
    fn removal_is_bound_to_the_original_chat_and_visit() {
        let mut view = state();
        let Chats::List(list) = &mut view.chats else { unreachable!() };
        let request = ChatRemoval { ticket:uuid::Uuid::new_v4(),nav:view.nav, new_chat_asked:view.new_chat_asked, selected:view.open_chat.clone(), chat:list.chats[0].clone() };
        let valid = |s:&SidebarState| request.valid(s.nav, s.new_chat_asked, &s.open_chat, &s.chats);
        assert!(valid(&view));
        view.new_chat_asked += 1;
        assert!(!valid(&view));
        view.new_chat_asked = request.new_chat_asked;
        view.open_chat = Some("b2".into());
        assert!(!valid(&view));
        view.open_chat = request.selected.clone();
        view.nav.show(Section::Calls, &[]);
        view.nav.show(Section::Chat, &[]);
        assert!(!valid(&view));
        view.nav = request.nav;
        let Chats::List(list) = &mut view.chats else { unreachable!() };
        list.chats[0].messages += 1;
        assert!(!valid(&view));
        for status in ["active","paused","completed","unavailable"] {
            let mut view = state();
            let Chats::List(list) = &mut view.chats else { unreachable!() };
            list.chats[0].objective_status = Some(status.into());
            assert!(!valid(&view));
            let body = html(view,true);
            assert!(!body.contains("Delete chat Plan the week"));
            assert!(body.contains("Delete chat Budget"));
        }
    }

    #[test]
    fn saved_chats_are_listed_with_a_delete_button_each() {
        let html = html(state(), true);
        assert!(html.contains(">Chats<"));
        assert!(html.contains("aria-label=\"New chat\""));
        assert!(html.contains("aria-label=\"Delete chat Plan the week\""));
        assert!(html.contains("aria-label=\"Delete chat Budget\""));
        assert_eq!(html.matches(">Answering<").count(), 1);
        assert!(!html.contains("couldn't be read"));
    }

    #[test]
    fn the_chats_group_says_why_it_has_no_rows() {
        let with = |chats: Chats| html(SidebarState { chats, open_chat: None, ..state() }, true);
        assert!(with(Chats::Reading).contains(">Reading chats<"));
        assert!(with(Chats::List(ChatList { chats: Vec::new(), unreadable: 0 })).contains(">No chats yet.<"));
        let one = with(Chats::List(ChatList { chats: Vec::new(), unreadable: 1 }));
        assert!(one.contains(">1 chat file couldn&#39;t be read.<") || one.contains(">1 chat file couldn't be read.<"));
        assert!(!one.contains("No chats yet."));
        let three = with(Chats::List(ChatList { chats: Vec::new(), unreadable: 3 }));
        assert!(three.contains("3 chat files couldn"));
        assert!(with(Chats::Failed("no answer".into())).contains("read chats: no answer"));
        // Misa is not running: there is nothing to list and nothing to say twice.
        assert!(!with(Chats::NotRunning).contains(">Chats<"));
    }

    #[test]
    fn a_page_whose_plugin_is_off_has_no_row() {
        let off = |plugins: &[&str]| SidebarState {
            nav: Nav::starting(Some(Section::Timeline)),
            settings_menu: true,
            plugins_off: plugins.iter().map(|plugin| plugin.to_string()).collect(),
            ..state()
        };
        let chat_off = html(off(&["chat"]), true);
        assert!(!chat_off.contains(">Chat</span>"));
        assert!(!chat_off.contains(">Chats<"));
        assert!(!chat_off.contains("aria-label=\"New chat\""));
        assert!(!chat_off.contains("Delete chat"));
        assert!(chat_off.contains(">Notes</span>"));
        assert!(!html(off(&["notes"]), true).contains(">Notes</span>"));
        let models_off = html(off(&["models"]), true);
        assert!(!models_off.contains(">AI models</span>"));
        assert!(models_off.contains(">Agents</span>"));
        assert!(html(off(&[]), true).contains(">AI models</span>"));
    }

    #[test]
    fn settings_lists_its_pages_only_while_opened() {
        // The footer says something no settings page is called.
        let state = || SidebarState { footer_text: "In a call".into(), ..state() };
        let closed = html(SidebarState { nav: Nav::starting(Some(Section::Agents)), ..state() }, true);
        for section in Section::SETTINGS {
            assert!(!closed.contains(&format!(">{}</span>", section.name())), "{section:?}");
        }
        // Closed, the Settings row itself is the open page.
        assert_eq!(current(&closed), ["Settings"]);

        let opened = SidebarState { nav: Nav::starting(Some(Section::Agents)), settings_menu: true, ..state() };
        let listed = html(opened.clone(), true);
        let mut last = 0;
        for section in Section::SETTINGS {
            let at = listed.find(&format!(">{}</span>", section.name())).unwrap_or_else(|| panic!("{section:?}"));
            assert!(at > last, "{section:?} is out of order");
            last = at;
        }
        assert_eq!(current(&listed), ["Agents"]);
        // Collapsed to icons the list is hidden, so the Settings icon carries the mark.
        assert_eq!(current(&html(opened, false)), ["Settings"]);
    }

    #[test]
    fn the_footer_shows_misas_state_and_its_one_button() {
        let footer = |recording: bool, text: &str, action: Option<FooterAction>| {
            html(SidebarState { recording, footer_text: text.into(), footer_action: action, ..state() }, true)
        };
        let recording = footer(true, "Recording", Some(FooterAction::Stop));
        assert!(recording.contains("data-recording=true") || recording.contains("data-recording=\"true\""));
        assert!(recording.contains(">Recording<") && recording.contains("aria-label=\"Stop\""));
        let stopped = footer(false, "Stopped", Some(FooterAction::Start));
        assert!(stopped.contains("data-recording=false") || stopped.contains("data-recording=\"false\""));
        assert!(stopped.contains(">Stopped<") && stopped.contains("aria-label=\"Start\""));
        let absent = footer(false, "Misa isn't running", Some(FooterAction::OpenMisa));
        assert!(absent.contains("aria-label=\"Open Misa\"") && absent.contains("running<"));
        let unreachable = footer(false, "Can't reach Misa", None);
        for name in ["Start", "Stop", "Open Misa"] {
            assert!(!unreachable.contains(&format!("aria-label=\"{name}\"")), "{name}");
        }
        assert!(unreachable.contains("reach Misa<"));
    }

    #[test]
    fn the_sidebar_collapses_to_icons_and_says_which_way_its_button_goes() {
        let open = html(state(), true);
        assert!(open.contains("data-state=\"Expanded\""));
        assert!(open.contains("aria-label=\"Collapse sidebar\""));
        assert!(open.contains("data-collapsible=\"\""));
        let collapsed = html(state(), false);
        assert!(collapsed.contains("data-state=\"Collapsed\""));
        assert!(collapsed.contains("data-collapsible=\"Icon\""));
        assert!(collapsed.contains("aria-label=\"Open sidebar\""));
        // Every row keeps its name for a pointer and for a screen reader.
        for name in ["Chat", "Timeline", "Calls", "Notes", "Settings"] {
            assert!(collapsed.contains(&format!("title=\"{name}  ⌘")), "{name}");
        }
        assert!(collapsed.contains("aria-label=\"New chat\""));
        assert!(collapsed.contains("aria-label=\"Stop\""));
    }
    #[test]
    fn linked_conversations_cannot_be_deleted() {
        let mut s = state();
        s.chats = Chats::List(serde_json::from_value(serde_json::json!({
            "chats":[{"id":"goal-a","title":"Audit","messages":0,"answering":false,"objective_status":"unavailable"}],
            "unreadable":0
        })).unwrap());
        let view = html(s, true);
        assert!(!view.contains("Delete chat Audit"));
        assert!(view.contains("unavailable"));
    }

}
