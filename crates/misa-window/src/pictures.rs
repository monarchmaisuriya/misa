//! The pictures held in memory: the open one, and the ones around it. The
//! page asks for a picture by its moment's number, and gets it from here.

use crate::picture::{Image, Picture};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

/// Pictures read ahead of the open one.
pub const AHEAD: usize = 7;
const MOST_PICTURES: usize = 24;
const MOST_BYTES: usize = 200 * 1024 * 1024;

/// What is kept, shared with the code that answers the page's requests.
pub type Shelf = Arc<Mutex<HashMap<i64, Picture>>>;

#[derive(Default)]
pub struct Pictures {
    kept: Shelf,
    /// Oldest first.
    order: VecDeque<i64>,
    /// The open moment's picture and what is read ahead of it.
    needed: HashSet<i64>,
    open: Option<i64>,
    /// The last picture shown. It stays until the next one is read.
    last: Option<i64>,
}

fn bytes(picture: &Picture) -> usize {
    match picture {
        Picture::Ready(image) => image.bytes.len(),
        _ => 0,
    }
}

fn locked(shelf: &Shelf) -> std::sync::MutexGuard<'_, HashMap<i64, Picture>> {
    shelf.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The image for a request path such as `/pictures/12`. `None` for any other
/// path, and for a picture that is not held.
pub fn served(shelf: &Shelf, path: &str) -> Option<Image> {
    let id: i64 = path.strip_prefix("/pictures/")?.parse().ok()?;
    match locked(shelf).get(&id)? {
        Picture::Ready(image) => Some(image.clone()),
        _ => None,
    }
}

impl Pictures {
    pub fn shelf(&self) -> Shelf {
        self.kept.clone()
    }

    pub fn get(&self, id: i64) -> Option<Picture> {
        locked(&self.kept).get(&id).cloned()
    }

    fn has(&self, id: i64) -> bool {
        locked(&self.kept).contains_key(&id)
    }

    pub fn show(&mut self, open: Option<i64>) {
        self.open = open;
        if open.is_none_or(|id| self.has(id)) {
            self.last = open;
        }
    }

    /// Another day opens: the picture on screen must not stand in for it.
    pub fn hide(&mut self) {
        self.open = None;
        self.last = None;
    }

    /// What to draw: the open picture, or the one before it while it is read.
    pub fn shown(&self) -> Option<(i64, Picture)> {
        let id = self.last?;
        Some((id, self.get(id)?))
    }

    /// What to read next: the open picture alone, so it shows at once, and only
    /// then the ones ahead.
    pub fn missing(&mut self, open: Option<i64>, ahead: &[i64]) -> Vec<i64> {
        self.needed = open.iter().chain(ahead).copied().collect();
        match open.filter(|&id| !self.has(id)) {
            Some(open) => vec![open],
            None => ahead.iter().copied().filter(|&id| !self.has(id)).collect(),
        }
    }

    /// Takes in what was read, and lets go of the oldest pictures over the
    /// limits. Returns how many went.
    pub fn keep(&mut self, read: Vec<(i64, Picture)>) -> usize {
        {
            let mut kept = locked(&self.kept);
            for (id, picture) in read {
                if kept.insert(id, picture).is_none() {
                    self.order.push_back(id);
                }
            }
        }
        self.show(self.open);

        let mut kept = locked(&self.kept);
        let mut held: usize = kept.values().map(bytes).sum();
        let mut gone = 0;
        let mut spared = VecDeque::new();
        while kept.len() > MOST_PICTURES || held > MOST_BYTES {
            let Some(id) = self.order.pop_front() else { break };
            if self.needed.contains(&id) || self.last == Some(id) {
                spared.push_back(id);
                continue;
            }
            if let Some(picture) = kept.remove(&id) {
                held -= bytes(&picture);
                gone += 1;
            }
        }
        spared.append(&mut self.order);
        self.order = spared;
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(ids: std::ops::Range<i64>) -> Vec<(i64, Picture)> {
        ids.map(|id| (id, Picture::NotKept)).collect()
    }

    fn ready(size: usize) -> Picture {
        Picture::Ready(Image { mime: "image/png", bytes: Arc::new(vec![0; size]) })
    }

    #[test]
    fn the_open_picture_is_read_before_the_ones_ahead() {
        let mut pictures = Pictures::default();
        assert_eq!(pictures.missing(Some(1), &[2, 3]), [1]);
        pictures.keep(read(1..2));
        assert_eq!(pictures.missing(Some(1), &[2, 3]), [2, 3]);
        pictures.keep(read(2..4));
        assert!(pictures.missing(Some(1), &[2, 3]).is_empty());
    }

    #[test]
    fn the_picture_before_stays_until_the_next_is_read() {
        let mut pictures = Pictures::default();
        pictures.show(Some(1));
        assert!(pictures.shown().is_none());
        pictures.keep(read(1..2));
        assert_eq!(pictures.shown().map(|(id, _)| id), Some(1));
        pictures.show(Some(2));
        assert_eq!(pictures.shown().map(|(id, _)| id), Some(1));
        pictures.keep(read(2..3));
        assert_eq!(pictures.shown().map(|(id, _)| id), Some(2));
        pictures.hide();
        assert!(pictures.shown().is_none());
    }

    #[test]
    fn old_pictures_go_but_never_the_ones_in_use() {
        let mut pictures = Pictures::default();
        pictures.show(Some(1));
        pictures.keep(read(1..2));
        pictures.missing(Some(40), &[2]);
        assert_eq!(pictures.keep(read(2..40)), 39 - MOST_PICTURES);
        // 1 is on screen and 2 is read ahead: both stay, older than all the rest.
        assert!(pictures.get(1).is_some() && pictures.get(2).is_some());
        assert!(pictures.get(3).is_none());
        assert!(pictures.get(39).is_some());

        // Bytes count too: one picture over the limit pushes out the rest.
        pictures.missing(Some(100), &[]);
        pictures.show(Some(100));
        pictures.keep(vec![(100, ready(MOST_BYTES)), (101, ready(1))]);
        assert!(pictures.get(100).is_some());
        assert!(pictures.get(39).is_none() && pictures.get(101).is_none());
    }

    #[test]
    fn a_request_gets_only_a_held_picture() {
        let mut pictures = Pictures::default();
        pictures.keep(vec![(7, ready(3)), (8, Picture::NotKept)]);
        let shelf = pictures.shelf();
        assert_eq!(served(&shelf, "/pictures/7").map(|image| image.bytes.len()), Some(3));
        for path in ["/pictures/8", "/pictures/9", "/pictures/7/..", "/pictures/", "/other/7", "/pictures/x"] {
            assert!(served(&shelf, path).is_none(), "{path}");
        }
    }
}
