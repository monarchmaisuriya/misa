//! Plays the sound of a call.

use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_avf_audio::AVAudioPlayer;
use objc2_foundation::NSData;
use std::path::PathBuf;
use std::time::Duration;

/// The player raises the speed up to this without distorting speech badly.
const FASTEST: f32 = 2.0;

/// True when an app other than Misa reads the microphone, as in a call.
pub fn microphone_in_use() -> Result<bool, String> {
    misa_mic::other_apps_on_microphone().map(|apps| !apps.is_empty())
}

pub trait Sound {
    /// Plays `files` at the same time, from the start. False when none can play.
    fn play(&mut self, files: &[PathBuf], speed: f32) -> bool;
    fn set_speed(&mut self, speed: f32);
    fn pause(&mut self);
    fn resume(&mut self);
    /// How far it is. `None` when nothing plays, or it has ended.
    fn position(&self) -> Option<Duration>;
    fn stop(&mut self);
}

#[derive(Default)]
pub struct Speakers {
    players: Vec<Retained<AVAudioPlayer>>,
    paused: bool,
}

impl Sound for Speakers {
    fn play(&mut self, files: &[PathBuf], speed: f32) -> bool {
        self.stop();
        for file in files {
            let bytes = match misa_db::sealed::read_data_file(file) {
                Ok(bytes) => NSData::with_bytes(&bytes),
                Err(error) => {
                    eprintln!("could not read a call's sound: {error}");
                    continue;
                }
            };
            // SAFETY: a new player, used only on this thread.
            match unsafe { AVAudioPlayer::initWithData_error(AVAudioPlayer::alloc(), &bytes) } {
                Ok(player) => {
                    unsafe { player.setEnableRate(true) };
                    self.players.push(player);
                }
                Err(error) => eprintln!("could not open a call's sound: {error}"),
            }
        }
        self.set_speed(speed);
        self.players.retain(|player| unsafe { player.play() });
        !self.players.is_empty()
    }

    fn set_speed(&mut self, speed: f32) {
        for player in &self.players {
            unsafe { player.setRate(speed.min(FASTEST)) };
        }
    }

    fn pause(&mut self) {
        // A part that already ended must not start again on resume.
        self.players.retain(|player| unsafe { player.isPlaying() });
        for player in &self.players {
            unsafe { player.pause() };
        }
        self.paused = true;
    }

    fn resume(&mut self) {
        for player in &self.players {
            unsafe { player.play() };
        }
        self.paused = false;
    }

    fn position(&self) -> Option<Duration> {
        let playing = self.players.iter().filter(|player| self.paused || unsafe { player.isPlaying() });
        playing
            .map(|player| Duration::from_secs_f64(unsafe { player.currentTime() }.max(0.0)))
            .max()
    }

    fn stop(&mut self) {
        for player in self.players.drain(..) {
            unsafe { player.stop() };
        }
        self.paused = false;
    }
}
