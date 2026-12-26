//! Speech worker. Keep the native inference backend out of the recorder process.
use anyhow::{bail, ensure, Context, Result};
use rubato::{FftFixedInOut, Resampler};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use transcribe_cpp::{Model, RunOptions, StreamOptions};

#[cfg(test)]
mod tests;

struct Weights {
    url: &'static str,
    sha: &'static str,
    size: u64,
    languages: &'static str,
}

fn weights(kind: &str) -> Result<Weights> {
    Ok(match kind {
        "parakeet" => Weights {
            url: "https://huggingface.co/handy-computer/parakeet-unified-en-0.6b-gguf/resolve/7e948f21b7bdbac698d3318db9d350f1096f3b6c/parakeet-unified-en-0.6b-Q8_0.gguf",
            sha: "4b50b6dd862bf6e346929aaf4f5eaacec003bfa3f56462d6c874b41ef2f38795",
            size: 731357568,
            languages: "en",
        },
        "parakeet-v2" => Weights {
            url: "https://huggingface.co/handy-computer/parakeet-tdt-0.6b-v2-gguf/resolve/58239cf6d0ecb0af921e7936c1e5e0a8dba91dbb/parakeet-tdt-0.6b-v2-Q8_0.gguf",
            sha: "f0d0e99cebb6d3b83f1f7069b82b5d3c2e39a54545b0da039cb4bafd9c4e5caa",
            size: 729574912,
            languages: "en",
        },
        "parakeet-v3" => Weights {
            url: "https://huggingface.co/handy-computer/parakeet-tdt-0.6b-v3-gguf/resolve/d8d8c32cb2017c57e5307767343e97870f8a7f53/parakeet-tdt-0.6b-v3-Q8_0.gguf",
            sha: "5859f77944efcd8eafa23a6350731960b2b55b2203df51f319665c807d802cc7",
            size: 739508576,
            languages: "bg hr cs da nl en et fi fr de el hu it lv lt mt pl pt ro sk sl es sv ru uk",
        },
        "nemotron" => Weights {
            url: "https://huggingface.co/handy-computer/nemotron-3.5-asr-streaming-0.6b-gguf/resolve/6d44e540bc31b0de1dbe174a3cea87f53a7f22fb/nemotron-3.5-asr-streaming-0.6b-Q8_0.gguf",
            sha: "b94545b313b3223fda7b2857a52681da813935c2127643d1e9ff0c23d988089c",
            size: 751094240,
            languages: "en-US en-GB es-US es-ES fr-FR fr-CA it-IT pt-BR pt-PT nl-NL de-DE tr-TR ru-RU ar-AR hi-IN ja-JP ko-KR vi-VN uk-UA pl-PL sv-SE cs-CZ nb-NO da-DK bg-BG fi-FI hr-HR sk-SK zh-CN hu-HU ro-RO et-EE",
        },
        "canary" => Weights {
            url: "https://huggingface.co/handy-computer/canary-180m-flash-gguf/resolve/46b86384d1db59108d6e060a0fc00924cb58499f/canary-180m-flash-Q8_0.gguf",
            sha: "f942ab746040b531a29ab78ca3afc8dc9564efd8e4c942b5541e53644be9c408",
            size: 218447648,
            languages: "en de es fr",
        },
        "cohere" => Weights {
            url: "https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf/resolve/e964315c3683c5c767418452ccce0819f455ac11/cohere-transcribe-2.0-nano-Q8_0.gguf",
            sha: "2afb16bce03e75f2c25aefc3dbc0eaba8734a98a6ddb3bba50147d6b6fcbcd89",
            size: 527797280,
            languages: "en fr de it es pt el nl pl zh ja ko vi ar",
        },
        _ => bail!("Unknown local speech model."),
    })
}

