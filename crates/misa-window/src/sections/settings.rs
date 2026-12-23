//! The Settings section: every setting the menu and config.toml have. Each
//! change goes to the running Misa, which saves it the way the menu does, so
//! the menu and the window cannot disagree.

use crate::controls::{button, choice, choices, pressable, switch};
use crate::fonts::MONO;
use crate::recorder::{self, SettingsState};
use crate::sections::{page, says};
use crate::text_field::TextField;
use crate::theme::Theme;
use gpui::{div, hsla, prelude::*, px, AnyElement, Context, Div, Entity, FontWeight, PathPromptOptions, Role, SharedString, Task, Window};
use misa_config::{text_covers_media, CaptureMode, KeepDays, MenuBarIcon, NotesRunner, UserConfig};
use misa_core::Language;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use tokio::runtime::Handle;

/// The menu's keep choices (misa-engine tray_menu.rs `KEEP_CHOICES`).
const KEEP_CHOICES: [KeepDays; 6] = [
    KeepDays::Days(7),
    KeepDays::Days(14),
    KeepDays::Days(30),
    KeepDays::Days(90),
    KeepDays::Days(365),
    KeepDays::Forever,
];

pub struct Settings {
    data_dir: PathBuf,
    background: Handle,
    shown: Shown,
    /// Misa's own words for the last refused change of each kind, until the
    /// next successful read.
    refused: HashMap<&'static str, String>,
    new_language: Entity<TextField>,
    new_app: Entity<TextField>,
}

#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Reading,
    /// From the running Misa; can be changed.
    Live(SettingsState),
    /// From config.toml while Misa is not running; read-only.
    FromFile(SettingsState),
    Failed(String),
}

/// One thing that changes a setting when pressed. Drawing and pressing both
/// come from `layout`, so what is shown is what gets sent.
#[derive(Debug, Clone, PartialEq)]
struct Pick {
    id: String,
    label: String,
    kind: &'static str,
    value: Value,
    picked: bool,
    allowed: bool,
}

enum Control {
    Choices(Vec<Pick>),
    Switch(Pick),
    Stepper { seconds: u32, less: Pick, more: Pick },
    /// Each name with its remove, if it can be removed; then a field to add.
    List { items: Vec<(String, Option<Pick>)>, add: Adds },
    Icon { picks: Vec<Pick>, own_image: bool, state: &'static str, kind: &'static str },
    Port(u16),
    Quit,
}

#[derive(Clone, Copy)]
enum Adds {
    Language,
    App,
}

struct Row {
    label: &'static str,
    hint: Option<String>,
    control: Control,
    /// The kinds whose refusal shows under this row.
    kinds: &'static [&'static str],
}

