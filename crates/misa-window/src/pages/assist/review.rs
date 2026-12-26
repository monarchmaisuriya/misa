#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_poll_cannot_reopen_an_old_grant() {
        let mut seen = Snapshot::default();
        assert!(seen.accept(1, "old", 55));
        assert!(seen.accept(3, "new", 1));
        assert!(!seen.accept(2, "old", 56));
        assert!(!seen.accept(4, "new", 0));
        assert!(seen.accept(5, "new", 2));
    }
}

#[derive(Default)]
pub(crate) struct Snapshot {
    received: u64,
    recorder: String,
    revision: u64,
}

impl Snapshot {
    pub(crate) fn accept(&mut self, sent: u64, recorder: &str, revision: u64) -> bool {
        if recorder.is_empty() || sent < self.received || (self.recorder == recorder && revision < self.revision) {
            return false;
        }
        self.received = sent;
        self.recorder = recorder.into();
        self.revision = revision;
        true
    }
}
