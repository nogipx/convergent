//! Run-based Fugue sequence, using the dot ordering of convergent 0.7.
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, OnceLock};

mod binary;
pub use binary::FugueTextBinaryCodec;
mod edit;
mod json;
pub use edit::{FugueOp, LamportClock};

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct Dot {
    pub counter: u64,
    pub replica: Arc<str>,
}

impl Dot {
    pub fn new(counter: u64, replica: impl Into<Arc<str>>) -> Self {
        Self {
            counter,
            replica: replica.into(),
        }
    }
    pub fn origin() -> Self {
        Self::new(0, "")
    }
    pub fn is_origin(&self) -> bool {
        self.counter == 0 && self.replica.is_empty()
    }
    fn offset(&self, n: usize) -> Self {
        Self::new(self.counter + n as u64, self.replica.clone())
    }
}

impl Ord for Dot {
    fn cmp(&self, other: &Self) -> Ordering {
        self.counter.cmp(&other.counter).then_with(|| {
            self.replica
                .encode_utf16()
                .cmp(other.replica.encode_utf16())
        })
    }
}
impl PartialOrd for Dot {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A contiguous run. Tombstone offsets are relative to its start dot.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct Block<T> {
    pub start: Dot,
    pub parent: Dot,
    pub right: bool,
    pub values: Vec<T>,
    pub deleted: BTreeSet<usize>,
}

#[derive(Clone, Debug, Default)]
struct Children {
    left: Vec<usize>,
    right: Vec<usize>,
}

#[derive(Clone, Debug)]
pub struct Fugue<T> {
    blocks: Vec<Block<T>>,
    by_replica: HashMap<Arc<str>, BTreeMap<u64, usize>>,
    children: HashMap<Dot, Children>,
    projection: OnceLock<Vec<TextPosition>>,
}

pub type TextPosition = (usize, usize);
pub type FugueText = Fugue<char>;

impl<T> Default for Fugue<T> {
    fn default() -> Self {
        Self {
            blocks: Vec::new(),
            by_replica: HashMap::new(),
            children: HashMap::new(),
            projection: OnceLock::new(),
        }
    }
}

impl<T: Clone> Fugue<T> {
    /// Runs of each author are disjoint. Only the last start at or before
    /// the end can overlap a new range without an earlier overlap too.
    fn overlapping_run(&self, start: &Dot, last: u64) -> Option<&Block<T>> {
        let (_, &index) = self
            .by_replica
            .get(&start.replica)?
            .range(..=last)
            .next_back()?;
        let run = &self.blocks[index];
        (run.start.counter + (run.values.len() - 1) as u64 >= start.counter).then_some(run)
    }

    fn add_block(&mut self, b: Block<T>) -> Result<(), &'static str> {
        if b.values.is_empty() || b.start.is_origin() {
            return Err("invalid empty Fugue run");
        }
        if b.deleted
            .last()
            .is_some_and(|&offset| offset >= b.values.len())
        {
            return Err("invalid tombstone offset");
        }
        let last = b
            .start
            .counter
            .checked_add(b.values.len() as u64 - 1)
            .ok_or("dot overflow")?;
        let index = self.blocks.len();
        if self.overlapping_run(&b.start, last).is_some() {
            return Err("overlapping Fugue dots");
        }
        let runs = self.by_replica.entry(b.start.replica.clone()).or_default();
        runs.insert(b.start.counter, index);
        let children = self.children.entry(b.parent.clone()).or_default();
        let siblings = if b.right || b.parent.is_origin() {
            &mut children.right
        } else {
            &mut children.left
        };
        let at = siblings.partition_point(|&i| self.blocks[i].start < b.start);
        siblings.insert(at, index);
        self.blocks.push(b);
        self.projection.take();
        Ok(())
    }

