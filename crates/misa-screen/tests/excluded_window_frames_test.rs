//! A window that was just excluded must not appear in the next screenshot.
#![cfg(target_os = "macos")]

use image::{Rgba, RgbaImage};
use sck_rs::FrameLatch;

fn frame(value: u8) -> RgbaImage {
    RgbaImage::from_pixel(1, 1, Rgba([value; 4]))
}

#[test]
fn a_changed_exclusion_list_drops_frames_drawn_before_it() {
    let mut latch = FrameLatch::default();
    latch.store(frame(1), 10.0);
    assert_eq!(latch.frame(), Some(&frame(1)));

    latch.restart(20.0);
    assert_eq!(latch.frame(), None, "the held frame was drawn before");

    latch.store(frame(2), 19.9);
    assert_eq!(latch.frame(), None, "a late frame was drawn before");

    latch.store(frame(3), 20.1);
    assert_eq!(latch.frame(), Some(&frame(3)));
}
