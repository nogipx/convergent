use crate::{CausalContext, Hlc};

#[derive(Clone, Debug)]
pub struct TaggedValue<T> {
    pub value: T,
    pub clock: Hlc,
    pub context: CausalContext,
}
impl<T: PartialEq> PartialEq for TaggedValue<T> {
    fn eq(&self, other: &Self) -> bool {
        self.clock == other.clock && self.value == other.value
    }
}
impl<T: Eq> Eq for TaggedValue<T> {}
impl<T: std::hash::Hash> std::hash::Hash for TaggedValue<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.clock.hash(state);
        self.value.hash(state);
    }
}

#[derive(Clone, Debug)]
pub struct MvRegister<T>(Vec<TaggedValue<T>>);

impl<T: PartialEq> PartialEq for MvRegister<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self.0.iter().all(|head| {
                other
                    .0
                    .iter()
                    .any(|peer| head == peer && head.context == peer.context)
            })
    }
}
impl<T: Eq> Eq for MvRegister<T> {}

impl<T: std::hash::Hash> std::hash::Hash for MvRegister<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        use std::hash::{DefaultHasher, Hasher};
        let mut hashes = Vec::with_capacity(self.0.len());
        for head in &self.0 {
            let mut item = DefaultHasher::new();
            head.hash(&mut item);
            head.context.hash(&mut item);
            hashes.push(item.finish());
        }
        hashes.sort_unstable();
        hashes.hash(state);
    }
}

impl<T> Default for MvRegister<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> MvRegister<T> {
    pub fn heads(&self) -> &[TaggedValue<T>] {
        &self.0
    }

    pub fn into_heads(self) -> Vec<TaggedValue<T>> {
        self.0
    }

    /// Builds a register from writes whose identities were deduplicated by the caller.
    fn from_distinct_heads(values: Vec<TaggedValue<T>>) -> Self {
        let visible: Vec<_> = values
            .iter()
            .map(|head| {
                !values
                    .iter()
                    .any(|peer| peer.clock != head.clock && peer.context.contains(&head.clock))
            })
            .collect();
        Self(
            values
                .into_iter()
                .zip(visible)
                .filter_map(|(head, live)| live.then_some(head))
                .collect(),
        )
    }

    pub fn observed(&self) -> CausalContext {
        let mut seen = CausalContext::default();
        for head in &self.0 {
            seen.merge(&head.context);
            seen.advance(&head.clock);
        }
        seen
    }

    pub fn single(value: T, clock: Hlc, context: CausalContext) -> Self {
        Self(vec![TaggedValue {
            value,
            clock,
            context,
        }])
    }

    pub fn single_value(&self) -> Option<&T> {
        match self.0.as_slice() {
            [head] => Some(&head.value),
            _ => None,
        }
    }

    pub fn has_conflict(&self) -> bool {
        self.0.len() > 1
    }

    /// Supplies payload identity for applications that key immutable writes by stamp.
    pub fn write_with_identity(
        &mut self,
        value: T,
        clock: Hlc,
        seen: &CausalContext,
        same_value: impl Fn(&T, &T) -> bool,
    ) {
        let mut context = seen.clone();
        self.0.retain(|head| {
            if seen.contains(&head.clock) {
                context.merge(&head.context);
                context.advance(&head.clock);
                false
            } else {
                true
            }
        });
        if self
            .0
            .iter()
            .any(|head| head.clock == clock && same_value(&head.value, &value))
        {
            return;
        }
        self.0.push(TaggedValue {
            value,
            clock,
            context,
        });
    }
}

impl<T: PartialEq> MvRegister<T> {
    pub fn write(&mut self, value: T, clock: Hlc, seen: &CausalContext) {
        self.write_with_identity(value, clock, seen, T::eq)
    }

    pub fn from_heads(values: Vec<TaggedValue<T>>) -> Self {
        Self::from_heads_with_identity(values, T::eq)
    }
}

impl<T> MvRegister<T> {
    pub fn from_heads_with_identity(
        values: Vec<TaggedValue<T>>,
        same_value: impl Fn(&T, &T) -> bool,
    ) -> Self {
        let mut distinct: Vec<TaggedValue<T>> = Vec::new();
        for head in values {
            if !distinct
                .iter()
                .any(|v| v.clock == head.clock && same_value(&v.value, &head.value))
            {
                distinct.push(head);
            }
        }
        Self::from_distinct_heads(distinct)
    }
}

impl<T: PartialEq + Clone> MvRegister<T> {
    pub fn join(&self, other: &Self) -> Self {
        let mut heads = self.0.clone();
        for incoming in &other.0 {
            if let Some(index) = heads
                .iter()
                .position(|head| head.clock == incoming.clock && head.value == incoming.value)
            {
                if !heads[index].context.dominates(&incoming.context) {
                    let mut head = heads.remove(index);
                    head.context.merge(&incoming.context);
                    heads.push(head);
                }
            } else {
                heads.push(incoming.clone());
            }
        }
        Self::from_distinct_heads(heads)
    }

    /// The winner inherits knowledge from both inputs, including observations
    /// from a head the MV join has already retired.
    pub fn join_lww(&self, other: &Self) -> Self
    where
        T: 'static,
    {
        self.join(other).collapse(self.0.iter().chain(&other.0))
    }

    fn winner(&self) -> Option<&TaggedValue<T>> {
        self.0
            .iter()
            .reduce(|a, b| if b.clock > a.clock { b } else { a })
    }

    fn collapse<'a>(&self, observations: impl Iterator<Item = &'a TaggedValue<T>>) -> Self
    where
        T: 'static,
    {
        let Some(mut winner) = self.winner().cloned() else {
            return Self::default();
        };
        for head in observations {
            if head.clock != winner.clock || !crate::codec::dart_equals(&head.value, &winner.value)
            {
                winner.context.merge(&head.context);
                winner.context.advance(&head.clock);
            }
        }
        Self(vec![winner])
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct LwwRegister<T>(pub MvRegister<T>);

impl<T> Default for LwwRegister<T> {
    fn default() -> Self {
        Self(MvRegister::default())
    }
}

impl<T> LwwRegister<T> {
    pub fn single(value: T, clock: Hlc, seen: CausalContext) -> Self {
        Self(MvRegister::single(value, clock, seen))
    }
}

impl<T: PartialEq + Clone> LwwRegister<T> {
    pub fn value(&self) -> Option<&T> {
        self.0.winner().map(|head| &head.value)
    }
    pub fn hlc(&self) -> Option<&Hlc> {
        self.0.winner().map(|head| &head.clock)
    }
    pub fn write(&mut self, value: T, clock: Hlc, seen: &CausalContext)
    where
        T: 'static,
    {
        self.0.write(value, clock, seen);
        self.0 = self.0.collapse(self.0.heads().iter());
    }
    pub fn join(&self, other: &Self) -> Self
    where
        T: 'static,
    {
        Self(self.0.join_lww(&other.0))
    }
}
