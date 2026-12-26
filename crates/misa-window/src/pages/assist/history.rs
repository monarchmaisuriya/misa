use super::*;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use objc2::{AnyThread, rc::Retained};
use objc2_avf_audio::AVAudioPlayer;
use objc2_foundation::NSData;
use std::{fs, io::{Read, Write}, os::unix::fs::{OpenOptionsExt, MetadataExt}, path::Path};
use uuid::Uuid;

fn valid(id:&str) -> bool {
    Uuid::parse_str(id).is_ok_and(|v| v.to_string()==id)
}

fn folder(dir:&Path, id:&str) -> Result<PathBuf> {
    ensure!(valid(id),"Unexpected session ID.");
    let mut path=dir.canonicalize()?;
    for part in ["data","assist","media",id] {
        path.push(part);
        ensure!(path.symlink_metadata()?.is_dir(),"Recording folder changed.");
    }
    Ok(path)
}

fn time(name:&str) -> Option<u64> {
    let (ms,tail)=name.split_once('-')?;
    let (id,ext)=tail.rsplit_once('.')?;
    if !valid(id) || !matches!(ext,"jpg"|"wav") || !ms.bytes().all(|c|c.is_ascii_digit()) { return None; }
    ms.parse().ok()
}

fn now() -> u64 { misa_time::Utc::now().timestamp_millis() as u64 }

fn files(dir:&Path,id:&str) -> Result<Vec<String>> {
    let mut names=Vec::new();
    for item in fs::read_dir(folder(dir,id)?)? {
        let item=item?;
        let name=item.file_name().into_string().map_err(|_|anyhow::anyhow!("Invalid recording name."))?;
        if !item.file_type()?.is_file() { anyhow::bail!("Recording must be a regular file."); }
        if let Some(ms)=time(&name) && archive::fresh(ms,now(),item.metadata()?.len()) { names.push(name); }
    }
    names.sort();
    Ok(names)
}

fn media(dir:&Path,id:&str,name:&str) -> Result<Vec<u8>> {
    let ms=time(name).context("Invalid recording name.")?;
    let path=folder(dir,id)?.join(name);
    let file=fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK).open(path)?;
    let info=file.metadata()?;
    ensure!(info.is_file() && info.nlink()==1 && archive::fresh(ms,now(),info.len()),"Expired or unsafe recording.");
    let mut bytes=Vec::new();
    file.take(info.len()+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64==info.len(),"Recording changed.");
    let plain=misa_db::sealed::unseal_data(&bytes)?;
    Ok(archive::payload(&plain,id,name).context("Recording does not match this session.")?.to_vec())
}

fn export(dir:&Path,entry:&Entry,name:&str,path:&Path) -> Result<()> {
    let parent=path.parent().context("Choose a folder.")?.canonicalize()?;
    ensure!(!parent.starts_with(dir.canonicalize()?),"Choose a folder outside Misa.");
    let bytes=if name.is_empty() {
        format!("{}\n{}\n{}",entry.title,entry.status,entry.events.join("\n")).into_bytes()
    } else { media(dir,&entry.id,name)? };
    let path=parent.join(path.file_name().context("Choose a file name.")?);
    let mut out=fs::OpenOptions::new().write(true).create_new(true).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW_ANY).open(path).context("Choose a new file outside Misa.")?;
    out.write_all(&bytes)?;
    out.sync_all()?;
    Ok(())
}

fn date(entry:&Entry) -> String {
    misa_time::DateTime::from_timestamp(entry.started,0)
        .map(|t|t.with_timezone(&misa_time::Local).format("%Y-%m-%d · %H:%M").to_string()).unwrap_or_default()
}

fn group(entry:&Entry,today:misa_time::NaiveDate) -> &'static str {
    let day=misa_time::DateTime::from_timestamp(entry.started,0).map(|t|t.with_timezone(&misa_time::Local).date_naive());
    if day==Some(today) { "Today" } else if day==today.pred_opt() { "Yesterday" } else { "Earlier" }
}

