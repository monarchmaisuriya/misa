//! Device choices apply only to shortcut dictation. Never switch the system default.
use anyhow::{bail, ensure, Context, Result};
use cidre::core_audio as ca;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use misa_config::{dictation::DictationPreferences, routing::Routing};
use crate::writing::overlay::failure;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};

pub(crate) fn apply_closed_lid_input(prefs: &mut DictationPreferences) -> Result<()> {
    if prefs.routing.closed_lid_input.is_none() { return Ok(()); }
    let output = std::process::Command::new("/usr/sbin/ioreg")
        .args(["-r", "-k", "AppleClamshellState", "-d", "1"]).output()
        .context("Cannot read lid position. Disable the closed-lid microphone.")?;
    ensure!(output.status.success(), "Cannot read lid position. Disable the closed-lid microphone.");
    select_input(prefs, &String::from_utf8_lossy(&output.stdout))
}

fn select_input(prefs: &mut DictationPreferences, data: &str) -> Result<()> {
    let state = data.lines().find_map(|line| line.split_once("\"AppleClamshellState\" = "));
    match state.map(|(_, value)| value.trim()) {
        Some("Yes") => {
            prefs.microphone = prefs.routing.closed_lid_input.clone();
            prefs.channel = None;
        }
        Some("No") => {}
        _ => bail!("No lid sensor found. Disable the closed-lid microphone."),
    }
    Ok(())
}

trait Output {
    fn muted(&self) -> Result<bool>;
    fn set_muted(&self, muted: bool) -> Result<()>;
}

const MUTE: ca::PropAddr = ca::PropSelector::DEVICE_MUTE.output_addr();

impl Output for ca::Device {
    fn muted(&self) -> Result<bool> {
        self.bool_prop(&MUTE).map_err(|e| anyhow::anyhow!("Cannot check output mute ({e:?}). Disable mute during dictation."))
    }

    fn set_muted(&self, muted: bool) -> Result<()> {
        self.set_prop(&MUTE, &u32::from(muted)).map_err(|e| {
            if muted { anyhow::anyhow!("Cannot mute this output ({e:?}). Disable mute during dictation.") }
            else { anyhow::anyhow!("Cannot restore sound ({e:?}). Check your output in System Settings.") }
        })
    }
}

// Keep the original device even if the default changes during recording.
struct Muted<T: Output>(Option<T>);

impl<T: Output> Muted<T> {
    fn acquire(output: T) -> Result<Self> {
        if output.muted()? { return Ok(Self(None)); }
        output.set_muted(true)?;
        Ok(Self(Some(output)))
    }

    fn restore(&mut self) -> Result<()> {
        if let Some(device) = self.0.take() {
            device.set_muted(false)?;
        }
        Ok(())
    }
}

impl<T: Output> Drop for Muted<T> {
    fn drop(&mut self) {
        if let Err(e) = self.restore() { failure(e.to_string()); }
    }
}

// The recorder may quit while a shortcut is held. A separate process owns the
// output, so pipe closure restores it even if the recorder cannot run Drop.
pub const MUTE_ARG: &str = "--hold-dictation-mute";

pub fn hold_mute() -> Result<()> {
    let mut input = std::io::stdin().lock();
    let mut request = [0];
    input.read_exact(&mut request)?;
    ensure!(request == *b"M", "Expected a dictation mute request.");
    let device = ca::System::default_output_device()
        .map_err(|e| anyhow::anyhow!("Cannot find the output to mute ({e:?})."))?;
    hold_until_closed(device, input, std::io::stdout().lock())
}

fn hold_until_closed(device: impl Output, mut input: impl Read, mut ready: impl Write) -> Result<()> {
    let mut muted = Muted::acquire(device)?;
    ready.write_all(b"M")?;
    ready.flush()?;
    input.read(&mut [0])?;
    muted.restore()
}

pub(crate) struct Guard {
    child: Option<Child>,
    feedback: Option<Routing>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Err(e) = self.release() { failure(e.to_string()); }
    }
}

