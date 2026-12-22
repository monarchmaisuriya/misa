//! Reads the pictures of screens, from a file or out of a video.

use anyhow::{ensure, Context, Result};
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use misa_db::{DayReader, PicturePlace};
use smallvec::smallvec;
use std::path::Path;
use std::sync::Arc;

/// One run of the video tool reads at most this many pictures in a row.
const MOST_IN_A_ROW: u32 = 12;

#[derive(Clone)]
pub enum Picture {
    Ready(Arc<RenderImage>),
    NotKept,
    DeletedByAge,
    Unreadable,
}

/// The picture of each screen in `ids`.
pub async fn read_pictures(reader: &DayReader, ids: &[i64]) -> Vec<(i64, Picture)> {
    let mut pictures = Vec::new();
    let mut in_video = Vec::new();
    for &id in ids {
        match reader.picture(id).await {
            Ok(PicturePlace::File(path)) => {
                let read = tokio::task::spawn_blocking(move || read_file(&path)).await;
                pictures.push((id, ready(read.map_err(Into::into).and_then(|read| read))));
            }
            Ok(PicturePlace::InVideo { video, position, pictures_per_second }) => {
                in_video.push((video, position, pictures_per_second, id));
            }
            Ok(PicturePlace::NotKept) => pictures.push((id, Picture::NotKept)),
            Ok(PicturePlace::DeletedByAge) => pictures.push((id, Picture::DeletedByAge)),
            Err(error) => pictures.push((id, ready(Err(error.into())))),
        }
    }

    in_video.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    let mut rest = in_video.as_slice();
    while let Some((video, first, ..)) = rest.first() {
        let together = |other: &&(_, u32, _, _)| other.0 == *video && other.1 - first < MOST_IN_A_ROW;
        let (run, after) = rest.split_at(rest.iter().take_while(together).count());
        rest = after;
        let (video, first, per_second, _) = &run[0];
        let count = run[run.len() - 1].1 - first + 1;
        match read_from_video(video, *first, *per_second, count).await {
            Ok(read) => pictures.extend(run.iter().map(|(_, position, _, id)| {
                let found = read.get((position - first) as usize).cloned();
                (*id, found.map_or(Picture::Unreadable, Picture::Ready))
            })),
            Err(error) => {
                eprintln!("could not read pictures from a video: {error:#}");
                pictures.extend(run.iter().map(|(.., id)| (*id, Picture::Unreadable)));
            }
        }
    }
    pictures
}

fn ready(read: Result<Arc<RenderImage>>) -> Picture {
    match read {
        Ok(image) => Picture::Ready(image),
        Err(error) => {
            eprintln!("could not read a picture: {error:#}");
            Picture::Unreadable
        }
    }
}

fn read_file(path: &Path) -> Result<Arc<RenderImage>> {
    let mut image = image::open(path)?.into_rgba8();
    // The window draws blue first.
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(for_window(image))
}

fn for_window(blue_first: RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(smallvec![Frame::new(blue_first)]))
}

/// `count` pictures from `first` on. Fewer when the video ends before that.
async fn read_from_video(
    video: &Path,
    first: u32,
    pictures_per_second: f64,
    count: u32,
) -> Result<Vec<Arc<RenderImage>>> {
    ensure!(pictures_per_second > 0.0, "the video has no picture rate");
    let ffmpeg = misa_core::find_ffmpeg_path().context("ffmpeg was not found")?;
    // Half a picture early, so rounding cannot skip the first one.
    let start = (f64::from(first) - 0.5).max(0.0) / pictures_per_second;
    let output = misa_core::ffmpeg_cmd_async(ffmpeg)
        .args(["-nostdin", "-loglevel", "error", "-ss", &start.to_string(), "-i"])
        .arg(video)
        .args(["-frames:v", &count.to_string(), "-fps_mode", "passthrough", "-an"])
        .args(["-c:v", "bmp", "-pix_fmt", "bgra", "-f", "image2pipe", "-"])
        .kill_on_drop(true)
        .output()
        .await?;
    ensure!(output.status.success(), "ffmpeg failed: {}", String::from_utf8_lossy(&output.stderr));
    let images = split_bitmaps(&output.stdout)?;
    ensure!(!images.is_empty(), "ffmpeg found no picture at position {first}");
    Ok(images.into_iter().map(for_window).collect())
}

