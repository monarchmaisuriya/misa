#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_swapped_and_expired_recordings() {
        let bytes = b"MISA-ASSIST-1\na\nclip.wav\naudio";
        assert_eq!(payload(bytes, "a", "clip.wav"), Some(&b"audio"[..]));
        assert_eq!(payload(bytes, "b", "clip.wav"), None);
        assert_eq!(payload(bytes, "a", "other.wav"), None);
        assert_eq!(payload(b"audio", "a", "clip.wav"), None);
        assert!(fresh(100, 101, 4194304));
        assert!(!fresh(100, 101, 4194305));
        assert!(!fresh(100, 604800100, 100));
        assert!(!fresh(100, 99, 100));
    }
}

pub(crate) fn payload<'a>(bytes: &'a [u8], id: &str, name: &str) -> Option<&'a [u8]> {
    bytes.strip_prefix(format!("MISA-ASSIST-1\n{id}\n{name}\n").as_bytes()).filter(|data| !data.is_empty())
}

pub(crate) fn fresh(timestamp: u64, now: u64, size: u64) -> bool {
    (1..=4 * 1024 * 1024).contains(&size) && timestamp <= now && now - timestamp < 7 * 86400000
}