impl Settings {
    pub fn new(data_dir: &Path, background: Handle, _misa: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            background,
            shown: Shown::Reading,
            refused: HashMap::new(),
            new_language: cx.new(|cx| TextField::new("Add a language, such as Hindi", cx)),
            new_app: cx.new(|cx| TextField::new("Add an app by name", cx)),
        }
    }

    /// Called each time the section opens, and after each accepted change.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.away(async move { recorder::settings(&data_dir).await }, cx, |this, read, _| {
            this.shown = match read {
                Ok(Some(live)) => Shown::Live(live),
                Ok(None) => match misa_config::load_user_config(&this.data_dir) {
                    Ok(config) => Shown::FromFile(from_file(&config)),
                    Err(error) => Shown::Failed(error),
                },
                Err(error) => Shown::Failed(error.to_string()),
            };
            if !matches!(this.shown, Shown::Failed(_)) {
                this.refused.clear();
            }
        })
        .detach();
    }

    /// Runs `work` away from the window, then `then` with its result.
    fn away<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        let work = self.background.spawn(work);
        cx.spawn(async move |this, cx| {
            if let Ok(result) = work.await {
                // The window may have closed.
                let _ = this.update(cx, |this, cx| {
                    then(this, result, cx);
                    cx.notify();
                });
            }
        })
    }

    /// The running config, as the window's state check last read it.
    pub fn heard(&mut self, live: SettingsState, cx: &mut Context<Self>) {
        if self.live() != Some(&live) {
            self.shown = Shown::Live(live);
            cx.notify();
        }
    }

    pub(crate) fn live(&self) -> Option<&SettingsState> {
        match &self.shown {
            Shown::Live(values) => Some(values),
            _ => None,
        }
    }

    /// Sends the pick with this id, if it can be pressed now.
    fn press(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(values) = self.live() else { return };
        let pick = layout(values)
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .flat_map(|row| picks(row.control))
            .find(|pick| pick.id == id);
        if let Some(pick) = pick.filter(|pick| pick.allowed) {
            self.set(pick.kind, pick.value, cx);
        }
    }

    fn set(&mut self, kind: &'static str, value: Value, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.send(kind, async move { recorder::set_setting(&data_dir, kind, value).await }, cx);
    }

    /// Reads again after an accepted change; keeps Misa's words for a refused one.
    fn send(&mut self, kind: &'static str, work: impl Future<Output = anyhow::Result<()>> + Send + 'static, cx: &mut Context<Self>) {
        self.away(work, cx, move |this, sent, cx| match sent {
            Ok(()) => this.reload(cx),
            Err(error) => {
                this.refused.insert(kind, error.to_string());
            }
        })
        .detach();
    }

    fn add(&mut self, adds: Adds, window: &mut Window, cx: &mut Context<Self>) {
        let Some(values) = self.live() else { return };
        let field = match adds {
            Adds::Language => &self.new_language,
            Adds::App => &self.new_app,
        };
        let typed = field.read(cx).text().trim().to_string();
        if typed.is_empty() {
            return;
        }
        // Misa checks the name with the parser config.toml uses.
        let (kind, value) = match adds {
            Adds::Language => {
                let mut names = values.spoken_languages.clone();
                names.push(typed);
                ("spoken_languages", json!(names))
            }
            Adds::App => ("excluded_apps_added", json!(typed)),
        };
        field.clone().update(cx, |field, cx| field.clear(window, cx));
        self.set(kind, value, cx);
    }

    fn pick_image(&mut self, state: &'static str, kind: &'static str, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as icon".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| this.use_image(state, kind, path, cx));
        })
        .detach();
    }

    fn use_image(&mut self, state: &'static str, kind: &'static str, path: PathBuf, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.send(kind, async move { recorder::use_icon_image(&data_dir, state, &path).await }, cx);
    }

    fn quit(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.send("quit", async move { recorder::quit(&data_dir).await }, cx);
    }
}

/// The same values as `/control/state`, read from config.toml.
fn from_file(config: &UserConfig) -> SettingsState {
    let keep = |days: KeepDays| days.days().map_or(json!("forever"), |days| json!(days));
    SettingsState {
        capture_mode: match config.capture_mode {
            CaptureMode::Changes => "changes",
            CaptureMode::Continuous => "continuous",
        }
        .into(),
        keep_media_days: keep(config.keep_media_days),
        keep_text_days: keep(config.keep_text_days),
        transcript_language: config.transcript_language.name(),
        menu_bar_icon_active: config.menu_bar_icon_active.name(),
        menu_bar_icon_inactive: config.menu_bar_icon_inactive.name(),
        start_at_login: config.start_at_login,
        notes_runner: config.notes_runner.name().into(),
        spoken_languages: config.spoken_languages.iter().map(|language| language.to_string()).collect(),
        excluded_apps: config.excluded_apps.clone(),
        built_in_excluded_apps: misa_config::DEFAULT_EXCLUDED_APPS.iter().map(|app| app.to_string()).collect(),
        continuous_interval_seconds: config.continuous_interval_s,
        search_by_meaning: config.search_by_meaning,
        api_port: config.api_port.unwrap_or(misa_config::DEFAULT_API_PORT),
    }
}

fn keep_days(value: &Value) -> KeepDays {
    value.as_u64().and_then(|days| u32::try_from(days).ok()).map_or(KeepDays::Forever, KeepDays::Days)
}

fn keep_label(days: KeepDays) -> String {
    match days {
        KeepDays::Days(days) => format!("{days} days"),
        KeepDays::Forever => "Forever".into(),
    }
}

fn capitalized(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn icon_label(icon: &MenuBarIcon) -> &'static str {
    match icon {
        MenuBarIcon::Misa => "Misa",
        MenuBarIcon::MisaDimmed => "Misa, dimmed",
        MenuBarIcon::Eye => "Eye",
        MenuBarIcon::EyeClosed => "Crossed-out eye",
        MenuBarIcon::CircleFilled => "Filled circle",
        MenuBarIcon::CircleEmpty => "Empty circle",
        MenuBarIcon::Image(_) => "Own image",
    }
}

