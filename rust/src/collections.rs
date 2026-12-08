use crate::Hlc;
use indexmap::{IndexMap, IndexSet};
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};

pub type DotSet = BTreeSet<Hlc>;
/// Grow-only set. Iteration follows the order in which values were first seen.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(
    transparent,
    bound(deserialize = "T: serde::Deserialize<'de> + Eq + Hash")
)]
pub struct GSet<T>(IndexSet<T>);

impl<T> GSet<T> {
    pub fn new() -> Self {
        Self(IndexSet::new())
    }
}
impl<T> Default for GSet<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> std::ops::Deref for GSet<T> {
    type Target = IndexSet<T>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl<T: Eq + Hash> GSet<T> {
    /// Set union, preserving the order in which values were first seen.
    #[must_use = "join returns a new set"]
    pub fn join(&self, other: &Self) -> Self
    where
        T: Clone,
    {
        self.iter().chain(other.iter()).cloned().collect()
    }

    pub fn insert(&mut self, value: T) -> bool {
        self.0.insert(value)
    }
}
impl<T: Eq + Hash> FromIterator<T> for GSet<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}
impl<T> IntoIterator for GSet<T> {
    type Item = T;
    type IntoIter = indexmap::set::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}
impl<'a, T> IntoIterator for &'a GSet<T> {
    type Item = &'a T;
    type IntoIter = indexmap::set::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
impl<T: Eq + Hash, const N: usize> From<[T; N]> for GSet<T> {
    fn from(items: [T; N]) -> Self {
        items.into_iter().collect()
    }
}
impl<T: Eq + Hash> PartialEq for GSet<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<T: Eq + Hash> Eq for GSet<T> {}
impl<T: Hash> Hash for GSet<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_unordered(self.iter(), state)
    }
}
pub(crate) fn hash_unordered<T: Hash, H: Hasher>(
    items: impl ExactSizeIterator<Item = T>,
    state: &mut H,
) {
    items.len().hash(state);
    let mut combined = 0;
    for item in items {
        let mut entry = DefaultHasher::new();
        item.hash(&mut entry);
        combined ^= entry.finish();
    }
    combined.hash(state);
}

pub trait DotSetWire: Sized {
    fn pack(&self) -> String;
    fn unpack(s: &str) -> Result<Self, &'static str>;
}
impl DotSetWire for DotSet {
    fn pack(&self) -> String {
        self.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(";")
    }
    fn unpack(s: &str) -> Result<Self, &'static str> {
        if s.is_empty() {
            return Ok(Self::new());
        }
        s.split(';').map(str::parse).collect()
    }
}

/// Observed removals keep individual dots, including gaps in each author's clock.
#[derive(Clone, Debug)]
pub struct OrSet<T> {
    pub dots: IndexSet<(T, Hlc)>,
    pub context: DotSet,
}

impl<T> Default for OrSet<T> {
    fn default() -> Self {
        Self {
            dots: IndexSet::new(),
            context: DotSet::new(),
        }
    }
}

impl<T: Eq + Hash> PartialEq for OrSet<T> {
    fn eq(&self, other: &Self) -> bool {
        self.dots == other.dots && self.context == other.context
    }
}
impl<T: Eq + Hash> Eq for OrSet<T> {}
impl<T: Hash> Hash for OrSet<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_unordered(self.dots.iter(), state);
        self.context.hash(state);
    }
}
impl<T: Eq + Hash + Clone> OrSet<T> {
    pub fn delta_add(value: T, stamp: Hlc) -> Self {
        let mut delta = Self::default();
        delta.add(value, stamp);
        delta
    }

    pub fn values(&self) -> IndexSet<&T> {
        self.dots.iter().map(|(value, _)| value).collect()
    }
    pub fn add(&mut self, value: T, stamp: Hlc) {
        if self.dots.insert((value, stamp.clone())) {
            self.context.insert(stamp);
        }
    }

    pub fn contains(&self, value: &T) -> bool
    where
        T: 'static,
    {
        self.dots
            .iter()
            .any(|(member, _)| crate::codec::dart_equals(member, value))
    }

    pub fn remove(&mut self, value: &T)
    where
        T: 'static,
    {
        self.dots
            .retain(|(member, _)| !crate::codec::dart_equals(member, value));
    }

    pub fn delta_remove(&self, value: &T) -> Self
    where
        T: 'static,
    {
        Self {
            dots: IndexSet::new(),
            context: self
                .dots
                .iter()
                .filter(|(v, _)| crate::codec::dart_equals(v, value))
                .map(|(_, stamp)| stamp.clone())
                .collect(),
        }
    }

    pub fn join(&self, other: &Self) -> Self {
        let surviving =
            |peer: &Self, dot: &(T, Hlc)| peer.dots.contains(dot) || !peer.context.contains(&dot.1);
        let dots = self
            .dots
            .iter()
            .filter(|dot| surviving(other, dot))
            .chain(other.dots.iter().filter(|dot| surviving(self, dot)))
            .cloned()
            .collect();
        Self {
            dots,
            context: self.context.union(&other.context).cloned().collect(),
        }
    }

    pub fn prune(&mut self, stable: &DotSet) {
        let live: DotSet = self.dots.iter().map(|(_, h)| h.clone()).collect();
        self.context
            .retain(|dot| !stable.contains(dot) || live.contains(dot));
    }
}

/// Positive and negative per-author totals. A delta carries the new total.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PnCounter(pub IndexMap<String, (i64, i64)>);
impl Hash for PnCounter {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_unordered(self.0.iter(), state)
    }
}

impl PnCounter {
    pub fn increment(&mut self, clock: &Hlc, amount: u64) {
        if amount > 0 {
            let totals = self.0.entry(clock.node.clone()).or_default();
            totals.0 = totals.0.wrapping_add_unsigned(amount);
        }
    }
    pub fn decrement(&mut self, clock: &Hlc, amount: u64) {
        if amount > 0 {
            let totals = self.0.entry(clock.node.clone()).or_default();
            totals.1 = totals.1.wrapping_add_unsigned(amount);
        }
    }
    pub fn delta(&self, node: &str, positive: u64, negative: u64) -> Self {
        let (p, n) = self.0.get(node).copied().unwrap_or_default();
        Self(IndexMap::from([(
            node.to_owned(),
            (
                p.wrapping_add_unsigned(positive),
                n.wrapping_add_unsigned(negative),
            ),
        )]))
    }
    pub fn join(&mut self, other: &Self) {
        for (node, totals) in &mut self.0 {
            if (totals.0 < 0 || totals.1 < 0) && !other.0.contains_key(node) {
                *totals = (totals.0.max(0), totals.1.max(0));
            }
        }
        for (node, &(p, n)) in &other.0 {
            let totals = self.0.entry(node.clone()).or_default();
            *totals = (totals.0.max(p), totals.1.max(n));
        }
    }
    pub fn value(&self) -> i64 {
        self.0
            .values()
            .fold(0_i64, |sum, &(p, n)| sum.wrapping_add(p).wrapping_sub(n))
    }
}
