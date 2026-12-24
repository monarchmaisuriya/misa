# RCA: junk lines in call transcripts

## Symptom

Call transcripts held lines that nobody said, such as "foreign", "you", "Yeah." and runs like "IIIIIIIII". In calls that mixed Hindi and English, short Hindi pieces also came out as wrong English words.

## Root cause

`process_audio_input` in `crates/misa-audio/src/transcription/stt.rs` sent each speaker piece to Whisper on its own. Speaker pieces are often 1 to 2 seconds long, and are volume-boosted before transcription. With that little audio, Whisper has no context, so it guesses the language wrongly and writes a filler word for noise.

Whisper's own guards did not catch this:

- Its no-speech score was 0.000 on every segment in the probes, pure noise included.
- Its repetition check only runs on outputs longer than 32 tokens, so a short "IIIIIIIII" passes.

## Evidence

All probes used the real model (large-v3-turbo-q8) on synthetic speech and noise, run through the real `process_audio_input`.

| Case | Before | After |
| --- | --- | --- |
| 1.4 s tail piece of a Hindi clip, English only | " you" | text joined into the piece it belongs to, no lone word |
| Same tail, English plus Hindi | correct Devanagari | correct Devanagari, joined into the main piece |
| 0.3 s noise burst sent to Whisper alone | " Yeah." | no line |
| Mixed Hindi and English call, English plus Hindi | correct | correct |

## Fix (owning layer: misa-audio speech-to-text)

1. One Whisper pass per audio chunk over all its speech pieces, joined with a 0.2 s pause between them, so every piece has the context around it.
2. The text is mapped back to the speaker pieces by Whisper's segment times: each segment goes to the piece it overlaps most.
3. The language may change only at a piece edge, or at a pause inside a piece, so a short Hindi piece is not merged into an English run.
4. A segment that is a decoding loop (one character six or more times, or one word five or more times in a row) is dropped.

## Why it cannot recur

Pieces no longer reach Whisper alone, so the short-context cause is gone. The loop filter catches the one junk shape that can still come out of a full-context pass.

## Limits

- A chunk that holds only a very short sound still goes to Whisper with little context. With English only, short Hindi clips still come out as English-sounding words, because English-only forces English.
- When one Whisper segment spans two pieces, the shorter piece shows no text of its own. The words appear with the longer piece.
- The real-world "foreign" line was not reproduced with synthetic speech. It belongs to the same short-context class.

## Tests

- `batch::tests`: loop detection, normal speech kept, joined text spacing.
- `stt::tests`: pieces joined with a pause, ranges tile the joined audio, segment-to-piece mapping, nearest piece for an outside segment, empty piece.