impl Weights {
    fn language(&self, tag: &str) -> Result<&'static str> {
        let base = tag.split('-').next().unwrap_or_default();
        self.languages.split_whitespace().find(|s| s.eq_ignore_ascii_case(tag) || s.eq_ignore_ascii_case(base))
            .with_context(|| format!("Select a supported spoken language: {}.", self.languages))
    }

    fn verified(&self, path: &Path) -> Result<bool> {
        if !path.try_exists()? { return Ok(false); }
        let meta = path.symlink_metadata()?;
        if !meta.is_file() || meta.len() != self.size { return Ok(false); }
        let mut hash = Sha256::new();
        let mut file = File::open(path)?;
        let mut chunk = vec![0; 256 * 1024];
        loop {
            let n = file.read(&mut chunk)?;
            if n == 0 { break; }
            hash.update(&chunk[..n]);
        }
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>() == self.sha)
    }

    fn install(&self, path: &Path) -> Result<()> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(path.parent().context("Missing model folder")?)?;
        let part = path.with_extension(format!("{}.part", std::process::id()));
        let mut file = OpenOptions::new().create_new(true).write(true).mode(0o600).open(&part)?;
        let result = (|| -> Result<()> {
            let mut child = Command::new("/usr/bin/curl")
                .args(["-q", "-fsL", "--proto", "=https", "--connect-timeout", "15", "--max-time", "900", self.url])
                .stdout(Stdio::piped()).stdin(Stdio::null()).spawn()?;
            let copied = io::copy(&mut child.stdout.take().context("Missing download stream")?.take(self.size + 1), &mut file);
            let status = child.wait()?;
            ensure!(copied? == self.size && status.success(), "Download incomplete. Check the connection and disk space.");
            file.sync_all()?;
            ensure!(self.verified(&part)?, "Speech model failed verification. Download again.");
            fs::rename(&part, path)?;
            Ok(())
        })();
        if result.is_err() { fs::remove_file(part).context("Cannot remove incomplete model")?; }
        result
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    ensure!((4..=5).contains(&args.len()), "Expected a model, language, action and optional sample rate.");
    let spec = weights(&args[1])?;
    let path = PathBuf::from(std::env::var_os("HOME").context("Missing home folder")?)
        .join("Library/Application Support/Misa/Models").join(format!("{}.gguf", spec.sha));
    match args[3].as_str() {
        "status" => {
            spec.language(&args[2])?;
            println!("{}", json!({"ready": spec.verified(&path)?}));
        }
        "install" => {
            if !spec.verified(&path)? { spec.install(&path)?; }
            println!("{}", json!({"ready": true}));
        }
        "stream" => {
            let language = spec.language(&args[2])?;
            let rate = args.get(4).map(|s| s.parse::<usize>()).transpose()?.unwrap_or(16000);
            ensure!((8000..=384000).contains(&rate), "Unsupported microphone sample rate.");
            ensure!(spec.verified(&path)?, "Download this speech model in dictation settings first.");
            transcribe_cpp::init_logging();
            let model = Model::load(&path).context("Cannot load the selected speech model")?;
            recognize(&model, language, rate)?;
        }
        _ => bail!("Unknown model action."),
    }
    Ok(())
}

fn emit(partial: bool, text: &str) -> Result<()> {
    let message = if partial { json!({"partial": text}) } else { json!({"final": text}) };
    let mut out = io::stdout().lock();
    writeln!(out, "{message}")?;
    out.flush()?;
    Ok(())
}

// Keep converter overlap between microphone callbacks. Remove its initial
// delay and drain the corresponding number of real samples at EOF.
fn read_audio(mut source: impl Read, rate: usize, mut push: impl FnMut(&[f32]) -> Result<()>) -> Result<()> {
    let mut fft = if rate == 16000 { None } else { Some(FftFixedInOut::<f32>::new(rate, 16000, rate / 20, 1)?) };
    let frames = fft.as_ref().map_or(800, |r| r.input_frames_next());
    let mut skip = fft.as_ref().map_or(0, |r| r.output_delay());
    let mut input = vec![0; frames * 4];
    let mut received = 0;
    let mut delivered = 0;
    loop {
        let mut n = 0;
        while n < input.len() {
            let bytes = source.read(&mut input[n..])?;
            if bytes == 0 { break; }
            n += bytes;
        }
        ensure!(n % 4 == 0, "Microphone input ended mid-sample.");
        received += n / 4;
        let expected = received * 16000 / rate;
        if n == 0 && delivered >= expected { break; }
        input[n..].fill(0);
        let samples: Vec<_> = input.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        ensure!(samples.iter().all(|s| s.is_finite()), "Invalid microphone sample.");
        let output = match &mut fft {
            Some(resampler) => resampler.process(&[samples], None)?.remove(0),
            None => samples,
        };
        let start = skip.min(output.len());
        skip -= start;
        let count = (expected - delivered).min(output.len() - start);
        if count > 0 { push(&output[start..start + count])?; }
        delivered += count;
    }
    Ok(())
}

fn append(text: &mut String, part: &str) {
    if part.trim().is_empty() { return; }
    if !text.is_empty() { text.push(' '); }
    text.push_str(part.trim());
}

fn recognize(model: &Model, language: &str, rate: usize) -> Result<()> {
    let mut session = model.session()?;
    let mut run = RunOptions::default();
    run.language = Some(language.into());
    let stdin = io::stdin();
    let mut text = String::new();
    let mut heard = false;
    if model.capabilities()?.supports_streaming {
        let mut stream = session.stream(&run, &StreamOptions::default())?;
        read_audio(stdin.lock(), rate, |audio| {
            heard |= audio.iter().any(|v| v.abs() > 0.0001);
            let update = stream.feed(audio)?;
            if heard && (update.committed_changed || update.tentative_changed) {
                emit(true, &stream.text().full)?;
            }
            Ok(())
        })?;
        if heard {
            ensure!(stream.finalize()?.is_final, "Streaming recognizer did not finish.");
            text = stream.text().full;
        }
    } else {
        // Segment batch-only engines at pauses; cap even uninterrupted speech.
        let mut segment = Vec::new();
        let mut silence = 0;
        read_audio(stdin.lock(), rate, |audio| {
            let quiet = audio.iter().all(|v| v.abs() < 0.003);
            silence = if quiet { silence + audio.len() } else { 0 };
            segment.extend_from_slice(audio);
            if segment.len() >= 20 * 16000 || (silence >= 8000 && segment.len() >= 2 * 16000) {
                if silence < segment.len() {
                    append(&mut text, &session.run(&segment, &run)?.text);
                    emit(true, &text)?;
                }
                segment.clear();
                silence = 0;
            }
            Ok(())
        })?;
        if silence < segment.len() {
            append(&mut text, &session.run(&segment, &run)?.text);
        }
    }
    emit(false, text.trim())
}
