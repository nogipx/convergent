use serde_json::Value;
use std::fmt::Write;

/// Canonical UTF-8 snapshot text. Dart orders strings by UTF-16 code units.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_value(value, &mut out);
    out
}

fn write_value(value: &Value, out: &mut String) {
    match value {
        Value::Array(values) => {
            out.push('[');
            for (i, item) in values.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(item, out);
            }
            out.push(']');
        }
        Value::Object(object) => {
            let mut keys: Vec<_> = object.keys().collect();
            keys.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap());
                out.push(':');
                write_value(&object[key], out);
            }
            out.push('}');
        }
        Value::Number(number) if number.is_f64() => {
            let n = number.as_f64().unwrap();
            if n == 0.0 {
                out.push('0');
            } else if n.fract() == 0.0 {
                write!(out, "{n:.0}").unwrap();
            } else {
                // Dart chooses the even final digit when two shortest decimals
                // are equally close. serde_json uses that tie rule, Rust Display
                // can choose the other digit. Dart prints exponent -6 in full.
                let shortest = number.to_string();
                if let Some(mantissa) = shortest.strip_suffix("e-6") {
                    if n.is_sign_negative() {
                        out.push('-');
                    }
                    out.push_str("0.00000");
                    out.extend(mantissa.chars().filter(|c| *c != '-' && *c != '.'));
                } else {
                    out.push_str(&shortest);
                }
            }
        }
        other => out.push_str(&other.to_string()),
    }
}

pub(super) fn sort_by_json<T>(values: &mut [T], key: impl Fn(&T) -> &super::JsonValue) {
    if values.len() < 2 {
        return;
    }
    let keys: Vec<_> = values
        .iter()
        .map(|v| {
            canonical_json(&key(v).to_json())
                .encode_utf16()
                .collect::<Vec<_>>()
        })
        .collect();
    let mut order: Vec<_> = (0..values.len()).collect();
    super::dart_sort::sort_indices(&mut order, &keys);
    // Move each original row to its destination without cloning JSON data.
    let mut destination = vec![0; values.len()];
    for (target, original) in order.into_iter().enumerate() {
        destination[original] = target;
    }
    for i in 0..values.len() {
        while destination[i] != i {
            let next = destination[i];
            values.swap(i, next);
            destination.swap(i, next);
        }
    }
}
