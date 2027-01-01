//! Expression hashes in node order. A graph copy shares completed blocks and takes
//! its own copy of the last, unfinished one. Each block is one part of a saved graph.

use super::save::BLOCK;
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Shapes {
    full: Vec<Arc<Vec<u128>>>,
    tail: Vec<u128>,
}

impl Shapes {
    pub(super) fn from_blocks(mut blocks: Vec<Vec<u128>>) -> Self {
        let tail = if blocks.last().is_some_and(|b| b.len() < BLOCK) { blocks.pop().unwrap() } else { Vec::new() };
        Self { full: blocks.into_iter().map(Arc::new).collect(), tail }
    }

    pub(super) fn len(&self) -> usize {
        self.full.len() * BLOCK + self.tail.len()
    }

    #[inline]
    pub(super) fn block(&self, b: usize) -> &[u128] {
        if b == self.full.len() { &self.tail } else { &self.full[b] }
    }

    #[inline]
    pub(super) fn push(&mut self, value: u128) {
        self.tail.push(value);
        if self.tail.len() == BLOCK {
            self.full.push(Arc::new(std::mem::replace(&mut self.tail, Vec::with_capacity(BLOCK))));
        }
    }
}

impl std::ops::Index<usize> for Shapes {
    type Output = u128;

    #[inline]
    fn index(&self, i: usize) -> &u128 {
        if let Some(block) = self.full.get(i / BLOCK) { &block[i % BLOCK] } else { &self.tail[i - self.full.len() * BLOCK] }
    }
}
