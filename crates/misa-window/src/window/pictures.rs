//! The pictures held in memory: the open one, and the ones around it.

use crate::picture::Picture;
use gpui::RenderImage;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

/// Pictures read ahead of the open one.
pub const AHEAD: usize = 7;
const MOST_PICTURES: usize = 24;
const MOST_BYTES: usize = 200 * 1024 * 1024;

#[derive(Default)]
pub struct Pictures {
    kept: HashMap<i64, Picture>,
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
        Picture::Ready(image) => {
            let size = image.size(0);
            size.width.0 as usize * size.height.0 as usize * 4
        }
        _ => 0,
    }
}

impl Pictures {
    pub fn get(&self, id: i64) -> Option<&Picture> {
        self.kept.get(&id)
    }

    pub fn show(&mut self, open: Option<i64>) {
        self.open = open;
        if open.is_none_or(|id| self.kept.contains_key(&id)) {
            self.last = open;
        }
    }

    /// Another day opens: the picture on screen must not stand in for it.
    pub fn hide(&mut self) {
        self.open = None;
        self.last = None;
    }

    /// What to draw: the open picture, or the one before it while it is read.
    pub fn shown(&self) -> Option<&Picture> {
        self.get(self.last?)
    }

    /// What to read next: the open picture alone, so it shows at once, and only
    /// then the ones ahead.
    pub fn missing(&mut self, open: Option<i64>, ahead: &[i64]) -> Vec<i64> {
        self.needed = open.iter().chain(ahead).copied().collect();
        match open.filter(|id| !self.kept.contains_key(id)) {
            Some(open) => vec![open],
            None => ahead.iter().copied().filter(|id| !self.kept.contains_key(id)).collect(),
        }
    }

    /// Takes in what was read and returns the images to free.
    pub fn keep(&mut self, read: Vec<(i64, Picture)>) -> Vec<Arc<RenderImage>> {
        for (id, picture) in read {
            if self.kept.insert(id, picture).is_none() {
                self.order.push_back(id);
            }
        }
        self.show(self.open);

        let mut held: usize = self.kept.values().map(bytes).sum();
        let mut gone = Vec::new();
        let mut spared = VecDeque::new();
        while self.kept.len() > MOST_PICTURES || held > MOST_BYTES {
            let Some(id) = self.order.pop_front() else { break };
            if self.needed.contains(&id) || self.last == Some(id) {
                spared.push_back(id);
                continue;
            }
            if let Some(picture) = self.kept.remove(&id) {
                held -= bytes(&picture);
                if let Picture::Ready(image) = picture {
                    gone.push(image);
                }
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
        assert!(pictures.shown().is_some());
        pictures.show(Some(2));
        assert_eq!(pictures.last, Some(1));
        pictures.keep(read(2..3));
        assert_eq!(pictures.last, Some(2));
        pictures.hide();
        assert!(pictures.shown().is_none());
    }

    #[test]
    fn old_pictures_go_but_never_the_ones_in_use() {
        let mut pictures = Pictures::default();
        pictures.keep(read(0..1));
        pictures.show(Some(0));
        pictures.missing(Some(0), &[1, 2]);
        pictures.keep(read(1..60));
        assert_eq!(pictures.kept.len(), MOST_PICTURES);
        assert!([0, 1, 2, 59].iter().all(|id| pictures.kept.contains_key(id)));
        assert!(!pictures.kept.contains_key(&3));
        assert_eq!(pictures.order.len(), MOST_PICTURES);
    }
}
