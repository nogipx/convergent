use super::{Codec, CodecError, JsonValue, Result};
use crate::{Crdt, CrdtFieldType, CrdtMapField};
use serde_json::Value;
use std::{any::TypeId, collections::BTreeMap};

struct TypedCodec<T, C>(CrdtFieldType<T>, C);
impl<T: Crdt + PartialEq + 'static, C: Codec<T>> Codec<CrdtMapField> for TypedCodec<T, C> {
    wire_methods!(CrdtMapField);
    fn encode_shared(&self, field: &CrdtMapField) -> Result<JsonValue> {
        self.1
            .encode_shared(self.0.read(field).map_err(CodecError::FieldTypeMismatch)?)
    }
    fn decode_shared(&self, value: &JsonValue) -> Result<CrdtMapField> {
        Ok(self.0.wrap(self.1.decode_shared(value)?))
    }
}
struct Formats {
    state_type: TypeId,
    versions: BTreeMap<u64, Box<dyn Codec<CrdtMapField>>>,
}

#[derive(Default)]
pub struct CrdtMapFieldCodec {
    formats: BTreeMap<String, Formats>,
}

/// Lets a nested document codec refer to its enclosing field registry. Construct
/// the registry with `Rc::new_cyclic` so recursive formats have no ownership cycle.
impl Codec<CrdtMapField> for std::rc::Weak<CrdtMapFieldCodec> {
    wire_methods!(CrdtMapField);
    fn encode_shared(&self, field: &CrdtMapField) -> Result<JsonValue> {
        self.upgrade()
            .ok_or("field registry has been dropped")?
            .encode_shared(field)
    }

    fn decode_shared(&self, value: &JsonValue) -> Result<CrdtMapField> {
        self.upgrade()
            .ok_or("field registry has been dropped")?
            .decode_shared(value)
    }
}
impl CrdtMapFieldCodec {
    pub fn register<T, C>(&mut self, field: CrdtFieldType<T>, codec: C, version: u64) -> Result<()>
    where
        T: Crdt + PartialEq + 'static,
        C: Codec<T> + 'static,
    {
        if field.id().is_empty() || version == 0 {
            return Err("expected a field id and positive version".into());
        }
        let formats = self
            .formats
            .entry(field.id().to_owned())
            .or_insert_with(|| Formats {
                state_type: TypeId::of::<T>(),
                versions: BTreeMap::new(),
            });
        if formats.state_type != TypeId::of::<T>() {
            return Err("field id registered with a different state type".into());
        }
        if formats.versions.contains_key(&version) {
            return Err("duplicate field codec version".into());
        }
        formats
            .versions
            .insert(version, Box::new(TypedCodec(field, codec)));
        Ok(())
    }
}
impl Codec<CrdtMapField> for CrdtMapFieldCodec {
    wire_methods!(CrdtMapField);
    fn encode_shared(&self, field: &CrdtMapField) -> Result<JsonValue> {
        let (version, codec) = self
            .formats
            .get(field.type_id())
            .and_then(|f| f.versions.last_key_value())
            .ok_or("field has no encoder")?;
        Ok(JsonValue::object([
            ("type", JsonValue::String(field.type_id().to_owned())),
            ("v", JsonValue::Number((*version).into())),
            ("state", codec.encode_shared(field)?),
        ]))
    }
    fn decode_shared(&self, value: &JsonValue) -> Result<CrdtMapField> {
        let id = match value.get("type") {
            Some(JsonValue::String(id)) if !id.is_empty() => id,
            _ => return Err("expected field id".into()),
        };
        let Some(JsonValue::Number(version)) = value.get("v") else {
            return Err("expected field version".into());
        };
        let version = version
            .as_u64()
            .filter(|v| *v > 0)
            .ok_or("expected field version")?;
        let state = value.member("state")?;
        let codec = self
            .formats
            .get(id)
            .and_then(|f| f.versions.get(&version))
            .ok_or_else(|| CodecError::UnsupportedField {
                id: id.into(),
                version,
            })?;
        codec.decode_shared(state)
    }
}
