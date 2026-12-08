use crate::{GSet, LwwRegister, MvRegister, OrSet, PnCounter};
use indexmap::IndexMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::{any::Any, rc::Rc};

/// An enclosing document key, retained with its original Rust type.
#[derive(Clone)]
pub struct MapKey(Rc<dyn ErasedKey>);
trait ErasedKey: fmt::Debug {
    fn value(&self) -> &dyn Any;
    fn equals(&self, other: &dyn Any) -> bool;
}
impl<K: Eq + fmt::Debug + 'static> ErasedKey for K {
    fn value(&self) -> &dyn Any {
        self
    }
    fn equals(&self, other: &dyn Any) -> bool {
        other.downcast_ref::<K>() == Some(self)
    }
}
impl MapKey {
    pub fn downcast_ref<K: 'static>(&self) -> Option<&K> {
        self.0.as_ref().value().downcast_ref()
    }
}
impl fmt::Debug for MapKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl PartialEq for MapKey {
    fn eq(&self, other: &Self) -> bool {
        self.0.equals(other.0.as_ref().value())
    }
}
impl Eq for MapKey {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeError {
    pub path: Vec<MapKey>,
    pub cause: MergeFailure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeFailure {
    InvalidState(String),
    FieldTypeMismatch(Box<CrdtFieldTypeMismatch>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrdtFieldTypeMismatch {
    pub expected_id: String,
    pub actual_id: String,
    pub expected_state: &'static str,
    pub actual_state: &'static str,
}

impl MergeError {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            path: Vec::new(),
            cause: MergeFailure::InvalidState(reason.into()),
        }
    }
    pub(crate) fn mismatch(
        expected_id: &str,
        expected_state: &'static str,
        actual_id: &str,
        actual_state: &'static str,
    ) -> Self {
        Self {
            path: Vec::new(),
            cause: MergeFailure::FieldTypeMismatch(Box::new(CrdtFieldTypeMismatch {
                expected_id: expected_id.to_owned(),
                actual_id: actual_id.to_owned(),
                expected_state,
                actual_state,
            })),
        }
    }
    fn at<K: Eq + Clone + fmt::Debug + 'static>(mut self, key: &K) -> Self {
        if matches!(self.cause, MergeFailure::FieldTypeMismatch(_)) {
            self.path.insert(0, MapKey(Rc::new(key.clone())));
        }
        self
    }
}
impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.cause {
            MergeFailure::InvalidState(reason) => f.write_str(reason)?,
            MergeFailure::FieldTypeMismatch(e) => write!(
                f,
                "expected {} ({}), got {} ({})",
                e.expected_id, e.expected_state, e.actual_id, e.actual_state
            )?,
        }
        if !self.path.is_empty() {
            write!(f, " at {:?}", self.path)?;
        }
        Ok(())
    }
}
impl std::error::Error for MergeError {}

/// A custom Rust field supplies its merge and, when needed, delta composition.
pub trait Crdt: Clone {
    fn empty(&self) -> Self;
    /// Merges two states. A field type mismatch in a map
    /// includes the path to the incompatible key in [`MergeError::path`].
    ///
    /// ```
    /// use convergent::{Crdt, CrdtFieldType, CrdtMap, MergeError, MergeFailure, OrSet, PnCounter};
    ///
    /// let tags = CrdtFieldType::<OrSet<String>>::new("tags");
    /// let count = CrdtFieldType::<PnCounter>::new("count");
    /// let local = CrdtMap::delta_put("labels", tags.wrap(OrSet::default()));
    /// let incoming = CrdtMap::delta_put("labels", count.wrap(PnCounter::default()));
    ///
    /// let result = local.join(&incoming);
    /// assert!(matches!(
    ///     result,
    ///     Err(MergeError { cause: MergeFailure::FieldTypeMismatch(_), .. })
    /// ));
    /// ```
    fn join(&self, other: &Self) -> Result<Self, MergeError>;

    /// Combines local deltas before transmission. Override this method when
    /// local composition differs from merging peer state.
    fn compose(&self, delta: &Self) -> Result<Self, MergeError> {
        self.join(delta)
    }

    /// Alias for [`join`](Self::join).
    fn try_join(&self, other: &Self) -> Result<Self, MergeError> {
        self.join(other)
    }

    /// Alias for [`compose`](Self::compose).
    fn try_compose(&self, delta: &Self) -> Result<Self, MergeError> {
        self.compose(delta)
    }
}

