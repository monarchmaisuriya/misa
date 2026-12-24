//! Reads chat answers aloud with the Mac's own voice.

use objc2::rc::Retained;
use objc2_avf_audio::{AVSpeechBoundary, AVSpeechSynthesizer, AVSpeechUtterance};
use objc2_foundation::NSString;

pub trait Speaker {
    /// Stops anything still being read, then reads `text`.
    fn say(&mut self, text: &str);
    fn stop(&mut self);
}

/// The system voice. Made on the first answer, so a window that never
/// reads aloud never starts speech.
#[derive(Default)]
pub struct MacVoice {
    synthesizer: Option<Retained<AVSpeechSynthesizer>>,
}

impl Speaker for MacVoice {
    fn say(&mut self, text: &str) {
        self.stop();
        if text.trim().is_empty() {
            return;
        }
        let synthesizer = self.synthesizer.get_or_insert_with(|| unsafe { AVSpeechSynthesizer::new() });
        unsafe {
            let utterance = AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(text));
            synthesizer.speakUtterance(&utterance);
        }
    }

    fn stop(&mut self) {
        if let Some(synthesizer) = &self.synthesizer {
            unsafe { synthesizer.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate) };
        }
    }
}
