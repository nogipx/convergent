use super::{array, canonical::sort_by_json, envelope, string, Codec, JsonValue, Result};
use crate::{
    fugue::Fugue, CausalContext, CrdtMap, DotSet, DotSetWire, GSet, Hlc, LwwRegister, MvRegister,
    OrSet, PnCounter, TaggedValue,
};
use indexmap::IndexMap;
use serde_json::{json, Value};

pub struct HlcCodec;
impl Codec<Hlc> for HlcCodec {
    fn encode(&self, clock: &Hlc) -> Result<Value> {
        Ok(clock.to_string().into())
    }
    fn decode(&self, value: &Value) -> Result<Hlc> {
        Ok(string(value)?.parse()?)
    }
}
pub struct CausalContextCodec;
impl Codec<CausalContext> for CausalContextCodec {
    fn encode(&self, ctx: &CausalContext) -> Result<Value> {
        Ok(ctx.to_string().into())
    }
    fn decode(&self, value: &Value) -> Result<CausalContext> {
        Ok(string(value)?.parse()?)
    }
}
pub struct DotSetCodec;
impl Codec<DotSet> for DotSetCodec {
    fn encode(&self, dots: &DotSet) -> Result<Value> {
        Ok(dots.pack().into())
    }
    fn decode(&self, value: &Value) -> Result<DotSet> {
        Ok(DotSet::unpack(string(value)?)?)
    }
}

