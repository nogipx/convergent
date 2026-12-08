use super::{Block, Dot, Fugue, FugueText};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], &'static str> {
        let (data, rest) = self
            .0
            .split_at_checked(count)
            .ok_or("truncated Fugue block")?;
        self.0 = rest;
        Ok(data)
    }
    fn number(&mut self) -> Result<u64, &'static str> {
        let mut result = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.take(1)?[0];
            if shift == 63 && byte > 1 {
                return Err("Fugue varint overflow");
            }
            result |= u64::from(byte & 0x7f) << shift;
            if byte < 128 {
                return Ok(result);
            }
        }
        Err("Fugue varint overflow")
    }
    fn count(&mut self) -> Result<usize, &'static str> {
        self.number()?
            .try_into()
            .map_err(|_| "Fugue length overflow")
    }
    fn string(&mut self) -> Result<&'a str, &'static str> {
        let n = self.count()?;
        let s = std::str::from_utf8(self.take(n)?).map_err(|_| "invalid Fugue UTF-8")?;
        // dart:convert's UTF-8 decoder consumes an initial byte-order mark.
        Ok(s.strip_prefix('\u{feff}').unwrap_or(s))
    }
}

fn number(out: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        out.push((n as u8 & 127) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn string(out: &mut Vec<u8>, s: &str) {
    number(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

impl FugueText {
    /// Returns the length consumed, since a file snapshot can have an extension
    /// after the Fugue bytes. A document-field payload normally has no tail.
    pub fn decode(bytes: &[u8]) -> Result<(Self, usize), &'static str> {
        decode_runs(bytes, |c| c)
    }

    pub fn encode(&self) -> Vec<u8> {
        encode_runs(self, |run| run.iter().collect())
    }
}

/// v1 string-run codec. Each element must be one Unicode scalar to round-trip.
pub struct FugueTextBinaryCodec;
impl FugueTextBinaryCodec {
    pub fn encode(&self, tree: &Fugue<String>) -> Vec<u8> {
        encode_runs(tree, |run| run.concat())
    }
    pub fn decode(&self, bytes: &[u8]) -> Result<Fugue<String>, &'static str> {
        decode_runs(bytes, |c| c.to_string()).map(|(tree, _)| tree)
    }
}

fn decode_runs<T: Clone>(
    bytes: &[u8],
    element: impl Fn(char) -> T,
) -> Result<(Fugue<T>, usize), &'static str> {
    let mut input = Reader(bytes);
    if input.take(1)? != [1] {
        return Err("unsupported Fugue version");
    }
    let mut replicas: Vec<Arc<str>> = Vec::new();
    for _ in 0..input.count()? {
        replicas.push(Arc::from(input.string()?));
    }
    let replica = |index: usize| replicas.get(index).cloned().ok_or("unknown Fugue replica");
    let mut tree = Fugue::default();
    for _ in 0..input.count()? {
        let author = replica(input.count()?)?;
        let start = Dot::new(input.number()?, author);
        let flags = input.take(1)?[0];
        let parent = if flags & 128 != 0 {
            Dot::origin()
        } else {
            let author = replica(input.count()?)?;
            Dot::new(input.number()?, author)
        };
        let text = input.string()?;
        let values: Vec<_> = text.chars().map(&element).collect();
        if input.count()? != values.len() {
            return Err("Fugue scalar count mismatch");
        }
        let mut deleted = BTreeSet::new();
        for _ in 0..input.count()? {
            let first = input.count()?;
            let end = first
                .checked_add(input.count()?)
                .filter(|&n| n <= values.len())
                .ok_or("invalid tombstone range")?;
            deleted.extend(first..end);
        }
        tree.add_block(Block {
            start,
            parent,
            right: flags & 1 != 0,
            values,
            deleted,
        })?;
    }
    Ok((tree, bytes.len() - input.0.len()))
}

fn encode_runs<T: Clone>(tree: &Fugue<T>, text: impl Fn(&[T]) -> String) -> Vec<u8> {
    let blocks = tree.raw_blocks();
    let mut indices = HashMap::new();
    let mut replicas = Vec::new();
    for b in &blocks {
        for dot in [&b.start, &b.parent] {
            if !dot.is_origin() && !indices.contains_key(&dot.replica) {
                indices.insert(&dot.replica, replicas.len());
                replicas.push(&dot.replica);
            }
        }
    }
    let mut out = vec![1];
    number(&mut out, replicas.len() as u64);
    for r in replicas {
        string(&mut out, r);
    }
    number(&mut out, blocks.len() as u64);
    for b in blocks {
        number(&mut out, indices[&b.start.replica] as u64);
        number(&mut out, b.start.counter);
        out.push(u8::from(b.right) | if b.parent.is_origin() { 128 } else { 0 });
        if !b.parent.is_origin() {
            number(&mut out, indices[&b.parent.replica] as u64);
            number(&mut out, b.parent.counter);
        }
        string(&mut out, &text(&b.values));
        number(&mut out, b.values.len() as u64);
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for &offset in &b.deleted {
            match ranges.last_mut() {
                Some((first, len)) if *first + *len == offset => *len += 1,
                _ => ranges.push((offset, 1)),
            }
        }
        number(&mut out, ranges.len() as u64);
        for (first, len) in ranges {
            number(&mut out, first as u64);
            number(&mut out, len as u64);
        }
    }
    out
}