/// Reads bitmaps written one after another, blue first, from the bottom row up.
fn split_bitmaps(mut bytes: &[u8]) -> Result<Vec<RgbaImage>> {
    let mut images = Vec::new();
    while !bytes.is_empty() {
        let number = |at: usize| -> Result<u32> {
            let four = bytes.get(at..at + 4).context("a bitmap ends in its header")?;
            Ok(u32::from_le_bytes(four.try_into()?))
        };
        let (size, start) = (number(2)? as usize, number(10)? as usize);
        let (width, height) = (number(18)?, number(22)?);
        ensure!(bytes[..2] == *b"BM" && bytes.get(28) == Some(&32), "not a 32-bit bitmap");
        // Pixels start after the 54-byte header and end before the next
        // bitmap, so each bitmap moves the reader forward.
        ensure!(start >= 54 && size > start, "a bitmap holds no pixels");
        let row = width as usize * 4;
        let pixels = bytes.get(start..size).context("a bitmap is cut off")?;
        ensure!(row > 0 && pixels.len() == row * height as usize, "a bitmap has the wrong size");
        let upright = pixels.chunks_exact(row).rev().flatten().copied().collect();
        images.push(RgbaImage::from_raw(width, height, upright).context("a bitmap has the wrong size")?);
        bytes = &bytes[size..];
    }
    Ok(images)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packs pictures the way the recorder does, each in its own grey.
    fn packed_video(path: &Path, count: u32, per_second: &str) {
        use std::io::Write;
        let ffmpeg = misa_core::find_ffmpeg_path().unwrap();
        let mut packing = misa_core::ffmpeg_cmd(ffmpeg)
            .args(["-loglevel", "error", "-f", "image2pipe", "-vcodec", "mjpeg", "-r", per_second, "-i", "-"])
            .args(["-vcodec", "libx265", "-tag:v", "hvc1", "-preset", "ultrafast", "-crf", "20"])
            .args(["-x265-params", "pools=1:frame-threads=1:bframes=0:log-level=error", "-threads", "1"])
            .args(["-movflags", "frag_keyframe+empty_moov+default_base_moof", "-pix_fmt", "yuv420p"])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = packing.stdin.take().unwrap();
        for ix in 0..count {
            let picture = image::RgbImage::from_pixel(320, 200, image::Rgb([grey(ix); 3]));
            let mut jpeg = std::io::Cursor::new(Vec::new());
            picture.write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
            input.write_all(jpeg.get_ref()).unwrap();
        }
        drop(input);
        assert!(packing.wait().unwrap().success());
    }

    fn grey(ix: u32) -> u8 {
        (20 + ix * 5) as u8
    }

    fn first_byte(image: &RenderImage) -> i32 {
        image.as_bytes(0).unwrap()[0].into()
    }

    #[tokio::test]
    async fn every_position_of_a_video_gives_its_own_picture() {
        let folder = tempfile::tempdir().unwrap();
        for (per_second, rate) in [("0.5", 0.5), ("1", 1.0), ("0.3333", 0.3333)] {
            let video = folder.path().join(format!("{per_second}.mp4"));
            packed_video(&video, 40, per_second);
            for (first, count) in [(0, 12), (1, 1), (13, 12), (27, 12), (39, 1)] {
                let read = read_from_video(&video, first, rate, count).await.unwrap();
                assert_eq!(read.len(), count as usize);
                for (ix, image) in read.iter().enumerate() {
                    let wanted = i32::from(grey(first + ix as u32));
                    let got = first_byte(image);
                    assert!((got - wanted).abs() <= 2, "{per_second}/s, {first}+{ix}: {got}, wanted {wanted}");
                }
            }
        }
    }

    #[tokio::test]
    async fn a_video_that_cannot_be_read_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let video = folder.path().join("v.mp4");
        std::fs::write(&video, b"no video").unwrap();
        assert!(read_from_video(&video, 0, 1.0, 1).await.is_err());
    }

    #[test]
    fn bitmaps_in_a_row_are_read_upright() {
        // A red row over a blue one, in the layout the video tool writes.
        let one = |top: [u8; 4], below: [u8; 4]| {
            let mut bytes = vec![0u8; 54];
            bytes[..2].copy_from_slice(b"BM");
            for (at, number) in [(2, 62u32), (10, 54), (18, 1), (22, 2)] {
                bytes[at..at + 4].copy_from_slice(&number.to_le_bytes());
            }
            bytes[28] = 32;
            [bytes, below.to_vec(), top.to_vec()].concat()
        };
        let (red, blue) = ([0, 0, 255, 255], [255, 0, 0, 255]);
        let both = [one(red, blue), one(blue, red)].concat();
        let read = split_bitmaps(&both).unwrap();
        assert_eq!(read[0].as_raw()[..], [red, blue].concat());
        assert_eq!(read[1].as_raw()[..], [blue, red].concat());
        assert!(split_bitmaps(&both[..both.len() - 1]).is_err());
    }

    #[test]
    fn a_bitmap_with_no_pixels_is_an_error_not_a_loop() {
        // Size 0 would leave the reader on the same bytes forever.
        let mut bytes = vec![0u8; 54];
        bytes[..2].copy_from_slice(b"BM");
        bytes[18..22].copy_from_slice(&1u32.to_le_bytes());
        bytes[28] = 32;
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || sender.send(split_bitmaps(&bytes).is_err()));
        let finished = receiver.recv_timeout(std::time::Duration::from_millis(50));
        assert_eq!(finished, Ok(true));
    }

    #[test]
    fn a_picture_file_is_drawn_blue_first() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("p.png");
        image::RgbImage::from_pixel(2, 2, image::Rgb([1, 2, 3])).save(&path).unwrap();
        assert_eq!(read_file(&path).unwrap().as_bytes(0).unwrap()[..4], [3, 2, 1, 255]);
    }
}
