use super::{Control, Frame, Target};
use cidre::{api, arc, cf, cg, objc, sc};
use misa_a11y::incognito::{is_title_private, private_window_ids, ListedWindow};
use std::sync::Arc;
use std::time::Duration;

fn started(pid: i32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // proc_pidinfo fills the whole buffer only on an exact size match.
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) };
    if n != size { return None; }
    let info = unsafe { info.assume_init() };
    Some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

fn content() -> Result<arc::R<sc::ShareableContent>,String> {
    if !api::macos_available("14.0") || !cg::screen_capture_access::preflight() {
        return Err("Selected window sharing needs macOS 14 and Screen Recording permission.".into());
    }
    futures::executor::block_on(sc::ShareableContent::current())
        .map_err(|_| "Could not list shareable windows.".into())
}

fn describe(window: &sc::Window) -> Option<Target> {
    let owner = window.owning_app()?;
    let pid = owner.process_id();
    if !window.is_on_screen() || window.window_layer() != 0 || pid <= 0 || pid as u32 == std::process::id() {
        return None;
    }
    let app = owner.app_name().to_string();
    let bundle = owner.bundle_id().to_string().to_lowercase();
    let title = window.title().map(|s| s.to_string()).unwrap_or_default();
    let name = app.to_lowercase();
    if name.is_empty() || ["terminal","iterm","warp","ghostty","alacritty","kitty","wezterm",
        "password","keychain","bitwarden","keepass","misa","securityagent","system settings"]
        .iter().any(|word| name.contains(word) || bundle.contains(word))
        || is_title_private(&title)
        || !misa_a11y::UiCaptureConfig::default().should_capture_target(&app, Some(&title)) {
        return None;
    }
    let frame = window.frame();
    let width = frame.size.width.round() as u32;
    let height = frame.size.height.round() as u32;
    if width < 2 || height < 2 { return None; }
    Some(Target { pid, app, title, started: started(pid)?, window_id: window.id(),
        x: frame.origin.x.round() as i32, y: frame.origin.y.round() as i32, width, height })
}

fn listed(t: &Target) -> ListedWindow {
    ListedWindow { id:t.window_id, pid:t.pid, app_name:t.app.clone(), title:t.title.clone(), on_screen:true }
}

pub fn targets() -> Result<Vec<Target>,String> {
    objc::ar_pool(|| {
        let content = content()?;
        let mut targets: Vec<_> = content.windows().iter().filter_map(describe).collect();
        let hidden = private_window_ids(&targets.iter().map(listed).collect::<Vec<_>>());
        targets.retain(|t| !hidden.contains(&t.window_id));
        Ok(targets)
    })
}

fn select<R>(target:&Target, f:impl FnOnce(&sc::Window, u32)->Result<R,String>) -> Result<R,String> {
    let content = content()?;
    let windows = content.windows();
    let window = windows.iter().find(|w| w.id() == target.window_id).ok_or("Selected window closed or hidden.")?;
    let current = describe(window).ok_or("Selected window is no longer shareable.")?;
    if &current != target {
        #[cfg(test)]
        eprintln!("Target changed: geometry={} app={} title={} start={}",
            (target.x,target.y,target.width,target.height) != (current.x,current.y,current.width,current.height),
            (target.pid,&target.app) != (current.pid,&current.app),
            target.title != current.title, target.started != current.started);
        return Err("Selected window identity, title or geometry changed.".into());
    }
    if !private_window_ids(&[listed(target)]).is_empty() {
        return Err("Cannot share a private or unverified browser window.".into());
    }
    let displays = content.displays();
    let display = displays.iter().find(|d| d.frame().contains_rect(&window.frame()))
        .ok_or("Keep the whole selected window on one display.")?;
    f(window, display.display_id().0)
}

pub(super) fn routine_bundle(bundle:&str) -> Option<String> {
    (bundle.contains('.') && bundle.split('.').all(|part| !part.is_empty()
        && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))).then(|| bundle.to_owned())
}

pub(super) fn identity(target:&Target) -> Result<(u32,Option<String>),String> {
    objc::ar_pool(|| select(target, |window, id| {
        let owner = window.owning_app().ok_or("Selected window lost its owner [owner-read].")?;
        Ok((id,routine_bundle(&owner.bundle_id().to_string())))
    }))
}

pub async fn capture(target:&Target, control:Arc<Control>) -> Result<Frame,String> {
    if target != &control.target { return Err("Capture target mismatch.".into()); }
    let job = tokio::task::spawn_blocking(move || objc::ar_pool(|| {
        let frame = select(&control.target, |window, display| {
            let filter = sc::ContentFilter::with_desktop_independent_window(window);
            let mut cfg = sc::StreamCfg::new();
            let size = window.frame().size;
            let scale = (1280.0 / size.width.max(size.height)).min(1.0);
            cfg.set_width((size.width * scale).round().max(1.) as usize);
            cfg.set_height((size.height * scale).round().max(1.) as usize);
            // All calls to select passed the macOS 14 availability check.
            #[allow(unused_unsafe)]
            unsafe { cfg.set_ignore_shadows_single_window(true) };
            if display != control.display { return Err("Window moved before capture.".into()); }
            let image = control.commit("capture", || {
                #[allow(unused_unsafe)]
                futures::executor::block_on(unsafe { sc::ScreenshotManager::capture_image(&filter, &cfg) })
                    .map_err(|_| "Unable to capture the selected window.".into())
            })?;
            let mut bytes = cf::DataMut::with_capacity(0);
            let mut dst = cg::ImageDst::with_data(&mut bytes, &cf::String::from_str("public.jpeg"), 1)
                .ok_or("JPEG encoder unavailable.")?;
            dst.add_image(&image, None);
            if !dst.finalize() || bytes.as_slice().len() > 4_000_000 { return Err("Invalid screenshot size.".into()); }
            Ok(Frame { jpeg:bytes.as_slice().to_vec(), width:image.width() as u32, height:image.height() as u32 })
        })?;
        control.check()?;
        Ok(frame)
    }));
    tokio::time::timeout(Duration::from_secs(8), job).await
        .map_err(|_| "Window capture timed out.")?.map_err(|_| "Window capture failed.")?
}

#[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
pub(super) fn fixture(pid:i32, window_id:u32) -> Result<Target,String> {
    objc::ar_pool(|| {
        let content = content()?;
        let windows = content.windows();
        let window = windows.iter().find(|w| w.id() == window_id
            && w.owning_app().is_some_and(|app| app.process_id() == pid)).ok_or("Fixture PID or window absent.")?;
        describe(window).filter(|w| w.title == "Assist isolated fixture").ok_or("Fixture title or eligibility changed.".into())
    })
}