fn runner_label(runner: NotesRunner) -> &'static str {
    match runner {
        NotesRunner::None => "Off",
        NotesRunner::Ollama => "Ollama",
        NotesRunner::Claude => "Claude",
        NotesRunner::Codex => "Codex",
        NotesRunner::Opencode => "OpenCode",
    }
}

fn pick(id: String, label: impl Into<String>, kind: &'static str, value: Value, picked: bool, allowed: bool) -> Pick {
    Pick { id, label: label.into(), kind, value, picked, allowed }
}

fn keep_row(label: &'static str, kind: &'static str, values: &SettingsState) -> Row {
    let (media, text) = (keep_days(&values.keep_media_days), keep_days(&values.keep_text_days));
    let current = if kind == "keep_media_days" { media } else { text };
    let mut options = KEEP_CHOICES.to_vec();
    if !options.contains(&current) {
        options.push(current);
        options.sort_by_key(|days| days.days().unwrap_or(u32::MAX));
    }
    let picks = options
        .into_iter()
        .map(|days| {
            // Text must be kept at least as long as media, as in the menu.
            let allowed = if kind == "keep_media_days" { text_covers_media(days, text) } else { text_covers_media(media, days) };
            let value = days.days().map_or(json!("forever"), |days| json!(days));
            pick(format!("{kind}:{}", keep_label(days)), keep_label(days), kind, value, days == current, allowed)
        })
        .collect();
    let hint = if kind == "keep_media_days" { "Screenshots and call audio." } else { "Screen text, transcripts and notes. At least as long as media." };
    Row { label, hint: Some(hint.into()), control: Control::Choices(picks), kinds: &[] }.with_kinds(kind)
}

fn icon_row(label: &'static str, state: &'static str, kind: &'static str, current: &str) -> Row {
    let picks = MenuBarIcon::BUILT_IN
        .iter()
        .map(|icon| pick(format!("{kind}:{}", icon.name()), icon_label(icon), kind, json!(icon.name()), current == icon.name(), true))
        .collect::<Vec<_>>();
    let own_image = !picks.iter().any(|pick| pick.picked);
    Row { label, hint: None, control: Control::Icon { picks, own_image, state, kind }, kinds: &[] }.with_kinds(kind)
}

impl Row {
    fn with_kinds(mut self, kind: &'static str) -> Self {
        self.kinds = match kind {
            "keep_media_days" => &["keep_media_days"],
            "keep_text_days" => &["keep_text_days"],
            "menu_bar_icon_active" => &["menu_bar_icon_active"],
            "menu_bar_icon_inactive" => &["menu_bar_icon_inactive"],
            _ => &[],
        };
        self
    }
}

