use super::{Block, Dot, Fugue};
use serde_json::{json, Value};
use std::collections::BTreeSet;

impl<T: Clone> Fugue<T> {
    pub fn from_json(
        value: &Value,
        read: impl Fn(&Value) -> Result<T, &'static str>,
    ) -> Result<Self, &'static str> {
        Self::try_from_json(value, read)
    }

    pub fn try_from_json<E: From<&'static str>>(
        value: &Value,
        read: impl Fn(&Value) -> Result<T, E>,
    ) -> Result<Self, E> {
        let rows = value["b"].as_array().ok_or("missing Fugue block list")?;
        let mut tree = Self::default();
        for row in rows {
            let dot = |index: usize| -> Result<Dot, &'static str> {
                Ok(Dot::new(
                    row[index].as_u64().ok_or("invalid dot counter")?,
                    row[index + 1].as_str().ok_or("invalid dot replica")?,
                ))
            };
            let values = row[5]
                .as_array()
                .ok_or("missing run")?
                .iter()
                .map(&read)
                .collect::<Result<Vec<_>, _>>()?;
            let mut deleted = BTreeSet::new();
            for pair in row[6]
                .as_array()
                .ok_or("missing tombstones")?
                .as_chunks::<2>()
                .0
            {
                let offset = pair[0].as_u64().ok_or("invalid tombstone")?;
                let len = pair[1].as_u64().ok_or("invalid tombstone length")?;
                let end = offset
                    .checked_add(len)
                    .filter(|n| *n <= values.len() as u64)
                    .ok_or("invalid tombstone range")?;
                deleted.extend(offset as usize..end as usize);
            }
            tree.add_block(Block {
                start: dot(0)?,
                parent: dot(2)?,
                right: row[4] == 1,
                values,
                deleted,
            })?;
        }
        Ok(tree)
    }

    pub fn to_json(&self, encode: impl Fn(&T) -> Value) -> Value {
        self.try_to_json(|v| Ok::<_, std::convert::Infallible>(encode(v)))
            .unwrap()
    }

    pub fn try_to_json<E>(&self, encode: impl Fn(&T) -> Result<Value, E>) -> Result<Value, E> {
        let rows: Vec<_> = self
            .raw_blocks()
            .into_iter()
            .map(|b| {
                let mut ranges: Vec<(usize, usize)> = Vec::new();
                for &index in &b.deleted {
                    if let Some((start, len)) = ranges.last_mut() {
                        if *start + *len == index {
                            *len += 1;
                            continue;
                        }
                    }
                    ranges.push((index, 1));
                }
                Ok(json!([
                    b.start.counter,
                    b.start.replica.as_ref(),
                    b.parent.counter,
                    b.parent.replica.as_ref(),
                    i32::from(b.right),
                    b.values
                        .iter()
                        .map(&encode)
                        .collect::<Result<Vec<_>, E>>()?,
                    ranges
                        .into_iter()
                        .flat_map(|(i, n)| [i, n])
                        .collect::<Vec<_>>()
                ]))
            })
            .collect::<Result<_, E>>()?;
        Ok(json!({"v":1, "b":rows}))
    }
}
