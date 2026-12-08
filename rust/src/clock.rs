use indexmap::IndexMap;
use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct Hlc {
    pub millis: i64,
    pub counter: i64,
    pub node: String,
}

impl Hlc {
    pub fn now(node: impl Into<String>) -> Self {
        let now = std::time::SystemTime::now();
        let millis = match now.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_millis() as i64,
            Err(e) => -(e.duration().as_millis() as i64),
        };
        Self::new(millis, 0, node)
    }
    pub fn new(millis: i64, counter: i64, node: impl Into<String>) -> Self {
        Self {
            millis,
            counter,
            node: node.into(),
        }
    }

    pub fn increment(&self, wall_ms: i64) -> Self {
        let (millis, counter) = if wall_ms > self.millis {
            (wall_ms, 0)
        } else {
            (self.millis, self.counter.wrapping_add(1))
        };
        Self::new(millis, counter, self.node.clone())
    }

    pub fn receive(&self, remote: &Self, wall_ms: i64, max_skew: Option<i64>) -> Self {
        let (remote_ms, remote_counter) = if remote.millis != wall_ms
            && max_skew.is_some_and(|skew| remote.millis > wall_ms.wrapping_add(skew))
        {
            (wall_ms, 0)
        } else {
            (remote.millis, remote.counter)
        };
        let millis = wall_ms.max(self.millis).max(remote_ms);
        let counter = match (millis == self.millis, millis == remote_ms) {
            (true, true) => self.counter.max(remote_counter).wrapping_add(1),
            (true, false) => self.counter.wrapping_add(1),
            (false, true) => remote_counter.wrapping_add(1),
            (false, false) => 0,
        };
        Self::new(millis, counter, self.node.clone())
    }
}

impl Ord for Hlc {
    fn cmp(&self, other: &Self) -> Ordering {
        self.millis
            .cmp(&other.millis)
            .then(self.counter.cmp(&other.counter))
            // String.compareTo in Dart compares UTF-16 code units.
            .then_with(|| self.node.encode_utf16().cmp(other.node.encode_utf16()))
    }
}

impl PartialOrd for Hlc {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Hlc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}-{}", self.millis, self.counter, self.node)
    }
}

impl FromStr for Hlc {
    type Err = &'static str;
    fn from_str(packed: &str) -> Result<Self, Self::Err> {
        let mut fields = packed.splitn(3, '-');
        let mut number = || {
            let token = fields.next().ok_or("invalid HLC")?.trim();
            let unsigned = token.strip_prefix('+').unwrap_or(token);
            if let Some(hex) = unsigned
                .strip_prefix("0x")
                .or_else(|| unsigned.strip_prefix("0X"))
            {
                // Dart VM int.parse accepts unsigned hexadecimal bit patterns.
                if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return Err("invalid HLC");
                }
                u64::from_str_radix(hex, 16)
                    .map(|bits| bits as i64)
                    .map_err(|_| "invalid HLC")
            } else {
                token.parse::<i64>().map_err(|_| "invalid HLC")
            }
        };
        let (millis, counter) = (number()?, number()?);
        Ok(Self::new(
            millis,
            counter,
            fields.next().ok_or("missing HLC node")?,
        ))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CausalContext(IndexMap<String, Hlc>);

impl std::hash::Hash for CausalContext {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        crate::collections::hash_unordered(self.0.iter(), state)
    }
}

impl CausalContext {
    pub fn from_entries(entries: impl IntoIterator<Item = (String, Hlc)>) -> Self {
        Self(entries.into_iter().collect())
    }
    pub fn entries(&self) -> &IndexMap<String, Hlc> {
        &self.0
    }
    pub fn is_concurrent_with(&self, other: &Self) -> bool {
        !self.dominates(other) && !other.dominates(self)
    }
    pub fn advance(&mut self, clock: &Hlc) {
        self.observe(&clock.node, clock);
    }

    fn observe(&mut self, node: &str, clock: &Hlc) {
        if self.0.get(node).is_none_or(|old| old < clock) {
            self.0.insert(node.into(), clock.clone());
        }
    }

    pub fn merge(&mut self, other: &Self) {
        for (node, clock) in &other.0 {
            self.observe(node, clock);
        }
    }

    pub fn contains(&self, clock: &Hlc) -> bool {
        self.0.get(&clock.node).is_some_and(|ours| ours >= clock)
    }

    pub fn dominates(&self, other: &Self) -> bool {
        other
            .0
            .iter()
            .all(|(node, clock)| self.0.get(node).is_some_and(|ours| ours >= clock))
    }
}

impl fmt::Display for CausalContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut entries: Vec<_> = self.0.iter().collect();
        entries.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
        for (i, (node, clock)) in entries.into_iter().enumerate() {
            if i != 0 {
                f.write_str(";")?;
            }
            write!(f, "{node}={clock}")?;
        }
        Ok(())
    }
}

impl FromStr for CausalContext {
    type Err = &'static str;
    fn from_str(packed: &str) -> Result<Self, Self::Err> {
        let mut entries = IndexMap::new();
        if !packed.is_empty() {
            for entry in packed.split(';') {
                let (node, clock) = entry.split_once('=').ok_or("invalid causal context")?;
                entries.insert(node.into(), clock.parse()?);
            }
        }
        Ok(Self(entries))
    }
}
