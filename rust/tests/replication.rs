use convergent::codec::{
    Codec, CodecError, CrdtMapFieldCodec, GSetCodec, IntCodec, PnCounterCodec, StringCodec,
};
use convergent::fugue::{Dot, Fugue, FugueOp, LamportClock};
use convergent::{
    CausalContext, Crdt, CrdtFieldType, CrdtMap, GSet, Hlc, LwwRegister, MergeError, Mutator,
    MvRegister, OrSet, PnCounter, TaggedValue,
};
use serde_json::json;

#[test]
fn repeated_mv_write_and_concurrent_join_have_set_semantics() {
    let a = Hlc::new(1, 0, "A");
    let b = Hlc::new(1, 0, "B");
    let empty = CausalContext::default();
    let mut left = MvRegister::single("x", a.clone(), empty.clone());
    left.write("x", a.clone(), &empty);
    assert_eq!(left.single_value(), Some(&"x"));
    let right = MvRegister::single("y", b.clone(), empty.clone());
    let merged = left.join(&right);
    assert!(merged.has_conflict());
    assert_eq!(merged, right.join(&left));
    assert_eq!(merged.join(&merged), merged);
    let mut seen = empty.clone();
    seen.advance(&b);
    let mut observed = left.heads()[0].clone();
    observed.context = seen;
    assert_eq!(observed, left.heads()[0]); // Identity of a write excludes its observations.
    let enriched = MvRegister::from_heads(vec![observed.clone(), observed]);
    assert_ne!(enriched, left); // Equality of replica states includes those observations.
    assert_eq!(left.join(&enriched).join(&right), enriched);
    assert_eq!(merged.join(&enriched), enriched);
}

#[test]
fn blind_lww_writes_and_merge_groupings_carry_all_observations() {
    let a = Hlc::new(2, 0, "A");
    let b = Hlc::new(10, 0, "B");
    let c = Hlc::new(20, 0, "C");
    let left = LwwRegister::single("a", a.clone(), CausalContext::default());
    let middle = LwwRegister::single("b", b.clone(), CausalContext::default());
    let mut right = middle.clone();
    right.write("c", c.clone(), &middle.0.observed());
    let result = left.join(&middle).join(&right);
    assert_eq!(result, left.join(&middle.join(&right)));
    assert_eq!(result.hlc(), Some(&c));
    assert!(result.0.heads()[0].context.contains(&a));
    assert!(result.0.heads()[0].context.contains(&b));
    let mut blind = left;
    blind.write("b", b, &CausalContext::default());
    assert_eq!(blind.value(), Some(&"b"));
    assert_eq!(blind.0.heads().len(), 1);
    assert_eq!(blind, blind.join(&blind));
}