    pub fn locate(&self, dot: &Dot) -> Option<TextPosition> {
        let (&start, &block) = self
            .by_replica
            .get(&dot.replica)?
            .range(..=dot.counter)
            .next_back()?;
        let offset = usize::try_from(dot.counter - start).ok()?;
        (offset < self.blocks[block].values.len()).then_some((block, offset))
    }

    pub fn dot_at(&self, (block, offset): TextPosition) -> Dot {
        self.blocks[block].start.offset(offset)
    }
    pub fn value_at(&self, (block, offset): TextPosition) -> &T {
        &self.blocks[block].values[offset]
    }
    pub fn last_counter(&self) -> u64 {
        self.blocks
            .iter()
            .map(|b| b.start.counter + (b.values.len() - 1) as u64)
            .max()
            .unwrap_or(0)
    }

    /// Iterative in-order traversal. Orphans stay stored until their parent arrives.
    pub fn visible(&self) -> Vec<TextPosition> {
        self.visible_positions().to_vec()
    }

    pub fn visible_positions(&self) -> &[TextPosition] {
        self.projection.get_or_init(|| self.project())
    }

    fn project(&self) -> Vec<TextPosition> {
        enum Visit {
            Expand(usize, usize),
            Emit(usize, usize),
        }
        let mut stack = Vec::new();
        if let Some(roots) = self.children.get(&Dot::origin()) {
            stack.extend(roots.right.iter().rev().map(|&i| Visit::Expand(i, 0)));
        }
        let mut visible = Vec::new();
        while let Some(visit) = stack.pop() {
            let (block, offset) = match visit {
                Visit::Expand(b, k) => (b, k),
                Visit::Emit(b, k) => {
                    if !self.blocks[b].deleted.contains(&k) {
                        visible.push((b, k));
                    }
                    continue;
                }
            };
            let run = &self.blocks[block];
            let dot = run.start.offset(offset);
            let children = self.children.get(&dot);
            let rights = children.map_or(&[][..], |kids| kids.right.as_slice());
            if offset + 1 < run.values.len() {
                let next = run.start.offset(offset + 1);
                let split = rights.partition_point(|&i| self.blocks[i].start < next);
                stack.extend(rights[split..].iter().rev().map(|&i| Visit::Expand(i, 0)));
                stack.push(Visit::Expand(block, offset + 1));
                stack.extend(rights[..split].iter().rev().map(|&i| Visit::Expand(i, 0)));
            } else {
                stack.extend(rights.iter().rev().map(|&i| Visit::Expand(i, 0)));
            }
            stack.push(Visit::Emit(block, offset));
            if let Some(kids) = children {
                stack.extend(kids.left.iter().rev().map(|&i| Visit::Expand(i, 0)));
            }
        }
        visible
    }

    fn right_origin(&self, anchor: &Dot) -> Option<Dot> {
        let explicit = self
            .children
            .get(anchor)
            .and_then(|c| c.right.first())
            .map(|&i| self.blocks[i].start.clone());
        let continuation = self.locate(anchor).and_then(|(i, n)| {
            (n + 1 < self.blocks[i].values.len()).then(|| self.blocks[i].start.offset(n + 1))
        });
        let mut next = explicit.into_iter().chain(continuation).min()?;
        while let Some(&left) = self.children.get(&next).and_then(|c| c.left.first()) {
            next = self.blocks[left].start.clone();
        }
        Some(next)
    }

