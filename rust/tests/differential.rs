use convergent::codec::{Codec, DoubleCodec, FugueCodec, StringCodec};
use convergent::fugue::{Fugue, FugueOp, FugueText, FugueTextBinaryCodec, LamportClock};
use serde_json::Value;
use std::{path::Path, process::Command};

fn dart_output(script: &str) -> String {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = crate_dir.parent().unwrap();
    let dart = std::env::var_os("DART").unwrap_or_else(|| "dart".into());
    let output = Command::new(dart)
        .current_dir(root)
        .arg("--packages=.dart_tool/package_config.json")
        .arg(crate_dir.join("tests").join(script))
        .output()
        .expect("could not run Dart; install the Dart SDK or set DART to its executable");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Run explicitly with a Dart SDK and the workspace package_config.json.
/// DART can point to the desired SDK executable when dart is not on PATH.
#[test]
#[ignore = "requires the Dart convergent 0.7.0 reference implementation"]
fn dart_and_rust_replay_the_same_histories() {
    let mut trees = Vec::new();
    let mut clocks = Vec::new();
    let mut deltas: Vec<Fugue<String>> = Vec::new();
    let codec = FugueCodec(StringCodec);
    let mut steps = 0;
    for line in dart_output("dart_histories.dart").lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        if let Some(bits) = row.get("bits") {
            let bytes: [u8; 8] = serde_json::from_value(bits.clone()).unwrap();
            let n = f64::from_be_bytes(bytes);
            assert_eq!(
                DoubleCodec.encode_canonical_bytes(&n).unwrap(),
                row["number"].as_str().unwrap().as_bytes(),
                "float {n:?}"
            );
            continue;
        }
        let step = row["step"].as_u64().unwrap();
        if step == 0 {
            trees = vec![Fugue::default(); 3];
            clocks = (0..3)
                .map(|i| LamportClock::new(format!("node-{i}"), 0))
                .collect();
            deltas.clear();
        }
        steps += 1;
        let author = row["author"].as_u64().unwrap() as usize;
        let tree = &mut trees[author];
        let clock = &mut clocks[author];
        if let Some(id) = row["deliver"].as_u64() {
            let incoming = &deltas[id as usize];
            tree.join(incoming).unwrap();
            clock.observe_all(incoming.dots());
        } else {
            let ops = row["ops"].as_array().unwrap().iter().map(|op| {
                let at = op[0].as_i64().unwrap() as isize;
                match op.get(1) {
                    Some(value) => FugueOp::Insert {
                        at,
                        value: value.as_str().unwrap().into(),
                    },
                    None => FugueOp::RemoveAt(at),
                }
            });
            let delta = tree.apply_ops(ops, clock).unwrap();
            assert_eq!(
                codec.encode(&delta).unwrap(),
                row["delta"],
                "delta at seed {} step {step}",
                row["seed"]
            );
            deltas.push(delta);
        }
        assert_eq!(
            tree.values()
                .into_iter()
                .map(String::as_str)
                .collect::<String>(),
            row["text"].as_str().unwrap(),
            "text at seed {} step {step}",
            row["seed"]
        );
        assert_eq!(
            codec.encode(tree).unwrap(),
            row["state"],
            "state at seed {} step {step}",
            row["seed"]
        );
        let bytes: Vec<u8> = serde_json::from_value(row["bytes"].clone()).unwrap();
        assert_eq!(FugueTextBinaryCodec.encode(tree), bytes);
        assert_eq!(FugueTextBinaryCodec.decode(&bytes).unwrap(), *tree);
        let (decoded, used) = FugueText::decode(&bytes).unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(decoded.encode(), bytes);
        assert_eq!(
            decoded.to_json(|c| Value::String(c.to_string())),
            row["state"]
        );
    }
    assert_eq!(steps, 32 * 64);
}

