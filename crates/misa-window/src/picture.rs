//! Reads the pictures of screens, from a file or out of a video.

use anyhow::{ensure, Context, Result};
use image::ImageFormat;
use misa_db::{DayReader, PicturePlace};
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

/// One run of the video tool reads at most this many pictures in a row.
const MOST_IN_A_ROW: u32 = 12;

/// A picture as the page asks for it: the bytes of an image file and its type.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub mime: &'static str,
    pub bytes: Arc<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Picture {
    Ready(Image),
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

fn ready(read: Result<Image>) -> Picture {
    match read {
        Ok(image) => Picture::Ready(image),
        Err(error) => {
            eprintln!("could not read a picture: {error:#}");
            Picture::Unreadable
        }
    }
}

/// The kinds of picture file the page shows as they are.
const SHOWN_AS_IS: [ImageFormat; 3] = [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP];

fn read_file(path: &Path) -> Result<Image> {
    let bytes = misa_db::sealed::read_data_file(path)?;
    let format = image::guess_format(&bytes)?;
    if SHOWN_AS_IS.contains(&format) {
        // Reading the size proves the file starts as a picture of that kind.
        image::ImageReader::with_format(Cursor::new(&bytes), format).into_dimensions()?;
        return Ok(Image { mime: format.to_mime_type(), bytes: Arc::new(bytes) });
    }
    let mut png = Cursor::new(Vec::new());
    image::load_from_memory_with_format(&bytes, format)?.write_to(&mut png, ImageFormat::Png)?;
    Ok(Image { mime: "image/png", bytes: Arc::new(png.into_inner()) })
}

fn bitmap(bytes: Vec<u8>) -> Image {
    Image { mime: "image/bmp", bytes: Arc::new(bytes) }
}

/// The file descriptor ffmpeg reads a decrypted video from.
const TOOL_INPUT_FD: i32 = 3;

/// `count` pictures from `first` on. Fewer when the video ends before that.
async fn read_from_video(
    video: &Path,
    first: u32,
    pictures_per_second: f64,
    count: u32,
) -> Result<Vec<Image>> {
    ensure!(pictures_per_second > 0.0, "the video has no picture rate");
    let ffmpeg = misa_core::find_ffmpeg_path().context("ffmpeg was not found")?;
    // Half a picture early, so rounding cannot skip the first one.
    let start = (f64::from(first) - 0.5).max(0.0) / pictures_per_second;
    let input = {
        let video = video.to_path_buf();
        tokio::task::spawn_blocking(move || misa_db::sealed::tool_input(&video)).await??
    };
    let mut command = misa_core::ffmpeg_cmd_async(ffmpeg);
    command.args(["-nostdin", "-loglevel", "error", "-ss", &start.to_string()]);
    command.args(input.ffmpeg_input_args(TOOL_INPUT_FD));
    input.attach(command.as_std_mut(), TOOL_INPUT_FD);
    let output = command
        .args(["-frames:v", &count.to_string(), "-fps_mode", "passthrough", "-an"])
        .args(["-c:v", "bmp", "-pix_fmt", "bgr24", "-f", "image2pipe", "-"])
        .kill_on_drop(true)
        .output()
        .await?;
    ensure!(output.status.success(), "ffmpeg failed: {}", String::from_utf8_lossy(&output.stderr));
    let images = split_bitmaps(&output.stdout)?;
    ensure!(!images.is_empty(), "ffmpeg found no picture at position {first}");
    Ok(images.into_iter().map(bitmap).collect())
}

/// Splits bitmaps written one after another into one file each. The page
/// draws a bitmap as it is, so the pixels are not changed.
fn split_bitmaps(mut bytes: &[u8]) -> Result<Vec<Vec<u8>>> {
    let mut images = Vec::new();
    while !bytes.is_empty() {
        let number = |at: usize| -> Result<u32> {
            let four = bytes.get(at..at + 4).context("a bitmap ends in its header")?;
            Ok(u32::from_le_bytes(four.try_into()?))
        };
        let (size, start) = (number(2)? as usize, number(10)? as usize);
        let (width, height) = (number(18)? as usize, number(22)? as usize);
        ensure!(bytes[..2] == *b"BM" && bytes.get(28) == Some(&24), "not a 24-bit bitmap");
        // Pixels start after the 54-byte header and end before the next
        // bitmap, so each bitmap moves the reader forward.
        ensure!(start >= 54 && size > start, "a bitmap holds no pixels");
        // Each row is filled up to a multiple of four bytes.
        let row = (width * 3).div_ceil(4) * 4;
        let pixels = bytes.get(start..size).context("a bitmap is cut off")?;
        ensure!(row > 0 && pixels.len() == row * height, "a bitmap has the wrong size");
        images.push(bytes[..size].to_vec());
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

    /// The blue of the first pixel a bitmap stores.
    fn first_byte(image: &Image) -> i32 {
        assert_eq!(image.mime, "image/bmp");
        image.bytes[54].into()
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

    /// A data key lasts for the whole process, so the sealed checks run in
    /// a child process of this test binary.
    #[test]
    fn sealed_pictures_videos_and_sounds_are_read() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "picture::tests::sealed_files_in_this_process", "--ignored", "--nocapture"])
            .status()
            .unwrap();
        assert!(status.success(), "the sealed checks failed in their own process");
    }

    #[tokio::test]
    #[ignore = "sets a process-wide data key; run by sealed_pictures_videos_and_sounds_are_read"]
    async fn sealed_files_in_this_process() {
        use misa_db::sealed;
        assert!(misa_db::set_data_key([7u8; 32]));
        let folder = tempfile::tempdir().unwrap();
        let work = folder.path().join("tmp");
        std::fs::create_dir_all(&work).unwrap();
        sealed::set_work_dir(work);
        let seal_copy = |plain: &Path, name: &str| {
            let path = folder.path().join(name);
            sealed::write_data_file(&path, &std::fs::read(plain).unwrap()).unwrap();
            assert!(sealed::is_sealed(&std::fs::read(&path).unwrap()), "{name} was not sealed");
            path
        };

        let png = folder.path().join("plain.png");
        image::RgbImage::from_pixel(8, 4, image::Rgb([grey(3); 3])).save(&png).unwrap();
        let picture = read_file(&seal_copy(&png, "picture.png")).unwrap();
        assert_eq!((picture.mime, &*picture.bytes), ("image/png", &std::fs::read(&png).unwrap()));

        let video = folder.path().join("plain.mp4");
        packed_video(&video, 6, "1");
        let read = read_from_video(&seal_copy(&video, "video.mp4"), 4, 1.0, 2).await.unwrap();
        assert_eq!(read.len(), 2);
        assert!((first_byte(&read[0]) - i32::from(grey(4))).abs() <= 2);

        let wav = folder.path().join("plain.wav");
        std::fs::write(&wav, silent_wav()).unwrap();
        use crate::sound::Sound;
        let mut speakers = crate::sound::Speakers::default();
        assert!(speakers.play(&[seal_copy(&wav, "sound.wav")], 1.0), "the sealed sound did not open");
        speakers.stop();
        crate::pages::assist::check_recordings(&silent_wav());
    }

    /// A tenth of a second of 16 kHz mono silence.
    fn silent_wav() -> Vec<u8> {
        let samples = 1600u32;
        let data = samples * 2;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&16_000u32.to_le_bytes());
        wav.extend_from_slice(&32_000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data.to_le_bytes());
        wav.resize(wav.len() + data as usize, 0);
        wav
    }

    #[tokio::test]
    async fn a_video_that_cannot_be_read_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let video = folder.path().join("v.mp4");
        std::fs::write(&video, b"no video").unwrap();
        assert!(read_from_video(&video, 0, 1.0, 1).await.is_err());
    }

    #[test]
    fn bitmaps_in_a_row_are_split_into_one_file_each() {
        // One pixel wide and two high: each row is three bytes and one to fill.
        let one = |top: [u8; 4], below: [u8; 4]| {
            let mut bytes = vec![0u8; 54];
            bytes[..2].copy_from_slice(b"BM");
            for (at, number) in [(2, 62u32), (10, 54), (18, 1), (22, 2)] {
                bytes[at..at + 4].copy_from_slice(&number.to_le_bytes());
            }
            bytes[28] = 24;
            [bytes, below.to_vec(), top.to_vec()].concat()
        };
        let (red, blue) = ([0, 0, 255, 0], [255, 0, 0, 0]);
        let both = [one(red, blue), one(blue, red)].concat();
        let read = split_bitmaps(&both).unwrap();
        assert_eq!(read, [one(red, blue), one(blue, red)]);
        assert!(split_bitmaps(&both[..both.len() - 1]).is_err());
        let mut alpha = one(red, blue);
        alpha[28] = 32;
        assert!(split_bitmaps(&alpha).is_err());
    }

    #[test]
    fn a_bitmap_with_no_pixels_is_an_error_not_a_loop() {
        // Size 0 would leave the reader on the same bytes forever.
        let mut bytes = vec![0u8; 54];
        bytes[..2].copy_from_slice(b"BM");
        bytes[18..22].copy_from_slice(&1u32.to_le_bytes());
        bytes[28] = 24;
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || sender.send(split_bitmaps(&bytes).is_err()));
        let finished = receiver.recv_timeout(std::time::Duration::from_millis(50));
        assert_eq!(finished, Ok(true));
    }

    #[test]
    fn a_picture_file_is_served_as_it_is_or_as_png() {
        let folder = tempfile::tempdir().unwrap();
        let jpeg = folder.path().join("p.jpg");
        image::RgbImage::from_pixel(2, 2, image::Rgb([1, 2, 3])).save(&jpeg).unwrap();
        let read = read_file(&jpeg).unwrap();
        assert_eq!((read.mime, &*read.bytes), ("image/jpeg", &std::fs::read(&jpeg).unwrap()));

        let other = folder.path().join("p.bmp");
        image::RgbImage::from_pixel(2, 2, image::Rgb([1, 2, 3])).save(&other).unwrap();
        let read = read_file(&other).unwrap();
        assert_eq!(read.mime, "image/png");
        assert_eq!(image::load_from_memory(&read.bytes).unwrap().into_rgb8().get_pixel(0, 0).0, [1, 2, 3]);

        let cut = folder.path().join("cut.png");
        std::fs::write(&cut, &b"\x89PNG\r\n\x1a\n"[..]).unwrap();
        assert!(read_file(&cut).is_err());
    }
}