fn matches_search(entry:&Entry,q:&str,today:misa_time::NaiveDate) -> bool {
    q.is_empty() || [&entry.title,&entry.status,&date(entry),group(entry,today)].into_iter()
        .any(|v:&str|v.to_lowercase().contains(q)) || entry.events.iter().any(|v|v.to_lowercase().contains(q))
}

fn confirmed_removal(mut body:Value) -> Value {
    if body["op"]=="purge_media" { body["confirmed"]=json!(true); }
    body
}

#[derive(Clone, PartialEq)]
enum Removal {
    Recordings,
    Session(Entry),
    Routine(Routine),
}

impl Removal {
    fn trigger(&self) -> String {
        match self {
            Self::Recordings => "remove-recordings".into(),
            Self::Session(e) => format!("delete-session-{}",e.id),
            Self::Routine(r) => format!("delete-routine-{}",r.id),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Recordings => "Remove all recordings".into(),
            Self::Session(e) => format!("Delete session {}",e.title),
            Self::Routine(r) => format!("Delete routine {}",r.name),
        }
    }
}

#[derive(Clone, PartialEq)]
struct RemovalReview {
    ticket:Uuid,
    item: Removal,
    recorder: String,
    revision: u64,
}

impl RemovalReview {
    fn new(item:Removal, state:&State) -> Self {
        Self { ticket:Uuid::new_v4(),item, recorder:state.recorder_id.clone(), revision:state.revision }
    }

    fn valid(&self, d:&Desk) -> bool {
        let s=&d.state;
        !d.busy && !s.active && !s.start_nonce.is_empty() && s.recorder_id==self.recorder
            && self.revision==s.revision && match &self.item {
                Removal::Recordings => true,
                Removal::Session(e) => s.history.iter().filter(|v|v.id==e.id).eq([e]),
                Removal::Routine(r) => s.routines.iter().filter(|v|v.id==r.id).eq([r]),
            }
    }

    fn cancel(pending:&mut Option<Self>, ticket:Uuid) {
        if pending.as_ref().is_some_and(|r|r.ticket==ticket) { *pending=None; }
    }

    fn accept(&self, pending:&mut Option<Self>, d:&Desk, phrase:&str) -> Option<Value> {
        if pending.as_ref()!=Some(self) { return None; }
        *pending=None;
        if !self.valid(d) { return None; }
        Some(confirmed_removal(match &self.item {
            Removal::Recordings if phrase=="Remove recordings" => json!({"op":"purge_media"}),
            Removal::Recordings => return None,
            Removal::Session(e) => json!({"op":"delete","id":e.id}),
            Removal::Routine(r) => json!({"op":"delete_routine","id":r.id}),
        }))
    }
}

#[component]
fn ConfirmRemoval(request:RemovalReview, mut pending:Signal<Option<RemovalReview>>) -> Element {
    let desk=use_context::<DeskSignal>();
    let mut phrase=use_signal(String::new);
    let bulk=request.item==Removal::Recordings;
    let trigger=request.item.trigger();
    let label=request.item.label();
    rsx! {
        div { class:"block", "data-misa-review":"{trigger}",
            strong { "{label}" }
            match &request.item {
                Removal::Recordings => rsx! {
                    p { "Permanently remove all optional recordings, including orphaned files? Timelines remain." }
                    label { "Type Remove recordings to confirm"
                        input { value:"{phrase}", oninput:move |e|phrase.set(e.value()) }
                    }
                },
                Removal::Session(_) => rsx! { p { "The session timeline and its recordings will be permanently deleted." } },
                Removal::Routine(r) => rsx! { p { "The saved steps for {r.app} will be permanently deleted." } },
            }
            div { class:"row",
                button { "aria-label":"Cancel", onclick:move |_|RemovalReview::cancel(&mut pending.write(),request.ticket), "Cancel" }
                button { class:"stop", "aria-label":"Confirm {label}",disabled:bulk && phrase()!="Remove recordings",
                    onclick:move |_| {
                        let effect=request.accept(&mut pending.write(),&desk.peek(),&phrase());
                        if let Some(body)=effect { send(desk,body); }
                    },"Remove permanently" }
            }
        }
    }
}

