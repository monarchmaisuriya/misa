//! A launch is authorized by the visible review, never by a later poll.
mod archive;
mod history;
#[cfg(test)]
pub(crate) use history::check_recordings;
mod review;

use crate::{app::{Section, Start}, key_recorder::KeyRecorder, recorder};
use dioxus::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

#[derive(Clone, PartialEq, Deserialize)]
struct Provider {
    id: String, label: String, model: String, cloud: bool, live: bool, ready: bool, key_set: bool,
}

#[derive(Clone, PartialEq, Deserialize)]
struct Entry {
    id: String, title: String, started: i64, status: String, events: Vec<String>,
    recorded: bool, savable: bool, replayable: bool,
}

#[derive(Clone, PartialEq, Deserialize)]
struct Routine { id: String, name: String, app: String }

#[derive(Default, Deserialize)]
struct State {
    recorder_id: String, draft_session_id: String, revision: u64, start_nonce: String, session_id: String,
    active: bool, status: String, transcript: String, answer: String, mic: bool,
    live: bool, provider: String, screen: bool, record: bool, started: i64,
    targets: Vec<Value>, providers: Vec<Provider>, history: Vec<Entry>, routines: Vec<Routine>,
    onboarded: bool, ask_key: String, talk_key: String, pending: Option<Value>, drawings: Vec<Value>,
}

#[derive(Clone, PartialEq)]
struct Draft {
    provider: String, model: String, mode: String, text: String, target: Option<Value>,
    record: bool, speak: bool, op: String, routine: String,
}

impl Default for Draft {
    fn default() -> Self {
        Self { provider: "demo".into(), model: String::new(), mode: "dry_run".into(),
            text: String::new(), target: None, record: false, speak: false, op: "start".into(), routine: String::new() }
    }
}

impl Draft {
    fn provider<'a>(&self, state: &'a State) -> Result<&'a Provider, &'static str> {
        let p = state.providers.iter().find(|p| p.id == self.provider).ok_or("Choose a provider.")?;
        if state.start_nonce.is_empty() || state.active { return Err("Refresh the session before starting."); }
        if !p.ready { return Err("Set up this provider in Settings first."); }
        if p.live && self.mode != "guide" { return Err("Live can guide you but cannot act."); }
        if self.target.as_ref().is_some_and(|t| !state.targets.contains(t)) { return Err("Select the window again."); }
        let screen = self.target.is_some();
        if matches!(self.mode.as_str(), "drive" | "background") && !screen { return Err("Choose a window to control."); }
        if !p.live && self.text.trim().is_empty() { return Err("Enter an instruction before starting."); }
        Ok(p)
    }

    fn launch(&self, state: &State, consent: [bool; 4]) -> Result<Value, &'static str> {
        let p = self.provider(state)?;
        let screen = self.target.is_some();
        let [text, results, picture, audio] = consent;
        if p.cloud && (!text || !results || (screen && !picture) || (p.live && !audio)) {
            return Err("Review each item before sharing.");
        }
        let model = if p.id == "ollama" { &self.model } else { &p.model };
        let mut body = json!({"op": self.op, "start_nonce":state.start_nonce, "request":{
            "provider":p.id,"model":model,"text":self.text,"mode":self.mode,"target":self.target,
            "live":p.live,"mic":p.live,"screen":screen,"speak":self.speak,"record":self.record,
            "consent_text":text,"consent_results":results,"consent_screen":picture,"consent_mic":audio
        }});
        if self.op == "run_routine" { body["id"] = json!(self.routine); }
        Ok(body)
    }
}

#[derive(Default)]
struct Desk {
    popup: bool, state: State, seen: review::Snapshot, sent: u64, dir: PathBuf,
    draft: Draft, review: bool, consent: [bool; 4], error: String, busy: bool,
    hidden_answer: String, escape: Option<std::time::Instant>,
}

