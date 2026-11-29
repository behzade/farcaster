use std::{collections::VecDeque, ops::Index};

const CAPACITY: usize = 4;

pub struct ResidentLayouts<T>(VecDeque<T>);

impl<T> Default for ResidentLayouts<T> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<T> ResidentLayouts<T> {
    pub fn remember(&mut self, layout: T, same_session: impl FnMut(&T) -> bool) {
        let mut same_session = same_session;
        self.0.retain(|old| !same_session(old));
        if self.0.len() == CAPACITY {
            self.0.pop_front();
        }
        self.0.push_back(layout);
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.0.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.0.iter_mut()
    }

    pub fn remove(&mut self, index: usize) -> Option<T> {
        self.0.remove(index)
    }
}

impl<T> Index<usize> for ResidentLayouts<T> {
    type Output = T;

    fn index(&self, index: usize) -> &T {
        &self.0[index]
    }
}
