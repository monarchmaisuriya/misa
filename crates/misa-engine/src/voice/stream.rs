//! One subprocess per utterance. Only the recorder can publish the final text.
use anyhow::{anyhow, bail, ensure, Context, Result};
use misa_config::dictation::DictationPreferences;
use std::{path::Path, process::{Child, Command, Stdio}, sync::mpsc, thread, time::{Duration, Instant}};
use std::io::{BufRead, BufReader, Read, Write};

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Output { Partial(String), Final(String) }

pub(super) struct Stream {
    child: Child,
    input: Option<mpsc::SyncSender<Vec<f32>>>,
    output: mpsc::Receiver<Result<Output>>,
    sent: usize,
}

impl Stream {
    pub(super) fn start(prefs: &DictationPreferences, rate: u32) -> Result<Self> {
        let path = std::env::current_exe()?.with_file_name(if prefs.engine.uses_model_runner() {
            "misa-model"
        } else { "misa-speech" });
        Self::open(&path, prefs, rate)
    }

    fn open(path: &Path, prefs: &DictationPreferences, rate: u32) -> Result<Self> {
        let engine = prefs.engine.helper_arg().context("Choose a streaming engine.")?;
        let child = Command::new(path).args([engine, &prefs.locale, "stream", &rate.to_string()])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().context("Cannot start the speech engine. Use the installed Misa app.")?;
        let (tx, rx) = mpsc::sync_channel::<Vec<f32>>(100);
        let (results, output) = mpsc::channel();
        let mut stream = Self { child, input: Some(tx), output, sent: 0 };
        let mut input = stream.child.stdin.take().context("Missing speech input")?;
        let out = stream.child.stdout.take().context("Missing speech output")?;
        let errors = results.clone();
        thread::Builder::new().name("speech-input".into()).spawn(move || {
            for samples in rx {
                for block in samples.chunks(16000) {
                    let bytes: Vec<_> = block.iter().flat_map(|v| v.to_le_bytes()).collect();
                    if let Err(e) = input.write_all(&bytes) {
                        let _ = errors.send(Err(e.into()));
                        return;
                    }
                }
            }
        })?;
        thread::Builder::new().name("speech-output".into()).spawn(move || {
            for line in BufReader::new(out).lines() {
                let result = line.map_err(anyhow::Error::from).and_then(|s| Ok(serde_json::from_str(&s)?));
                if results.send(result).is_err() { break; }
            }
        })?;
        Ok(stream)
    }

    pub(super) fn drain(&mut self, all: &mut Vec<f32>, count: usize) -> Result<()> {
        ensure!(count <= self.sent && count <= all.len(), "Cannot remove unsubmitted audio.");
        all.drain(..count);
        self.sent -= count;
        Ok(())
    }
    pub(super) fn push(&mut self, all: &[f32]) -> Result<()> {
        let tail = all.get(self.sent..).context("The microphone buffer changed.")?;
        if !tail.is_empty() {
            self.input.as_ref().context("Speech input already closed.")?.try_send(tail.to_vec())
                .map_err(|_| anyhow!("Speech stopped accepting audio. Check the installed language."))?;
            self.sent = all.len();
        }
        Ok(())
    }

    fn check_exit(&mut self) -> Result<bool> {
        let Some(status) = self.child.try_wait()? else { return Ok(false) };
        if !status.success() {
            let mut message = String::new();
            if let Some(err) = self.child.stderr.take() { err.take(2048).read_to_string(&mut message)?; }
            bail!("Speech recognition stopped ({status}). {}", message.trim());
        }
        Ok(true)
    }

    pub(super) fn partial(&mut self) -> Result<Option<String>> {

        let mut latest = None;
        for item in self.output.try_iter() {
            match item? {
                Output::Partial(s) => latest = Some(s),
                Output::Final(_) => bail!("Speech finished before release."),
            }
        }
        if latest.is_none() {
            ensure!(!self.check_exit()?, "Speech stopped before the recording ended.");
        }
        Ok(latest)
    }

