use convergent::codec::*;
use convergent::fugue::{Fugue, FugueOp, FugueText, LamportClock};
use convergent::{
    CausalContext, CrdtFieldType, CrdtMap, CrdtMapField, DotSet, GSet, Hlc, LwwRegister,
    MvRegister, OrSet, PnCounter,
};
use serde_json::{json, Value};
use std::fmt::Debug;

fn vectors() -> Value {
    serde_json::from_str(include_str!("dart_0_7.json")).unwrap()
}

/// Compare an independently built Rust state with bytes produced and decoded by Dart.
fn check<T: PartialEq + Debug>(vectors: &Value, name: &str, codec: &impl Codec<T>, state: T) {
    let bytes = vectors[name].as_str().unwrap();
    assert_eq!(
        codec.encode_canonical_bytes(&state).unwrap(),
        bytes.as_bytes(),
        "{name}"
    );
    assert_eq!(
        codec.decode(&serde_json::from_str(bytes).unwrap()).unwrap(),
        state,
        "{name}"
    );
}

#[test]
fn clock_register_collection_and_field_snapshots_match_dart() {
    let vectors = vectors();
    let a = Hlc::new(10, 0, "mobile-a");
    let b = Hlc::new(10, 0, "桌面");
    let mut seen = CausalContext::default();
    seen.advance(&b);
    seen.advance(&a);
    check(&vectors, "hlc", &HlcCodec, a.clone());
    check(&vectors, "context", &CausalContextCodec, seen);
    let dots = DotSet::from([a.clone(), b.clone()]);
    check(&vectors, "dots", &DotSetCodec, dots.clone());
    let x = MvRegister::single("one".to_owned(), a.clone(), CausalContext::default());
    let y = MvRegister::single("два".to_owned(), b.clone(), CausalContext::default());
    check(&vectors, "mv", &MvRegisterCodec(StringCodec), y.join(&x));
    check(
        &vectors,
        "lww",
        &LwwRegisterCodec(StringCodec),
        LwwRegister(x).join(&LwwRegister(y)),
    );
    check(
        &vectors,
        "gset",
        &GSetCodec(StringCodec),
        GSet::from(["A".into(), "\u{E000}".into(), "\u{10000}".into()]),
    );
    let value = "x".to_owned();
    let old = OrSet::delta_add(value.clone(), a.clone());
    let live = old
        .join(&old.delta_remove(&value))
        .join(&OrSet::delta_add(value, b.clone()));
    check(&vectors, "orset", &OrSetCodec(StringCodec), live.clone());
    let mut pruned = live.clone();
    pruned.prune(&dots);
    check(&vectors, "pruned", &OrSetCodec(StringCodec), pruned);
    let mut counter = PnCounter::default();
    counter.increment(&a, 3);
    counter.decrement(&b, 2);
    check(&vectors, "counter", &PnCounterCodec, counter.clone());

    let mut registry = CrdtMapFieldCodec::default();
    registry
        .register(CrdtFieldType::new("flags"), OrSetCodec(StringCodec), 1)
        .unwrap();
    for version in [3, 1] {
        registry
            .register(CrdtFieldType::new("count"), PnCounterCodec, version)
            .unwrap();
    }
    let legacy = registry
        .decode(&json!({"v":1,"type":"count","state": PnCounterCodec.encode(&counter).unwrap()}))
        .unwrap();
    let mut fields = CrdtMap::<i64, CrdtMapField>::default();
    fields.put(11, legacy).unwrap();
    fields
        .put(7, CrdtFieldType::new("flags").wrap(live))
        .unwrap();
    check(
        &vectors,
        "fields",
        &CrdtMapCodec(IntCodec, registry),
        fields,
    );
}

#[test]
fn canonical_primitives_match_dart_including_non_bmp_keys_and_large_doubles() {
    let v = vectors();
    check(&v, "bool", &BoolCodec, true);
    check(&v, "int", &IntCodec, -9007199254740991);
    check(&v, "double", &DoubleCodec, 1.234567890123456e-10);
    let numbers = json!({"\u{10000}": [true,null,2.5], "\u{E000}": ["\0\x08\n\x0b",1e-6,-0.0,1.0,1.25e-7,1e100,5e-324]});
    let golden = v["json"].as_str().unwrap().as_bytes();
    assert_eq!(
        JsonCodec.encode_canonical_bytes(&numbers.into()).unwrap(),
        golden
    );
    // Integral doubles are deliberately encoded as JSON integers.
    let read = JsonCodec
        .decode(&serde_json::from_slice(golden).unwrap())
        .unwrap();
    assert_eq!(JsonCodec.encode_canonical_bytes(&read).unwrap(), golden);
    assert!(DoubleCodec.encode(&f64::INFINITY).is_err());
}

#[test]
fn local_fugue_edits_deltas_and_binary_match_dart() {
    let v = vectors();
    let mut clock = LamportClock::new("A", 0);
    let mut tree = Fugue::<String>::default();
    tree.apply_ops(
        ["Ж", "界", "я"].map(|s| FugueOp::Insert {
            at: 100,
            value: s.into(),
        }),
        &mut clock,
    )
    .unwrap();
    let mut remote = tree.clone();
    let mut peer = LamportClock::new("B", 0);
    peer.observe_all(tree.dots());
    let delta = tree.apply_ops([FugueOp::RemoveAt(1)], &mut clock).unwrap();
    let peer_delta = remote
        .apply_ops(
            [FugueOp::Insert {
                at: 1,
                value: "!".into(),
            }],
            &mut peer,
        )
        .unwrap();
    let merged = tree.joined(&peer_delta).unwrap();
    let codec = FugueCodec(StringCodec);
    check(&v, "delta", &codec, delta.clone());
    check(&v, "peerDelta", &codec, peer_delta);
    check(&v, "fugue", &codec, merged.clone());
    assert_eq!(remote.joined(&delta).unwrap(), merged);
    let text = FugueText::from_json(&codec.encode(&merged).unwrap(), |v| {
        v.as_str()
            .and_then(|s| s.chars().next())
            .ok_or("expected scalar")
    })
    .unwrap();
    let bytes = serde_json::from_value::<Vec<u8>>(v["binary"].clone()).unwrap();
    assert_eq!(text.encode(), bytes);
    assert_eq!(FugueText::decode(&bytes).unwrap(), (text, bytes.len()));
}