    pub fn insert_run(
        &mut self,
        anchor: &Dot,
        start: Dot,
        values: &[T],
    ) -> Result<(), &'static str> {
        if values.is_empty() {
            return Ok(());
        }
        let last = start
            .counter
            .checked_add(values.len() as u64 - 1)
            .ok_or("dot overflow")?;
        let (parent, right) = self
            .right_origin(anchor)
            .map_or_else(|| (anchor.clone(), true), |p| (p, false));
        if right
            && start.replica == parent.replica
            && parent.counter.checked_add(1) == Some(start.counter)
        {
            if let Some((i, offset)) = self.locate(&parent) {
                if offset + 1 == self.blocks[i].values.len() {
                    if self.by_replica[&start.replica]
                        .range(start.counter..=last)
                        .next()
                        .is_some()
                    {
                        return Err("overlapping Fugue dots");
                    }
                    self.blocks[i].values.extend_from_slice(values);
                    self.projection.take();
                    return Ok(());
                }
            }
        }
        self.add_block(Block {
            start,
            parent,
            right,
            values: values.to_vec(),
            deleted: BTreeSet::new(),
        })
    }

    pub fn delete(&mut self, (block, offset): TextPosition) {
        let run = &mut self.blocks[block];
        assert!(offset < run.values.len(), "invalid Fugue position");
        if run.deleted.insert(offset) {
            self.projection.take();
        }
    }

    pub fn join(&mut self, other: &Self) -> Result<(), &'static str> {
        self.merge(other)
    }

    /// Merge a delivery into this replica. Use `joined` to keep both inputs.
    pub fn merge(&mut self, other: &Self) -> Result<(), &'static str> {
        // Validate first so a malformed delivery cannot leave a partial merge.
        // A small incoming delta only needs to look up its own intervals.
        for b in &other.blocks {
            let last = b.start.counter + (b.values.len() - 1) as u64;
            if self
                .overlapping_run(&b.start, last)
                .is_some_and(|local| local.start != b.start)
            {
                return Err("overlapping Fugue dots");
            }
        }
        self.merge_blocks(other)
    }

    pub fn joined(&self, other: &Self) -> Result<Self, &'static str> {
        let mut result = self.clone();
        result.merge(other)?;
        Ok(result)
    }

    fn merge_blocks(&mut self, other: &Self) -> Result<(), &'static str> {
        self.projection.take();
        for b in &other.blocks {
            if let Some((index, _)) = self.locate(&b.start) {
                let local = &mut self.blocks[index];
                if b.values.len() > local.values.len() {
                    local
                        .values
                        .extend_from_slice(&b.values[local.values.len()..]);
                }
                local.deleted.extend(&b.deleted);
            } else {
                self.add_block(b.clone())?;
            }
        }
        Ok(())
    }

    pub fn is_live(&self, dot: &Dot) -> bool {
        self.locate(dot)
            .is_some_and(|(block, index)| !self.blocks[block].deleted.contains(&index))
    }

    pub fn shares_history(&self, other: &Self) -> bool
    where
        T: PartialEq,
    {
        let mut overlap = false;
        for b in &self.blocks {
            for (i, value) in b.values.iter().enumerate() {
                if let Some(position) = other.locate(&b.start.offset(i)) {
                    if other.value_at(position) != value {
                        return false;
                    }
                    overlap = true;
                }
            }
        }
        overlap
    }

    /// Wholly stable tombstoned runs can disappear once all replicas observed
    /// the same barrier. Retain every ancestor of a surviving run as an anchor.
    pub fn prune(&self, stable: &BTreeSet<Dot>) -> Result<Self, &'static str> {
        let mut keep = vec![false; self.blocks.len()];
        for (index, block) in self.blocks.iter().enumerate() {
            if block.deleted.len() == block.values.len()
                && (0..block.values.len()).all(|i| stable.contains(&block.start.offset(i)))
            {
                continue;
            }
            let mut cursor = Some(index);
            while let Some(i) = cursor {
                if keep[i] {
                    break;
                }
                keep[i] = true;
                cursor = self.locate(&self.blocks[i].parent).map(|pos| pos.0);
            }
        }
        let mut result = Self::default();
        for (block, keep) in self.blocks.iter().zip(keep) {
            if keep {
                result.add_block(block.clone())?;
            }
        }
        Ok(result)
    }
}

impl FugueText {
    pub fn char_at(&self, position: TextPosition) -> char {
        *self.value_at(position)
    }
    pub fn text(&self) -> String {
        self.visible()
            .into_iter()
            .map(|pos| self.char_at(pos))
            .collect()
    }
}
