use indexmap::IndexMap;
use serde_json::{Number, Value};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// A Dart JSON payload. Cloning a list or map retains its object identity.
/// Parsing another copy from the wire creates fresh lists and maps. Eq and
/// Hash model Dart set/map lookup; `dart_equals` models a direct comparison.
#[derive(Clone, Debug)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Arc<Vec<JsonValue>>),
    Object(Arc<IndexMap<String, JsonValue>>),
}

// Only set/map membership uses object addresses. Wire codecs order encoded JSON.
#[derive(PartialEq, Eq, Hash)]
enum Key<'a> {
    Null,
    Bool(bool),
    Integer(i64),
    Double(u64),
    String(&'a str),
    Array(*const Vec<JsonValue>),
    Object(*const IndexMap<String, JsonValue>),
}

impl JsonValue {
    /// Dart's direct == comparison. Its VM rounds integers in mixed int/double
    /// comparisons. Beyond 2^53 that can differ from hashed set/map lookup.
    pub fn dart_equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) if a.is_i64() != b.is_i64() => {
                a.as_f64() == b.as_f64()
            }
            _ => self == other,
        }
    }
    pub(super) fn object<const N: usize>(fields: [(&str, Self); N]) -> Self {
        Self::Object(Arc::new(
            fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
        ))
    }
    pub(super) fn array(values: Vec<Self>) -> Self {
        Self::Array(Arc::new(values))
    }
    pub(super) fn items(&self) -> super::Result<&[Self]> {
        match self {
            Self::Array(items) => Ok(items),
            _ => Err("expected array".into()),
        }
    }
    pub(super) fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Object(fields) => fields.get(key),
            _ => None,
        }
    }
    pub(super) fn member(&self, key: &str) -> super::Result<&Self> {
        self.get(key)
            .ok_or_else(|| super::CodecError::Invalid(format!("missing {key}")))
    }
    pub(super) fn rows(&self, key: &str) -> super::Result<&[Self]> {
        if self.get("v") != Some(&Self::Number(1.into())) {
            return Err("unsupported CRDT version".into());
        }
        self.member(key)?.items()
    }
    fn key(&self) -> Key<'_> {
        match self {
            Self::Null => Key::Null,
            Self::Bool(b) => Key::Bool(*b),
            Self::Number(n) => {
                if let Some(i) = n.as_i64() {
                    return Key::Integer(i);
                }
                let f = n.as_f64().expect("finite JSON number");
                // Dart's x64 hash intrinsic converts overflow to i64::MIN
                // (CVTTSD2SI), while ARM64 FCVTZS saturates to i64::MAX.
                // Only +2^63 can round-trip differently: MAX as f64 is +2^63.
                if cfg!(target_arch = "x86_64") && f == -(i64::MIN as f64) {
                    return Key::Double(f.to_bits());
                }
                let i = f as i64;
                if f == i as f64 {
                    Key::Integer(i)
                } else {
                    Key::Double(f.to_bits())
                }
            }
            Self::String(s) => Key::String(s),
            Self::Array(list) => Key::Array(Arc::as_ptr(list)),
            Self::Object(map) => Key::Object(Arc::as_ptr(map)),
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Bool(b) => Value::Bool(*b),
            Self::Number(n) => Value::Number(dart_number(n.clone())),
            Self::String(s) => Value::String(s.clone()),
            Self::Array(list) => Value::Array(list.iter().map(Self::to_json).collect()),
            Self::Object(map) => {
                Value::Object(map.iter().map(|(k, v)| (k.clone(), v.to_json())).collect())
            }
        }
    }
}

impl From<Value> for JsonValue {
    fn from(value: Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(b),
            Value::Number(n) => Self::Number(dart_number(n)),
            Value::String(s) => Self::String(s),
            Value::Array(list) => Self::Array(Arc::new(list.into_iter().map(Self::from).collect())),
            Value::Object(map) => Self::Object(Arc::new(
                map.into_iter().map(|(k, v)| (k, Self::from(v))).collect(),
            )),
        }
    }
}
impl From<&Value> for JsonValue {
    fn from(value: &Value) -> Self {
        match value {
            Value::Array(list) => Self::array(list.iter().map(Self::from).collect()),
            Value::Object(map) => Self::Object(Arc::new(
                map.iter()
                    .map(|(k, v)| (k.clone(), Self::from(v)))
                    .collect(),
            )),
            scalar => Self::from(scalar.clone()),
        }
    }
}
fn dart_number(number: Number) -> Number {
    // JSON integers outside the signed 64-bit range parse as doubles on the Dart VM.
    if number.is_u64() && !number.is_i64() {
        Number::from_f64(number.as_u64().unwrap() as f64).unwrap()
    } else {
        number
    }
}

impl PartialEq for JsonValue {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}
impl Eq for JsonValue {}
impl Hash for JsonValue {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

/// Most Rust payloads use the same equality for lookup and direct comparison.
/// The JSON payload type also models Dart's mixed numeric comparison.
pub(crate) fn dart_equals<T: PartialEq + 'static>(a: &T, b: &T) -> bool {
    use std::any::Any;
    match (
        (a as &dyn Any).downcast_ref::<JsonValue>(),
        (b as &dyn Any).downcast_ref::<JsonValue>(),
    ) {
        (Some(a), Some(b)) => a.dart_equals(b),
        _ => a == b,
    }
}
