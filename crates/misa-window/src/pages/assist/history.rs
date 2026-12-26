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

#[component]
pub(super) fn History() -> Element {
    let mut desk=use_context::<DeskSignal>();
    let mut selected=use_signal(String::new);
    let mut search=use_signal(String::new);
    let mut confirm=use_signal(||None::<Value>);
    let d=desk.read();
    let s=&d.state;
    let q=search().to_lowercase();
    let today=misa_time::Local::now().date_naive();
    let shown:Vec<_>=s.history.iter().filter(|e|matches_search(e,&q,today)).collect();
    let entry=shown.iter().find(|e|e.id==selected()).or_else(||shown.first());
    rsx! {
        header {
            h2 { "Assist history" }
            button { disabled:s.active || d.busy, onclick:move |_|confirm.set(Some(json!({"op":"purge_media"}))),"Remove all recordings" }
        }
        if let Some(body)=confirm() {
            div { class:"warn",
                if body["op"]=="purge_media" { "Permanently remove all optional recordings, including orphaned files? Timelines remain." }
                else { "Permanently delete this item?" }
                div { class:"row",
                    button { onclick:move |_|confirm.set(None),"Cancel" }
                    button { class:"stop",disabled:s.active || d.busy,onclick:move |_| {
                        confirm.set(None); send(desk,confirmed_removal(body.clone()));
                    },"Remove permanently" }
                }
            }
        }
        if !s.routines.is_empty() {
            h3 { "Saved routines" }
            for routine in &s.routines {
                div { class:"row",
                    strong { "{routine.name} · {routine.app}" }
                    button { disabled:s.active,onclick:{
                        let routine=routine.clone();
                        move |_| {
                            let mut d=desk.write();
                            d.reset_review();
                            d.draft=Draft{op:"run_routine".into(),routine:routine.id.clone(),text:routine.name.clone(),
                                provider:"ollama".into(),mode:"background".into(),..Default::default()};
                        }
                    }, "Review run" }
                    button { onclick:{ let id=routine.id.clone(); move |_|confirm.set(Some(json!({"op":"delete_routine","id":id}))) },"Delete" }
                }
            }
        }
        if d.draft.op=="run_routine" || d.draft.op=="insert" {
            div { style:"max-width:360px", Command {} }
        }
        div { class:"columns",
            aside {
                input { placeholder:"Search history", "aria-label":"Search history",value:"{search}",oninput:move |e|search.set(e.value()) }
                for (index,item) in shown.iter().enumerate() {
                    if index==0 || group(shown[index-1],today)!=group(item,today) {
                        h3 { {group(item,today)} }
                    }
                    button { "aria-pressed":if entry.is_some_and(|e|e.id==item.id) {"true"} else {"false"},
                        onclick:{ let id=item.id.clone(); move |_|selected.set(id.clone()) },
                        "{item.title}" br {}
                        small { {date(item)} " · {item.status}" }
                    }
                }
            }
            if let Some(entry)=entry {
                Detail { key:"{entry.id}-{entry.recorded}", entry:(**entry).clone(), remove:move |id:String|confirm.set(Some(json!({"op":"delete","id":id}))) }
            } else { p { "No matching sessions." } }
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

#[component]
fn Detail(entry:Entry,remove:EventHandler<String>) -> Element {
    let desk=use_context::<DeskSignal>();
    let mut name=use_signal(String::new);
    let mut preview=use_signal(String::new);
    let mut player=use_signal(||None::<Retained<AVAudioPlayer>>);
    let mut warning=use_signal(||None::<String>);
    let mut result=use_signal(String::new);
    let d=desk.read();
    let dir=d.dir.clone();
    let id=entry.id.clone();
    let items=use_hook(|| if entry.recorded { files(&dir,&id).map_err(|e|e.to_string()) } else {Ok(Vec::new())});
    let mut clip=use_signal(String::new);
    let mut enlarged=use_signal(||false);
    let delete=id.clone();
    let replay=id.clone();
    let save=id.clone();
    let copy=entry.clone();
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
                button { onclick:move |_|warning.set(Some(String::new())), "Export timeline" }
                button { onclick:move |_|remove.call(delete.clone()), "Delete" }
            }
            if entry.savable {
                input { placeholder:"Routine name", "aria-label":"Routine name",value:"{name}",oninput:move |e|name.set(e.value()) }
                button { disabled:name.read().trim().is_empty(),onclick:move |_|send(desk,json!({"op":"save_routine","id":save,"name":name()})),"Save routine" }
            }
            if let Err(e)=&items { p {role:"alert","{e}"} }
            if let Ok(list)=&items && !list.is_empty() {
                select { "aria-label":"Recording", value:"{clip}",onchange:move |e| {
                    clip.set(e.value()); preview.set(String::new()); player.set(None); warning.set(None);
                },
                    option {value:"","Choose a recording"}
                    for file in list { option {value:"{file}","{file}"} }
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
                        button {onclick:move |_|warning.set(Some(clip())),"Export recording"}
                    }
                }
                if !preview.read().is_empty() {
                    button {title:"Toggle enlarged image", onclick:move |_|enlarged.toggle(),
                        onkeydown:move |e|if e.key()==Key::Escape { enlarged.set(false); },
                        img { src:"{preview}", alt:"Selected window recording",width:if enlarged() {"100%"} else {"200"} }
                    }
                }
            }
            if let Some(file)=warning() {
                div { class:"warn",
                    "This copy is unencrypted. Even a timeline can reveal sensitive text. Choose a private folder outside Misa."
                    button {onclick:move |_|warning.set(None),"Cancel"}
                    button {onclick:move |_| {
                        let file=file.clone();
                        let entry=copy.clone();
                        let dir=desk.peek().dir.clone();
                        warning.set(None);
                        spawn(async move {
                            let filename=if file.is_empty() {format!("{}.txt",entry.id)} else {file.clone()};
                            if let Some(out)=rfd::AsyncFileDialog::new().set_file_name(filename).save_file().await {
                                let path=out.path().to_owned();
                                let saved=tokio::task::spawn_blocking(move ||export(&dir,&entry,&file,&path)).await;
                                result.set(match saved {Ok(Ok(()))=>"Exported.".into(),Ok(Err(e))=>e.to_string(),Err(e)=>e.to_string()});
                            }
                        });
                    },"Choose export location"}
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
