//! With a data key set, a screen snapshot is written sealed and still decodes.

use image::{DynamicImage, RgbImage};
use misa_screen::snapshot_writer::SnapshotWriter;

#[test]
fn snapshots_are_sealed_when_a_key_is_set() {
    assert!(misa_db::set_data_key([9u8; 32]));
    let folder = tempfile::tempdir().unwrap();
    let writer = SnapshotWriter::new(folder.path(), 80, 0);
    let image = DynamicImage::ImageRgb8(RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8, y as u8, 90])));

    let path = writer.write(&image, misa_time::Utc::now(), 1).unwrap();

    assert!(std::fs::read(&path).unwrap().starts_with(b"MISASEAL"));
    let bytes = misa_db::sealed::read_data_file(&path).unwrap();
    let decoded = image::load_from_memory(&bytes).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (64, 48));
}