#[test]
fn mutator_accumulates_only_local_deltas_and_keeps_causal_gaps() {
    let a = Hlc::new(3, 0, "A");
    let missing = Hlc::new(4, 0, "A");
    let b = Hlc::new(5, 0, "A");
    let mut m = Mutator::new(OrSet::<i64>::default());
    m.apply_local(&OrSet::delta_add(1, a.clone())).unwrap();
    m.apply_remote(&OrSet::delta_add(2, missing.clone()))
        .unwrap();
    m.apply_local(&OrSet::delta_add(3, b.clone())).unwrap();
    let sent = m.flush_delta();
    assert!(!m.has_pending_delta());
    assert_eq!(sent.context, [a, b].into());
    assert!(m.state().context.contains(&missing));
    m.apply_local(&m.state().delta_remove(&2)).unwrap();
    assert!(m.has_pending_delta()); // Only a tombstone is pending.
    m.discard_pending_delta();
    assert!(!m.has_pending_delta());
    assert!(!m.state().values().contains(&2));
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Custom(u32);
impl Crdt for Custom {
    fn empty(&self) -> Self {
        Self::default()
    }
    fn join(&self, other: &Self) -> Result<Self, MergeError> {
        Ok(Self(self.0.max(other.0)))
    }
    fn compose(&self, other: &Self) -> Result<Self, MergeError> {
        self.0
            .checked_add(other.0)
            .map(Self)
            .ok_or_else(|| MergeError::new("delta overflow"))
    }
}

#[test]
fn composition_failure_keeps_joined_local_state_and_the_previous_delta() {
    let mut m = Mutator::new(Custom(0));
    m.apply_local(&Custom(1)).unwrap();
    assert!(m.apply_local(&Custom(u32::MAX)).is_err());
    assert_eq!(m.state(), &Custom(u32::MAX));
    assert_eq!(m.flush_delta(), Custom(1));
}

#[test]
fn enriched_heads_follow_the_dart_iteration_and_lww_tie_order() {
    let stamp = Hlc::new(1, 0, "a");
    let single = |value, ctx| MvRegister::single(value, stamp.clone(), ctx);
    let both =
        single("first", CausalContext::default()).join(&single("second", CausalContext::default()));
    let mut context = CausalContext::default();
    context.advance(&Hlc::new(2, 0, "b"));
    let incoming = single("first", context);
    let enriched = both.join(&incoming);
    assert_eq!(
        enriched.heads().iter().map(|h| h.value).collect::<Vec<_>>(),
        ["second", "first"]
    );
    assert_eq!(
        LwwRegister(both).join(&LwwRegister(incoming)).value(),
        Some(&"second")
    );
}

#[test]
fn nested_fields_delegate_custom_composition_and_report_mismatch_paths() {
    let kind = CrdtFieldType::<Custom>::new("custom");
    let inner = |v| CrdtMap::delta_put("x", v);
    let outer = |v| CrdtMap::delta_put(4, inner(v));
    let mut m = Mutator::new(CrdtMap::default());
    m.apply_local(&outer(kind.wrap(Custom(2)))).unwrap();
    m.apply_local(&outer(kind.wrap(Custom(3)))).unwrap();
    assert_eq!(kind.read(&m.state().0[&4].0["x"]).unwrap(), &Custom(3));
    assert_eq!(
        kind.read(&m.pending_delta().0[&4].0["x"]).unwrap(),
        &Custom(5)
    );
    let state = m.state().clone();
    let pending = m.pending_delta().clone();
    for wrong in [
        CrdtFieldType::new("other").wrap(Custom(2)),
        CrdtFieldType::new("custom").wrap(PnCounter::default()),
    ] {
        let expected = kind.wrap(Custom(3));
        assert_eq!(expected.join(&wrong), expected.try_join(&wrong));
        assert!(expected.compose(&wrong).is_err());
        let incoming = outer(wrong);
        let err = m.apply_local(&incoming).unwrap_err();
        assert_eq!(state.join(&incoming), Err(err.clone()));
        assert_eq!(state.compose(&incoming), Err(err.clone()));
        assert_eq!(err.path.len(), 2);
        assert_eq!(err.path[0].downcast_ref::<i32>(), Some(&4));
        assert_eq!(err.path[1].downcast_ref::<&str>(), Some(&"x"));
        assert_eq!(m.state(), &state);
        assert_eq!(m.pending_delta(), &pending);
    }
}

#[test]
fn heterogeneous_registry_checks_formats_and_keeps_previous_versions_readable() {
    let mut reg = CrdtMapFieldCodec::default();
    reg.register(CrdtFieldType::new("labels"), GSetCodec(StringCodec), 1)
        .unwrap();
    assert!(reg
        .register(CrdtFieldType::new("labels"), GSetCodec(IntCodec), 2)
        .is_err());
    assert!(reg
        .register(CrdtFieldType::new("labels"), GSetCodec(StringCodec), 1)
        .is_err());
    assert!(reg
        .register(CrdtFieldType::new(""), PnCounterCodec, 1)
        .is_err());
    assert!(reg
        .register(CrdtFieldType::new("count"), PnCounterCodec, 0)
        .is_err());
    assert!(matches!(
        reg.decode(&json!({"v":2,"type":"labels","state":null})),
        Err(CodecError::UnsupportedField { version: 2, .. })
    ));
    assert!(matches!(
        reg.decode(&json!({"v":2,"type":"labels"})),
        Err(CodecError::Invalid(_))
    ));
    assert!(reg
        .encode(&CrdtFieldType::new("labels").wrap(GSet::from([5_i64])))
        .is_err());
}

#[test]
fn stable_positions_and_stability_barrier_survive_reordered_delta_delivery() {
    let mut a = LamportClock::new("A", 0);
    let mut tree = Fugue::default();
    let parent = tree
        .apply_ops([FugueOp::Insert { at: 0, value: 1 }], &mut a)
        .unwrap();
    let anchor = tree.position_at(0).unwrap();
    let mut b = LamportClock::new("B", a.value());
    let child = tree
        .apply_ops([FugueOp::Insert { at: 1, value: 2 }], &mut b)
        .unwrap();
    assert_eq!(child.orphan_block_count(), 1);
    assert!(child.is_empty());
    let healed = child.joined(&parent).unwrap();
    assert_eq!(healed, tree);
    assert_eq!(tree.index_of(&anchor), Some(0));
    tree.delete_dot(&anchor);
    assert_eq!(tree.index_of(&anchor), None);
    assert_eq!(tree.value_at_dot(&anchor), Some(&1));
    let stable = tree.dots().collect();
    assert_eq!(tree.prune(&stable).unwrap(), tree); // Live child needs this anchor.
    tree.delete_at(0);
    assert_eq!(tree.prune(&stable).unwrap().block_count(), 0);
    let start = tree.insert_after(&anchor, 3, b.tick().unwrap()).unwrap();
    assert_ne!(start, Dot::origin());
    assert_eq!(tree.values(), [&3]);
}

#[test]
fn fugue_is_a_map_value_and_a_failed_batch_is_atomic() {
    let mut tree = Fugue::<i64>::default();
    let mut clk = LamportClock::new("A", u64::MAX - 1);
    let ops = [
        FugueOp::Insert { at: 0, value: 1 },
        FugueOp::Insert { at: 1, value: 2 },
    ];
    assert!(tree.apply_ops(ops, &mut clk).is_err());
    assert_eq!(clk.value(), u64::MAX - 1);
    assert!(tree.is_empty());
    let delta = tree
        .apply_ops([FugueOp::Insert { at: 0, value: 8 }], &mut clk)
        .unwrap();
    let mut m = Mutator::new(CrdtMap::default());
    m.apply_local(&CrdtMap::delta_put("numbers", delta))
        .unwrap();
    assert_eq!(m.flush_delta().0["numbers"], tree);
}

#[test]
fn clocks_respect_skew_and_context_keeps_unseen_replicas_concurrent() {
    let a = Hlc::new(10, 1, "A");
    let b = Hlc::new(400, 42, "B");
    assert_eq!(a.receive(&b, 11, Some(3)), Hlc::new(11, 1, "A"));
    assert_eq!(a.receive(&b, 11, None), Hlc::new(400, 43, "A"));
    let mut left = CausalContext::default();
    left.advance(&a);
    let mut right = CausalContext::default();
    right.advance(&b);
    assert!(left.is_concurrent_with(&right));
    left.merge(&right);
    assert!(left.dominates(&right));
    assert_eq!(left.to_string().parse::<CausalContext>().unwrap(), left);
    let tag = TaggedValue {
        value: 0,
        clock: a.clone(),
        context: left,
    };
    assert_eq!(tag.clock.increment(9), Hlc::new(10, 2, "A"));
}

#[test]
fn legacy_numeric_envelopes_and_counters_normalize_like_dart() {
    let restored = PnCounterCodec
        .decode(&json!({"v":1.0,"state":{"A":[3.9,1.0],"B":[-1,2]}}))
        .unwrap();
    assert_eq!(
        PnCounterCodec.encode(&restored).unwrap(),
        json!({"v":1,"state":{"A":[3,1],"B":[-1,2]}})
    );
    assert!(PnCounterCodec.decode(&json!({"v":2,"state":{}})).is_err());
    assert!(PnCounterCodec
        .decode(&json!({"v":1,"state":{"A":[0]}}))
        .is_err());
    assert_eq!(
        convergent::codec::DoubleCodec
            .encode_canonical_bytes(&(2_101_350_281_192_080.0 + 0.25))
            .unwrap(),
        b"2101350281192080.2"
    );
}

#[test]
fn field_version_upgrade_reads_the_original_representation() {
    struct Legacy;
    impl Codec<GSet<String>> for Legacy {
        fn encode(&self, value: &GSet<String>) -> convergent::codec::Result<serde_json::Value> {
            Ok(json!(value))
        }
        fn decode(&self, value: &serde_json::Value) -> convergent::codec::Result<GSet<String>> {
            serde_json::from_value(value.clone()).map_err(|e| CodecError::Invalid(e.to_string()))
        }
    }
    let mut reg = CrdtMapFieldCodec::default();
    reg.register(CrdtFieldType::new("labels"), GSetCodec(StringCodec), 2)
        .unwrap();
    reg.register(CrdtFieldType::new("labels"), Legacy, 1)
        .unwrap();
    let field = reg
        .decode(&json!({"type":"labels","v":1,"state":["y","x"]}))
        .unwrap();
    assert_eq!(
        reg.encode(&field).unwrap(),
        json!({"type":"labels","v":2,"state":{"v":1,"values":["x","y"]}})
    );
    let wrong = CrdtFieldType::new("labels").wrap(GSet::from([1_i64]));
    assert!(matches!(
        reg.encode(&wrong),
        Err(CodecError::FieldTypeMismatch(_))
    ));
}

#[test]
fn invalid_overlapping_delivery_preserves_the_original_replica() {
    let mut local = Fugue::<char>::default();
    local
        .insert_run(&Dot::origin(), Dot::new(1, "A"), &['a', 'b'])
        .unwrap();
    let old = local.clone();
    let mut incoming = Fugue::default();
    incoming
        .insert_after(&Dot::origin(), 'x', Dot::new(5, "B"))
        .unwrap();
    incoming
        .insert_after(&Dot::origin(), 'y', Dot::new(2, "A"))
        .unwrap();
    let error = MergeError::new("overlapping Fugue dots");
    assert_eq!(Crdt::join(&local, &incoming), Err(error.clone()));
    assert_eq!(local.compose(&incoming), Err(error));
    assert!(local.merge(&incoming).is_err());
    assert_eq!(local, old);
    let mut stale = LamportClock::new("A", 0);
    assert!(local
        .apply_ops(
            [FugueOp::RemoveAt(0), FugueOp::Insert { at: 0, value: 'c' }],
            &mut stale
        )
        .is_err());
    assert_eq!(local, old);
    assert_eq!(stale.value(), 0);
}