#[test]
#[ignore = "requires the Dart convergent 0.7.0 reference implementation"]
fn json_payloads_follow_dart_equality_on_replay() {
    use convergent::codec::{
        CrdtMapCodec, CrdtMapFieldCodec, GSetCodec, JsonCodec, LwwRegisterCodec, MvRegisterCodec,
        OrSetCodec, PnCounterCodec,
    };
    use convergent::{Crdt, CrdtFieldType, CrdtMap, GSet, LwwRegister, OrSet, PnCounter};
    let mv = MvRegisterCodec(JsonCodec);
    let lww = LwwRegisterCodec(JsonCodec);
    let map = CrdtMapCodec(JsonCodec, PnCounterCodec);
    let field = CrdtFieldType::new("payload");
    let mut fields = CrdtMapFieldCodec::default();
    fields
        .register(CrdtFieldType::new("payload"), MvRegisterCodec(JsonCodec), 1)
        .unwrap();
    let doc = CrdtMapCodec(JsonCodec, fields);
    let (mut cases, mut pairs, mut maps, mut orders) = (0, 0, 0, 0);
    for line in dart_output("dart_payloads.dart").lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        if let Some(keys) = row["order"].as_array() {
            let mut counter = PnCounter::default();
            let mut context = convergent::CausalContext::default();
            let mut set = GSet::new();
            for key in keys {
                let stamp = convergent::Hlc::new(1, 0, key.as_str().unwrap());
                set.insert(stamp.node.clone());
                counter.increment(&stamp, 1);
                context.advance(&stamp);
            }
            assert_eq!(
                serde_json::json!(counter.0.keys().collect::<Vec<_>>()),
                row["counterKeys"]
            );
            assert_eq!(
                serde_json::json!(context.entries().keys().collect::<Vec<_>>()),
                row["contextKeys"]
            );
            assert_eq!(serde_json::json!(set), row["setValues"]);
            assert_eq!(
                PnCounterCodec.encode_canonical_bytes(&counter).unwrap(),
                row["counterWire"].as_str().unwrap().as_bytes()
            );
            orders += 1;
            continue;
        }
        if let Some(pair) = row.get("pair") {
            pairs += 1;
            let a = JsonCodec.decode(&pair[0]).unwrap();
            let b = JsonCodec.decode(&pair[1]).unwrap();
            assert_eq!(a.dart_equals(&b), row["equal"], "{pair}");
            let stamp = convergent::Hlc::new(1, 0, "a");
            let mut observed = OrSet::delta_add(a.clone(), stamp.clone());
            assert_eq!(observed.contains(&b), row["contains"]);
            assert_eq!(
                OrSetCodec(JsonCodec)
                    .encode(&observed.delta_remove(&b))
                    .unwrap(),
                row["deltaRemove"]
            );
            observed.remove(&b);
            assert_eq!(
                OrSetCodec(JsonCodec).encode(&observed).unwrap(),
                row["removed"]
            );
            let first =
                convergent::MvRegister::single(a.clone(), stamp.clone(), Default::default());
            let second = convergent::MvRegister::single(b.clone(), stamp, Default::default());
            assert_eq!(
                mv.encode(&first.join(&second)).unwrap(),
                row["mv"],
                "{pair}"
            );
            assert_eq!(
                lww.encode(&LwwRegister(first).join(&LwwRegister(second)))
                    .unwrap(),
                row["last"],
                "{pair}"
            );
            assert_eq!(
                GSetCodec(JsonCodec).encode(&GSet::from([a, b])).unwrap(),
                row["values"],
                "{pair}"
            );
            continue;
        }
        if let Some(raw) = row.get("mapInput") {
            maps += 1;
            let result = map
                .encode_canonical_bytes(&map.decode(raw).unwrap())
                .unwrap();
            assert_eq!(
                String::from_utf8(result).unwrap(),
                row["encoded"].as_str().unwrap()
            );
            continue;
        }
        let wire = row["input"].as_str().unwrap();
        let read = || mv.decode(&serde_json::from_str(wire).unwrap()).unwrap();
        let first = read();
        let second = read();
        let parsed =
            convergent::codec::JsonValue::from(serde_json::from_str::<Value>(wire).unwrap());
        let shared = mv.decode_shared(&parsed).unwrap();
        assert_eq!(
            mv.encode(&shared.join(&mv.decode_shared(&parsed).unwrap()))
                .unwrap(),
            row["parsedTwice"]
        );
        assert_eq!(
            mv.decode_shared(&mv.encode_shared(&shared).unwrap())
                .unwrap(),
            shared
        );
        let x = first.single_value().unwrap();
        let y = second.single_value().unwrap();
        let document = CrdtMap::delta_put(x.clone(), field.wrap(first.clone()));
        let encoded = doc.encode_shared(&document).unwrap();
        let same = doc.decode_shared(&encoded).unwrap();
        assert_eq!(document, same);
        assert_eq!(
            doc.encode(&document.join(&same).unwrap()).unwrap(),
            row["nestedShared"]
        );
        let fresh = doc.decode(&encoded.to_json()).unwrap();
        assert_eq!(
            doc.encode(&document.join(&fresh).unwrap()).unwrap(),
            row["nestedFresh"]
        );
        let stamp = first.heads()[0].clock.clone();
        let g = GSet::from([x.clone()]);
        assert_eq!(g.contains(y), row["containsFresh"]);
        assert_eq!(
            GSetCodec(JsonCodec)
                .encode(&g.join(&GSet::from([y.clone()])))
                .unwrap(),
            row["growFresh"]
        );
        let a = OrSet::delta_add(x.clone(), stamp.clone());
        let b = OrSet::delta_add(y.clone(), stamp);
        for (state, name) in [
            (a.join(&a), "orSame"),
            (a.join(&b), "orFresh"),
            (a.join(&a.delta_remove(y)), "removeFresh"),
            (a.join(&a.delta_remove(x)), "removeSame"),
        ] {
            assert_eq!(
                OrSetCodec(JsonCodec).encode(&state).unwrap(),
                row[name],
                "{name} {wire}"
            );
        }
        let m = CrdtMap::delta_put(x.clone(), PnCounter::default().delta("a", 3, 0));
        let n = CrdtMap::delta_put(y.clone(), PnCounter::default().delta("a", 0, 2));
        assert_eq!(map.encode(&m.join(&n).unwrap()).unwrap(), row["mapAB"]);
        assert_eq!(map.encode(&n.join(&m).unwrap()).unwrap(), row["mapBA"]);
        assert_eq!(
            mv.encode(&first.join(&first)).unwrap(),
            row["mvSame"],
            "{wire}"
        );
        assert_eq!(
            mv.encode(&first.join(&second)).unwrap(),
            row["mvFresh"],
            "{wire}"
        );
        let left = LwwRegister(first);
        let right = LwwRegister(second);
        assert_eq!(
            lww.encode(&left.join(&left)).unwrap(),
            row["lwwSame"],
            "{wire}"
        );
        assert_eq!(
            lww.encode(&left.join(&right)).unwrap(),
            row["lwwFresh"],
            "{wire}"
        );
        cases += 1;
    }
    assert_eq!((cases, pairs, maps, orders), (9, 12, 6, 1));
}

