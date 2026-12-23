//! A small recording (two snapshots, a two-frame screen video and two seconds
//! of sound) exported to MP4, with the recorded files sealed or left plain.

use std::path::{Path, PathBuf};
use std::process::Command;

use misa_core::find_ffmpeg_path;
use misa_db::{sealed, DatabaseManager};
use misa_time::{TimeDelta, Utc};

fn make(ffmpeg: &Path, args: &[&str], out: &Path) {
    let status = Command::new(ffmpeg)
        .args(["-nostdin", "-y", "-loglevel", "error"])
        .args(args)
        .arg(out)
        .status()
        .unwrap();
    assert!(status.success(), "ffmpeg could not make {}", out.display());
}

fn seal_in_place(path: &Path) {
    let plain = std::fs::read(path).unwrap();
    sealed::write_data_file(path, &plain).unwrap();
    assert!(std::fs::read(path).unwrap().starts_with(b"MISASEAL"));
}

fn probe(ffmpeg: &Path, args: &[&str], file: &Path) -> String {
    let ffprobe = ffmpeg.with_file_name("ffprobe");
    let out = Command::new(ffprobe).args(["-v", "error"]).args(args).arg(file).output().unwrap();
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Exports the fixture and checks the MP4 has 64x48 video and about two
/// seconds of sound. Returns the work folder for encrypted files, or `None`
/// when ffmpeg is missing (the test then passes without running).
pub async fn export_and_check(seal: bool) -> Option<PathBuf> {
    let ffmpeg = find_ffmpeg_path()?;
    let data = tempfile::tempdir().unwrap();
    let work = data.path().join("tmp");
    if seal {
        assert!(misa_db::set_data_key([4u8; 32]));
        sealed::set_work_dir(work.clone());
    }

    let snap_a = data.path().join("a.jpg");
    let snap_b = data.path().join("b.jpg");
    let video = data.path().join("screen.mp4");
    let sound = data.path().join("Mic (input)_2026-12-23_10-00-00.mp4");
    make(&ffmpeg, &["-f", "lavfi", "-i", "testsrc=size=64x48:rate=1", "-frames:v", "1"], &snap_a);
    make(&ffmpeg, &["-f", "lavfi", "-i", "testsrc=size=64x48:rate=1", "-frames:v", "1"], &snap_b);
    make(&ffmpeg, &["-f", "lavfi", "-i", "testsrc=size=64x48:rate=1", "-frames:v", "2", "-pix_fmt", "yuv420p"], &video);
    make(&ffmpeg, &["-f", "lavfi", "-i", "sine=frequency=440:duration=2", "-c:a", "aac"], &sound);
    if seal {
        for file in [&snap_a, &snap_b, &video, &sound] {
            seal_in_place(file);
        }
    }

    let db = DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap();
    let t0 = Utc::now() - TimeDelta::seconds(60);
    let at = |s: i64| t0 + TimeDelta::seconds(s);
    for (when, path) in [(0, &snap_a), (1, &snap_b)] {
        db.insert_snapshot_frame("screen", at(when), path.to_str().unwrap(), None, None, None, true, None, None, None, None, None, None)
            .await
            .unwrap();
    }
    db.insert_video_chunk(video.to_str().unwrap(), "screen-video").await.unwrap();
    for (when, offset) in [(2, 0), (3, 1)] {
        let id = db.insert_frame("screen-video", Some(at(when)), None, None, None, true, Some(offset)).await.unwrap();
        assert!(id > 0, "the video frame is stored");
    }
    db.insert_audio_chunk(sound.to_str().unwrap(), Some(at(0))).await.unwrap();

    let out = data.path().join("export.mp4");
    misa_engine::meeting_export::export_range_to_mp4(&db, at(-1), at(5), &out).await.unwrap();
    db.close().await;

    let dims = probe(&ffmpeg, &["-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=s=x:p=0"], &out);
    assert_eq!(dims, "64x48", "the export has the recorded screen");
    let sound_secs: f64 = probe(&ffmpeg, &["-select_streams", "a:0", "-show_entries", "stream=duration", "-of", "default=noprint_wrappers=1:nokey=1"], &out)
        .parse()
        .unwrap();
    assert!((1.8..=2.3).contains(&sound_secs), "the export has the recorded sound, got {sound_secs} s");

    if seal {
        let left: Vec<_> = std::fs::read_dir(&work).map(|d| d.collect()).unwrap_or_default();
        assert!(left.is_empty(), "the export leaves nothing in the work folder");
    }
    Some(work)
}