#[derive(Default)]
struct Selection {
    id:String,
    search:String,
    export:Option<ExportReview>,
}

impl Selection {
    fn select(&mut self, id:String) {
        self.export=None;
        self.id=id;
    }

    fn filter(&mut self, search:String) {
        self.export=None;
        self.search=search;
    }

    fn visible<'a>(&self, history:&'a [Entry], today:misa_time::NaiveDate) -> (Vec<&'a Entry>,Option<&'a Entry>) {
        let q=self.search.to_lowercase();
        let shown:Vec<_>=history.iter().filter(|e|matches_search(e,&q,today)).collect();
        let entry=shown.iter().find(|e|e.id==self.id).or_else(||shown.first()).copied();
        (shown,entry)
    }

    fn export(&mut self, request:&ExportReview, history:&[Entry], clip:&str) -> Option<(Entry,String)> {
        let (_,entry)=self.visible(history,misa_time::Local::now().date_naive());
        let entry=entry?;
        let file=request.take(&mut self.export,entry,clip)?;
        Some((entry.clone(),file))
    }
}

#[component]
pub(super) fn History() -> Element {
    let mut desk=use_context::<DeskSignal>();
    let mut selection=use_signal(Selection::default);
    let mut confirm=use_signal(||None::<RemovalReview>);
    let d=desk.read();
    let s=&d.state;
    let view=selection.read();
    let today=misa_time::Local::now().date_naive();
    let (shown,entry)=view.visible(&s.history,today);
    let locked=s.active || d.busy || s.start_nonce.is_empty();
    if confirm.peek().as_ref().is_some_and(|v|!v.valid(&d)) { confirm.set(None); }
    rsx! {
        header {
            h1 { tabindex:"-1", class:"text-2xl font-semibold", "Assist history" }
            button { id:"remove-recordings", disabled:locked, onclick:move |_| {
                confirm.set(Some(RemovalReview::new(Removal::Recordings,&desk.peek().state)));
            },"Remove all recordings" }
        }
        if s.active { p { role:"status","Stop the session before removing items." } }
        for request in confirm().into_iter() {
            ConfirmRemoval { key:"{request.ticket}", request, pending:confirm }
        }
        if !s.routines.is_empty() {
            h3 { "Saved routines" }
            for routine in &s.routines {
                div { class:"row",
                    strong { "{routine.name} · {routine.app}" }
                    button { disabled:s.active,onclick:{
                        let routine=routine.clone();
                        move |_| {
                            confirm.set(None);
                            let mut d=desk.write();
                            d.reset_review();
                            d.draft=Draft{op:"run_routine".into(),routine:routine.id.clone(),text:routine.name.clone(),
                                provider:"ollama".into(),mode:"background".into(),..Default::default()};
                        }
                    }, "Review run" }
                    button { id:"delete-routine-{routine.id}", "aria-label":"Delete routine {routine.name}", disabled:locked,
                        onclick:{
                            let item=Removal::Routine(routine.clone());
                            move |_|confirm.set(Some(RemovalReview::new(item.clone(),&desk.peek().state)))
                        },"Delete" }
                }
            }
        }
        if d.draft.op=="run_routine" || d.draft.op=="insert" {
            div { style:"max-width:360px", Command {} }
        }
        div { class:"columns",
            aside {
                input { placeholder:"Search history", "aria-label":"Search history",value:"{view.search}",oninput:move |e| { confirm.set(None); selection.write().filter(e.value()); } }
                for (index,item) in shown.iter().enumerate() {
                    if index==0 || group(shown[index-1],today)!=group(item,today) {
                        h3 { {group(item,today)} }
                    }
                    button { "aria-pressed":if entry.is_some_and(|e|e.id==item.id) {"true"} else {"false"},
                        onclick:{ let id=item.id.clone(); move |_| { confirm.set(None); selection.write().select(id.clone()); } },
                        "{item.title}" br {}
                        small { {date(item)} " · {item.status}" }
                    }
                }
            }
            if let Some(entry)=entry {
                Detail { key:"{entry.id}-{entry.recorded}", entry:entry.clone(), selection, remove:{
                    let item=Removal::Session(entry.clone());
                    move |_|confirm.set(Some(RemovalReview::new(item.clone(),&desk.peek().state)))
                } }
            } else if view.search.is_empty() { p { "No sessions yet. Start with a Dry-run in Desktop assist." } }
            else {
                p { "No matching sessions." }
                button { onclick:move |_| { confirm.set(None); selection.write().filter(String::new()); }, "Clear search" }
            }
        }
    }
}

