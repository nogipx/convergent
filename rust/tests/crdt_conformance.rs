use convergent::codec::*;
use convergent::{
    CausalContext, Crdt, CrdtMap, DotSet, DotSetWire, GSet, Hlc, LwwRegister, Mutator, MvRegister,
    OrSet, PnCounter, Pruneable, TaggedValue,
};
use std::fmt::Debug;
use std::hash::{DefaultHasher, Hash, Hasher};

fn h(ms: i64, node: &str) -> Hlc {
    Hlc::new(ms, 0, node)
}
fn seen(clocks: &[&Hlc]) -> CausalContext {
    let mut context = CausalContext::default();
    for clock in clocks {
        context.advance(clock);
    }
    context
}
fn laws<T: Crdt + PartialEq + Debug>(states: &[T]) {
    for a in states {
        assert_eq!(a.join(&a.empty()).unwrap(), *a);
        assert_eq!(a.join(a).unwrap(), *a);
        for b in states {
            let ab = a.join(b).unwrap();
            assert_eq!(ab, b.join(a).unwrap());
            assert_eq!(ab.join(b).unwrap(), ab);
            for c in states {
                assert_eq!(ab.join(c).unwrap(), a.join(&b.join(c).unwrap()).unwrap());
            }
        }
    }
}
fn round_trip<T: PartialEq + Debug>(codec: &impl Codec<T>, state: &T) {
    let bytes = codec.encode_canonical_bytes(state).unwrap();
    let restored = codec
        .decode(&serde_json::from_slice(&bytes).unwrap())
        .unwrap();
    assert_eq!(&restored, state);
    assert_eq!(bytes, codec.encode_canonical_bytes(&restored).unwrap());
}

#[test]
fn hybrid_clock_send_receive_and_skew_bound() {
    round_trip(&CausalContextCodec, &CausalContext::default());
    round_trip(&CausalContextCodec, &seen(&[&h(1, "A"), &h(2, "B")]));
    round_trip(&HlcCodec, &h(0, "x"));
    for (wall, expected) in [(300, (300, 0)), (200, (200, 6)), (100, (200, 6))] {
        assert_eq!(
            Hlc::new(200, 5, "A").increment(wall),
            Hlc::new(expected.0, expected.1, "A")
        );
    }
    for (local, remote, wall, skew, ms, count) in [
        ((100, 3), (150, 7), 300, None, 300, 0),
        ((200, 3), (200, 7), 100, None, 200, 8),
        ((200, 3), (150, 9), 100, None, 200, 4),
        ((150, 9), (200, 3), 100, None, 200, 4),
        (
            (1000, 0),
            (3_153_600_001_000, 42),
            1000,
            None,
            3_153_600_001_000,
            43,
        ),
        (
            (1000, 0),
            (3_153_600_001_000, 42),
            1000,
            Some(300_000),
            1000,
            1,
        ),
        ((1000, 0), (31_000, 3), 1000, Some(300_000), 31_000, 4),
        ((1000, 2), (1000, 9), 1000, Some(300_000), 1000, 10),
        ((1000, 0), (1300, 3), 1000, Some(300), 1300, 4),
        ((100, 1), (100, 7), 100, Some(-1), 100, 8),
        (
            (i64::MAX - 1, 1),
            (i64::MAX, 7),
            i64::MAX - 1,
            Some(2),
            i64::MAX - 1,
            2,
        ),
    ] {
        let out =
            Hlc::new(local.0, local.1, "A").receive(&Hlc::new(remote.0, remote.1, "B"), wall, skew);
        assert_eq!(out, Hlc::new(ms, count, "A"));
        round_trip(&HlcCodec, &out);
    }
}

#[test]
fn singleton_deltas_and_observed_remove_peer_exchange() {
    let a = h(1, "A");
    let b = h(1, "B");
    let mut written = MvRegister::default();
    written.write("x", a.clone(), &seen(&[]));
    let delta = MvRegister::single("x", a.clone(), seen(&[]));
    assert_eq!(MvRegister::default().join(&delta), written);
    let mut alice = Mutator::new(OrSet::default());
    let mut bob = Mutator::new(OrSet::default());
    alice.apply_local(&OrSet::delta_add("hello", a)).unwrap();
    alice
        .apply_local(&OrSet::delta_add("world", h(2, "A")))
        .unwrap();
    let sent = alice.flush_delta();
    bob.apply_remote(&sent).unwrap();
    assert_eq!(bob.state().values(), [&"hello", &"world"].into());
    assert!(!bob.has_pending_delta());
    bob.apply_local(&OrSet::delta_add("!", b)).unwrap();
    alice.apply_remote(&bob.flush_delta()).unwrap();
    assert_eq!(alice.state(), bob.state());
    let removal = alice.state().delta_remove(&"world");
    assert!(removal.values().is_empty());
    assert_eq!(removal.context, [h(2, "A")].into());
    alice.apply_local(&removal).unwrap();
    bob.apply_remote(&alice.flush_delta()).unwrap();
    bob.apply_remote(&sent).unwrap();
    assert_eq!(bob.state().values(), [&"hello", &"!"].into());
    assert_eq!(alice.state(), bob.state());
}