pub(crate) fn begin(routing: &Routing, sounds: bool) -> Result<Guard> {
    let feedback = (sounds && routing.volume > 0).then(|| routing.clone());
    if let Some(settings) = &feedback {
        // Complete the start cue before muting the very same device.
        if routing.mute { cue(settings, 740.0)?; }
        else { cue_async(settings.clone(), 740.0)?; }
    }
    let mut guard = Guard { child: None, feedback };
    if routing.mute {
        use std::os::unix::process::CommandExt;
        let child = Command::new(std::env::current_exe()?).arg(MUTE_ARG)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .process_group(0).spawn().context("Cannot start the output mute helper.")?;
        let child = guard.child.insert(child);
        child.stdin.as_mut().context("Missing mute request pipe.")?.write_all(b"M")?;
        let mut ready = [0];
        if child.stdout.as_mut().context("Missing mute response pipe.")?.read(&mut ready)? != 1 || ready != *b"M" {
            guard.release()?;
            bail!("The output mute helper did not start.");
        }
    }
    Ok(guard)
}

impl Guard {
    fn release(&mut self) -> Result<()> {
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            let result = child.wait_with_output().context("Check sound output in System Settings.")?;
            ensure!(result.status.success(), "Dictation mute failed. Check sound output in System Settings. {}",
                String::from_utf8_lossy(&result.stderr).trim());
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<()> {
        self.release()?;
        if let Some(settings) = self.feedback.take() { cue_async(settings, 520.0)?; }
        Ok(())
    }
}

fn cue_async(settings: Routing, hz: f32) -> Result<()> {
    std::thread::Builder::new().name("misa-sound".into()).spawn(move || {
        if let Err(e) = cue(&settings, hz) { failure(format!("Recording sound failed: {e}")); }
    }).context("Cannot start the recording sound.")?;
    Ok(())
}

fn cue(settings: &Routing, hz: f32) -> Result<()> {
    let host = cpal::default_host();
    let output = match &settings.output {
        None => host.default_output_device().context("No sound output is connected.")?,
        Some(name) => {
            let mut matches = host.output_devices()?.filter(|d| d.name().ok().as_ref() == Some(name));
            let output = matches.next().context("Recording sound output disconnected. Choose another output.")?;
            ensure!(matches.next().is_none(), "Multiple sound outputs share this name. Choose the default output.");
            output
        }
    };
    let config = output.default_output_config()?.config();
    let channels = usize::from(config.channels);
    let rate = config.sample_rate.0;
    ensure!(channels > 0 && rate > 0, "The selected sound output has no playable format.");
    let samples = tone(rate, hz, settings.volume);
    let mut offset = 0;
    let (done, wait) = std::sync::mpsc::sync_channel(1);
    let errors = done.clone();
    let stream = output.build_output_stream(&config, move |data: &mut [f32], _| {
        if offset >= samples.len() {
            data.fill(0.0);
            let _ = done.try_send(Ok(()));
            return;
        }
        for frame in data.chunks_mut(channels) {
            frame.fill(samples.get(offset).copied().unwrap_or_default());
            offset += 1;
        }
    }, move |e| { let _ = errors.try_send(Err(e)); }, None)?;
    stream.play()?;
    wait.recv_timeout(std::time::Duration::from_secs(2)).context("Sound output stopped responding.")??;
    Ok(())
}

fn tone(rate: u32, hz: f32, volume: u8) -> Vec<f32> {
    let length = rate / 16;
    (0..length).map(|i| {
        let t = i as f32 / rate as f32;
        let envelope = (std::f32::consts::PI * i as f32 / length as f32).sin();
        (std::f32::consts::TAU * hz * t).sin() * envelope * f32::from(volume) * 0.002
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    struct Device<'a>(&'a Cell<bool>);

    impl Output for Device<'_> {
        fn muted(&self) -> Result<bool> { Ok(self.0.get()) }
        fn set_muted(&self, value: bool) -> Result<()> { self.0.set(value); Ok(()) }
    }

    #[test]
    fn recorder_exit_closes_the_pipe_and_restores_sound() {
        let output = Cell::new(false);
        let mut reply = vec![];
        hold_until_closed(Device(&output), std::io::empty(), &mut reply).unwrap();
        assert_eq!(reply, b"M");
        assert!(!output.get());
    }

    #[test]
    fn recorder_exit_before_acknowledgement_also_restores_sound() {
        let output = Cell::new(false);
        assert!(hold_until_closed(Device(&output), std::io::empty(), &mut [][..]).is_err());
        assert!(!output.get());
    }

    #[test]
    fn cancel_unmutes_only_the_device_that_was_audible() {
        let audible = Cell::new(false);
        let muted = Cell::new(true);
        let session = Muted::acquire(Device(&audible)).unwrap();
        assert!(audible.get());
        drop(session);
        assert!(!audible.get());
        drop(Muted::acquire(Device(&muted)).unwrap());
        assert!(muted.get());
    }

    #[test]
    fn finish_relinquishes_control_before_the_user_mutes_again() {
        let output = Cell::new(false);
        let mut session = Muted::acquire(Device(&output)).unwrap();
        session.restore().unwrap();
        assert!(!output.get());
        output.set(true);
        drop(session);
        assert!(output.get());
    }

    #[test]
    fn closed_lid_uses_alternate_input_without_the_original_channel() {
        let mut prefs = DictationPreferences::default();
        prefs.routing.closed_lid_input = Some("Desk mic".into());
        prefs.channel = Some(3);
        assert!(select_input(&mut prefs, "").is_err());
        select_input(&mut prefs, "  \"AppleClamshellState\" = No").unwrap();
        assert_eq!(prefs.channel, Some(3));
        select_input(&mut prefs, "  \"AppleClamshellState\" = Yes").unwrap();
        assert_eq!(prefs.microphone.as_deref(), Some("Desk mic"));
        assert_eq!(prefs.channel, None);
    }

    #[test]
    fn feedback_scales_without_changing_system_volume() {
        let half = tone(48000, 740.0, 50);
        assert_eq!(half.len(), 3000);
        assert!(half.iter().any(|v| v.abs() > 0.09));
        assert!(half.iter().all(|v| v.abs() <= 0.101));
        assert_eq!(tone(48000, 740.0, 0), vec![0.0; 3000]);
    }
}

// A headset may still be playing another device's audio. Request its playback
// route for the active dictation only, without changing the system default.
pub(crate) fn hold_headset(input_name: &str) -> Result<Option<cpal::Stream>> {
    let devices = ca::System::devices().map_err(|e| anyhow::anyhow!("Cannot inspect Bluetooth audio ({e:?})."))?;
    let bluetooth = |device: &ca::Device| matches!(device.transport_type(),
        Ok(ca::DeviceTransportType::BLUETOOTH | ca::DeviceTransportType::BLUETOOTH_LE));
    let mut inputs = devices.iter().filter(|d| bluetooth(d)
        && d.name().is_ok_and(|name| name.to_string() == input_name)
        && d.input_stream_cfg().is_ok_and(|config| config.number_buffers() > 0));
    let Some(input) = inputs.next() else { return Ok(None) };
    ensure!(inputs.next().is_none(), "Multiple Bluetooth microphones have this name. Rename one in System Settings.");
    let related = input.prop_vec::<ca::Device>(&ca::PropSelector::DEVICE_RELATED_DEVICES.global_addr());
    let uid = input.uid().ok().map(|s| s.to_string());
    let mut outputs = devices.iter().filter(|d| bluetooth(d)
        && d.output_stream_cfg().is_ok_and(|config| config.number_buffers() > 0)
        && (*d == input || related.as_ref().is_ok_and(|devices| devices.contains(d))
            || paired_uids(uid.as_deref(), d.uid().ok().map(|s| s.to_string()).as_deref())));
    let output = outputs.next().context("Reconnect the Bluetooth headset or turn off AirPods mode.")?;
    ensure!(outputs.next().is_none(), "Cannot identify a single paired Bluetooth output. Turn off AirPods mode.");
    let name = output.name().map_err(|e| anyhow::anyhow!("Cannot identify the headset output ({e:?})."))?.to_string();
    let mut matching = cpal::default_host().output_devices()?.filter(|d| d.name().is_ok_and(|n| n == name));
    let speaker = matching.next().context("Bluetooth output disconnected. Reconnect the headset.")?;
    ensure!(matching.next().is_none(), "Multiple outputs have the headset name. Rename one in System Settings.");
    let config = speaker.default_output_config()?.config();
    let stream = speaker.build_output_stream(&config, |data: &mut [f32], _| data.fill(0.0),
        |e| failure(format!("Could not keep the headset connected: {e}")), None)?;
    stream.play()?;
    Ok(Some(stream))
}

fn paired_uids(input: Option<&str>, output: Option<&str>) -> bool {
    let Some(id) = input.and_then(|s| s.strip_suffix(":input")) else { return false };
    !id.is_empty() && output.and_then(|s| s.strip_suffix(":output")) == Some(id)
}

#[test]
fn headset_hold_requires_the_same_device_and_direction() {
    assert!(paired_uids(Some("abc:input"), Some("abc:output")));
    assert!(!paired_uids(Some("abc:input"), Some("abd:output")));
    assert!(!paired_uids(Some("abc:input"), Some("abc:input")));
    assert!(!paired_uids(Some(":input"), Some(":output")));
    assert!(!paired_uids(None, None));
}