impl Desk {
    fn escaped_twice(&mut self, now:std::time::Instant) -> bool {
        if let Some(first)=self.escape.take() && now.duration_since(first)<=Duration::from_secs(1) { return true; }
        self.escape=Some(now);
        false
    }

    fn reset_review(&mut self) {
        self.consent = [false; 4];
        self.review = false;
    }

    fn update(&mut self, sent: u64, state: State) {
        if !self.seen.accept(sent, &state.recorder_id, state.revision) { return; }
        let restart = self.state.recorder_id != state.recorder_id;
        if restart || self.state.start_nonce != state.start_nonce || self.state.providers != state.providers {
            self.reset_review();
            self.draft.target = None;
            self.draft.record = false;
        }
        if !state.draft_session_id.is_empty() && state.draft_session_id == state.session_id
            && self.state.draft_session_id != state.draft_session_id && !state.mic && !state.transcript.is_empty() {
            self.draft.text = state.transcript.clone();
        }
        if self.state.session_id != state.session_id { self.hidden_answer.clear(); self.escape=None; }
        self.state = state;
    }
}

type DeskSignal = Signal<Desk>;

fn send(mut desk: DeskSignal, body: Value) {
    let stop = body["op"] == "stop";
    let drive = body["request"]["mode"] == "drive";
    let popup = desk.peek().popup;
    let (dir, sent) = {
        let mut d = desk.write();
        if d.busy && !stop { return; }
        d.busy = true;
        d.error.clear();
        d.sent += 1;
        d.reset_review();
        (d.dir.clone(), d.sent)
    };
    if drive {
        if popup { dioxus::desktop::window().set_visible(false); }
        else { dioxus::desktop::window().set_minimized(true); }
    }
    spawn(async move {
        let launched = matches!(body["op"].as_str(), Some("start" | "insert" | "run_routine"));
        let reply = recorder::post::<State>(&dir, "assist", body).await;
        if drive {
            if reply.is_err() {
                if popup { dioxus::desktop::window().set_visible(true); }
                else { dioxus::desktop::window().set_minimized(false); }
            } else if popup {
                dioxus::desktop::window().close();
            }
        }
        let mut d = desk.write();
        if sent != d.sent { return; }
        d.busy = false;
        match reply {
            Ok(state) => {
                if launched { d.draft = Draft::default(); }
                d.update(sent, state);
            }
            Err(e) => d.error = e.to_string(),
        }
    });
}

fn open(mut desk: DeskSignal, section: &'static str) {
    let dir = desk.peek().dir.clone();
    spawn(async move {
        let replacing=desk.peek().popup.then_some(std::process::id());
        if let Err(e) = recorder::change(&dir, "window", json!({"section":section,"replacing":replacing})).await {
            desk.write().error = e.to_string();
        }
    });
}