#[test]
fn mv_register_population_join_laws_and_survivors() {
    let (a1, a2, b1, b2, c1) = (
        h(100, "A"),
        h(200, "A"),
        h(150, "B"),
        h(250, "B"),
        h(180, "C"),
    );
    let tag = |value: &str, clock: &Hlc, observed: &[&Hlc]| TaggedValue {
        value: value.to_owned(),
        clock: clock.clone(),
        context: seen(observed),
    };
    let writes = [
        tag("a1", &a1, &[]),
        tag("a2", &a2, &[&a1, &b1]),
        tag("b1", &b1, &[]),
        tag("b2", &b2, &[&b1]),
        tag("c1", &c1, &[&a1]),
    ];
    let samples: &[&[usize]] = &[
        &[],
        &[0],
        &[1],
        &[2],
        &[3],
        &[0, 2],
        &[1, 3],
        &[0, 2, 4],
        &[1, 3, 4],
        &[0, 1, 2, 3, 4],
    ];
    let population: Vec<_> = samples
        .iter()
        .map(|ids| MvRegister::from_heads(ids.iter().map(|&i| writes[i].clone()).collect()))
        .collect();
    laws(&population);
    for a in &population {
        round_trip(&MvRegisterCodec(StringCodec), a);
        for b in &population {
            let joined = a.join(b);
            for v in a.heads().iter().chain(b.heads()) {
                let dominated = a
                    .heads()
                    .iter()
                    .chain(b.heads())
                    .any(|w| w.clock != v.clock && w.context.contains(&v.clock));
                assert_eq!(joined.heads().contains(v), !dominated);
            }
        }
    }
    let reduce = |states: Vec<&MvRegister<String>>| {
        states
            .into_iter()
            .fold(MvRegister::default(), |a, b| a.join(b))
    };
    assert_eq!(
        reduce(population.iter().collect()),
        reduce(population.iter().rev().collect())
    );
    let mut reg = population[1].join(&population[3]);
    assert!(reg.has_conflict());
    reg.write("new".into(), c1.clone(), &seen(&[&a1, &b1]));
    assert_eq!(reg.single_value().map(String::as_str), Some("new"));
    let mut blind = population[1].clone();
    blind.write("blind".into(), c1, &seen(&[]));
    assert!(blind.has_conflict());
    let mut richer = writes[0].clone();
    richer.context.advance(&b1);
    fn hash(v: &impl Hash) -> u64 {
        let mut h = DefaultHasher::new();
        v.hash(&mut h);
        h.finish()
    }
    assert_eq!(richer, writes[0]);
    assert_eq!(hash(&richer), hash(&writes[0]));
}

#[test]
fn supersession_carries_indirect_observations_and_lww_limits_heads() {
    let (a, b, c) = (h(1, "A"), h(2, "B"), h(3, "C"));
    let first = MvRegister::single(1, a.clone(), seen(&[]));
    let second = MvRegister::single(2, b.clone(), seen(&[&a]));
    let mut third = first.join(&second);
    third.write(3, c, &seen(&[&b]));
    assert_eq!(
        first.join(&second).join(&third),
        first.join(&second.join(&third))
    );
    assert_eq!(first.join(&third).single_value(), Some(&3));
    assert!(third.heads()[0].context.contains(&a));
    let mut winner = LwwRegister::<i64>::default();
    assert_eq!(winner.value(), None);
    round_trip(&LwwRegisterCodec(IntCodec), &winner);
    let loser = LwwRegister::single(-1, h(4, "A"), seen(&[]));
    for i in 0..100 {
        let next = LwwRegister::single(i, h(4, &format!("R{i:02}")), seen(&[]));
        assert_eq!(next.value(), Some(&i));
        winner = winner.join(&next);
        assert_eq!(winner.0.heads().len(), 1);
        assert_eq!(winner.value(), Some(&i));
    }
    let late = LwwRegister::single(100, h(5, "A"), seen(&[]));
    laws(&[loser.clone(), winner.clone(), late.clone()]);
    let result = winner.join(&loser).join(&late).join(&loser);
    assert_eq!(result.value(), Some(&100));
    round_trip(&LwwRegisterCodec(IntCodec), &result);
}