/// Every setting, grouped, in the order shown.
fn layout(values: &SettingsState) -> Vec<(&'static str, Vec<Row>)> {
    let choices_of = |kind: &'static str, current: &str, options: Vec<(String, String)>| {
        Control::Choices(
            options
                .into_iter()
                .map(|(label, value)| pick(format!("{kind}:{value}"), label, kind, json!(value), value == current, true))
                .collect(),
        )
    };
    let flag = |kind: &'static str, label: &str, on: bool| {
        Control::Switch(pick(kind.into(), label, kind, json!(!on), on, true))
    };
    let seconds = values.continuous_interval_seconds;
    let step = |id: &str, label: &str, to: u32| {
        let allowed = (1..=60).contains(&to) && to != seconds;
        pick(id.into(), label, "continuous_interval_seconds", json!(to), false, allowed)
    };

    let english = Language::English.to_string();
    let mut languages = vec![(capitalized(&english), english)];
    if values.transcript_language != "spoken" && values.transcript_language != languages[0].1 {
        languages.push((capitalized(&values.transcript_language), values.transcript_language.clone()));
    }
    languages.push(("The language spoken".into(), "spoken".into()));

    let spoken = values
        .spoken_languages
        .iter()
        .map(|name| {
            let rest: Vec<_> = values.spoken_languages.iter().filter(|other| *other != name).collect();
            (capitalized(name), Some(pick(format!("spoken_languages:remove:{name}"), "Remove", "spoken_languages", json!(rest), false, true)))
        })
        .collect();
    let apps = values
        .excluded_apps
        .iter()
        .map(|app| {
            let built_in = values.built_in_excluded_apps.contains(app);
            let remove = (!built_in)
                .then(|| pick(format!("excluded_apps_removed:{app}"), "Remove", "excluded_apps_removed", json!(app), false, true));
            (app.clone(), remove)
        })
        .collect();

    vec![
        (
            "Capture",
            vec![
                Row {
                    label: "Capture",
                    hint: Some("When something changes, or on a fixed beat.".into()),
                    control: choices_of(
                        "capture_mode",
                        &values.capture_mode,
                        vec![("When something changes".into(), "changes".into()), ("Continuously".into(), "continuous".into())],
                    ),
                    kinds: &["capture_mode"],
                },
                Row {
                    label: "Continuous beat",
                    hint: Some("Seconds between captures in continuous mode, 1 to 60.".into()),
                    control: Control::Stepper {
                        seconds,
                        less: step("continuous_interval_seconds:less", "One second less", seconds.saturating_sub(1)),
                        more: step("continuous_interval_seconds:more", "One second more", seconds + 1),
                    },
                    kinds: &["continuous_interval_seconds"],
                },
            ],
        ),
        ("Keep", vec![keep_row("Keep media for", "keep_media_days", values), keep_row("Keep text for", "keep_text_days", values)]),
        (
            "Calls",
            vec![
                Row {
                    label: "Write calls in",
                    hint: None,
                    control: choices_of("transcript_language", &values.transcript_language, languages),
                    kinds: &["transcript_language"],
                },
                Row {
                    label: "Languages spoken",
                    hint: Some("Used when calls are written in the language spoken. None: Misa finds one language per call.".into()),
                    control: Control::List { items: spoken, add: Adds::Language },
                    kinds: &["spoken_languages"],
                },
            ],
        ),
        (
            "Menu bar",
            vec![
                icon_row("Icon when recording", "active", "menu_bar_icon_active", &values.menu_bar_icon_active),
                icon_row("Icon when stopped", "inactive", "menu_bar_icon_inactive", &values.menu_bar_icon_inactive),
                Row {
                    label: "Start at login",
                    hint: Some("Open Misa when you log in to this Mac.".into()),
                    control: flag("start_at_login", "Start at login", values.start_at_login),
                    kinds: &["start_at_login"],
                },
            ],
        ),
        (
            "Notes",
            vec![Row {
                label: "Notes written by",
                hint: Some("The program that writes the daily note. Off: no notes.".into()),
                control: choices_of(
                    "notes_runner",
                    &values.notes_runner,
                    NotesRunner::ALL.iter().map(|runner| (runner_label(*runner).into(), runner.name().into())).collect(),
                ),
                kinds: &["notes_runner"],
            }],
        ),
        (
            "Privacy",
            vec![
                Row {
                    label: "Search by meaning",
                    hint: Some("Finds moments by what they are about, not only by their words.".into()),
                    control: flag("search_by_meaning", "Search by meaning", values.search_by_meaning),
                    kinds: &["search_by_meaning"],
                },
                Row {
                    label: "Apps never recorded",
                    hint: Some("Password managers are always left out.".into()),
                    control: Control::List { items: apps, add: Adds::App },
                    kinds: &["excluded_apps_added", "excluded_apps_removed"],
                },
            ],
        ),
        (
            "Misa",
            vec![
                Row {
                    label: "Local API port",
                    hint: Some("Change api_port in config.toml, then restart Misa.".into()),
                    control: Control::Port(values.api_port),
                    kinds: &[],
                },
                Row {
                    label: "Quit Misa",
                    hint: Some("Stops recording until you open Misa again.".into()),
                    control: Control::Quit,
                    kinds: &["quit"],
                },
            ],
        ),
    ]
}

fn picks(control: Control) -> Vec<Pick> {
    match control {
        Control::Choices(picks) | Control::Icon { picks, .. } => picks,
        Control::Switch(pick) => vec![pick],
        Control::Stepper { less, more, .. } => vec![less, more],
        Control::List { items, .. } => items.into_iter().filter_map(|(_, remove)| remove).collect(),
        Control::Port(_) | Control::Quit => vec![],
    }
}

/// A refused change, in Misa's words.
const REFUSED: fn() -> gpui::Hsla = || hsla(0., 0.72, 0.5, 1.);

impl Settings {
    fn pressing(&self, pick: &Pick, element: gpui::Stateful<Div>, live: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        if live && pick.allowed {
            let id = pick.id.clone();
            element.on_click(cx.listener(move |this, _, _, cx| this.press(&id, cx)))
        } else {
            element
        }
    }

