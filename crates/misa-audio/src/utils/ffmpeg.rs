use anyhow::Result;
use misa_time::{DateTime, Utc};
use misa_core::find_ffmpeg_path;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use tracing::debug;
use tracing::error;

fn encode_single_audio(
    data: &[u8],
    sample_rate: u32,
    channels: u16,
    output_path: &Path,
) -> anyhow::Result<()> {
    debug!("Starting FFmpeg process");

    // MISA-CLI-T0 / T5: the previous `.expect("Failed to spawn FFmpeg
    // process")` panicked the worker thread (no bundled ffmpeg on Linux,
    // user hasn't installed it). Same for find_ffmpeg_path().unwrap(),
    // stdin.take().expect(), wait_with_output().unwrap(), and
    // to_str().unwrap() — none should panic the recording pipeline. Return
    // a clear error so the caller can log and skip the chunk instead.
    let ffmpeg_path = find_ffmpeg_path()
        .ok_or_else(|| anyhow::anyhow!("ffmpeg not found in PATH or bundled binaries — install ffmpeg (e.g. `apt install ffmpeg` / `brew install ffmpeg`) and restart"))?;

    let output_path_str = output_path.to_str().ok_or_else(|| {
        anyhow::anyhow!("output path is not valid UTF-8: {}", output_path.display())
    })?;

    // With a data key, ffmpeg writes into a file with no name and Misa seals
    // that content into `output_path`. ffmpeg's faststart pass corrupts audio
    // written through a file descriptor, so the sealed form leaves it out.
    let sealed_output = if misa_db::sealed::seals_new_files() {
        Some(misa_db::sealed::unnamed_file(&misa_db::sealed::work_folder()?)?)
    } else {
        None
    };
    const OUTPUT_FD: i32 = 3;
    let output_args: Vec<std::ffi::OsString> = match sealed_output {
        Some(_) => ["-f", "mp4", "-fd", "3", "fd:"].map(Into::into).to_vec(),
        None => ["-movflags", "+faststart", "-f", "mp4", output_path_str].map(Into::into).to_vec(),
    };

    let mut command = misa_core::ffmpeg_cmd(ffmpeg_path);
    if let Some(file) = &sealed_output {
        misa_db::sealed::give_to_child(&mut command, file, OUTPUT_FD);
    }
    command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "f32le",
            "-ar",
            &sample_rate.to_string(),
            "-ac",
            &channels.to_string(),
            "-i",
            "pipe:0",
            "-c:a",
            "aac",
            "-threads",
            "1",
            "-b:a",
            "64k", // Reduced bitrate for higher compression
            "-profile:a",
            "aac_low", // Use AAC-LC profile for better compatibility
        ])
        .args(&output_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    debug!("FFmpeg command: {:?}", command);

    #[allow(clippy::zombie_processes)]
    let mut ffmpeg = command
        .spawn()
        .map_err(|e| anyhow::anyhow!("Failed to spawn FFmpeg process: {e}"))?;
    debug!("FFmpeg process spawned");
    let mut stdin = ffmpeg
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("Failed to open FFmpeg stdin"))?;

    stdin.write_all(data)?;

    debug!("Dropping stdin");
    drop(stdin);
    debug!("Waiting for FFmpeg process to exit");
    let output = ffmpeg
        .wait_with_output()
        .map_err(|e| anyhow::anyhow!("FFmpeg wait failed: {e}"))?;
    let status = output.status;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    debug!("FFmpeg process exited with status: {}", status);
    debug!("FFmpeg stdout: {}", stdout);
    debug!("FFmpeg stderr: {}", stderr);

    if !status.success() {
        error!("FFmpeg process failed with status: {}", status);
        error!("FFmpeg stderr: {}", stderr);
        return Err(anyhow::anyhow!(
            "FFmpeg process failed with status: {}",
            status
        ));
    }

    if let Some(mut file) = sealed_output {
        use std::io::{Read, Seek};
        let mut content = Vec::new();
        file.rewind()?;
        file.read_to_end(&mut content)?;
        anyhow::ensure!(!content.is_empty(), "ffmpeg wrote no audio");
        misa_db::sealed::write_data_file(output_path, &content)?;
    }

    Ok(())
}

pub fn get_new_file_path_with_timestamp(
    device: &str,
    output_path: &PathBuf,
    capture_time: Option<DateTime<Utc>>,
) -> String {
    let ts = capture_time.unwrap_or_else(Utc::now);
    let new_file_name = ts.format("%Y-%m-%d_%H-%M-%S").to_string();
    let sanitized_device_name = device.replace(['/', '\\'], "_");
    PathBuf::from(output_path)
        .join(format!("{}_{}.mp4", sanitized_device_name, new_file_name))
        .to_str()
        .expect("Failed to create valid path")
        .to_string()
}

/// Decode an audio file (MP4/AAC) back to 16kHz mono f32 PCM using ffmpeg.
/// Returns (samples, sample_rate).
pub fn read_audio_from_file(path: &Path) -> Result<(Vec<f32>, u32)> {
    let sample_rate: u32 = 16000;

    let ffmpeg_path = find_ffmpeg_path()
        .ok_or_else(|| anyhow::anyhow!("ffmpeg not found in PATH or bundled binaries"))?;
    let path_str = path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("path is not valid UTF-8: {}", path.display()))?;

    let input = misa_db::sealed::tool_input(Path::new(path_str))?;
    let mut command = misa_core::ffmpeg_cmd(ffmpeg_path);
    input.attach(&mut command, 3);
    command
        .args(input.ffmpeg_input_args(3))
        .args([
            "-f",
            "f32le",
            "-ar",
            &sample_rate.to_string(),
            "-ac",
            "1",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    #[allow(clippy::zombie_processes)]
    let output = command
        .output()
        .map_err(|e| anyhow::anyhow!("failed to run ffmpeg for audio decode: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow::anyhow!("ffmpeg audio decode failed: {}", stderr));
    }

    let samples: Vec<f32> = bytemuck::cast_slice(&output.stdout).to_vec();
    Ok((samples, sample_rate))
}

pub fn write_audio_to_file(
    audio: &[f32],
    sample_rate: u32,
    path: &PathBuf,
    skip_encoding: bool,
) -> Result<()> {
    // Run FFmpeg in a separate task
    if !skip_encoding {
        encode_single_audio(
            bytemuck::cast_slice(audio),
            sample_rate,
            1,
            &PathBuf::from(path),
        )?;
    }
    Ok(())
}