fn play(bytes:&[u8]) -> Result<Retained<AVAudioPlayer>> {
    // SAFETY: bytes are copied by NSData. The player stays on the UI thread.
    unsafe {
        let p=AVAudioPlayer::initWithData_error(AVAudioPlayer::alloc(),&NSData::with_bytes(bytes))
            .map_err(|_|anyhow::anyhow!("Cannot decode this recording."))?;
        ensure!(p.play(),"Cannot start playback.");
        Ok(p)
    }
}

#[derive(Clone,PartialEq)]
struct ExportReview {
    ticket:Uuid,
    entry:Entry,
    file:String,
}

impl ExportReview {
    fn new(entry:&Entry,file:String) -> Self {
        Self {ticket:Uuid::new_v4(),entry:entry.clone(),file}
    }

    fn cancel(pending:&mut Option<Self>,ticket:Uuid) {
        if pending.as_ref().is_some_and(|r|r.ticket==ticket) { *pending=None; }
    }

    fn take(&self,pending:&mut Option<Self>,entry:&Entry,clip:&str) -> Option<String> {
        if pending.as_ref()!=Some(self) { return None; }
        let review=pending.take()?;
        if &review.entry!=entry || (!review.file.is_empty() && review.file!=clip) { return None; }
        Some(review.file)
    }
}

