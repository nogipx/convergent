use convergent::codec::*;
use convergent::fugue::{Dot, Fugue};
use convergent::{
    CausalContext, Crdt, CrdtFieldType, CrdtMap, CrdtMapField, DotSet, DotSetWire, GSet, Hlc,
    LwwRegister, MergeFailure, MvRegister, OrSet, PnCounter,
};
use serde_json::{json, Value};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

type Document = CrdtMap<String, CrdtMapField>;
#[test]
fn json_handles_survive_shared_round_trips_and_wire_reads_create_new_objects() {
    let codec = MvRegisterCodec(JsonCodec);
    for (payload, heads) in [
        (json!([1]), 2),
        (json!({"n":1}), 2),
        (json!(null), 1),
        (json!("x"), 1),
    ] {
        let wire = json!({"v":1, "values":[{"ctx":"","hlc":"1-0-a","value":payload}]});
        let first = codec.decode(&wire).unwrap();
        let shared = codec
            .decode_shared(&codec.encode_shared(&first).unwrap())
            .unwrap();
        assert_eq!(first, shared);
        assert_eq!(
            first.join(&codec.decode(&wire).unwrap()).heads().len(),
            heads
        );
    }
}

#[test]
fn accepted_v1_snapshots_reencode_missing_nulls_and_extra_pair_elements() {
    let head = json!({"v":1, "values":[{"hlc":"1-0-a","ctx":""}]});
    let mv = MvRegisterCodec(JsonCodec);
    assert_eq!(
        mv.decode(&head).unwrap().single_value(),
        Some(&JsonValue::Null)
    );
    let dots = json!({"v":1,"dots":[{"hlc":"1-0-a"}],"ctx":"1-0-a"});
    let observed = OrSetCodec(JsonCodec).decode(&dots).unwrap();
    assert!(observed.contains(&JsonValue::Null));
    let map = CrdtMapCodec(StringCodec, PnCounterCodec);
    let input = json!({"v":1,"entries":[["n",{"v":1,"state":{"a":[2,1]}}, false]]});
    let rebuilt = map.decode(&input).unwrap();
    assert_eq!(rebuilt.0["n"].value(), 1);
    assert_eq!(
        map.encode(&rebuilt).unwrap()["entries"][0]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
fn nested() -> CrdtFieldType<Document> {
    CrdtFieldType::new("map/string")
}
fn text() -> CrdtFieldType<Fugue<String>> {
    CrdtFieldType::new("text")
}
#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
struct Tag(String);
fn tags() -> CrdtFieldType<OrSet<Tag>> {
    CrdtFieldType::new("or-set/example.tag")
}
struct TagCodec;
impl Codec<Tag> for TagCodec {
    fn encode(&self, tag: &Tag) -> Result<Value> {
        StringCodec.encode(&tag.0)
    }
    fn decode(&self, v: &Value) -> Result<Tag> {
        StringCodec.decode(v).map(Tag)
    }
}

fn registry() -> Rc<CrdtMapFieldCodec> {
    Rc::new_cyclic(|this| {
        let mut registry = CrdtMapFieldCodec::default();
        registry
            .register(nested(), CrdtMapCodec(StringCodec, this.clone()), 1)
            .unwrap();
        registry.register(tags(), OrSetCodec(TagCodec), 1).unwrap();
        registry
            .register(text(), FugueCodec(StringCodec), 1)
            .unwrap();
        registry
    })
}
fn edit(author: &str) -> Document {
    let mut body = Fugue::default();
    body.insert(0, author.to_owned(), Dot::new(1, author))
        .unwrap();
    let members = OrSet::delta_add(Tag(author.to_owned()), Hlc::new(1, 0, author));
    let mut doc = Document::delta_put("body".into(), text().wrap(body));
    doc.put(
        "metadata".into(),
        nested().wrap(Document::delta_put("tags".into(), tags().wrap(members))),
    )
    .unwrap();
    doc
}

fn hash(value: &impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

#[test]
fn recursive_documents_exchange_between_independent_registries(
) -> std::result::Result<(), convergent::MergeError> {
    let writer = registry();
    let reader = registry();
    let write = CrdtMapCodec(StringCodec, writer.as_ref());
    let read = CrdtMapCodec(StringCodec, reader.as_ref());
    let (a, b, mut c) = (edit("A"), edit("B"), edit("C"));
    let copy = read
        .decode(&serde_json::from_slice(&write.encode_canonical_bytes(&a).unwrap()).unwrap())
        .unwrap();
    assert_eq!(copy, a);
    assert_eq!(hash(&copy), hash(&a));
    assert_eq!(copy.join(&copy)?, a);
    // Include a map containing another map field using the same registry.
    c.put("labels".into(), nested().wrap(a.clone()))?;
    let merged = copy.join(&b)?.join(&c)?;
    let bytes = write.encode_canonical_bytes(&merged).unwrap();
    let restored = read
        .decode(&serde_json::from_slice(&bytes).unwrap())
        .unwrap();
    assert_eq!(merged, restored);
    for equivalent in [
        a.join(&b.join(&c)?)?,
        c.join(&b.join(&a)?)?,
        restored.join(&b)?.join(&c)?,
    ] {
        assert_eq!(equivalent, merged);
        assert_eq!(read.encode_canonical_bytes(&equivalent).unwrap(), bytes);
    }
    let body = text().read(&merged.0["body"]).unwrap();
    assert_eq!(
        body.values()
            .into_iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["A", "B", "C"]
    );
    let metadata = nested().read(&merged.0["metadata"]).unwrap();
    let members = tags().read(&metadata.0["tags"]).unwrap();
    assert_eq!(
        members
            .values()
            .into_iter()
            .map(|t| t.0.as_str())
            .collect::<Vec<_>>(),
        ["A", "B", "C"]
    );
    let weak = Rc::downgrade(&reader);
    drop(reader);
    assert!(matches!(
        weak.decode(&json!(null)),
        Err(CodecError::Invalid(_))
    ));
    Ok(())
}

#[test]
fn recursive_field_errors_and_removal_survive_exchange() {
    let original = edit("A");
    let metadata = nested().read(&original.0["metadata"]).unwrap();
    let bad = text().wrap(Fugue::default());
    let changed = Document::delta_put(
        "metadata".into(),
        nested().wrap(Document::delta_put("tags".into(), bad.clone())),
    );
    for err in [
        original.join(&changed).unwrap_err(),
        original.compose(&changed).unwrap_err(),
        original.try_join(&changed).unwrap_err(),
        original.try_compose(&changed).unwrap_err(),
    ] {
        assert_eq!(
            err.path
                .iter()
                .map(|key| key.downcast_ref::<String>().unwrap().as_str())
                .collect::<Vec<_>>(),
            ["metadata", "tags"]
        );
        let MergeFailure::FieldTypeMismatch(detail) = err.cause else {
            panic!("expected a type mismatch")
        };
        assert_eq!(detail.expected_id, tags().id());
        assert_eq!(detail.actual_id, text().id());
        assert_ne!(detail.expected_state, detail.actual_state);
    }
    assert!(tags().read(&bad).is_err());
    assert_eq!(original, edit("A"));
    let mut updated = metadata.clone();
    let error = updated.put("tags".into(), bad.clone()).unwrap_err();
    assert_eq!(updated.try_put("tags".into(), bad), Err(error.clone()));
    assert_eq!(error.path.len(), 1);
    assert_eq!(error.path[0].downcast_ref::<String>().unwrap(), "tags");
    assert_eq!(&updated, metadata);
    let stale = tags().read(&metadata.0["tags"]).unwrap();
    let mut removed = stale.clone();
    removed.remove(&Tag("A".into()));
    let wire = registry().encode(&tags().wrap(removed.clone())).unwrap();
    let decoded = registry().decode(&wire).unwrap();
    assert_eq!(
        tags()
            .read(&decoded.join(&tags().wrap(stale.clone())).unwrap())
            .unwrap(),
        &removed
    );
    assert_eq!(decoded.join(&decoded.empty()).unwrap(), decoded);
    let reader = registry();
    for v in [
        Value::Null,
        json!({}),
        json!({"type":"future","v":1}),
        json!({"type":"","v":1,"state":null}),
        json!({"type":"text","v":"1","state":null}),
        json!({"type":"text","v":0,"state":null}),
    ] {
        assert!(matches!(reader.decode(&v), Err(CodecError::Invalid(_))));
    }
    assert_eq!(
        reader
            .decode(&json!({"type":"future","v":3,"state":null}))
            .unwrap_err(),
        CodecError::UnsupportedField {
            id: "future".into(),
            version: 3
        }
    );
}

#[derive(Clone, Debug, Hash, Ord, PartialOrd, Eq, PartialEq)]
struct Key(String, i64);
struct KeyCodec {
    index_first: bool,
}
impl Codec<Key> for KeyCodec {
    fn encode(&self, k: &Key) -> Result<Value> {
        Ok(if self.index_first {
            json!({"index":k.1,"name":k.0})
        } else {
            json!({"name":k.0,"index":k.1})
        })
    }
    fn decode(&self, v: &Value) -> Result<Key> {
        Ok(Key(
            StringCodec.decode(&v["name"])?,
            IntCodec.decode(&v["index"])?,
        ))
    }
}

#[test]
fn canonical_bytes_for_structured_keys_v1_contexts_and_numbers() {
    let first = CrdtMapCodec(KeyCodec { index_first: true }, GSetCodec(StringCodec));
    let second = CrdtMapCodec(KeyCodec { index_first: false }, GSetCodec(StringCodec));
    let legacy = json!({"v":1,"entries":[[{"name":"Б","index":2},{"v":1,"values":["z","a"]}],
        [{"name":"А","index":1},{"v":1,"values":[]}]]});
    let decoded = second.decode(&legacy).unwrap();
    let mut expected = CrdtMap::delta_put(Key("А".into(), 1), GSet::new());
    expected
        .put(Key("Б".into(), 2), GSet::from(["a".into(), "z".into()]))
        .unwrap();
    assert_eq!(decoded, expected);
    let golden = r#"{"entries":[[{"index":1,"name":"А"},{"v":1,"values":[]}],[{"index":2,"name":"Б"},{"v":1,"values":["a","z"]}]],"v":1}"#;
    for codec in [first, second] {
        assert_eq!(
            codec.encode_canonical_bytes(&expected).unwrap(),
            golden.as_bytes()
        );
        assert_eq!(
            codec
                .decode(&serde_json::from_str(golden).unwrap())
                .unwrap(),
            expected
        );
    }
    assert_eq!(
        canonical_json(&json!({"2":[true,null],"10":{"z":"й\n","a":[2,1]}})),
        r#"{"10":{"a":[2,1],"z":"й\n"},"2":[true,null]}"#
    );
    assert_ne!(
        canonical_json(&json!([1, 2])),
        canonical_json(&json!([2, 1]))
    );
    assert_eq!(
        canonical_json(&json!([
            1.0,
            -0.0,
            0.125,
            1e-7,
            1e21,
            1152921504606846976.0
        ])),
        "[1,0,0.125,1e-7,1000000000000000000000,1152921504606846976]"
    );
    for n in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(DoubleCodec.encode(&n).is_err());
    }
    assert_eq!(DoubleCodec.decode(&json!(4)).unwrap(), 4.0);
    let clock = Hlc::new(2, 1 << 60, "A");
    assert_eq!(clock.to_string(), "2-1152921504606846976-A");
    assert_eq!(clock.to_string().parse::<Hlc>().unwrap(), clock);
    let legacy: CausalContext = "B=10-0-B;A=2-0-A".parse().unwrap();
    let mut expected = CausalContext::default();
    expected.advance(&Hlc::new(2, 0, "A"));
    expected.advance(&Hlc::new(10, 0, "B"));
    assert_eq!(legacy, expected);
    assert_eq!(hash(&legacy), hash(&expected));
    assert_eq!(legacy.to_string(), "A=2-0-A;B=10-0-B");
    assert_eq!(
        DotSet::unpack("10-0-B;2-0-A").unwrap().pack(),
        "2-0-A;10-0-B"
    );
    let counts = PnCounterCodec
        .decode(&json!({"v":1,"state":{"B":[0,3],"A":[2,0]}}))
        .unwrap();
    let mut expected = PnCounter::default();
    expected.increment(&Hlc::new(2, 0, "A"), 2);
    expected.decrement(&Hlc::new(10, 0, "B"), 3);
    assert_eq!(counts, expected);
}

#[test]
fn canonical_register_and_set_metadata_survive_reordering() {
    let a = Hlc::new(2, 0, "A");
    let b = Hlc::new(10, 0, "B");
    let c = Hlc::new(20, 0, "C");
    let old = OrSet::delta_add("removed".to_owned(), a.clone());
    let mut removed = old.clone();
    removed.remove(&"removed".to_owned());
    removed.add("same".to_owned(), b.clone());
    let concurrent = OrSet::delta_add("same".to_owned(), c.clone());
    let codec = OrSetCodec(StringCodec);
    let merged = removed.join(&concurrent);
    assert_eq!(
        codec.encode(&merged).unwrap(),
        codec.encode(&concurrent.join(&removed)).unwrap()
    );
    let received = codec
        .decode(&codec.encode(&merged).unwrap())
        .unwrap()
        .join(&old);
    assert_eq!(received.dots.len(), 2);
    assert_eq!(
        received.context,
        DotSet::from([a.clone(), b.clone(), c.clone()])
    );
    assert_eq!(received.values().len(), 1);
    let winner = LwwRegister::single(3, c.clone(), CausalContext::default());
    let left = winner.join(&LwwRegister::single(1, a.clone(), CausalContext::default()));
    let right = winner.join(&LwwRegister::single(2, b.clone(), CausalContext::default()));
    let full = left.join(&right);
    assert_ne!(left, right);
    assert_eq!(full.0.heads()[0].context.entries().len(), 2);
    assert_eq!(full, winner.join(&full));
    assert_eq!(hash(&full), hash(&right.join(&left)));
    let codec = LwwRegisterCodec(IntCodec);
    assert_eq!(
        codec.encode_canonical_bytes(&full).unwrap(),
        codec.encode_canonical_bytes(&right.join(&left)).unwrap()
    );
    let mut seen_a = CausalContext::default();
    seen_a.advance(&a);
    let mut seen_b = CausalContext::default();
    seen_b.advance(&b);
    let early = MvRegister::single(0, a, CausalContext::default());
    let partial = MvRegister::single(3, c.clone(), seen_a);
    let other = MvRegister::single(3, c, seen_b);
    assert_ne!(partial, other);
    assert_eq!(partial.join(&other).heads()[0].context.entries().len(), 2);
    assert_eq!(partial.join(&other), other.join(&early).join(&partial));
}