    fn control(&self, control: &Control, live: bool, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let choice_of = |pick: &Pick, cx: &mut Context<Self>| {
            let element = choice(SharedString::from(pick.id.clone()), pick.label.clone(), pick.picked, pick.allowed && live, theme);
            self.pressing(pick, element, live, cx)
        };
        match control {
            Control::Choices(picks) => {
                let items: Vec<_> = picks.iter().map(|pick| choice_of(pick, cx)).collect();
                choices("", items).into_any_element()
            }
            Control::Icon { picks, own_image, state, kind } => {
                let mut items: Vec<_> = picks.iter().map(|pick| choice_of(pick, cx)).collect();
                if *own_image {
                    items.push(choice(SharedString::from(format!("{kind}:own")), "Own image", true, false, theme));
                }
                let (state, kind) = (*state, *kind);
                let choose = choice(SharedString::from(format!("{kind}:choose")), "Choose image...", false, live, theme);
                items.push(if live { choose.on_click(cx.listener(move |this, _, _, cx| this.pick_image(state, kind, cx))) } else { choose });
                choices("", items).into_any_element()
            }
            Control::Switch(pick) => {
                let element = switch(SharedString::from(pick.id.clone()), pick.label.clone(), pick.picked, theme);
                self.pressing(pick, element, live, cx).into_any_element()
            }
            Control::Stepper { seconds, less, more } => {
                let step = |pick: &Pick, sign: &'static str, cx: &mut Context<Self>| {
                    let element = pressable(SharedString::from(pick.id.clone()), pick.label.clone(), theme)
                        .size(px(26.))
                        .justify_center()
                        .border_1()
                        .border_color(theme.line)
                        .when(!(live && pick.allowed), |element| element.text_color(theme.muted.opacity(0.5)))
                        .child(sign);
                    self.pressing(pick, element, live, cx)
                };
                div()
                    .id("continuous_interval_seconds")
                    .role(Role::SpinButton)
                    .aria_label("Continuous beat in seconds")
                    .aria_numeric_value(*seconds as f64)
                    .aria_min_numeric_value(1.)
                    .aria_max_numeric_value(60.)
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(step(less, "-", cx))
                    .child(div().w(px(40.)).text_center().font_family(MONO).child(format!("{seconds} s")))
                    .child(step(more, "+", cx))
                    .into_any_element()
            }
            Control::List { items, add } => {
                let add = *add;
                let (field, id, name) = match add {
                    Adds::Language => (self.new_language.clone(), "add-language", "Add language"),
                    Adds::App => (self.new_app.clone(), "add-app", "Add app"),
                };
                let rows = items.iter().enumerate().map(|(position, (name, remove))| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .h(px(28.))
                        .px_2()
                        .rounded_md()
                        .bg(theme.panel)
                        .child(div().min_w_0().truncate().child(name.clone()))
                        .child(match remove {
                            Some(pick) => {
                                let element = pressable(SharedString::from(pick.id.clone()), format!("Remove {name}"), theme)
                                    .px_2()
                                    .h(px(22.))
                                    .text_color(theme.muted)
                                    .child("Remove");
                                self.pressing(pick, element, live, cx).into_any_element()
                            }
                            None => div().id(("built-in", position)).text_color(theme.muted).child("Built in").into_any_element(),
                        })
                });
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(rows)
                    .when(live, |list| {
                        list.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .pt_1()
                                .child(div().flex_1().min_w_0().h(px(28.)).px_2().rounded_md().border_1().border_color(theme.line).child(field))
                                .child(
                                    pressable(id, name, theme)
                                        .h(px(28.))
                                        .px_3()
                                        .border_1()
                                        .border_color(theme.line)
                                        .child("Add")
                                        .on_click(cx.listener(move |this, _, window, cx| this.add(add, window, cx))),
                                ),
                        )
                    })
                    .into_any_element()
            }
            Control::Port(port) => div().font_family(MONO).child(port.to_string()).into_any_element(),
            Control::Quit => {
                let quit = button("quit", "Quit Misa", theme)
                    .h(px(28.))
                    .px_3()
                    .border_1()
                    .border_color(theme.line)
                    .when(!live, |quit| quit.text_color(theme.muted.opacity(0.5)))
                    .child("Quit Misa");
                if live {
                    quit.hover(|style| style.bg(theme.hover)).on_click(cx.listener(|this, _, _, cx| this.quit(cx))).into_any_element()
                } else {
                    quit.into_any_element()
                }
            }
        }
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let (values, live) = match &self.shown {
            Shown::Reading => return page("Settings", "settings", None::<Div>, says("Reading settings", theme), theme),
            Shown::Failed(error) => return page("Settings", "settings", None::<Div>, says(error.clone(), theme), theme),
            Shown::Live(values) => (values.clone(), true),
            Shown::FromFile(values) => (values.clone(), false),
        };
        let groups = layout(&values).into_iter().enumerate().map(|(group, (title, rows))| {
            let rows = rows.into_iter().map(|row| {
                let refused: Vec<_> = row.kinds.iter().filter_map(|kind| self.refused.get(kind).cloned()).collect();
                div()
                    .flex()
                    .gap_6()
                    .py_3()
                    .border_t_1()
                    .border_color(theme.line)
                    .child(
                        div()
                            .flex_none()
                            .w(px(200.))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().font_weight(FontWeight::MEDIUM).child(row.label))
                            .children(row.hint.map(|hint| div().text_size(px(12.)).text_color(theme.muted).child(hint))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(self.control(&row.control, live, theme, cx))
                            .children(refused.into_iter().map(|error| {
                                div()
                                    .id(SharedString::from(format!("refused:{}", row.label)))
                                    .role(Role::Alert)
                                    .aria_label(error.clone())
                                    .text_color(REFUSED())
                                    .child(error)
                            })),
                    )
            });
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(("group", group))
                        .role(Role::Heading)
                        .aria_level(2)
                        .pb_2()
                        .text_color(theme.muted)
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .children(rows)
        });
        let body = div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_8()
            .px_6()
            .pb_8()
            .when(!live, |body| {
                body.child(
                    div()
                        .mx(px(-24.))
                        .child(says("Misa isn't running. These are the settings in config.toml; open Misa to change them.", theme)),
                )
            })
            .children(groups);
        page("Settings", "settings", None::<Div>, body, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::harness::Shown as Window_;
    use gpui::EntityInputHandler;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A stand-in for the running Misa. Answers `/control/state` with
    /// `settings`, keeps each POST as "route body", and refuses any setting
    /// change whose body contains `refuse`.
    fn fake_misa(folder: &Path, refuse: Option<&'static str>) -> mpsc::Receiver<String> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(folder.join("config.toml"), format!("api_port = {port}\n")).unwrap();
        std::fs::write(folder.join("control-token"), "control\n").unwrap();
        let (sent, asked) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read_exact(&mut byte).is_err() {
                        break;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .map_or(0, |n| n.trim().parse().unwrap());
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                let body = String::from_utf8(body).unwrap();
                let (status, reply) = if let Some(route) = head.strip_prefix("post ") {
                    let route = route.split_whitespace().next().unwrap().to_string();
                    let refused = refuse.is_some_and(|word| body.contains(word));
                    let _ = sent.send(format!("{route} {body}"));
                    if refused {
                        ("400 Bad Request", r#"{"error":"keep_text_days must cover keep_media_days"}"#.to_string())
                    } else {
                        ("200 OK", r#"{"ok":true}"#.to_string())
                    }
                } else {
                    ("200 OK", format!(r#"{{"paused":false,"status":null,"login_item":null,"last_note_failure":null,"settings":{}}}"#, settings_json(port)))
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        asked
    }

    fn settings_json(port: u16) -> String {
        json!({
            "capture_mode": "changes",
            "keep_media_days": 14,
            "keep_text_days": 90,
            "transcript_language": "english",
            "menu_bar_icon_active": "misa",
            "menu_bar_icon_inactive": "misa-dimmed",
            "start_at_login": true,
            "notes_runner": "ollama",
            "spoken_languages": ["english", "hindi"],
            "excluded_apps": ["1Password", "Notes App"],
            "built_in_excluded_apps": ["1Password"],
            "continuous_interval_seconds": 5,
            "search_by_meaning": true,
            "api_port": port,
        })
        .to_string()
    }

    struct Open {
        window: Window_<Settings>,
        asked: mpsc::Receiver<String>,
        _folder: tempfile::TempDir,
        _runtime: tokio::runtime::Runtime,
    }

    fn open(refuse: Option<&'static str>, running: bool) -> Open {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let asked = if running {
            fake_misa(folder.path(), refuse)
        } else {
            // A port nothing listens on: Misa is not running.
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            std::fs::write(
                folder.path().join("config.toml"),
                format!("api_port = {port}\ncapture_mode = \"continuous\"\nkeep_media_days = 30\n"),
            )
            .unwrap();
            std::fs::write(folder.path().join("control-token"), "control\n").unwrap();
            mpsc::channel().1
        };
        let (data_dir, background) = (folder.path().to_path_buf(), runtime.handle().clone());
        let mut window = Window_::new(move |_, cx| {
            let mut settings = Settings::new(&data_dir, background, PathBuf::from("misa"), cx);
            settings.reload(cx);
            settings
        });
        window.until("the settings", |this| !matches!(this.shown, Shown::Reading));
        Open { window, asked, _folder: folder, _runtime: runtime }
    }

    impl Open {
        fn press(&mut self, id: &str) -> String {
            let id = id.to_string();
            self.window.act(move |this, _, cx| this.press(&id, cx));
            self.asked.recv_timeout(Duration::from_secs(5)).unwrap()
        }
    }

    #[test]
    fn each_control_sends_its_kind_and_value() {
        let mut open = open(None, true);
        assert!(matches!(open.window.act(|this, _, _| this.shown.clone()), Shown::Live(_)));
        for (id, sent) in [
            ("capture_mode:continuous", r#"{"kind":"capture_mode","value":"continuous"}"#),
            ("continuous_interval_seconds:more", r#"{"kind":"continuous_interval_seconds","value":6}"#),
            ("continuous_interval_seconds:less", r#"{"kind":"continuous_interval_seconds","value":4}"#),
            ("keep_media_days:30 days", r#"{"kind":"keep_media_days","value":30}"#),
            ("keep_text_days:Forever", r#"{"kind":"keep_text_days","value":"forever"}"#),
            ("transcript_language:spoken", r#"{"kind":"transcript_language","value":"spoken"}"#),
            ("spoken_languages:remove:hindi", r#"{"kind":"spoken_languages","value":["english"]}"#),
            ("menu_bar_icon_active:eye", r#"{"kind":"menu_bar_icon_active","value":"eye"}"#),
            ("menu_bar_icon_inactive:circle-empty", r#"{"kind":"menu_bar_icon_inactive","value":"circle-empty"}"#),
            ("start_at_login", r#"{"kind":"start_at_login","value":false}"#),
            ("notes_runner:claude", r#"{"kind":"notes_runner","value":"claude"}"#),
            ("search_by_meaning", r#"{"kind":"search_by_meaning","value":false}"#),
            ("excluded_apps_removed:Notes App", r#"{"kind":"excluded_apps_removed","value":"Notes App"}"#),
        ] {
            assert_eq!(open.press(id), format!("/control/settings {sent}"), "pressing {id}");
        }
    }

    #[test]
    fn typed_entries_are_added_through_misa() {
        let mut open = open(None, true);
        for (field, add, typed, sent) in [
            (Adds::Language, "language", "Tamil", r#"{"kind":"spoken_languages","value":["english","hindi","Tamil"]}"#),
            (Adds::App, "app", "Signal", r#"{"kind":"excluded_apps_added","value":"Signal"}"#),
        ] {
            open.window.act(move |this, window, cx| {
                let field_entity = match field {
                    Adds::Language => this.new_language.clone(),
                    Adds::App => this.new_app.clone(),
                };
                field_entity.update(cx, |field, cx| field.replace_text_in_range(None, typed, window, cx));
                this.add(field, window, cx);
            });
            assert_eq!(open.asked.recv_timeout(Duration::from_secs(5)).unwrap(), format!("/control/settings {sent}"), "adding an {add}");
        }
    }

    #[test]
    fn a_refused_change_shows_misas_words_until_the_next_read() {
        let mut open = open(Some("keep_text_days"), true);
        open.press("keep_text_days:Forever");
        open.window.until("the refusal", |this| !this.refused.is_empty());
        let refused = open.window.act(|this, _, _| this.refused.get("keep_text_days").cloned());
        assert_eq!(refused.as_deref(), Some("keep_text_days must cover keep_media_days"));
        open.window.draw("settings-refused");
        open.window.act(|this, _, cx| this.reload(cx));
        open.window.until("the next read", |this| this.refused.is_empty());
    }

    #[test]
    fn keep_choices_that_would_keep_text_shorter_than_media_cannot_be_pressed() {
        let open = open(None, true);
        let mut open = open;
        let (media, text) = open.window.act(|this, _, _| {
            let Shown::Live(values) = &this.shown else { panic!("not live") };
            let allowed = |kind: &str| -> Vec<String> {
                layout(values)
                    .into_iter()
                    .flat_map(|(_, rows)| rows)
                    .flat_map(|row| picks(row.control))
                    .filter(|pick| pick.kind == kind && pick.allowed)
                    .map(|pick| pick.label)
                    .collect()
            };
            (allowed("keep_media_days"), allowed("keep_text_days"))
        });
        // Text is kept 90 days, media 14.
        assert_eq!(media, ["7 days", "14 days", "30 days", "90 days"]);
        assert_eq!(text, ["14 days", "30 days", "90 days", "365 days", "Forever"]);
        open.window.act(|this, _, cx| this.press("keep_media_days:365 days", cx));
        assert!(open.asked.recv_timeout(Duration::from_millis(300)).is_err(), "a disallowed pair was sent");
    }

    #[test]
    fn the_api_port_is_shown_but_cannot_be_changed() {
        let mut open = open(None, true);
        let (port, picks_for_port) = open.window.act(|this, _, _| {
            let Shown::Live(values) = &this.shown else { panic!("not live") };
            let port = layout(values)
                .into_iter()
                .flat_map(|(_, rows)| rows)
                .find(|row| row.label == "Local API port")
                .map(|row| match row.control {
                    Control::Port(port) => (port, picks(Control::Port(port)).len()),
                    _ => panic!("the port is not a read-only value"),
                });
            (values.api_port, port)
        });
        assert_eq!(picks_for_port, Some((port, 0)));
        assert!(!settings_kinds().contains(&"api_port"));
    }

    /// Every kind Settings can send.
    fn settings_kinds() -> Vec<&'static str> {
        let values: SettingsState = serde_json::from_str(&settings_json(1)).unwrap();
        layout(&values).into_iter().flat_map(|(_, rows)| rows).flat_map(|row| picks(row.control)).map(|pick| pick.kind).collect()
    }

    #[test]
    fn every_setting_kind_misa_takes_can_be_sent() {
        let mut kinds = settings_kinds();
        kinds.extend(["excluded_apps_added", "menu_bar_icon_active", "menu_bar_icon_inactive"]);
        for kind in [
            "capture_mode",
            "keep_media_days",
            "keep_text_days",
            "transcript_language",
            "menu_bar_icon_active",
            "menu_bar_icon_inactive",
            "start_at_login",
            "notes_runner",
            "spoken_languages",
            "excluded_apps_added",
            "excluded_apps_removed",
            "continuous_interval_seconds",
            "search_by_meaning",
        ] {
            assert!(kinds.contains(&kind), "{kind} cannot be changed in Settings");
        }
    }

    #[test]
    fn quit_asks_misa_to_quit() {
        let mut open = open(None, true);
        open.window.act(|this, _, cx| this.quit(cx));
        assert_eq!(open.asked.recv_timeout(Duration::from_secs(5)).unwrap(), "/control/quit {}");
    }

    #[test]
    fn an_icon_image_goes_to_its_own_route() {
        let mut open = open(None, true);
        open.window.act(|this, _, cx| this.use_image("inactive", "menu_bar_icon_inactive", PathBuf::from("/tmp/icon.png"), cx));
        let asked = open.asked.recv_timeout(Duration::from_secs(5)).unwrap();
        let (route, body) = asked.split_once(' ').unwrap();
        assert_eq!(route, "/control/menu-icon-image");
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({"state": "inactive", "source_path": "/tmp/icon.png"}));
    }

    #[test]
    fn without_misa_the_settings_come_from_config_toml_and_cannot_be_changed() {
        let mut open = open(None, false);
        let shown = open.window.act(|this, _, _| this.shown.clone());
        let Shown::FromFile(values) = shown else { panic!("expected settings from config.toml, got {shown:?}") };
        assert_eq!((values.capture_mode.as_str(), values.keep_media_days.clone()), ("continuous", json!(30)));
        // A change sent with Misa away would fail and be shown as refused.
        open.window.act(|this, _, cx| this.press("capture_mode:changes", cx));
        std::thread::sleep(Duration::from_millis(300));
        open.window.act(|_, _, _| ());
        assert!(open.window.act(|this, _, _| this.refused.is_empty()), "a change was sent while Misa is not running");
        open.window.draw("settings-from-file");
    }

    #[test]
    fn draws_every_group() {
        let mut open = open(None, true);
        open.window.draw("settings");
    }
}