pub struct MvRegisterCodec<C>(pub C);
impl<T: PartialEq, C: Codec<T>> Codec<MvRegister<T>> for MvRegisterCodec<C> {
    wire_methods!(MvRegister<T>);
    fn encode_shared(&self, register: &MvRegister<T>) -> Result<JsonValue> {
        let mut rows = Vec::new();
        for head in register.heads() {
            rows.push(JsonValue::object([
                ("value", self.0.encode_shared(&head.value)?),
                ("hlc", HlcCodec.encode_shared(&head.clock)?),
                ("ctx", CausalContextCodec.encode_shared(&head.context)?),
            ]));
        }
        sort_by_json(&mut rows, |v| v);
        Ok(JsonValue::object([
            ("v", JsonValue::Number(1.into())),
            ("values", JsonValue::array(rows)),
        ]))
    }
    fn decode_shared(&self, value: &JsonValue) -> Result<MvRegister<T>> {
        let mut heads = Vec::new();
        for row in value.rows("values")? {
            heads.push(TaggedValue {
                value: self
                    .0
                    .decode_shared(row.get("value").unwrap_or(&JsonValue::Null))?,
                clock: HlcCodec.decode_shared(row.member("hlc")?)?,
                context: CausalContextCodec.decode_shared(row.member("ctx")?)?,
            });
        }
        Ok(MvRegister::from_heads(heads))
    }
}
impl<T, C: Codec<T> + ?Sized> Codec<T> for &C {
    fn encode(&self, value: &T) -> Result<Value> {
        (**self).encode(value)
    }
    fn decode(&self, value: &Value) -> Result<T> {
        (**self).decode(value)
    }
    fn encode_shared(&self, value: &T) -> Result<JsonValue> {
        (**self).encode_shared(value)
    }
    fn decode_shared(&self, value: &JsonValue) -> Result<T> {
        (**self).decode_shared(value)
    }
}
pub struct LwwRegisterCodec<C>(pub C);
impl<T: PartialEq, C: Codec<T>> Codec<LwwRegister<T>> for LwwRegisterCodec<C> {
    wire_methods!(LwwRegister<T>);
    fn encode_shared(&self, register: &LwwRegister<T>) -> Result<JsonValue> {
        MvRegisterCodec(&self.0).encode_shared(&register.0)
    }
    fn decode_shared(&self, value: &JsonValue) -> Result<LwwRegister<T>> {
        Ok(LwwRegister(MvRegisterCodec(&self.0).decode_shared(value)?))
    }
}
pub struct GSetCodec<C>(pub C);
impl<T: Eq + std::hash::Hash, C: Codec<T>> Codec<GSet<T>> for GSetCodec<C> {
    wire_methods!(GSet<T>);
    fn encode_shared(&self, set: &GSet<T>) -> Result<JsonValue> {
        let mut rows = set
            .iter()
            .map(|v| self.0.encode_shared(v))
            .collect::<Result<Vec<_>>>()?;
        sort_by_json(&mut rows, |v| v);
        Ok(JsonValue::object([
            ("v", JsonValue::Number(1.into())),
            ("values", JsonValue::array(rows)),
        ]))
    }
    fn decode_shared(&self, value: &JsonValue) -> Result<GSet<T>> {
        value
            .rows("values")?
            .iter()
            .map(|v| self.0.decode_shared(v))
            .collect()
    }
}
pub struct OrSetCodec<C>(pub C);
impl<T: Eq + std::hash::Hash, C: Codec<T>> Codec<OrSet<T>> for OrSetCodec<C> {
    wire_methods!(OrSet<T>);
    fn encode_shared(&self, set: &OrSet<T>) -> Result<JsonValue> {
        let mut rows = Vec::new();
        for (value, clock) in &set.dots {
            rows.push(JsonValue::object([
                ("value", self.0.encode_shared(value)?),
                ("hlc", HlcCodec.encode_shared(clock)?),
            ]));
        }
        sort_by_json(&mut rows, |v| v);
        Ok(JsonValue::object([
            ("v", JsonValue::Number(1.into())),
            ("dots", JsonValue::array(rows)),
            ("ctx", DotSetCodec.encode_shared(&set.context)?),
        ]))
    }
    fn decode_shared(&self, value: &JsonValue) -> Result<OrSet<T>> {
        let mut dots = indexmap::IndexSet::new();
        for row in value.rows("dots")? {
            dots.insert((
                self.0
                    .decode_shared(row.get("value").unwrap_or(&JsonValue::Null))?,
                HlcCodec.decode_shared(row.member("hlc")?)?,
            ));
        }
        Ok(OrSet {
            dots,
            context: DotSetCodec.decode_shared(value.member("ctx")?)?,
        })
    }
}
pub struct PnCounterCodec;
impl Codec<PnCounter> for PnCounterCodec {
    fn encode(&self, counter: &PnCounter) -> Result<Value> {
        Ok(json!({"v":1,"state":counter.0}))
    }
    fn decode(&self, value: &Value) -> Result<PnCounter> {
        let mut state = IndexMap::new();
        for (node, pair) in envelope(value, "state")?
            .as_object()
            .ok_or("expected counter state")?
        {
            let pair = array(pair)?;
            if pair.len() < 2 {
                return Err("invalid counter totals".into());
            }
            state.insert(
                node.clone(),
                (
                    super::IntCodec.decode(&pair[0])?,
                    super::IntCodec.decode(&pair[1])?,
                ),
            );
        }
        Ok(PnCounter(state))
    }
}
pub struct CrdtMapCodec<K, V>(pub K, pub V);
impl<K: Eq + std::hash::Hash, V, KC: Codec<K>, VC: Codec<V>> Codec<CrdtMap<K, V>>
    for CrdtMapCodec<KC, VC>
{
    wire_methods!(CrdtMap<K,V>);
    fn encode_shared(&self, map: &CrdtMap<K, V>) -> Result<JsonValue> {
        let mut rows = Vec::new();
        for (key, value) in &map.0 {
            rows.push((self.0.encode_shared(key)?, self.1.encode_shared(value)?));
        }
        sort_by_json(&mut rows, |pair| &pair.0);
        let pairs = rows
            .into_iter()
            .map(|(k, v)| JsonValue::array(vec![k, v]))
            .collect();
        Ok(JsonValue::object([
            ("v", JsonValue::Number(1.into())),
            ("entries", JsonValue::array(pairs)),
        ]))
    }
    fn decode_shared(&self, value: &JsonValue) -> Result<CrdtMap<K, V>> {
        let mut entries = IndexMap::new();
        for pair in value.rows("entries")? {
            let pair = pair.items()?;
            if pair.len() < 2 {
                return Err("invalid map entry".into());
            }
            entries.insert(
                self.0.decode_shared(&pair[0])?,
                self.1.decode_shared(&pair[1])?,
            );
        }
        Ok(CrdtMap(entries))
    }
}
pub struct FugueCodec<C>(pub C);
impl<T: Clone, C: Codec<T>> Codec<Fugue<T>> for FugueCodec<C> {
    fn encode(&self, tree: &Fugue<T>) -> Result<Value> {
        tree.try_to_json(|v| self.0.encode(v))
    }
    fn decode(&self, value: &Value) -> Result<Fugue<T>> {
        Fugue::try_from_json(value, |v| self.0.decode(v))
    }
}
