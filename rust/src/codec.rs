//! Version 1 wire formats from convergent 0.7. Codecs compose independently of replica state.
// Composite formats traverse a shared tree once. The wire methods explicitly
// cross the serialization boundary and therefore create fresh JSON payloads.
macro_rules! wire_methods {
    ($state:ty) => {
        fn encode(&self, value: &$state) -> Result<Value> {
            Ok(self.encode_shared(value)?.to_json())
        }
        fn decode(&self, value: &Value) -> Result<$state> {
            self.decode_shared(&JsonValue::from(value))
        }
    };
}
mod canonical;
mod dart_sort;
mod field;
mod json_value;
mod state;
pub use canonical::canonical_json;
pub use field::CrdtMapFieldCodec;
pub(crate) use json_value::dart_equals;
pub use json_value::JsonValue;
pub use state::*;

use serde_json::Value;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    Invalid(String),
    FieldTypeMismatch(crate::MergeError),
    UnsupportedField { id: String, version: u64 },
}
impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::FieldTypeMismatch(error) => fmt::Display::fmt(error, f),
            Self::UnsupportedField { id, version } => {
                write!(f, "unknown field {id} version {version}")
            }
        }
    }
}
impl std::error::Error for CodecError {}
impl From<&str> for CodecError {
    fn from(message: &str) -> Self {
        Self::Invalid(message.to_owned())
    }
}
pub type Result<T> = std::result::Result<T, CodecError>;

pub trait Codec<T> {
    fn encode(&self, value: &T) -> Result<Value>;
    fn decode(&self, json: &Value) -> Result<T>;
    /// Encode within one process, retaining shared JSON payload objects.
    fn encode_shared(&self, value: &T) -> Result<JsonValue> {
        self.encode(value).map(JsonValue::from)
    }
    /// Decode an already parsed tree. JsonCodec retains list/map identities.
    fn decode_shared(&self, json: &JsonValue) -> Result<T> {
        self.decode(&json.to_json())
    }
    fn encode_canonical_bytes(&self, value: &T) -> Result<Vec<u8>> {
        Ok(canonical_json(&self.encode(value)?).into_bytes())
    }
}

pub struct JsonCodec;
impl Codec<JsonValue> for JsonCodec {
    fn encode(&self, value: &JsonValue) -> Result<Value> {
        Ok(value.to_json())
    }
    fn decode(&self, json: &Value) -> Result<JsonValue> {
        Ok(json.into())
    }
    fn encode_shared(&self, value: &JsonValue) -> Result<JsonValue> {
        Ok(value.clone())
    }
    fn decode_shared(&self, json: &JsonValue) -> Result<JsonValue> {
        Ok(json.clone())
    }
}
pub struct StringCodec;
impl Codec<String> for StringCodec {
    fn encode(&self, value: &String) -> Result<Value> {
        Ok(Value::String(value.clone()))
    }
    fn decode(&self, json: &Value) -> Result<String> {
        Ok(string(json)?.to_owned())
    }
}
pub struct BoolCodec;
impl Codec<bool> for BoolCodec {
    fn encode(&self, value: &bool) -> Result<Value> {
        Ok(Value::Bool(*value))
    }
    fn decode(&self, json: &Value) -> Result<bool> {
        json.as_bool().ok_or_else(|| "expected boolean".into())
    }
}
pub struct IntCodec;
impl Codec<i64> for IntCodec {
    fn encode(&self, value: &i64) -> Result<Value> {
        Ok((*value).into())
    }
    fn decode(&self, json: &Value) -> Result<i64> {
        json.as_i64()
            .or_else(|| json.as_f64().map(|n| n as i64))
            .ok_or_else(|| "expected number".into())
    }
}
pub struct DoubleCodec;
impl Codec<f64> for DoubleCodec {
    fn encode(&self, value: &f64) -> Result<Value> {
        serde_json::Number::from_f64(*value)
            .map(Value::Number)
            .ok_or_else(|| "non-finite number".into())
    }
    fn decode(&self, json: &Value) -> Result<f64> {
        json.as_f64().ok_or_else(|| "expected number".into())
    }
}
fn string(json: &Value) -> Result<&str> {
    json.as_str().ok_or_else(|| "expected string".into())
}
fn array(json: &Value) -> Result<&[Value]> {
    json.as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "expected array".into())
}
fn member<'a>(json: &'a Value, key: &str) -> Result<&'a Value> {
    json.get(key)
        .ok_or_else(|| CodecError::Invalid(format!("missing {key}")))
}
fn envelope<'a>(json: &'a Value, key: &str) -> Result<&'a Value> {
    // The v1 Dart envelopes compare numeric values (1 and 1.0 are equal).
    // The heterogeneous field registry separately requires an integer version.
    if json["v"].as_f64() != Some(1.0) {
        return Err("unsupported CRDT version".into());
    }
    member(json, key)
}
