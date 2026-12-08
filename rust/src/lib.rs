// SPDX-FileCopyrightText: 2026 Karim "nogipx" Mamatkazin <nogipx@gmail.com>
// SPDX-License-Identifier: MIT

#![doc = include_str!("../README.md")]

mod clock;
pub mod codec;
mod collections;
mod field;
pub mod fugue;
mod map;
mod mutator;
mod register;

pub use clock::{CausalContext, Hlc};
pub use collections::{DotSet, DotSetWire, GSet, OrSet, PnCounter};
pub use field::{CrdtFieldType, CrdtMapField};
pub use map::{Crdt, CrdtFieldTypeMismatch, CrdtMap, MapKey, MergeError, MergeFailure};
pub use mutator::Mutator;
pub use register::{LwwRegister, MvRegister, TaggedValue};

/// Stable dots may be discarded after every active replica has observed them.
pub trait Pruneable {
    type Stable;
    fn pruned(&self, stable: &Self::Stable) -> Self;
}

impl<T: Clone + Eq + std::hash::Hash> Pruneable for OrSet<T> {
    type Stable = DotSet;
    fn pruned(&self, stable: &DotSet) -> Self {
        let mut next = self.clone();
        next.prune(stable);
        next
    }
}
