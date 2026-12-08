use super::{Block, Dot, Fugue};
use crate::{Crdt, MergeError, Pruneable};
use std::collections::BTreeSet;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct LamportClock {
    pub replica: Arc<str>,
    counter: u64,
}

impl LamportClock {
    pub fn new(replica: impl Into<Arc<str>>, counter: u64) -> Self {
        Self {
            replica: replica.into(),
            counter,
        }
    }
    pub fn value(&self) -> u64 {
        self.counter
    }
    pub fn tick(&mut self) -> Result<Dot, &'static str> {
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or("Lamport clock exhausted")?;
        Ok(Dot::new(self.counter, self.replica.clone()))
    }
    pub fn observe(&mut self, counter: u64) {
        self.counter = self.counter.max(counter);
    }
    pub fn observe_all(&mut self, dots: impl IntoIterator<Item = Dot>) {
        for dot in dots {
            self.observe(dot.counter);
        }
    }
}

#[derive(Clone, Debug)]
pub enum FugueOp<T> {
    Insert { at: isize, value: T },
    RemoveAt(isize),
}

impl<T: Clone> Fugue<T> {
    pub fn raw_blocks(&self) -> Vec<&Block<T>> {
        let mut blocks: Vec<_> = self.blocks.iter().collect();
        blocks.sort_unstable_by(|a, b| a.start.cmp(&b.start));
        blocks
    }
    pub fn from_raw_blocks(
        blocks: impl IntoIterator<Item = Block<T>>,
    ) -> Result<Self, &'static str> {
        let mut tree = Self::default();
        for block in blocks {
            tree.add_block(block)?;
        }
        Ok(tree)
    }
    pub fn dots(&self) -> impl Iterator<Item = Dot> + '_ {
        self.blocks
            .iter()
            .flat_map(|b| (0..b.values.len()).map(|i| b.start.offset(i)))
    }
    pub fn values(&self) -> Vec<&T> {
        self.visible_positions()
            .iter()
            .map(|pos| self.value_at(*pos))
            .collect()
    }
    pub fn len(&self) -> usize {
        self.visible_positions().len()
    }
    pub fn is_empty(&self) -> bool {
        self.visible_positions().is_empty()
    }
    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }
    pub fn element_count(&self) -> usize {
        self.blocks.iter().map(|b| b.values.len()).sum()
    }
    pub fn orphan_block_count(&self) -> usize {
        self.blocks
            .iter()
            .filter(|b| !b.parent.is_origin() && self.locate(&b.parent).is_none())
            .count()
    }
    pub fn position_at(&self, index: usize) -> Option<Dot> {
        self.visible_positions()
            .get(index)
            .map(|pos| self.dot_at(*pos))
    }
    pub fn index_of(&self, dot: &Dot) -> Option<usize> {
        let pos = self.locate(dot)?;
        self.visible_positions().iter().position(|p| p == &pos)
    }
    pub fn value_at_dot(&self, dot: &Dot) -> Option<&T> {
        self.locate(dot).map(|p| self.value_at(p))
    }
    pub fn insert_after(&mut self, anchor: &Dot, value: T, dot: Dot) -> Result<Dot, &'static str> {
        self.insert_run(anchor, dot.clone(), &[value])?;
        Ok(self.blocks[self.locate(&dot).unwrap().0].start.clone())
    }
    pub fn insert(&mut self, at: isize, value: T, dot: Dot) -> Result<Dot, &'static str> {
        let visible = self.visible_positions();
        let index = (at.max(0) as usize).min(visible.len());
        let anchor = index
            .checked_sub(1)
            .map(|i| self.dot_at(visible[i]))
            .unwrap_or_else(Dot::origin);
        let mut projection = self.projection.take().unwrap();
        let start = self.insert_after(&anchor, value, dot.clone())?;
        if !self.children.contains_key(&dot) {
            projection.insert(index, self.locate(&dot).unwrap());
            self.projection = projection.into();
        }
        Ok(start)
    }
    pub fn delete_dot(&mut self, dot: &Dot) -> Option<Dot> {
        let pos = self.locate(dot)?;
        self.delete(pos);
        Some(self.blocks[pos.0].start.clone())
    }
    pub fn delete_at(&mut self, index: usize) -> Option<Dot> {
        let pos = *self.visible_positions().get(index)?;
        self.projection.get_mut().unwrap().remove(index);
        self.blocks[pos.0].deleted.insert(pos.1);
        Some(self.blocks[pos.0].start.clone())
    }

    /// Returns only runs touched by the batch, including tombstones and their original start dots.
    pub fn apply_ops(
        &mut self,
        ops: impl IntoIterator<Item = FugueOp<T>>,
        clock: &mut LamportClock,
    ) -> Result<Self, &'static str> {
        let ops: Vec<_> = ops.into_iter().collect();
        let inserts = ops
            .iter()
            .filter(|op| matches!(op, FugueOp::Insert { .. }))
            .count() as u64;
        if inserts > 0 {
            let end = clock
                .counter
                .checked_add(inserts)
                .ok_or("Lamport clock exhausted")?;
            let first = Dot::new(clock.counter + 1, clock.replica.clone());
            if self.overlapping_run(&first, end).is_some() {
                return Err("Lamport clock would reuse a stored dot");
            }
        }
        let mut touched = BTreeSet::new();
        for op in ops {
            match op {
                FugueOp::Insert { at, value } => {
                    touched.insert(self.insert(at, value, clock.tick()?)?);
                }
                FugueOp::RemoveAt(at) if at >= 0 => {
                    if let Some(start) = self.delete_at(at as usize) {
                        touched.insert(start);
                    }
                }
                FugueOp::RemoveAt(_) => {}
            }
        }
        Self::from_raw_blocks(
            touched
                .iter()
                .map(|start| self.blocks[self.locate(start).unwrap().0].clone()),
        )
    }
}

impl<T: PartialEq> PartialEq for Fugue<T> {
    fn eq(&self, other: &Self) -> bool {
        self.blocks.len() == other.blocks.len()
            && self.blocks.iter().all(|block| {
                other
                    .by_replica
                    .get(&block.start.replica)
                    .and_then(|runs| runs.get(&block.start.counter))
                    .is_some_and(|&index| *block == other.blocks[index])
            })
    }
}
impl<T: Eq> Eq for Fugue<T> {}
impl<T: Clone + std::hash::Hash> std::hash::Hash for Fugue<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.raw_blocks().hash(state);
    }
}

impl<T: Clone> Crdt for Fugue<T> {
    fn empty(&self) -> Self {
        Self::default()
    }
    fn join(&self, other: &Self) -> Self {
        self.joined(other).expect("incompatible Fugue histories")
    }
    fn try_join(&self, other: &Self) -> Result<Self, MergeError> {
        self.joined(other).map_err(MergeError::new)
    }
    fn try_compose(&self, other: &Self) -> Result<Self, MergeError> {
        self.try_join(other)
    }
}
impl<T: Clone> Pruneable for Fugue<T> {
    type Stable = BTreeSet<Dot>;
    fn pruned(&self, stable: &Self::Stable) -> Self {
        self.prune(stable).expect("valid Fugue runs")
    }
}