#[component]
pub fn Assist(#[props(default)] section: Option<Section>) -> Element {
    let dir = if section.is_some() { use_context::<Start>().data_dir } else { use_context::<PathBuf>() };
    let mut desk = use_context_provider(|| Signal::new(Desk { popup: section.is_none(), dir: dir.clone(), ..Desk::default() }));
    use_future(move || {
        let dir = dir.clone();
        async move {
            loop {
                if !desk.peek().busy {
                    let sent = { let mut d = desk.write(); d.sent += 1; d.sent };
                    let result = recorder::read::<State>(&dir, "assist").await;
                    let mut d = desk.write();
                    if sent == d.sent {
                        match result {
                            Ok(Some(state)) => d.update(sent, state),
                            other => {
                                d.reset_review();
                                d.state.start_nonce.clear();
                                d.error = other.err().map_or_else(|| "Open Misa to reconnect.".into(), |e| e.to_string());
                            }
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(700)).await;
            }
        }
    });
    if section.is_none() {
        // The popup owns its webview. Listen even when a control loses focus on launch.
        use_future(move || async move {
            let mut keys=document::eval(r#"
                window.addEventListener("keydown", e => {
                    if (e.key === "Escape" && !e.repeat && document.hasFocus()) {
                        e.preventDefault()
                        dioxus.send(true)
                    }
                })
                await new Promise(() => {})
            "#);
            while let Ok(true)=keys.recv::<bool>().await {
                let active={ let d=desk.peek(); d.state.active || d.busy };
                if active {
                    let stop=desk.write().escaped_twice(std::time::Instant::now());
                    if stop {send(desk,json!({"op":"stop"}));}
                } else if desk.peek().review {
                    desk.write().reset_review();
                } else {
                    dioxus::desktop::window().close();
                }
            }
        });
        dioxus::desktop::use_wry_event_handler(move |event, _| {
            use dioxus::desktop::tao::event::{Event, WindowEvent};
            if matches!(event,Event::WindowEvent{event:WindowEvent::Focused(false),..}) && !desk.peek().busy {
                dioxus::desktop::window().close();
            }
        });
    }
    let d = desk.read();
    rsx! {
        style { {include_str!("assist/style.css")} }
        div { class: if section.is_none() { "assist popup" } else { "assist page" },
            if !d.error.is_empty() { div { role: "alert", class: "warn", "{d.error}" } }
            if d.state.active || d.busy {
                div { class: "row active",
                    strong { "{d.state.status}" }
                    button { class: "stop", onclick: move |_| send(desk,json!({"op":"stop"})), "Stop" }
                }
            }
            if d.state.recorder_id.is_empty() {
                p { role: "status", "Connecting to Misa…" }
            } else {
                match section {
                    Some(Section::AssistHistory) => rsx! { history::History {} },
                    Some(Section::AssistSettings) => rsx! { Settings {} },
                    Some(Section::AssistOnboarding) => rsx! { Setup {} },
                    _ => rsx! { Command {} },
                }
            }
        }
    }
}

fn review(mut desk: DeskSignal) {
    let mut d = desk.write();
    d.error.clear();
    d.reset_review();
    match d.draft.provider(&d.state) {
        Ok(_) => d.review = true,
        Err(e) => d.error = e.into(),
    }
}

fn start(mut desk: DeskSignal) {
    let result = {
        let d = desk.peek();
        if !d.review { return; }
        d.draft.launch(&d.state, d.consent)
    };
    match result {
        Ok(body) => send(desk, body),
        Err(e) => desk.write().error = e.into(),
    }
}

fn choose(mut desk: DeskSignal, id: String) {
    let mut d = desk.write();
    let live = d.state.providers.iter().any(|p| p.id == id && p.live);
    d.reset_review();
    d.draft = Draft { provider: id, text: d.draft.text.clone(),
        mode: if live { "guide".into() } else { "dry_run".into() }, ..Draft::default() };
}

#[component]
fn Command() -> Element {
    let mut desk = use_context::<DeskSignal>();
    let d = desk.read();
    let s = &d.state;
    let draft = &d.draft;
    let live = s.providers.iter().any(|p| p.id == draft.provider && p.live);
    let demo = draft.provider == "demo";
    let local_action = draft.op != "start";
    let talk = crate::key_recorder::keycaps(&s.talk_key).join(" ");
    let mic = s.mic && !s.live;
    rsx! {
        div { style: "display:contents",
            header {
                div { class:"row", span { class:"dot" } strong { "Desktop assist" } }
                button { title:"Settings", "aria-label":"Assist settings", onclick:move |_| open(desk,"assist-settings"),
                    icons::Settings { class:"size-4" } }
            }
            if d.review {
                Review {}
            } else {
                div { class:"ask",
                    button { disabled:local_action || d.busy || (s.active && !mic), title:"Record a local draft",
                        "aria-label":if mic {"Finish local recording"} else {"Record a local draft"},
                        onclick:move |_| {
                            let body = {
                                let snapshot = desk.peek();
                                let state = &snapshot.state;
                                if state.mic { json!({"op":"mic_stop","session_id":state.session_id}) }
                                else { json!({"op":"mic_start","start_nonce":state.start_nonce}) }
                            };
                            send(desk, body);
                        },
                        if mic { "■" } else { icons::Mic { class:"size-4" } }
                    }
                    input { r#type:"text", autofocus:true, placeholder:"What should I help with?", "aria-label":"Instructions",
                        value:"{draft.text}", disabled:s.active || local_action, oninput:move |e| desk.write().draft.text=e.value(),
                        onkeydown:move |e| if e.key()==Key::Enter { review(desk) } }
                }
                small { style:"margin:6px 0",
                    if !talk.is_empty() { "Hold {talk} to dictate. " }
                    "Release to review locally."
                }
                if !s.active {
                    if local_action {
                        div { class:"row",
                            strong { if draft.op=="insert" {"Insert locally"} else {"Run locally"} }
                            button { onclick:move |_|desk.write().draft=Draft::default(), "Cancel" }
                        }
                    } else {
                    div { class:"row",
                        select { class:"grow", "aria-label":"Provider", value:"{draft.provider}",
                            onchange:move |e| choose(desk,e.value()),
                            for p in &s.providers { option { value:"{p.id}", "{p.label}" } }
                        }
                        label { input { r#type:"checkbox", checked:live, onchange:move |e| {
                            let id = match (desk.peek().draft.provider.as_str(),e.checked()) {
                                ("gemini",true)=>"gemini-live", (_,true)=>"openai-live",
                                ("gemini-live",false)=>"gemini", _=>"openai",
                            };
                            choose(desk,id.into());
                        } } "Live" }
                    }
                    if draft.provider=="ollama" {
                        input { placeholder:"Installed model", "aria-label":"Local model", value:"{draft.model}",
                            oninput:move |e| desk.write().draft.model=e.value() }
                    }
                    }
                    div { class:"modes",
                        for (id,label) in [("dry_run","Dry-run"),("background","Background"),("drive","Drive"),("guide","Guide")] {
                            button { "aria-pressed":if draft.mode==id {"true"} else {"false"},
                                disabled:(local_action && !matches!(id,"drive"|"background")) || (live && id!="guide") || (demo && matches!(id,"background"|"drive")),
                                onclick:move |_| desk.write().draft.mode=id.into(), "{label}" }
                        }
                    }
                    small {
                        if live { "Live can guide you but cannot act." }
                        else if demo { "Practice locally. Try “chart” or “scroll down”." }
                        else { {match draft.mode.as_str() {
                            "background"=>"Acts in one window without moving your pointer.",
                            "drive"=>"Uses your pointer and keyboard. Move to take over.",
                            "guide"=>"Points and explains. You do the clicking.",
                            _=>"Preview steps without acting.",
                        }} }
                    }
                    if !demo {
                        div { class:"row",
                            button { disabled:d.busy, onclick:move |_| send(desk,json!({"op":"refresh"})), "List windows" }
                            select { class:"grow", "aria-label":"Select window", onchange:move |e| {
                                let mut d=desk.write();
                                d.draft.target=e.value().parse::<usize>().ok().and_then(|i|d.state.targets.get(i).cloned());
                            },
                                option { value:"", selected:draft.target.is_none(), "No screen" }
                                for (i,t) in s.targets.iter().enumerate() {
                                    option { value:"{i}", selected:draft.target.as_ref()==Some(t),
                                        {format!("{} · {}",t["app"].as_str().unwrap_or(""),t["title"].as_str().unwrap_or(""))} }
                                }
                            }
                        }
                    }
                    button { class:"primary", style:"margin:8px 0", disabled:d.busy || s.start_nonce.is_empty(),
                        onclick:move |_| review(desk), "Review session" }
                }
                div { class:"scroll",
                    if !s.onboarded { button { onclick:move |_| open(desk,"assist-onboarding"), "Set up desktop assist" } }
                    if s.active {
                        h3 { "Now · {s.provider} · {elapsed(s.started)}s" }
                        p { "{s.transcript}" }
                        if s.screen { small { "Only the selected window is shared. " } }
                        if s.record { small { "Recording. " } }
                        if s.live { p { "Live can guide you but cannot act. Stop, then select a window and review a new supervised turn." } }
                        if let Some(pending)=&s.pending {
                            p { class:"warn", {pending["label"].as_str().unwrap_or("Review in the floating bar")} }
                            button { onclick:move |_| {
                                let id=desk.peek().state.pending.as_ref().map(|p|p["id"].clone());
                                send(desk,json!({"op":"deny","id":id}));
                            }, "Cancel action" }
                        }
                        if !s.drawings.is_empty() {
                            button { onclick:move |_|send(desk,json!({"op":"clear"})), "Clear drawings" }
                            for i in 0..s.drawings.len() {
                                button { onclick:move |_|send(desk,json!({"op":"dismiss","index":i})), "Erase {i+1}" }
                            }
                        }
                    } else if !s.status.is_empty() { p { role:"status", "{s.status}" } }
                    if !s.answer.is_empty() && d.hidden_answer != s.answer {
                        p { class:"reading", "{s.answer}" }
                        div { class:"row",
                            button { onclick:move |_| {
                                let mut d=desk.write(); d.hidden_answer=d.state.answer.clone();
                            }, "Dismiss" }
                            button { onclick:move |_| {
                                let answer=desk.peek().state.answer.clone();
                                spawn(async move {
                                    let mut eval=document::eval("try { await navigator.clipboard.writeText(await dioxus.recv()); dioxus.send(true) } catch { dioxus.send(false) }");
                                    if eval.send(answer).is_err() || !matches!(eval.recv::<bool>().await,Ok(true)) {
                                        desk.write().error="Copy failed. Select the answer to copy it.".into();
                                    }
                                });
                            }, "Copy" }
                            if !s.active { button { onclick:move |_| {
                                let mut d=desk.write(); d.draft=Draft { op:"insert".into(), provider:"ollama".into(), text:d.state.answer.clone(), ..Default::default() };
                                d.draft.mode="background".into();
                            }, "Insert" } }
                        }
                    }
                    if !s.history.is_empty() { h3 { "Recent" } }
                    for item in s.history.iter().filter(|e|e.id!=s.session_id || !s.active).take(3) {
                        div { class:"block", "{item.title}" small { " · {item.status}" } }
                    }
                }
            }
            footer {
                button { onclick:move |_|open(desk,"assist-history"), "History" }
                button { onclick:move |_|open(desk,"assist-settings"), "Settings" }
                if d.popup { button { onclick:move |_|dioxus::desktop::window().close(), "Close" } }
            }
        }
    }
}

fn elapsed(started: i64) -> i64 { (misa_time::Utc::now().timestamp() - started).max(0) }

#[component]
fn Review() -> Element {
    let mut desk = use_context::<DeskSignal>();
    let d=desk.read();
    let draft=&d.draft;
    let Some(p)=d.state.providers.iter().find(|p|p.id==draft.provider) else {
        return rsx! { p { role:"alert", "Provider unavailable. Review the session again." } };
    };
    let ready=draft.launch(&d.state,d.consent).is_ok();
    let model=if p.id=="ollama" { &draft.model } else { &p.model };
    rsx! {
        div { class:"scroll",
            h2 { "Review this session" }
            if draft.op=="start" { strong { "{p.label} · {model}" } } else { strong { "Local action · no provider" } }
            if p.id=="openrouter" { p { "OpenRouter sends this request to OpenAI only." } }
            p { class:"reading", "{draft.text}" }
            if draft.op=="insert" { p { "Insert the previous answer into the selected window." } }
            if draft.op=="run_routine" { p { "Run the saved steps in this window." } }
            if let Some(t)=&draft.target {
                p { "Only the selected window is shared. " {t["title"].as_str().unwrap_or("")} }
            }
            if p.live {
                p { "Live can guide you but cannot act. Late marks may be dropped. After 15 seconds without a reply, Misa shows a local warning without sending another request." }
            }
            if draft.mode=="drive" {
                p { "This panel will move aside. Start only if the selected window is directly behind it." }
            }
            if matches!(draft.mode.as_str(),"drive"|"background") {
                p { class:"warn", "Allow supervised clicks, typing and scrolling. Move to take over. Enter passwords yourself." }
            }
            if p.cloud {
                p { class:"warn", "This provider may charge for the session."
                    if p.id=="gemini-live" { " Gemini Live generates audio even when muted. Audio charges may apply." }
                    if matches!(p.id.as_str(),"gemini"|"gemini-live") {
                        " People may review unpaid Gemini requests and replies. Keep personal, confidential and sensitive information out."
                    }
                }
                if p.live {
                    p { "Long sessions may lose earlier context. Reconnecting resends the typed task with fresh input only. Repeat voice-only requests. Past media and actions are not replayed." }
                }
                for (i,label) in ["Send instructions","Send action results","Share selected-window images","Stream microphone audio"].into_iter().enumerate() {
                    if i<2 || (i==2 && draft.target.is_some()) || (i==3 && p.live) {
                        label { input { r#type:"checkbox", checked:d.consent[i], onchange:move |e| desk.write().consent[i]=e.checked() } "{label}" }
                    }
                }
            }
            if draft.op=="start" && p.id!="demo" {
                label { input { r#type:"checkbox", checked:draft.speak, onchange:move |e|desk.write().draft.speak=e.checked() } if p.live { "Play spoken replies" } else { "Read the answer aloud" } }
            }
            if p.live || draft.target.is_some() {
                label { input { r#type:"checkbox", checked:draft.record, onchange:move |e|desk.write().draft.record=e.checked() }
                    "Save media locally, up to 7 days and 2 GB across sessions" }
            }
        }
        div { class:"row",
            button { onclick:move |_|desk.write().reset_review(), "Back" }
            button { class:"primary", disabled:d.busy || !ready, onclick:move |_|start(desk), "Start session" }
        }
    }
}

#[component]
fn Settings() -> Element {
    let desk=use_context::<DeskSignal>();
    let d=desk.read();
    let s=&d.state;
    rsx! {
        h2 { "Desktop assist" }
        p { "With the command box focused, press Escape twice within one second to stop. Otherwise use the floating Stop button." }
        for (id,label,key) in [("ask","Open command box",&s.ask_key),("talk","Hold to dictate locally",&s.talk_key)] {
            div { class:"row block", strong { "{label}" }
                KeyRecorder { id:"assist-{id}", label:label.to_string(), saved:key.clone(), needs_modifier:true,
                    allow_off:true, disabled:d.busy || s.active, on_key:move |key:String| {
                        let body={
                            let d=desk.peek();
                            let mut body=json!({"op":"shortcuts","ask_key":d.state.ask_key,"talk_key":d.state.talk_key});
                            body[format!("{id}_key")]=json!(key);
                            body
                        };
                        send(desk,body);
                    }
                }
            }
        }
        h3 { "Providers" }
        p { "Each cloud mode needs its own key. Keys stay encrypted on this Mac. Starting a session requires a separate review." }
        for p in &s.providers {
            if p.cloud { Credential { key:"{p.id}", provider:p.clone() } }
            else { p { "{p.label} · Local" } }
        }
        h3 { "Safety and privacy" }
        p { "Live is guidance only. Stop and review a separate session to act. Passwords are always manual. Optional media expires after 7 days or sooner at 2 GB. Manage recordings in Assist history." }
    }
}

#[component]
fn Credential(provider: Provider) -> Element {
    let desk=use_context::<DeskSignal>();
    let mut secret=use_signal(String::new);
    let save=provider.id.clone();
    let clear=provider.id.clone();
    rsx! {
        div { class:"block",
            strong { "{provider.label} · {provider.model}" }
            if provider.id=="openrouter" { p { "Recipient via OpenRouter is OpenAI." } }
            div { class:"row",
                div { class:"grow",
                    input { r#type:"password", autocomplete:"off", "aria-label":"Key for {provider.label}",
                        placeholder:if provider.key_set {"Key saved"} else {"API key"},
                        value:"{secret}", oninput:move |e|secret.set(e.value()) }
                }
                button { disabled:secret.read().trim().is_empty() || desk.read().busy,
                    onclick:move |_| {
                        let key=secret.take();
                        send(desk,json!({"op":"set_key","provider":save,"key":key}));
                    }, "Save key" }
                if provider.key_set {
                    button { disabled:desk.read().busy, onclick:move |_|send(desk,json!({"op":"set_key","provider":clear,"key":""})), "Clear key" }
                }
            }
        }
    }
}

#[component]
fn Setup() -> Element {
    let desk=use_context::<DeskSignal>();
    let mut step=use_signal(||0usize);
    let steps=[
        ("Agent","Start with local practice. Choose a model in the command box and add cloud keys in Desktop assist settings."),
        ("Share","Only the selected window is shared. Check it for private text. Review the recipient, instructions, results and media each time."),
        ("Permissions","Screen Recording allows window images. Accessibility and Input Monitoring are required for control. Allow only what you need in System Settings under Privacy & Security."),
        ("Voice","Hold the talk shortcut to draft locally. Live sends microphone audio after consent. Live can guide you but cannot act."),
        ("Practice","Try a chart in a local preview. Move to take over in a real session. Use the floating Stop button or press Escape twice while the command box has focus. Enter passwords yourself."),
    ];
    let (title,body)=steps[step()];
    rsx! {
        div { style:"margin:auto;max-width:640px;padding:24px",
            small { "Set up desktop assist · {step()+1} of 5" }
            h2 { "{title}" }
            p { "{body}" }
            div { class:"row",
                if step()>0 { button { onclick:move |_|step-=1, "Back" } }
                if step()<4 { button { class:"primary", onclick:move |_|step+=1, "Continue" } }
                else {
                    button { onclick:move |_|send(desk,json!({"op":"onboard"})), "Finish setup" }
                    if desk.read().state.onboarded { strong { "Setup complete" } }
                }
            }
            if step()==4 {
                div { style:"max-width:360px;margin:20px auto", Command {} }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cloud() -> Desk {
        let mut d=Desk::default();
        d.state.recorder_id="mac".into();
        d.state.start_nonce="one".into();
        d.state.providers.push(Provider{id:"openai-live".into(),label:"Voice".into(),model:"test".into(),
            cloud:true,live:true,ready:true,key_set:true});
        d.draft.provider="openai-live".into();
        d.draft.mode="guide".into();
        d
    }

    #[test]
    fn live_audio_playback_is_an_explicit_per_session_choice() {
        for provider in ["openai-live","gemini-live"] {
            let mut d=cloud();
            d.draft.provider=provider.into();
            d.state.providers[0].id=provider.into();
            for speak in [false,true] {
                d.draft.speak=speak;
                let body=d.draft.launch(&d.state,[true,true,false,true]).unwrap();
                assert_eq!(body["request"]["speak"],speak);
                assert_eq!(body["request"]["provider"],provider);
            }
        }
    }

    #[test]
    fn review_is_per_recipient_per_gesture_and_live_cannot_act() {
        let mut d=cloud();
        for i in [0,1,3] {
            let mut consent=[true;4];
            consent[i]=false;
            assert!(d.draft.launch(&d.state,consent).is_err());
        }
        let body=d.draft.launch(&d.state,[true,true,false,true]).unwrap();
        assert_eq!(body["start_nonce"],"one");
        assert_eq!(body["request"]["mic"],true);
        assert!(body["request"].get("start_nonce").is_none());
        d.draft.mode="drive".into();
        assert!(d.draft.launch(&d.state,[true;4]).unwrap_err().contains("Live"));
        d.review=true;
        d.consent=[true;4];
        d.update(2,State{recorder_id:"mac".into(),start_nonce:"two".into(),providers:d.state.providers.clone(),..Default::default()});
        assert!(!d.review);
        assert_eq!(d.consent,[false;4]);
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;

    #[test]
    fn two_escape_presses_are_limited_to_one_session_and_one_second() {
        let mut d=Desk::default();
        let now=std::time::Instant::now();
        assert!(!d.escaped_twice(now));
        assert!(!d.escaped_twice(now+Duration::from_millis(1001)));
        assert!(d.escaped_twice(now+Duration::from_millis(2001)));
        assert!(!d.escaped_twice(now+Duration::from_millis(2100)));
        d.update(1,State{recorder_id:"one".into(),session_id:"new".into(),..Default::default()});
        assert!(!d.escaped_twice(now+Duration::from_millis(2200)));
    }

    #[test]
    fn completed_shortcut_draft_loads_once_and_does_not_submit() {
        let mut d=Desk::default();
        let draft=||State { recorder_id:"one".into(), draft_session_id:"recording".into(),session_id:"recording".into(),
            transcript:"Transcript".into(),..Default::default() };
        d.update(1,draft());
        assert_eq!(d.draft.text,"Transcript");
        assert!(!d.review && !d.busy);
        d.draft.text="My edit".into();
        d.update(2,draft());
        assert_eq!(d.draft.text,"My edit");
    }

    #[component]
    fn Example(review:bool) -> Element {
        use_context_provider(|| {
            let mut d=Desk::default();
            d.popup=true;
            d.state.recorder_id="test".into();
            d.state.start_nonce="fresh".into();
            d.state.onboarded=true;
            d.state.talk_key="Control+Space".into();
            d.state.providers=vec![
                Provider { id:"demo".into(),label:"Practice".into(),model:"Local".into(),ready:true,cloud:false,live:false,key_set:false },
                Provider { id:"openai-live".into(),label:"OpenAI Live".into(),model:"Synthetic model".into(),ready:true,cloud:true,live:true,key_set:true },
            ];
            d.state.history.push(Entry {id:"sample".into(),title:"Desktop task".into(),started:123,
                status:"Completed".into(),events:vec![],savable:false,recorded:false,replayable:true});
            if review {
                d.review=true;
                d.draft.provider="openai-live".into();
                d.draft.mode="guide".into();
                d.draft.text="Explain the chart".into();
                d.draft.target=Some(json!({"title":"Sample workbook"}));
                d.state.targets.push(d.draft.target.clone().unwrap());
            }
            Signal::new(d)
        });
        rsx! {
            style { {include_str!("assist/style.css")} }
            div { class:"assist popup", style:"max-width:360px;max-height:560px", Command {} }
        }
    }

    #[test]
    fn command_box_shows_four_modes_and_local_voice_hint() {
        let html=crate::page::keep_sample(dioxus_ssr::render_element(rsx! { Example { review:false } }));
        for item in ["Dry-run","Background","Drive","Guide","Release to review locally","Review session","History","Settings"] {
            assert!(html.contains(item),"{item}");
        }
        assert!(!html.contains("Start session"));
    }

    #[test]
    fn live_review_discloses_the_selected_window_and_every_data_type() {
        let html=crate::page::keep_sample(dioxus_ssr::render_element(rsx! { Example { review:true } }));
        for label in ["Only the selected window is shared","Live can guide you but cannot act","Sample workbook",
            "Send instructions","Send action results","Share selected-window images","Stream microphone audio",
            "Late marks may be dropped","local warning","7 days and 2 GB","Play spoken replies","may charge","Start session"] {
            assert!(html.contains(label),"{label}");
        }
        assert!(!html.contains("checked=\"true\""));
    }
}