#[test]
fn grow_only_set_map_and_mutator_delta_exchange() {
    let mut set = GSet::<i64>::new();
    assert!(set.is_empty());
    assert!(set.insert(1));
    assert!(!set.insert(1));
    let two = GSet::from([2]);
    assert_eq!(set.join(&two), GSet::from([1, 2]));
    laws(&[GSet::new(), set.clone(), two.clone(), set.join(&two)]);
    let a = CrdtMap::delta_put("x".to_owned(), set.clone());
    let b = CrdtMap::delta_put("y".to_owned(), two.clone());
    let mut ab = a.clone();
    ab.put("x".into(), two.clone()).unwrap();
    assert_eq!(ab.0["x"], GSet::from([1, 2]));
    let maps = [CrdtMap::default(), a.clone(), b.clone(), ab];
    laws(&maps);
    for map in &maps {
        round_trip(&CrdtMapCodec(StringCodec, GSetCodec(IntCodec)), map);
    }
    for state in [GSet::new(), set.clone(), set.join(&two)] {
        round_trip(&GSetCodec(IntCodec), &state);
    }
    let mut alice = Mutator::new(CrdtMap::default());
    let mut bob = Mutator::new(CrdtMap::default());
    alice.apply_local(&a).unwrap();
    bob.apply_local(&b).unwrap();
    assert_eq!(alice.state(), &a);
    assert_eq!(alice.pending_delta(), &a);
    bob.apply_remote(&alice.flush_delta()).unwrap();
    assert_eq!(bob.pending_delta(), &b);
    alice.apply_remote(&bob.flush_delta()).unwrap();
    assert_eq!(alice.state(), bob.state());
    assert_eq!(alice.state(), &a.join(&b).unwrap());
    assert!(!alice.has_pending_delta() && !bob.has_pending_delta());
    alice
        .apply_local(&CrdtMap::delta_put("z".to_owned(), two))
        .unwrap();
    alice.discard_pending_delta();
    assert!(!alice.has_pending_delta());
    assert!(alice.state().0.contains_key("z"));
}

#[test]
fn observed_remove_convergence_and_stability_barrier() {
    let (a, b, c) = (h(1, "A"), h(2, "B"), h(3, "C"));
    let first = OrSet::delta_add(1, a.clone());
    let mut removed = first.clone();
    removed.remove(&0);
    assert_eq!(removed, first);
    let deletion = removed.delta_remove(&1);
    removed.remove(&1);
    assert_eq!(removed, first.join(&deletion));
    assert_eq!(removed.context, first.context);
    assert!(removed.dots.is_empty());
    let mut concurrent = OrSet::delta_add(1, b.clone());
    concurrent.add(1, b.clone());
    assert_eq!(concurrent.dots.len(), 1);
    let joint = removed.join(&concurrent);
    assert_eq!(joint.values(), [&1].into());
    assert_eq!(joint.dots, [(1, b.clone())].into());
    let third = OrSet::delta_add(2, c.clone());
    laws(&[
        OrSet::default(),
        first.clone(),
        removed.clone(),
        concurrent.clone(),
        third.clone(),
        joint.clone(),
    ]);
    for set in [&OrSet::default(), &removed, &joint] {
        round_trip(&OrSetCodec(IntCodec), set);
    }
    let stable = DotSet::from([a.clone(), b.clone()]);
    let safe = joint.pruned(&stable);
    assert_eq!(safe.context, DotSet::from([b.clone()]));
    assert_eq!(safe, safe.pruned(&stable));
    assert_eq!(joint.pruned(&DotSet::from([c.clone()])), joint);
    assert_eq!(joint.pruned(&DotSet::new()), joint);
    let premature = removed.pruned(&stable);
    assert!(premature.join(&first).values().contains(&1));
    let peer = first.join(&removed);
    assert!(premature.join(&peer.pruned(&stable)).values().is_empty());
    let mut reused = premature;
    reused.add(1, c.clone());
    assert_eq!(reused.join(&peer).dots, [(1, c)].into());
    assert_eq!(DotSet::unpack(&stable.pack()).unwrap(), stable);
    assert!(stable.is_superset(&[a.clone()].into()) && stable.is_superset(&stable));
    let single = DotSet::from([a]);
    assert_eq!(single.join(&stable).unwrap(), stable.join(&single).unwrap());
    assert_eq!(single.join(&single).unwrap(), single);
}

#[test]
fn pn_counter_independent_totals_and_successive_deltas() {
    let (a, b) = (h(1, "A"), h(1, "B"));
    let mut state = PnCounter::default();
    assert_eq!(state.value(), 0);
    state.decrement(&a, 0);
    assert_eq!(state, PnCounter::default());
    state.increment(&a, 5);
    state.decrement(&a, 2);
    assert_eq!(state.value(), 3);
    let mut peer = PnCounter::default();
    peer.increment(&b, 4);
    assert_eq!(Crdt::join(&state, &peer).unwrap().value(), 7);
    laws(&[
        PnCounter::default(),
        state.clone(),
        peer.clone(),
        Crdt::join(&state, &peer).unwrap(),
    ]);
    let mut alice = Mutator::new(state.clone());
    let mut bob = Mutator::new(state);
    for amount in [1, 2, 3] {
        let delta = alice.state().delta("A", amount, 0);
        alice.apply_local(&delta).unwrap();
    }
    let delta = alice.flush_delta();
    bob.apply_remote(&delta).unwrap();
    bob.apply_remote(&delta).unwrap();
    assert_eq!(bob.state().value(), 9);
    assert_eq!(alice.state(), bob.state());
    round_trip(&PnCounterCodec, &Crdt::join(bob.state(), &peer).unwrap());
}
