use crate::{Crdt, MergeError};

/// Accumulates only local deltas. Remote deliveries update the replica state.
pub struct Mutator<C> {
    state: C,
    pending: C,
}

impl<C: Crdt> Mutator<C> {
    pub fn new(initial: C) -> Self {
        Self {
            pending: initial.empty(),
            state: initial,
        }
    }
    pub fn state(&self) -> &C {
        &self.state
    }
    pub fn pending_delta(&self) -> &C {
        &self.pending
    }
    pub fn has_pending_delta(&self) -> bool
    where
        C: PartialEq,
    {
        self.pending != self.state.empty()
    }
    /// Applies a local edit, then composes its pending delta. If only composition
    /// fails, the state includes the edit and the previous pending delta is retained.
    pub fn apply_local(&mut self, delta: &C) -> Result<(), MergeError> {
        self.state = self.state.join(delta)?;
        self.pending = self.pending.compose(delta)?;
        Ok(())
    }
    pub fn apply_remote(&mut self, delta: &C) -> Result<(), MergeError> {
        self.state = self.state.join(delta)?;
        Ok(())
    }
    pub fn flush_delta(&mut self) -> C {
        std::mem::replace(&mut self.pending, self.state.empty())
    }
    pub fn discard_pending_delta(&mut self) {
        self.pending = self.state.empty();
    }
}