#[component]
fn Detail(entry:Entry,mut selection:Signal<Selection>,remove:EventHandler<()>) -> Element {
    let desk=use_context::<DeskSignal>();
    let mut name=use_signal(String::new);
    let mut preview=use_signal(String::new);
    let mut player=use_signal(||None::<Retained<AVAudioPlayer>>);
    let mut result=use_signal(String::new);
    let d=desk.read();
    let dir=d.dir.clone();
    let id=entry.id.clone();
    let items=use_hook(|| if entry.recorded { files(&dir,&id).map_err(|e|e.to_string()) } else {Ok(Vec::new())});
    let mut clip=use_signal(String::new);
    let mut enlarged=use_signal(||false);
    let replay=id.clone();
    let save=id.clone();
    let timeline=entry.clone();
    let recording=entry.clone();
    let warning=selection.read().export.clone().filter(|r|r.entry==entry);
    rsx! {
        section {
            h2 { "{entry.title}" }
            small { "{entry.status}" }
            div { class:"row",
                if entry.replayable {
                    button { disabled:d.state.active, onclick:move |_| {
                        let nonce=desk.peek().state.start_nonce.clone();
                        send(desk,json!({"op":"replay","id":replay,"start_nonce":nonce}));
                    },"Replay in Dry-run" }
                }
                button { id:"export-timeline-{entry.id}", onclick:move |_|{ selection.write().export=Some(ExportReview::new(&timeline,String::new())); }, "Export timeline" }
                button { id:"delete-session-{entry.id}", "aria-label":"Delete session {entry.title}",
                    disabled:d.state.active || d.busy || d.state.start_nonce.is_empty(), onclick:move |_|remove.call(()), "Delete" }
            }
            if entry.savable {
                input { placeholder:"Routine name", "aria-label":"Routine name",value:"{name}",oninput:move |e|name.set(e.value()) }
                button { disabled:name.read().trim().is_empty(),onclick:move |_|send(desk,json!({"op":"save_routine","id":save,"name":name()})),"Save routine" }
            }
            if let Err(e)=&items { p {role:"alert","{e}"} }
            if let Ok(list)=&items && !list.is_empty() {
                select { id:"recording-{entry.id}", "aria-label":"Recording", value:"{clip}",onchange:move |e| {
                    clip.set(e.value()); preview.set(String::new()); player.set(None); selection.write().export=None;
                },
                    option {value:"",selected:clip().is_empty(),"Choose a recording"}
                    for file in list { option {value:"{file}",selected:clip().as_str()==file.as_str(),"{file}"} }
                }
                if !clip().is_empty() {
                    div { class:"row",
                        button { onclick:move |_| {
                            let n=clip();
                            let loaded=media(&dir,&id,&n).and_then(|bytes| {
                                if n.ends_with(".wav") { player.set(Some(play(&bytes)?)); }
                                else { preview.set(format!("data:image/jpeg;base64,{}",STANDARD.encode(bytes))); }
                                Ok(())
                            });
                            if let Err(e)=loaded { result.set(e.to_string()); }
                        }, if clip().ends_with(".wav") { "Play" } else { "Preview" } }
                        if player.read().is_some() { button {onclick:move |_|player.set(None),"Stop playback"} }
                        button {id:"export-recording-{entry.id}",onclick:move |_|{ selection.write().export=Some(ExportReview::new(&recording,clip())); },"Export recording"}
                    }
                }
                if !preview.read().is_empty() {
                    button {title:"Toggle enlarged image", onclick:move |_|enlarged.toggle(),
                        onkeydown:move |e|if e.key()==Key::Escape { enlarged.set(false); },
                        img { src:"{preview}", alt:"Selected window recording",width:if enlarged() {"100%"} else {"200"} }
                    }
                }
            }
            for request in warning.into_iter() {
                div { key:"{request.ticket}",
                    crate::parts::Confirm {
                        question:format!("Export the {} for “{}”? This copy is unencrypted. Even a timeline can reveal sensitive text. Choose a private folder outside Misa.",if request.file.is_empty() {"timeline".to_owned()} else {format!("recording “{}”",request.file)},entry.title),
                        yes:"Choose export location",
                        yes_name:"Choose export location",
                        return_focus:format!("export-{}-{}",if request.file.is_empty() {"timeline"} else {"recording"},entry.id),
                        on_cancel:move |_|ExportReview::cancel(&mut selection.write().export,request.ticket),
                        on_yes:move |_| {
                            let Some((entry,file))=selection.write().export(&request,&desk.peek().state.history,&clip()) else { return };
                            let dir=desk.peek().dir.clone();
                            spawn(async move {
                                let filename=if file.is_empty() {format!("{}.txt",entry.id)} else {file.clone()};
                                if let Some(out)=rfd::AsyncFileDialog::new().set_file_name(filename).save_file().await {
                                    let path=out.path().to_owned();
                                    let saved=tokio::task::spawn_blocking(move ||export(&dir,&entry,&file,&path)).await;
                                    result.set(match saved {Ok(Ok(()))=>"Exported.".into(),Ok(Err(e))=>e.to_string(),Err(e)=>e.to_string()});
                                }
                            });
                        }
                    }
                }
            }
            p {role:"status","{result}"}
            for line in &entry.events { p {class:"reading block","{line}"} }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_history_before_render_refuses_the_old_export() {
        let a=Entry{id:"a".into(),title:"First".into(),started:123,status:"Done".into(),
            events:vec![],recorded:true,savable:false,replayable:false};
        let b=Entry{id:"b".into(),title:"Second".into(),..a.clone()};
        let history=[a.clone(),b.clone()];
        for filter in [false,true] {
            let mut view=Selection::default();
            view.select(a.id.clone());
            let first=ExportReview::new(&a,"clip.wav".into());
            view.export=Some(first.clone());
            if filter { view.filter("Second".into()); } else { view.select(b.id.clone()); }
            assert!(view.export.is_none());
            assert!(view.export(&first,&history,"clip.wav").is_none());
            view.export=Some(first.clone());
            assert!(view.export(&first,&history,"clip.wav").is_none());
            let current=ExportReview::new(&b,String::new());
            view.export=Some(current.clone());
            assert!(view.export(&current,&history,"").is_some());
            assert!(view.export(&current,&history,"").is_none());
        }
    }

    #[test]
    fn export_accepts_only_one_current_selection() {
        let entry=Entry{id:"practice".into(),title:"Example".into(),started:123,status:"Done".into(),
            events:vec![],recorded:true,savable:false,replayable:false};
        for file in ["","clip.wav"] {
            let first=ExportReview::new(&entry,file.into());
            let mut pending=Some(first.clone());
            ExportReview::cancel(&mut pending,first.ticket);
            assert!(first.take(&mut pending,&entry,file).is_none());
            let current=ExportReview::new(&entry,file.into());
            pending=Some(current.clone());
            ExportReview::cancel(&mut pending,first.ticket);
            assert!(first.take(&mut pending,&entry,file).is_none());
            assert_eq!(current.take(&mut pending,&entry,file).as_deref(),Some(file));
            assert!(current.take(&mut pending,&entry,file).is_none());
            pending=Some(current.clone());
            let other=Entry{id:"other".into(),..entry.clone()};
            assert!(current.take(&mut pending,&other,file).is_none());
            if !file.is_empty() {
                pending=Some(current.clone());
                assert!(current.take(&mut pending,&entry,"clip.jpg").is_none());
            }
        }
    }

    #[test]
    fn recording_controls_review_only_the_selected_file() {
        use crate::app::shared_sample::{activate,target,preview};
        use dioxus::html::{PlatformEventData,SerializedFormData,SerializedHtmlEventConverter,set_event_converter};
        use std::{any::Any,rc::Rc};

        fn sample() -> Element {
            let (dir,id)=use_context::<(PathBuf,String)>();
            use_context_provider(|| Signal::new(Desk { dir,..Desk::default() }));
            let entry=Entry{id,title:"Practice".into(),started:123,status:"Done".into(),events:vec![],
                recorded:true,savable:false,replayable:false};
            let selection=use_signal(Selection::default);
            rsx! { style { {include_str!("style.css")} } div { class:"assist page", Detail { entry,selection,remove:|_|{} } } }
        }

        set_event_converter(Box::new(SerializedHtmlEventConverter));
        let dir=tempfile::tempdir().unwrap();
        let id=Uuid::new_v4().to_string();
        let folder=dir.path().join("data/assist/media").join(&id);
        fs::create_dir_all(&folder).unwrap();
        let names=["wav","jpg"].map(|ext|format!("{}-{}.{ext}",now(),Uuid::new_v4()));
        for name in &names { fs::write(folder.join(name),b"fixture").unwrap(); }
        let mut dom=VirtualDom::new(sample);
        dom.insert_any_root_context(Box::new((dir.path().to_owned(),id.clone())));
        let first=dom.rebuild_to_vec();
        let select=target(&first,&format!("recording-{id}"));
        for (index,name) in names.into_iter().enumerate() {
            let form=PlatformEventData::new(Box::new(SerializedFormData::new(name.clone(),Vec::new())));
            dom.runtime().handle_event("change",Event::new(Rc::new(form) as Rc<dyn Any>,true),select);
            dom.process_events();
            let changes=dom.render_immediate_to_vec();
            let body=dioxus_ssr::render(&dom);
            let option=body.split("<option ").find(|tag|tag.split('>').next().unwrap().contains(&name)).unwrap();
            assert!(option.split('>').next().unwrap().contains("selected"));
            assert!(body.contains(if index==0 {">Play<"} else {">Preview<"}));
            assert!(!body.contains("Choose export location"));
            preview(if index==0 {"assist-playback"} else {"assist-image"},&body);
            if index==0 {
                activate(&mut dom,target(&changes,&format!("export-recording-{id}")));
                let review=dioxus_ssr::render(&dom);
                preview("assist-export",&review);
                assert!(review.contains("unencrypted"));
                assert!(review.contains(&format!("recording “{name}”")));
                assert!(review.contains("data-misa-review="));
            }
        }
    }

    #[test]
    fn history_names_its_removal_targets() {
        #[component]
        fn Example() -> Element {
            use_context_provider(|| {
                let mut d=Desk::default();
                d.state.recorder_id="sample".into();
                d.state.start_nonce="nonce".into();
                d.state.routines.push(Routine{id:"weekly".into(),name:"Weekly review".into(),app:"Editor".into()});
                d.state.history.push(Entry{id:"sample".into(),title:"Session one".into(),started:123,
                    status:"Completed".into(),events:vec!["Step".repeat(80)],savable:false,recorded:false,replayable:true});
                Signal::new(d)
            });
            rsx! { style { {include_str!("style.css")} } div { class:"assist page", History {} } }
        }
        let body=dioxus_ssr::render_element(rsx! { Example {} });
        crate::app::shared_sample::preview("assist-history",&body);
        assert!(body.contains("Delete routine Weekly review"));
        assert!(body.contains("Delete session Session one"));
    }

    #[test]
    fn reopening_a_purge_rejects_the_old_approval() {
        let mut d=Desk::default();
        d.state.recorder_id="sample".into();
        d.state.start_nonce="nonce".into();
        let first=RemovalReview::new(Removal::Recordings,&d.state);
        let current=RemovalReview::new(Removal::Recordings,&d.state);
        let mut pending=Some(current.clone());
        RemovalReview::cancel(&mut pending,first.ticket);
        assert!(first.accept(&mut pending,&d,"Remove recordings").is_none());
        assert!(current.accept(&mut pending,&d,"Remove recordings").is_some());
    }

    #[test]
    fn removals_consume_only_the_reviewed_target_once() {
        let mut d=Desk::default();
        d.state.recorder_id="sample".into();
        d.state.start_nonce="nonce".into();
        let routine=Routine{id:"routine".into(),name:"Example".into(),app:"Editor".into()};
        let entry=Entry{id:"sample".into(),title:"Example".into(),started:123,
            status:"Completed".into(),events:vec![],savable:false,recorded:false,replayable:false};
        d.state.routines.push(routine.clone());
        d.state.history.push(entry.clone());
        for (item,expected) in [
            (Removal::Session(entry),json!({"op":"delete","id":"sample"})),
            (Removal::Routine(routine),json!({"op":"delete_routine","id":"routine"})),
            (Removal::Recordings,json!({"op":"purge_media","confirmed":true})),
        ] {
            let request=RemovalReview::new(item,&d.state);
            let phrase="Remove recordings";
            assert_eq!(request.accept(&mut None,&d,phrase),None);
            let mut pending=Some(request.clone());
            d.state.revision+=1;
            assert_eq!(request.accept(&mut pending,&d,phrase),None);
            d.state.revision-=1;
            pending=Some(request.clone());
            d.state.active=true;
            assert_eq!(request.accept(&mut pending,&d,phrase),None);
            d.state.active=false;
            pending=Some(request.clone());
            if request.item==Removal::Recordings {
                assert_eq!(request.accept(&mut pending,&d,"Remove"),None);
            } else {
                let other=RemovalReview::new(Removal::Recordings,&d.state);
                assert_eq!(request.accept(&mut Some(other),&d,phrase),None);
            }
            pending=Some(request.clone());
            assert_eq!(request.accept(&mut pending,&d,phrase),Some(expected));
            assert_eq!(request.accept(&mut pending,&d,phrase),None);
        }
    }

    #[test]
    fn confirmation_only_marks_purge_and_search_uses_safe_history() {
        let prompt=json!({"op":"purge_media"});
        assert!(prompt.get("confirmed").is_none());
        assert_eq!(confirmed_removal(prompt),json!({"op":"purge_media","confirmed":true}));
        let delete=json!({"op":"delete","id":"entry"});
        assert_eq!(confirmed_removal(delete.clone()),delete);
        let entry=Entry{id:"hidden".into(),title:"Desktop task".into(),started:100,status:"Stopped".into(),
            events:vec!["Click performed".into()],recorded:false,replayable:false,savable:false};
        let day=misa_time::DateTime::from_timestamp(100,0).unwrap().with_timezone(&misa_time::Local).date_naive();
        assert_eq!(group(&entry,day),"Today");
        assert_eq!(group(&entry,day.succ_opt().unwrap()),"Yesterday");
        for q in ["today","stop","click","desktop",&date(&entry)] {assert!(matches_search(&entry,q,day));}
        assert!(!matches_search(&entry,"hidden",day));
    }

    #[test]
    fn recording_rejects_invalid_paths_links_and_plaintext() {
        use std::os::unix::fs::symlink;
        let tmp=tempfile::tempdir().unwrap();
        let id=Uuid::new_v4().to_string();
        let name=format!("{}-{}.wav", now(),Uuid::new_v4());
        let root=tmp.path().join("data/assist/media").join(&id);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(&name),b"plaintext").unwrap();
        assert!(media(tmp.path(),&id,&name).is_err());
        assert!(time(&name).is_some());
        assert!(time(&format!("{name}.tmp")).is_none());
        assert!(time(&format!("../{name}")).is_none());
        assert!(folder(tmp.path(),"..").is_err());
        let alias=Uuid::new_v4().to_string();
        symlink(&root,root.parent().unwrap().join(&alias)).unwrap();
        assert!(folder(tmp.path(),&alias).is_err());
        symlink(root.join(&name),root.join(format!("{}-{}.jpg",now(),Uuid::new_v4()))).unwrap();
        assert!(files(tmp.path(),&id).is_err());
    }

    #[test]
    fn timeline_export_is_new_private_and_outside_misa() {
        let tmp=tempfile::tempdir().unwrap();
        let dir=tmp.path().join("private");
        fs::create_dir(&dir).unwrap();
        let entry=Entry{id:Uuid::new_v4().to_string(),title:"Synthetic".into(),started:0,status:"done".into(),
            events:vec!["A test event".into()],recorded:false,replayable:false,savable:false};
        assert!(export(&dir,&entry,"",&dir.join("unsafe.txt")).is_err());
        let path=tmp.path().join("out.txt");
        export(&dir,&entry,"",&path).unwrap();
        assert_eq!(path.metadata().unwrap().mode() & 0o777,0o600);
        assert_eq!(fs::read_to_string(&path).unwrap(),"Synthetic\ndone\nA test event");
        assert!(export(&dir,&entry,"",&path).is_err());
    }
}

/// Called only from the isolated picture test with a synthetic process key.
#[cfg(test)]
pub(crate) fn check_recordings(silence:&[u8]) {
    let temp=tempfile::tempdir().unwrap();
    let dir=temp.path().join("private");
    let id=Uuid::new_v4().to_string();
    let root=dir.join("data/assist/media").join(&id);
    fs::create_dir_all(&root).unwrap();
    let entry=Entry{id:id.clone(),title:"Local".into(),started:0,status:"done".into(),
        events:vec![],recorded:true,replayable:false,savable:false};
    let image=image::RgbImage::from_pixel(12,8,image::Rgb([128;3]));
    let mut jpeg=std::io::Cursor::new(Vec::new());
    image.write_to(&mut jpeg,image::ImageFormat::Jpeg).unwrap();
    for (ext,input) in [("wav",silence),("jpg",jpeg.get_ref().as_slice())] {
        let name=format!("{}-{}.{ext}",now(),Uuid::new_v4());
        let mut bytes=format!("MISA-ASSIST-1\n{id}\n{name}\n").into_bytes();
        bytes.extend_from_slice(input);
        misa_db::sealed::write_data_file(&root.join(&name),&bytes).unwrap();
        let decoded=media(&dir,&id,&name).unwrap();
        assert_eq!(decoded,input);
        if ext=="wav" {
            let player=play(&decoded).unwrap();
            // SAFETY: this thread owns the synthetic silent player.
            unsafe { player.stop() };
        } else {
            assert_eq!(image::load_from_memory(&decoded).unwrap().width(),12);
        }
        let destination=temp.path().join(&name);
        export(&dir,&entry,&name,&destination).unwrap();
        assert_eq!(fs::read(destination).unwrap(),input);
        let swapped=format!("{}-{}.{ext}",now(),Uuid::new_v4());
        fs::copy(root.join(&name),root.join(&swapped)).unwrap();
        assert!(media(&dir,&id,&swapped).is_err());
    }
}
