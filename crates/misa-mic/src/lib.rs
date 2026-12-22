//! Which other apps are using the microphone right now.
//!
//! Core Audio keeps one process object per app that uses audio, with a flag
//! that is true while the app reads from an input device. An app counts as
//! "another app" unless it is this process or one of Misa's own apps (bundle
//! id `dev.misa.app` or `dev.misa.app.<anything>`), so Misa's own recording
//! never counts.

/// One app as Core Audio reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioProcess {
    pub pid: i32,
    pub bundle_id: Option<String>,
    pub running_input: bool,
}

/// Bundle id of Misa's menu bar app; the timeline window adds `.timeline`.
const MISA_BUNDLE_ID: &str = "dev.misa.app";

fn is_misa(bundle_id: &str) -> bool {
    bundle_id == MISA_BUNDLE_ID
        || bundle_id.strip_prefix(MISA_BUNDLE_ID).is_some_and(|rest| rest.starts_with('.'))
}

/// The process ids in `processes` reading the microphone that are neither
/// `own_pid` nor one of Misa's apps, in the order given.
pub fn mic_takers(processes: &[AudioProcess], own_pid: i32) -> Vec<i32> {
    processes
        .iter()
        .filter(|p| p.running_input && p.pid != own_pid)
        .filter(|p| !p.bundle_id.as_deref().is_some_and(is_misa))
        .map(|p| p.pid)
        .collect()
}

/// Every app Core Audio knows about. Fails where Core Audio has no process
/// objects (before macOS 14) or the list can't be read.
#[cfg(target_os = "macos")]
pub fn audio_processes() -> Result<Vec<AudioProcess>, String> {
    use cidre::core_audio as ca;
    let list = ca::Process::list().map_err(|e| format!("listing audio processes: {e:?}"))?;
    Ok(list
        .iter()
        .filter_map(|process| {
            let pid = process.pid().ok()?;
            let running_input = process.is_running_input().unwrap_or(false);
            let bundle_id = process.bundle_id().ok().map(|id| id.to_string());
            Some(AudioProcess { pid, bundle_id, running_input })
        })
        .collect())
}

#[cfg(not(target_os = "macos"))]
pub fn audio_processes() -> Result<Vec<AudioProcess>, String> {
    Err("audio process objects exist only on macOS".into())
}

/// Process ids of other apps reading the microphone right now.
pub fn other_apps_on_microphone() -> Result<Vec<i32>, String> {
    Ok(mic_takers(&audio_processes()?, std::process::id() as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: i32, bundle_id: Option<&str>, running_input: bool) -> AudioProcess {
        AudioProcess { pid, bundle_id: bundle_id.map(str::to_string), running_input }
    }

    #[test]
    fn only_other_apps_reading_the_microphone_count() {
        let processes = [
            process(10, Some("us.zoom.xos"), true),
            process(11, Some("com.apple.Music"), false),
            process(12, Some("dev.misa.app"), true),
            process(13, Some("dev.misa.app.timeline"), true),
            process(14, None, true),
            process(99, Some("anything"), true),
            process(15, Some("dev.misa.application"), true),
        ];
        assert_eq!(mic_takers(&processes, 99), vec![10, 14, 15]);
    }

    #[test]
    fn nobody_on_the_microphone_gives_an_empty_list() {
        assert!(mic_takers(&[], 1).is_empty());
        assert!(mic_takers(&[process(2, Some("us.zoom.xos"), false)], 1).is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn this_mac_lists_its_audio_processes() {
        let processes = audio_processes().expect("Core Audio process list");
        assert!(processes.iter().all(|p| p.pid > 0), "{processes:?}");
    }
}