#[test]
#[ignore = "requires the Dart convergent 0.7.0 reference implementation"]
fn dart_and_rust_exchange_heterogeneous_document_histories() {
    use convergent::codec::{
        CrdtMapCodec, CrdtMapFieldCodec, GSetCodec, IntCodec, LwwRegisterCodec, MvRegisterCodec,
        OrSetCodec, PnCounterCodec,
    };
    use convergent::{
        CausalContext, Crdt, CrdtFieldType, CrdtMap, CrdtMapField, GSet, Hlc, LwwRegister,
        MvRegister, OrSet, PnCounter,
    };
    type Document = CrdtMap<String, CrdtMapField>;
    let mut fields = CrdtMapFieldCodec::default();
    fields
        .register(CrdtFieldType::new("multi"), MvRegisterCodec(IntCodec), 1)
        .unwrap();
    fields
        .register(CrdtFieldType::new("last"), LwwRegisterCodec(IntCodec), 1)
        .unwrap();
    fields
        .register(CrdtFieldType::new("members"), OrSetCodec(IntCodec), 1)
        .unwrap();
    fields
        .register(CrdtFieldType::new("count"), PnCounterCodec, 1)
        .unwrap();
    fields
        .register(CrdtFieldType::new("history"), GSetCodec(IntCodec), 1)
        .unwrap();
    let codec = CrdtMapCodec(StringCodec, fields);
    fn get<T: Crdt + Default + PartialEq + 'static>(doc: &Document, name: &str) -> T {
        doc.0
            .get(name)
            .map(|field| CrdtFieldType::<T>::new(name).read(field).unwrap().clone())
            .unwrap_or_default()
    }
    let mut peers = Vec::new();
    let mut messages: Vec<Document> = Vec::new();
    let mut steps = 0;
    for line in dart_output("dart_document_histories.dart").lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        if let Some(packed) = row["packed"].as_str() {
            let normalized = packed.parse::<Hlc>().ok().map(|clock| clock.to_string());
            assert_eq!(normalized.as_deref(), row["clock"].as_str(), "{packed}");
            continue;
        }
        if let Some(wall) = row["wall"].as_i64() {
            let remote = Hlc::new(row["remote"].as_i64().unwrap(), 7, "B");
            let out = Hlc::new(wall, 1, "A").receive(&remote, wall, row["skew"].as_i64());
            assert_eq!(out.to_string(), row["clock"].as_str().unwrap(), "{row}");
            continue;
        }
        let step = row["step"].as_i64().unwrap();
        if step == 0 {
            peers = vec![Document::default(); 3];
            messages.clear();
        }
        let author = row["author"].as_u64().unwrap() as usize;
        let doc = &mut peers[author];
        let check_wire = |state: &Document, name: &str| {
            let wire = row[name].as_str().unwrap();
            assert_eq!(
                codec.encode_canonical_bytes(state).unwrap(),
                wire.as_bytes(),
                "{name} seed {} step {step}",
                row["seed"]
            );
            assert_eq!(
                &codec.decode(&serde_json::from_str(wire).unwrap()).unwrap(),
                state
            );
        };
        if let Some(index) = row["deliver"].as_u64() {
            *doc = doc.join(&messages[index as usize]).unwrap();
        } else {
            let value = row["value"].as_i64().unwrap();
            let stamp = Hlc::new(step + 1, 0, format!("r{author}"));
            let mut mv = get::<MvRegister<i64>>(doc, "multi");
            let mut lww = get::<LwwRegister<i64>>(doc, "last");
            let mut seen = CausalContext::default();
            if row["observe"].as_bool().unwrap() {
                for head in mv.heads() {
                    seen.advance(&head.clock);
                }
            }
            mv.write(value, stamp.clone(), &seen);
            lww.write(value, stamp.clone(), &seen);
            let set = if row["add"].as_bool().unwrap() {
                OrSet::delta_add(value, stamp.clone())
            } else {
                get::<OrSet<i64>>(doc, "members").delta_remove(&value)
            };
            let amount = value as u64;
            let (positive, negative) = if row["increment"].as_bool().unwrap() {
                (amount, 0)
            } else {
                (0, amount)
            };
            let total = get::<PnCounter>(doc, "count").delta(&stamp.node, positive, negative);
            let mut delta = Document::default();
            for field in [
                CrdtFieldType::new("multi").wrap(mv),
                CrdtFieldType::new("last").wrap(lww),
                CrdtFieldType::new("members").wrap(set),
                CrdtFieldType::new("count").wrap(total),
                CrdtFieldType::new("history").wrap(GSet::from([value])),
            ] {
                delta.put(field.type_id().to_owned(), field).unwrap();
            }
            check_wire(&delta, "delta");
            *doc = doc.join(&delta).unwrap();
            messages.push(delta);
        }
        check_wire(doc, "state");
        steps += 1;
    }
    assert_eq!(steps, 32 * 64);
}