impl<T: PartialEq + Clone> Crdt for MvRegister<T> {
    fn empty(&self) -> Self {
        Self::default()
    }
    fn join(&self, other: &Self) -> Result<Self, MergeError> {
        Ok(self.join(other))
    }
}
impl<T: PartialEq + Clone + 'static> Crdt for LwwRegister<T> {
    fn empty(&self) -> Self {
        Self::default()
    }
    fn join(&self, other: &Self) -> Result<Self, MergeError> {
        Ok(self.join(other))
    }
}
impl<T: Eq + Hash + Clone> Crdt for OrSet<T> {
    fn empty(&self) -> Self {
        Self::default()
    }
    fn join(&self, other: &Self) -> Result<Self, MergeError> {
        Ok(self.join(other))
    }
}
impl<T: Eq + Hash + Clone> Crdt for GSet<T> {
    fn empty(&self) -> Self {
        Self::new()
    }
    fn join(&self, other: &Self) -> Result<Self, MergeError> {
        Ok(self.join(other))
    }
}
impl<T: Ord + Clone> Crdt for std::collections::BTreeSet<T> {
    fn empty(&self) -> Self {
        Self::new()
    }
    fn join(&self, other: &Self) -> Result<Self, MergeError> {
        Ok(self.union(other).cloned().collect())
    }
}
impl Crdt for PnCounter {
    fn empty(&self) -> Self {
        Self::default()
    }
    fn join(&self, other: &Self) -> Result<Self, MergeError> {
        let mut next = self.clone();
        PnCounter::join(&mut next, other);
        Ok(next)
    }
}

#[derive(Clone, Debug)]
pub struct CrdtMap<K, V>(pub IndexMap<K, V>);

impl<K: Eq + Hash, V: PartialEq> PartialEq for CrdtMap<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<K: Eq + Hash, V: Eq> Eq for CrdtMap<K, V> {}
impl<K: Hash, V: Hash> Hash for CrdtMap<K, V> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        crate::collections::hash_unordered(self.0.iter(), state);
    }
}

impl<K, V> Default for CrdtMap<K, V> {
    fn default() -> Self {
        Self(IndexMap::new())
    }
}

impl<K: Eq + Hash + Clone + fmt::Debug + 'static, V: Crdt> CrdtMap<K, V> {
    pub fn delta_put(key: K, value: V) -> Self {
        Self(IndexMap::from([(key, value)]))
    }
    /// Inserts a value or merges it with the value at the same key.
    ///
    /// If the merge fails, the existing value is retained.
    pub fn put(&mut self, key: K, value: V) -> Result<(), MergeError> {
        use indexmap::map::Entry;
        match self.0.entry(key) {
            Entry::Vacant(slot) => {
                slot.insert(value);
            }
            Entry::Occupied(mut slot) => {
                let joined = slot.get().join(&value).map_err(|err| err.at(slot.key()))?;
                slot.insert(joined);
            }
        }
        Ok(())
    }
    /// Alias for [`put`](Self::put).
    pub fn try_put(&mut self, key: K, value: V) -> Result<(), MergeError> {
        self.put(key, value)
    }
    fn merge(
        &self,
        other: &Self,
        combine: fn(&V, &V) -> Result<V, MergeError>,
    ) -> Result<Self, MergeError> {
        let mut fields = self.0.clone();
        for (key, value) in &other.0 {
            let merged = match fields.get(key) {
                Some(current) => combine(current, value).map_err(|err| err.at(key))?,
                None => value.clone(),
            };
            fields.insert(key.clone(), merged);
        }
        Ok(Self(fields))
    }
}
impl<K: Eq + Hash + Clone + fmt::Debug + 'static, V: Crdt> Crdt for CrdtMap<K, V> {
    fn empty(&self) -> Self {
        Self::default()
    }
    fn join(&self, other: &Self) -> Result<Self, MergeError> {
        self.merge(other, Crdt::join)
    }
    fn compose(&self, other: &Self) -> Result<Self, MergeError> {
        self.merge(other, Crdt::compose)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn map_of_counter_deltas_is_idempotent() -> Result<(), MergeError> {
        let total = PnCounter::default();
        let first = total.delta("phone", 2, 0);
        let second = first.delta("phone", 3, 0);
        let mut a = CrdtMap::default();
        a.put("counter", first)?;
        let mut b = CrdtMap::default();
        b.put("counter", second)?;
        let result = a.compose(&b)?.join(&b)?;
        assert_eq!(result.0["counter"].value(), 5);
        Ok(())
    }
}
