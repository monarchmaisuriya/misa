# Local dictation on an Apple M5 Pro

**Try Parakeet Unified first for English with live previews.** For short English recordings where only the final text matters, Cohere Transcribe 2 Nano was the quickest helper with no word errors in this small sample. For supported European languages, try Parakeet TDT v3. Keep Whisper for translation or languages outside the chosen model's coverage. Confidence is moderate for the tested workflow and low for predicting real-world accuracy.

## Local comparison

The first column of numbers is the number of word insertions, deletions or substitutions in 60 reference words. The second measures elapsed time to process a complete clip, including launching and closing a fresh helper. The last measures the time from the final audio chunk to helper exit in a separate paced test.

| Engine | Word errors per pass | Median whole clip | Helper exit after audio |
| --- | ---: | ---: | ---: |
| Canary Flash | 1 | 243 ms | 125 ms |
| Apple Speech | 2 | 309 ms | Not measured |
| Cohere Transcribe 2 Nano | 0 | 387 ms | 74 ms |
| Apple Dictation | 3 | 393 ms | Not measured |
| Parakeet TDT v2 | 0 | 457 ms | 127 ms |
| Parakeet TDT v3 | 0 | 488 ms | 126 ms |
| Parakeet Unified | 0 | 550 ms | 73 ms |
| Nemotron Streaming | 2 | 573 ms | 75 ms |
| Whisper Large v3 Turbo quantized | 0 | Separate test | Not measured |

Whisper ran through the local Rust library in a debug test program. Its warm median was 1,028 ms across eight decodes. It used a shared model and ran during compilation. The helper numbers came from optimized executables. These differences preclude a fair speed ratio against the installed Whisper engine.

## What the numbers mean

- The paced English test fed one 4.07-second recording in 50 ms chunks. Only Nemotron and Unified showed text before the end, after 1.14 and 2.15 seconds respectively. All six returned the correct sentence. Final text appeared 31 to 68 ms after the last chunk. Helper exit excludes microphone startup, formatting, clipboard and paste. Small timing differences are inconclusive.
- NVIDIA describes [TDT v2](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2) as English and [TDT v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) as covering 25 European languages. The local v3 model also returned one synthetic German sentence exactly. Hindi is outside v3's supported list. Misa’s Nemotron option accepts hi-IN. No Hindi accuracy test was run.
- [Parakeet Unified](https://huggingface.co/nvidia/parakeet-unified-en-0.6b) is the English streaming choice. Misa runs TDT v2 and v3 in segments. [Canary Flash](https://huggingface.co/nvidia/canary-180m-flash) is a smaller alternative. [Qwen3-ASR](https://huggingface.co/Qwen/Qwen3-ASR-0.6B) merits a future multilingual comparison. It was not measured or added. Published benchmark scores on other hardware and datasets cannot rank these builds on this Mac.

## Method and limits

Four macOS synthetic English voices (Samantha, Daniel, Rishi and Karen) spoke one sentence each at 175 words per minute. Convert to 16 kHz mono float audio. Repeat the four recordings twice, reversing helper order for the second pass. Each clip lasts 4.07 to 5.45 seconds. Ignore punctuation and case and compare lowercased alphanumeric words using edit distance. All engines had the same word error count on both passes. The machine was also building software. The Apple engines used the on-device en-US language assets.

1. Could you move the planning meeting to Thursday and send everyone the revised agenda?
2. Before we merge the pull request please check the database migration and update the release notes.
3. I will share the recording with the team after lunch and follow up tomorrow morning.
4. The microphone stopped working when I switched from my headphones to the built in speakers.

These are synthetic voices with clean audio. The test did not measure natural speech, background noise, names, technical vocabulary, code switching or real microphone accuracy. For a stronger decision, use the same representative recordings with every engine and compare word corrections, punctuation, and median and worst-case time until text appears.

## Repeat the helper checks

On macOS use each specified voice at 175 words per minute with the matching sentence above. For example, in a fresh test folder run the following for Unified. Replace the model argument with parakeet-v2, parakeet-v3, canary, cohere or nemotron for the other local models. Apple engines use the misa-speech executable with speech or dictation. Verify the chosen model or language is installed first.

```sh
say -v Samantha -r 175 -o sample.aiff "Could you move the planning meeting to Thursday and send everyone the revised agenda?"
ffmpeg -loglevel error -i sample.aiff -ar 16000 -ac 1 -f f32le sample.raw
time "$HOME/Applications/Misa.app/Contents/MacOS/misa-model" parakeet en-US stream 16000 <sample.raw
```

For the paced run, launch the helper and read its output concurrently. Feed 3,200 bytes every 50 ms using a monotonic clock. Send the final short block at the clip's exact duration. Close input, then measure time until the process exits. Count only nonempty partials emitted before the last block. Use the final response for scoring.

Local evidence for this run is in /private/tmp/misa-voice-0710/english-bench.log, /private/tmp/misa-voice-0710/paced-bench.log, /private/tmp/misa-voice-0710/apple, /private/tmp/misa-voice-0710/whisper and /private/tmp/misa-voice-0710/german. The release pins the downloaded model revisions and checksums in [the speech helper](https://github.com/monarchmaisuriya/misa/blob/v0.7.10/app/model-runner/src/main.rs).
