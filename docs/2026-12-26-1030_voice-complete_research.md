# Dictation reliability and model coverage

## Diagnosis
The 0.7.8 error “No speech detected” follows an empty transcription or cleanup. It happens before any editing or paste. The model had loaded successfully. No recording level was saved for that failure, so its exact cause is unknown. The input control was at 27 out of 100 when inspected. This does not measure speech.

A separate experiment reproduced a structural problem. With the same synthetic English phrase and cached Whisper model, scaling the loudest one-second block to 0.014 returned no words. At 0.016 all five passes recognized “weekly report”. Both signed Apple engines also recognized the quieter audio. The early return in crates/misa-audio/src/transcription/whisper/batch.rs checks a fixed 0.015 threshold before decoding. Removing the threshold everywhere would expose calls to false text on silent inputs. Separate the dictation policy from meeting transcription and use speech evidence for quiet recordings. Never infer the language, input device or words from a failed recording.

## Choices
The [reference catalog](https://github.com/cjpais/Handy/blob/v0.10.3/src-tauri/src/catalog/catalog.json) names model artifacts and digests. The [separate speech library](https://github.com/handy-computer/transcribe.cpp) has Rust bindings and native backends. Isolate it in a helper to keep the existing Whisper dependency separate and keep native application code independent. Importing a second app would split permissions and storage. The installed webrtc-vad 0.4.0 source specifies 10, 20 or 30 ms frames at a configured sample rate. Use 16 kHz for normalized dictation audio. A sample rate chosen for a different source would misclassify durations.

Keep microphone reuse opt-in because a warm device stays active. Keep the existing encrypted archive rather than adding a second transcript store. Do not store credentials in the archive. Scope custom provider access to its chosen destination. Verify local paths and synthetic replies without sending personal speech.

## Reproduce the quiet-speech check
Run from the workspace root on macOS with the Samantha voice, FFmpeg and quantized Whisper Large v3 Turbo available. Audio is synthetic mono little-endian float32 at 16 kHz. The loudest non-overlapping second has root mean square amplitude 0.014, below the previous 0.015 cutoff. The test requires “weekly report” on five decodes and during preview. Repeat at 0.016 as a positive control. This shows a failure mechanism, not the level of a particular microphone recording.

```sh
set -eu
work=$(mktemp -d)
say -v Samantha -o "$work/phrase.aiff" "Please remember to write the weekly report tomorrow morning."
ffmpeg -loglevel error -i "$work/phrase.aiff" -ac 1 -ar 16000 -f f32le "$work/audio"
python3 - "$work/audio" <<'PY'
from array import array
from pathlib import Path
import sys
p = Path(sys.argv[1])
samples = array('f', p.read_bytes())
blocks = [samples[i:i+16000] for i in range(0,len(samples),16000)]
level = max((sum(x*x for x in b)/len(b))**0.5 for b in blocks)
p.write_bytes(array('f', (x*0.014/level for x in samples)).tobytes())
PY
MISA_TEST_SPEECH="$work/audio" cargo test --locked -p misa-audio --lib dictation_from_cold -- --ignored --nocapture
```
