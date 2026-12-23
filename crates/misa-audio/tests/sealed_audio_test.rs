//! With a data key set, recorded audio is written sealed and ffmpeg still
//! reads it back.

use misa_audio::utils::ffmpeg::{read_audio_from_file, write_audio_to_file};

#[test]
fn audio_is_sealed_when_a_key_is_set_and_reads_back() {
    assert!(misa_db::set_data_key([5u8; 32]));
    let work = tempfile::tempdir().unwrap();
    misa_db::sealed::set_work_dir(work.path().join("tmp"));
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("call.mp4");
    let samples: Vec<f32> = (0..32_000).map(|n| (n as f32 * 0.05).sin() * 0.3).collect();

    write_audio_to_file(&samples, 16_000, &path, false).unwrap();

    assert!(std::fs::read(&path).unwrap().starts_with(b"MISASEAL"));
    let (read, rate) = read_audio_from_file(&path).unwrap();
    assert_eq!(rate, 16_000);
    let seconds = read.len() as f32 / rate as f32;
    assert!((1.9..2.2).contains(&seconds), "read back {seconds} s of 2 s");
}
