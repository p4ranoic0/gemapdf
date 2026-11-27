//! Stateful threshold decoding, T.800 (08/2002) B.10.2.
use crate::{tier2::PacketBits, JpxError};
use alloc::vec::Vec;
#[derive(Clone, Default)]
struct Node {
    low: u16,
    value: Option<u16>,
}
struct Level {
    width: usize,
    start: usize,
}
pub(crate) struct TagTree {
    nodes: Vec<Node>,
    levels: Vec<Level>,
    leaves: usize,
}
impl TagTree {
    pub fn new(width: u32, height: u32) -> Result<Self, JpxError> {
        let (mut w, mut h) = (width as usize, height as usize);
        let leaves = w.checked_mul(h).ok_or(JpxError::Limit("tag tree leaves"))?;
        let mut levels = Vec::new();
        let mut count: usize = 0;
        if leaves != 0 {
            loop {
                let size = w.checked_mul(h).ok_or(JpxError::Limit("tag tree nodes"))?;
                levels
                    .try_reserve(1)
                    .map_err(|_| JpxError::Limit("tag tree allocation"))?;
                levels.push(Level {
                    width: w,
                    start: count,
                });
                count = count
                    .checked_add(size)
                    .filter(|&n| n <= 1_000_000)
                    .ok_or(JpxError::Limit("tag tree nodes"))?;
                if w == 1 && h == 1 {
                    break;
                }
                w = w.div_ceil(2);
                h = h.div_ceil(2);
            }
        }
        let mut nodes = Vec::new();
        nodes
            .try_reserve_exact(count)
            .map_err(|_| JpxError::Limit("tag tree allocation"))?;
        nodes.resize(count, Node::default());
        Ok(Self {
            nodes,
            levels,
            leaves,
        })
    }
    /// Return whether the leaf's value is strictly less than threshold.
    pub fn decode(
        &mut self,
        leaf: usize,
        threshold: u16,
        bits: &mut PacketBits<'_>,
    ) -> Result<bool, JpxError> {
        if leaf >= self.leaves {
            return Err(JpxError::Malformed("tag tree leaf"));
        }
        let first = self
            .levels
            .first()
            .ok_or(JpxError::Malformed("empty tag tree"))?;
        let (mut x, mut y) = (leaf % first.width, leaf / first.width);
        let mut path = [0usize; 33];
        for (depth, level) in self.levels.iter().enumerate() {
            let index = y
                .checked_mul(level.width)
                .and_then(|n| n.checked_add(x))
                .and_then(|n| n.checked_add(level.start))
                .ok_or(JpxError::Limit("tag tree path"))?;
            *path
                .get_mut(depth)
                .ok_or(JpxError::Limit("tag tree depth"))? = index;
            x /= 2;
            y /= 2;
        }
        let mut low = 0;
        for depth in (0..self.levels.len()).rev() {
            let index = *path
                .get(depth)
                .ok_or(JpxError::Malformed("tag tree depth"))?;
            let node = self
                .nodes
                .get_mut(index)
                .ok_or(JpxError::Malformed("tag tree node"))?;
            low = low.max(node.low);
            while low < threshold && node.value.is_none() {
                if bits.bit()? != 0 {
                    node.value = Some(low);
                } else {
                    low += 1;
                }
            }
            node.low = low;
        }
        Ok(self
            .nodes
            .get(leaf)
            .and_then(|n| n.value)
            .is_some_and(|v| v < threshold))
    }
}