    pub(super) fn finish(mut self, active: impl Fn() -> bool, timeout: Duration, recovery: &mut String) -> Result<String> {
        self.input.take();
        let start = Instant::now();
        let mut text = None;
        let mut failure = None;
        loop {
            ensure!(active(), "Dictation cancelled.");
            ensure!(start.elapsed() < timeout, "Speech recognition timed out. Check the selected language.");
            match self.output.recv_timeout(Duration::from_millis(25)) {
                Ok(Err(e)) => { failure.get_or_insert(e); }
                Ok(Ok(item)) => match item {
                    Output::Final(s) => ensure!(text.replace(s).is_none(), "Duplicate speech result."),
                    Output::Partial(words) => {
                        ensure!(text.is_none(), "Unexpected speech after final result.");
                        if !words.trim().is_empty() { *recovery = words; }
                    }
                },
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if self.check_exit()? {
                        if let Some(error) = failure { return Err(error); }
                        let words = text.context("Speech recognition returned no final result.")?;
                        ensure!(!words.trim().is_empty() || recovery.is_empty(), "Speech ended without confirming the transcript.");
                        return Ok(words);
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use misa_config::dictation::Engine;

    #[test]
    fn a_helper_failure_after_release_preserves_late_words() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("interrupted");
        std::fs::write(&path, "#!/bin/sh\ncat >/dev/null\necho '{\"partial\":\"completed\"}'\nexit 1\n")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
        let prefs = DictationPreferences { engine: Engine::Speech, ..Default::default() };
        let mut session = Stream::open(&path, &prefs, 16000)?;
        session.push(&[0.1])?;
        let mut recovery = String::new();
        assert!(session.finish(|| true, Duration::from_secs(3), &mut recovery).is_err());
        assert_eq!(recovery, "completed");
        Ok(())
    }

    #[test]
    fn cancellation_reaps_the_helper_and_a_shrinking_buffer_is_rejected() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("synthetic");
        std::fs::write(&path, "#!/bin/sh\nexec /bin/sleep 30\n")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
        let prefs = DictationPreferences { engine: Engine::Speech, ..Default::default() };
        let mut session = Stream::open(&path, &prefs, 16000)?;
        session.push(&[1., 2.])?;
        session.push(&[1., 2., 3.])?;
        assert_eq!(session.sent, 3);
        assert!(session.push(&[1.]).is_err());
        let mut input = vec![1., 2., 3., 4.];
        assert!(session.drain(&mut input, 4).is_err());
        session.drain(&mut input, 2)?;
        session.push(&input)?;
        assert_eq!(session.sent, 2);
        let pid = session.child.id();
        assert!(session.finish(|| false, Duration::from_secs(1), &mut String::new()).unwrap_err().to_string().contains("cancelled"));
        assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
        Ok(())
    }

    #[test]
    #[ignore = "requires signed helper and installed en-US assets"]
    fn recognizes_incremental_audio() -> Result<()> {
        let path = std::env::var("MISA_SPEECH_HELPER")?;
        let raw = std::fs::read(std::env::var("MISA_TEST_SPEECH")?)?;
        let samples: Vec<_> = raw.chunks_exact(4).map(|s| f32::from_le_bytes(s.try_into().unwrap())).collect();
        for engine in [Engine::Speech, Engine::Dictation] {
            let prefs = DictationPreferences { engine, ..Default::default() };
            let mut stream = Stream::open(Path::new(&path), &prefs, 16000)?;
            let mut live = false;
            for end in (1600..samples.len()).step_by(1600) {
                stream.push(&samples[..end])?;
                thread::sleep(Duration::from_millis(100));
                live |= stream.partial()?.is_some_and(|s| !s.trim().is_empty());
            }
            stream.push(&samples)?;
            let text = stream.finish(|| true, Duration::from_secs(15), &mut String::new())?;
            assert!(live && text.to_lowercase().contains("report"), "{engine:?}: live={live}, {text}");
        }
        Ok(())
    }
}
